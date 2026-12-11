//! 内置 Nexus Mods 浏览窗口（QQ 式外壳：自绘地址栏/标签栏 + 网页渲染区）。
//!
//! 架构：一个原生窗口挂多个 WebView（`Window::add_child`，Tauri unstable API）：
//! - `nexus-shell`：本地 HTML，画标签栏/地址栏/按钮，**有 IPC 权限**，负责发命令。
//! - `nexus-tab-N`：外部网页，**无任何 capability**，只渲染 Nexus 站点。
//!
//! 边界（刻意为之）：
//! - **不碰** nxm 解析与下载核心：网页里触发的 `nxm://` 一律原样交给
//!   `lib.rs::intake_nxm`，与协议拉起、单实例转交走完全相同的收件箱与事件链路。
//! - 只允许在窗口内导航到 `nexusmods.com` 及其子域；其余 **http/https** 交给系统浏览器，
//!   `file:` / `ms-*` / 其它 scheme 一律丢弃（交给 shell = 让页面执行本机程序）。
//! - 外壳与网页 WebView 各有独立 data_directory：Tauri 要求 browser args / 配置不同的
//!   实例必须用不同目录，共用会触发 `0x80070490`。
//! - 不关 WebView2 沙箱：这里加载第三方 CDN 与广告，`--no-sandbox` 没有收益只有风险。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::{
    webview::{NewWindowResponse, WebviewBuilder}, AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, WebviewUrl,
    Webview, Window, WindowBuilder, WindowEvent,
};

use crate::schema::{AppResult, CommandError};

/// 唯一窗口标签：重复点击只聚焦，不重复开窗。
pub const WINDOW_LABEL: &str = "nexus-browser";
/// 外壳 WebView 标签。
pub const SHELL_LABEL: &str = "nexus-shell";
/// 标签 WebView 前缀，序号由 TAB_SEQ 生成。
pub const TAB_PREFIX: &str = "nexus-tab-";
/// 单行浏览器工具栏的高度（逻辑像素）。
pub const SHELL_HEIGHT: f64 = 52.0;
/// 默认落地页。
pub const NEXUS_HOME: &str = "https://www.nexusmods.com/cyberpunk2077";
/// 标准 Edge UA。WebView2 默认 UA 含 `HeadlessChrome` / 无完整 Accept 头，
/// 会被 Cloudflare 判为机器人，验证页直接失败。这里伪装成正常 Edge 浏览器。
pub const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";

pub static TAB_OPERATIONS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static ACTIVE_TAB: Mutex<Option<String>> = Mutex::new(None);

static TAB_SEQ: AtomicUsize = AtomicUsize::new(0);

/// 每个标签的当前标题 / 地址。网页 WebView 没有 title getter，只能靠
/// on_document_title_changed 回调记录；导航时也在这里更新地址。
static TAB_META: OnceLock<Mutex<HashMap<String, (String, String)>>> = OnceLock::new();

fn tab_meta() -> &'static Mutex<HashMap<String, (String, String)>> {
    TAB_META.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 外壳监听此事件实时刷新标签标题。
pub const TAB_CHANGED_EVENT: &str = "nexus-browser-tabs-changed";

/// 外壳监听此事件拉取最新主题快照（主窗口切换皮肤/明暗/强调色时触发）。
pub const THEME_CHANGED_EVENT: &str = "nexus-browser-theme-changed";

/// 主窗口推过来的外观快照。外壳与主窗口是两份独立 WebView2 用户数据目录，
/// localStorage 不共享，只能由主进程转发计算后的 CSS 变量，保证两套界面同皮肤。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellTheme {
    /// 计算后的 CSS 变量（--bg / --accent-rgb / --btn-cut 等），键含前导 `--`。
    pub vars: HashMap<String, String>,
    /// 视觉风格 id（ncpd / arasaka2077 / modern）。
    pub style: String,
    /// 折算后的明暗（light / dark）。
    pub mode: String,
}

static SHELL_THEME: OnceLock<Mutex<ShellTheme>> = OnceLock::new();

fn shell_theme() -> &'static Mutex<ShellTheme> {
    SHELL_THEME.get_or_init(|| Mutex::new(ShellTheme::default()))
}

/// 每个标签的缩放比例（WebView 本身没有 getter，自己记一份）。
static TAB_ZOOM: OnceLock<Mutex<HashMap<String, f64>>> = OnceLock::new();

fn tab_zooms() -> &'static Mutex<HashMap<String, f64>> {
    TAB_ZOOM.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 一条标签的对外描述（给外壳页面渲染）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserTab {
    pub label: String,
    pub title: String,
    pub url: String,
    pub active: bool,
    pub zoom: f64,
}

/// 允许在窗口内停留的站点：nexusmods.com 及其子域。
///
/// 另放行 Cloudflare Turnstile 验证域名：Nexus 用 Cloudflare 人机验证，
/// 挑战脚本/iframe 来自 challenges.cloudflare.com；拦掉它验证页永远过不去，
/// 用户只会看到「浏览器扩展或网络配置不兼容」。这些域名只承载验证，不放行任意站点。
pub fn is_allowed_host(url: &tauri::Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    url.host_str()
        .map(|host| {
            let host = host.to_ascii_lowercase();
            host == "nexusmods.com"
                || host.ends_with(".nexusmods.com")
                || host == "challenges.cloudflare.com"
                || host == "cloudflare.com"
                || host.ends_with(".cloudflare.com")
        })
        .unwrap_or(false)
}

/// 只有 http/https 才允许「交给系统浏览器」。
pub fn is_external_link(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// WebView 内部产生的导航（空白页、内联数据、blob）放行，避免白屏。
pub fn is_internal_scheme(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "about" | "data" | "blob")
}

/// 内置窗口专属的 WebView2 用户数据目录。
///
/// 带 `-v2` 后缀：UA 与导航白名单改动后，旧 profile 里缓存的 Cloudflare
/// 失败页会被 WebView2 复用，导致改了代码仍看到同样的验证失败。换目录强制全新开始。
pub fn nexus_profile_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("EBWebView-Nexus-v2").join("nexus-tab-1")
}

/// 外壳 WebView 的数据目录（与网页 WebView 分开，避免配置冲突）。
fn shell_profile_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("EBWebView-Nexus-Shell")
}

/// 生成下一个标签 WebView 的 label。
fn next_tab_label() -> String {
    let n = TAB_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    format!("{TAB_PREFIX}{n}")
}

/// 当前窗口里所有标签 WebView 的 label（按创建顺序）。
fn tab_labels(window: &Window) -> Vec<String> {
    let mut labels: Vec<String> = window
        .webviews()
        .iter()
        .map(|w| w.label().to_string())
        .filter(|l| l.starts_with(TAB_PREFIX))
        .collect();
    labels.sort_by_key(|l| {
        l.strip_prefix(TAB_PREFIX)
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(usize::MAX)
    });
    labels
}

/// 构造落地页 URL（可选 mod/file 直达文件页）。
fn home_url(mod_id: Option<u64>, file_id: Option<u64>) -> AppResult<tauri::Url> {
    let mut home = NEXUS_HOME
        .parse::<tauri::Url>()
        .map_err(|err| CommandError::new("NEXUS_URL_INVALID", format!("默认地址无效：{err}")))?;
    if let Some(mod_id) = mod_id {
        home.set_path(&format!("/cyberpunk2077/mods/{mod_id}"));
        let mut query = home.query_pairs_mut();
        query.append_pair("tab", "files");
        if let Some(file_id) = file_id {
            query.append_pair("file_id", &file_id.to_string());
        }
    }
    Ok(home)
}

/// 判断 URL 是否允许作为初始地址（防注入：外壳传来的地址必须是 Nexus 站内）。
fn safe_initial_url(raw: &str) -> AppResult<tauri::Url> {
    let url = tauri::Url::parse(raw)
        .map_err(|err| CommandError::new("NEXUS_URL_INVALID", format!("地址无效：{err}")))?;
    if !is_allowed_host(&url) {
        return Err(CommandError::new(
            "NEXUS_URL_BLOCKED",
            "只允许打开 Nexus 站点".to_string(),
        ));
    }
    Ok(url)
}

fn tabs_changed(app: &AppHandle) {
    let _ = app.emit_to(SHELL_LABEL, TAB_CHANGED_EVENT, ());
}

fn handle_link(app: &AppHandle, url: &tauri::Url) {
    if url.scheme() == "nxm" {
        crate::intake_nxm(app, &[url.to_string()]);
    } else if is_external_link(url) {
        let _ = crate::open_via_explorer(url.as_str());
    }
}

fn logical_size(window: &Window) -> AppResult<LogicalSize<f64>> {
    let failed = |err: tauri::Error| CommandError::new("NEXUS_WINDOW_FAILED", err.to_string());
    let scale = window.scale_factor().map_err(failed)?;
    Ok(window.inner_size().map_err(failed)?.to_logical(scale))
}

fn require_tab(app: &AppHandle, label: &str) -> AppResult<Webview> {
    app.get_webview(label)
        .filter(|webview| label.starts_with(TAB_PREFIX) && webview.window().label() == WINDOW_LABEL)
        .ok_or_else(|| CommandError::new("NEXUS_TAB_MISSING", "标签不存在"))
}

#[cfg(windows)]
fn install_browser_shortcuts(webview: &Webview, app: AppHandle) {
    use webview2_com::{
        AcceleratorKeyPressedEventHandler,
        Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
        },
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT, VK_TAB,
    };

    let _ = webview.with_webview(move |platform| {
        let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, event| {
            let Some(event) = event else { return Ok(()) };
            let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
            let mut key = 0;
            // WebView2 calls the handler on the Windows UI thread with live event arguments.
            let action = unsafe {
                event.KeyEventKind(&mut kind)?;
                event.VirtualKey(&mut key)?;
                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                    || GetKeyState(i32::from(VK_CONTROL)) >= 0
                    || GetKeyState(i32::from(VK_MENU)) < 0
                {
                    return Ok(());
                }
                let shift = GetKeyState(i32::from(VK_SHIFT)) < 0;
                let action = match (key, shift) {
                    (0x4c, false) => "address",
                    (0x57, false) => "close",
                    (key, false) if key == u32::from(VK_TAB) => "next",
                    (key, true) if key == u32::from(VK_TAB) => "previous",
                    _ => return Ok(()),
                };
                event.SetHandled(true)?;
                action
            };
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if action == "address" {
                    if let Some(shell) = app.get_webview(SHELL_LABEL) {
                        let _ = shell.set_focus();
                    }
                }
                let _ = app.emit_to(SHELL_LABEL, "nexus-browser-shortcut", action);
            });
            Ok(())
        }));
        let mut token = 0;
        // The controller holds the callback for that tab's lifetime.
        let _ = unsafe { platform.controller().add_AcceleratorKeyPressed(&handler, &mut token) };
    });
}

/// 在窗口里新建一个网页 WebView 标签。
///
/// 注意：Windows 上 `add_child` 在同步 command 里会死锁，本函数由 async 命令调用。
fn add_tab(app: &AppHandle, data_dir: &Path, url: tauri::Url) -> AppResult<String> {
    let window = app
        .get_window(WINDOW_LABEL)
        .ok_or_else(|| CommandError::new("NEXUS_WINDOW_MISSING", "浏览窗口不存在".to_string()))?;
    let label = next_tab_label();
    let size = logical_size(&window)?;
    let previous = ACTIVE_TAB.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let zoom = previous.as_deref().map(zoom_of).unwrap_or(1.0);
    let nav_handle = app.clone();
    let popup_handle = app.clone();
    let popup_label = label.clone();
    let popup_data_dir = data_dir.to_path_buf();
    let home = url.to_string();
    tab_meta().lock().unwrap_or_else(|e| e.into_inner())
        .insert(label.clone(), ("Nexus".to_string(), home));

    let child = window.add_child(
        WebviewBuilder::new(&label, WebviewUrl::External(url))
            .user_agent(BROWSER_UA)
            .data_directory(nexus_profile_dir(data_dir))
            .on_navigation(move |url| {
                if is_allowed_host(url) || is_internal_scheme(url) {
                    return true;
                }
                handle_link(&nav_handle, url);
                false
            })
            .on_new_window(move |url, _features| {
                let handle = popup_handle.clone();
                let data_dir = popup_data_dir.clone();
                let opener = popup_label.clone();
                tauri::async_runtime::spawn(async move {
                    if is_allowed_host(&url) {
                        let _operation = TAB_OPERATIONS.lock().await;
                        if require_tab(&handle, &opener).is_ok() {
                            if let Err(err) = add_tab(&handle, &data_dir, url) {
                                let _ = handle.emit_to(SHELL_LABEL, "nexus-browser-error", err);
                            }
                        }
                    } else {
                        handle_link(&handle, &url);
                    }
                });
                NewWindowResponse::Deny
            })
            .on_page_load(|webview, payload| {
                let mut meta = tab_meta().lock().unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = meta.get_mut(webview.label()) {
                    entry.1 = payload.url().to_string();
                }
                drop(meta);
                tabs_changed(webview.app_handle());
            })
            .on_document_title_changed(|webview, title| {
                let mut meta = tab_meta().lock().unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = meta.get_mut(webview.label()) {
                    entry.0 = title;
                }
                drop(meta);
                tabs_changed(webview.app_handle());
            }),
        LogicalPosition::new(0.0, SHELL_HEIGHT),
        LogicalSize::new(size.width, (size.height - SHELL_HEIGHT).max(0.0)),
    );
    let result = match child {
        Ok(webview) => {
            #[cfg(windows)]
            install_browser_shortcuts(&webview, app.clone());
            let result = set_zoom(app, &label, zoom).and_then(|_| activate_tab(app, &label, true));
            if result.is_err() {
                let _ = webview.close();
                if let Some(previous) = previous {
                    let _ = activate_tab(app, &previous, true);
                }
            }
            result
        }
        Err(err) => Err(CommandError::new("NEXUS_TAB_FAILED", err.to_string())),
    };
    if result.is_err() {
        forget_tab(&label);
    }
    result.map(|_| label)
}

/// 打开（或聚焦）内置浏览器窗口。
pub fn open(app: &AppHandle, data_dir: &Path, mod_id: Option<u64>, file_id: Option<u64>) -> AppResult<()> {
    let home = home_url(mod_id, file_id)?;
    if let Some(existing) = app.get_window(WINDOW_LABEL) {
        // 已打开：把首页作为新标签，不覆盖用户当前标签。
        add_tab(app, data_dir, home)?;
        let _ = existing.unminimize();
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }

    // 空窗口（不带 WebView），随后 add_child 挂外壳与网页。
    let window = WindowBuilder::new(app, WINDOW_LABEL)
        .title("Nexus Mods — CyberDeck")
        .inner_size(1280.0, 860.0)
        .min_inner_size(900.0, 620.0)
        .center()
        .resizable(true)
        .visible(false)
        // 关掉 Windows 系统标题栏：外壳 HTML 自绘标题栏（与主窗口同款），
        // 拖动/双击最大化由 data-tauri-drag-region 交给 Tauri drag.js。
        .decorations(false)
        .build()
        .map_err(|err| {
            CommandError::new("NEXUS_WINDOW_FAILED", format!("无法创建浏览窗口：{err}"))
        })?;

    let resize_handle = app.clone();
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }) {
            let _ = relayout(&resize_handle);
        } else if matches!(event, WindowEvent::Destroyed) {
            ACTIVE_TAB.lock().unwrap_or_else(|e| e.into_inner()).take();
            tab_meta().lock().unwrap_or_else(|e| e.into_inner()).clear();
            tab_zooms().lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
    });
    let result = (|| {
        let size = logical_size(&window)?;
        window.add_child(
            WebviewBuilder::new(SHELL_LABEL, WebviewUrl::App("nexus-shell-v9.html".into()))
                .data_directory(shell_profile_dir(data_dir))
                .on_navigation(|url| matches!(url.scheme(), "tauri" | "http" | "https")
                    && matches!(url.host_str(), Some("tauri.localhost" | "tauri" | "localhost"))
                    && url.path() == "/nexus-shell-v9.html"),
            LogicalPosition::new(0.0, 0.0),
            LogicalSize::new(size.width, SHELL_HEIGHT),
        ).map_err(|err| CommandError::new("NEXUS_WINDOW_FAILED", err.to_string()))?;
        add_tab(app, data_dir, home)?;
        window.show().map_err(|err| CommandError::new("NEXUS_WINDOW_FAILED", err.to_string()))
    })();
    if result.is_err() {
        let _ = window.close();
    }
    result
}

/// 列出当前所有标签（外壳首次挂载时拉取）。
pub fn list_tabs(app: &AppHandle) -> AppResult<Vec<BrowserTab>> {
    let window = app
        .get_window(WINDOW_LABEL)
        .ok_or_else(|| CommandError::new("NEXUS_WINDOW_MISSING", "浏览窗口不存在".to_string()))?;
    let labels = tab_labels(&window);
    let active = ACTIVE_TAB.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let meta = tab_meta().lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut out = Vec::with_capacity(labels.len());
    for label in labels {
        let (title, observed_url) = meta
            .get(&label)
            .cloned()
            .unwrap_or_else(|| ("Nexus".to_string(), NEXUS_HOME.to_string()));
        let url = require_tab(app, &label).ok().and_then(|webview| webview.url().ok())
            .filter(|url| is_external_link(url)).map(|url| url.to_string())
            .unwrap_or(observed_url);
        out.push(BrowserTab {
            title,
            url,
            label: label.clone(),
            active: active.as_deref() == Some(label.as_str()),
            zoom: zoom_of(&label),
        });
    }
    Ok(out)
}

/// 外壳命令：新建标签。
pub fn new_tab(app: &AppHandle, data_dir: &Path, url: &str) -> AppResult<String> {
    add_tab(app, data_dir, safe_initial_url(url)?)
}

fn forget_tab(label: &str) {
    tab_meta().lock().unwrap_or_else(|e| e.into_inner()).remove(label);
    tab_zooms().lock().unwrap_or_else(|e| e.into_inner()).remove(label);
}

/// 关闭活动标签后选中邻近标签。最后一个标签关闭整个窗口。
pub fn close_tab(app: &AppHandle, label: &str, focus_page: bool) -> AppResult<()> {
    let webview = require_tab(app, label)?;
    let window = webview.window();
    let labels = tab_labels(&window);
    let index = labels.iter().position(|candidate| candidate == label)
        .ok_or_else(|| CommandError::new("NEXUS_TAB_MISSING", "标签不存在"))?;
    if labels.len() == 1 {
        return window_action(app, "close");
    }
    let was_active = ACTIVE_TAB.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == Some(label);
    if was_active {
        let next = labels.get(index + 1).unwrap_or(&labels[index.saturating_sub(1)]);
        activate_tab(app, next, focus_page)?;
    }
    if let Err(err) = webview.close() {
        if was_active {
            let _ = activate_tab(app, label, focus_page);
        }
        return Err(CommandError::new("NEXUS_TAB_FAILED", err.to_string()));
    }
    forget_tab(label);
    tabs_changed(app);
    Ok(())
}

/// 外壳命令：切换活动标签（其余隐藏）。
pub fn activate_tab(app: &AppHandle, label: &str, focus_page: bool) -> AppResult<()> {
    let target = require_tab(app, label)?;
    let failed = |err: tauri::Error| CommandError::new("NEXUS_TAB_FAILED", err.to_string());
    target.show().map_err(failed)?;
    for webview in target.window().webviews() {
        if webview.label().starts_with(TAB_PREFIX) && webview.label() != label {
            webview.hide().map_err(failed)?;
        }
    }
    *ACTIVE_TAB.lock().unwrap_or_else(|e| e.into_inner()) = Some(label.to_string());
    if focus_page {
        let _ = target.set_focus();
    }
    tabs_changed(app);
    Ok(())
}

/// 外壳命令：导航当前活动标签。
pub fn navigate(app: &AppHandle, label: &str, url: &str) -> AppResult<()> {
    let webview = require_tab(app, label)?;
    webview
        .navigate(safe_initial_url(url)?)
        .map_err(|err| CommandError::new("NEXUS_NAV_FAILED", err.to_string()))
}

/// 外壳命令：后退/前进/刷新/主页（用 WebView eval 走 history）。
pub fn history_action(app: &AppHandle, label: &str, action: &str) -> AppResult<()> {
    let webview = require_tab(app, label)?;
    let script = match action {
        "back" => "history.back()",
        "forward" => "history.forward()",
        "reload" => "location.reload()",
        "home" => return navigate(app, label, NEXUS_HOME),
        other => {
            return Err(CommandError::new(
                "NEXUS_ACTION_INVALID",
                format!("未知操作：{other}"),
            ))
        }
    };
    webview
        .eval(script)
        .map_err(|err| CommandError::new("NEXUS_ACTION_FAILED", err.to_string()))
}

/// 窗口尺寸变化时重新布局（外壳固定高度，网页占剩余）。
pub fn relayout(app: &AppHandle) -> AppResult<()> {
    let window = app
        .get_window(WINDOW_LABEL)
        .ok_or_else(|| CommandError::new("NEXUS_WINDOW_MISSING", "浏览窗口不存在".to_string()))?;
    let size = logical_size(&window)?;
    let body_h = (size.height - SHELL_HEIGHT).max(0.0);
    for webview in window.webviews() {
        if webview.label() == SHELL_LABEL {
            let _ = webview.set_size(LogicalSize::new(size.width, SHELL_HEIGHT));
        } else if webview.label().starts_with(TAB_PREFIX) {
            let _ = webview.set_position(LogicalPosition::new(0.0, SHELL_HEIGHT));
            let _ = webview.set_size(LogicalSize::new(size.width, body_h));
        }
    }
    Ok(())
}

/// 主题变量白名单：只接受外壳实际用到的 token，防止前端被攻破后注入任意 CSS。
const THEME_VAR_ALLOWLIST: &[&str] = &[
    "--bg", "--bg-rgb", "--bg-2", "--panel", "--panel-2", "--panel-3",
    "--line", "--line-soft", "--line-hot", "--text", "--text-2", "--muted", "--muted-2",
    "--accent", "--accent-rgb", "--accent-soft", "--accent-hover", "--accent-ink",
    "--accent-ink-rgb", "--accent-text", "--accent-text-rgb", "--accent-text-hover",
    "--cyan", "--red", "--green", "--orange", "--ok", "--warn", "--danger",
    "--font", "--display", "--mono", "--shadow", "--ui-scale",
    "--btn-cut", "--cut-panel", "--cut-card", "--cut-tile",
    "--nav-mark-width", "--nav-mark-glow", "--panel-rule-width", "--panel-rule-opacity",
    "--scanline-opacity", "--grid-opacity", "--corner-opacity",
];

/// 主窗口推送外观快照。
pub fn publish_theme(app: &AppHandle, theme: ShellTheme) -> AppResult<()> {
    let mut safe = ShellTheme {
        vars: theme
            .vars
            .into_iter()
            .filter(|(k, _)| THEME_VAR_ALLOWLIST.contains(&k.as_str()))
            .filter(|(_, v)| v.chars().count() <= 200)
            .collect(),
        style: theme.style.chars().take(32).collect(),
        mode: theme.mode.chars().take(16).collect(),
    };
    if safe.style != "ncpd" && safe.style != "arasaka2077" && safe.style != "modern" {
        safe.style = "ncpd".to_string();
    }
    if safe.mode != "light" && safe.mode != "dark" {
        safe.mode = "dark".to_string();
    }
    {
        let mut slot = shell_theme().lock().unwrap_or_else(|e| e.into_inner());
        *slot = safe;
    }
    let _ = app.emit_to(SHELL_LABEL, THEME_CHANGED_EVENT, ());
    Ok(())
}

/// 外壳读取当前外观快照。
pub fn current_theme() -> ShellTheme {
    shell_theme()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// 缩放范围钳制（0.5x–2.0x），抽成纯函数便于测试。
fn clamp_zoom(factor: f64) -> f64 {
    if !factor.is_finite() { return 1.0; }
    factor.clamp(0.5, 2.0)
}

/// 设置标签缩放（0.5–2.0）。新标签继承当前缩放值，避免每次开标签都回到 100%。
pub fn set_zoom(app: &AppHandle, label: &str, factor: f64) -> AppResult<f64> {
    let factor = clamp_zoom(factor);
    let webview = require_tab(app, label)?;
    webview
        .set_zoom(factor)
        .map_err(|err| CommandError::new("NEXUS_ZOOM_FAILED", err.to_string()))?;
    {
        let mut zooms = tab_zooms().lock().unwrap_or_else(|e| e.into_inner());
        zooms.insert(label.to_string(), factor);
    }
    Ok(factor)
}

/// 读取标签当前缩放。
pub fn zoom_of(label: &str) -> f64 {
    tab_zooms()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(label)
        .copied()
        .unwrap_or(1.0)
}

/// 窗口控制：外壳自绘标题栏用（窗口无系统装饰）。
pub fn window_action(app: &AppHandle, action: &str) -> AppResult<()> {
    let window = app
        .get_window(WINDOW_LABEL)
        .ok_or_else(|| CommandError::new("NEXUS_WINDOW_MISSING", "浏览窗口不存在".to_string()))?;
    match action {
        "minimize" => window.minimize(),
        "maximize" => {
            if window.is_maximized().unwrap_or(false) {
                window.unmaximize()
            } else {
                window.maximize()
            }
        }
        "close" => window.close(),
        other => {
            return Err(CommandError::new(
                "NEXUS_ACTION_INVALID",
                format!("未知窗口操作：{other}"),
            ))
        }
    }
    .map_err(|err| CommandError::new("NEXUS_WINDOW_FAILED", err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(value: &str) -> tauri::Url {
        value.parse().expect("test url")
    }

    #[test]
    fn nexus_profile_is_separate_from_main_webview_profile() {
        let dir = std::path::Path::new("cyberdeck-data");
        let nexus = nexus_profile_dir(dir);
        assert_eq!(nexus, dir.join("EBWebView-Nexus-v2").join("nexus-tab-1"));
        assert_ne!(nexus, dir.join("EBWebView"));
        assert_ne!(shell_profile_dir(dir), nexus);
    }

    #[test]
    fn tab_labels_are_prefixed() {
        let label = next_tab_label();
        assert!(label.starts_with(TAB_PREFIX));
        assert!(label.strip_prefix(TAB_PREFIX).unwrap().parse::<usize>().is_ok());
    }

    #[test]
    fn allows_nexus_root_and_subdomains() {
        assert!(is_allowed_host(&parse("https://nexusmods.com/cyberpunk2077")));
        assert!(is_allowed_host(&parse(
            "https://www.nexusmods.com/cyberpunk2077/mods/107"
        )));
        assert!(is_allowed_host(&parse("https://users.nexusmods.com/login")));
        assert!(is_allowed_host(&parse("http://nexusmods.com/")));
    }

    /// 页面里的 `file:` / `ms-*` 链接不能进 shell（2026-11-10 自检 P1-2）。
    #[test]
    fn only_http_links_go_to_shell() {
        assert!(is_external_link(&parse("https://www.google.com/")));
        assert!(is_external_link(&parse("http://example.com/")));
        assert!(!is_external_link(&parse(
            "file:///C:/Windows/System32/calc.exe"
        )));
        assert!(!is_external_link(&parse("ms-settings:privacy")));
        assert!(!is_external_link(&parse("javascript:alert(1)")));
    }

    #[test]
    fn rejects_lookalike_and_external_hosts() {
        assert!(!is_allowed_host(&parse("https://evilnexusmods.com/")));
        assert!(!is_allowed_host(&parse("https://nexusmods.com.evil.com/")));
        assert!(!is_allowed_host(&parse("https://www.google.com/")));
        assert!(!is_allowed_host(&parse("nxm://cyberpunk2077/mods/107")));
    }

    /// Cloudflare Turnstile 验证域名必须放行，否则 Nexus 进不去。
    #[test]
    fn allows_cloudflare_challenge_hosts() {
        assert!(is_allowed_host(&parse("https://challenges.cloudflare.com/turnstile/v0/api.js")));
        assert!(is_allowed_host(&parse("https://www.cloudflare.com/")));
        assert!(!is_allowed_host(&parse("https://challenges.cloudflare.com.evil.com/")));
    }

    #[test]
    fn allows_internal_schemes_only() {
        assert!(is_internal_scheme(&parse("about:blank")));
        assert!(is_internal_scheme(&parse(
            "data:text/html,<p>hi</p>"
        )));
        assert!(!is_internal_scheme(&parse("javascript:alert(1)")));
        assert!(!is_internal_scheme(&parse(
            "https://www.nexusmods.com/"
        )));
    }

    #[test]
    fn nxm_scheme_is_detected_by_caller() {
        assert_eq!(parse("nxm://cyberpunk2077/mods/107").scheme(), "nxm");
    }

    #[test]
    fn zoom_is_clamped_to_sane_range() {
        assert_eq!(clamp_zoom(0.1), 0.5);
        assert_eq!(clamp_zoom(5.0), 2.0);
        assert_eq!(clamp_zoom(1.0), 1.0);
        assert_eq!(clamp_zoom(f64::NAN), 1.0);
    }

    #[test]
    fn safe_initial_url_blocks_non_nexus() {
        assert!(safe_initial_url("https://www.nexusmods.com/cyberpunk2077").is_ok());
        assert!(safe_initial_url("https://evil.com/").is_err());
        assert!(safe_initial_url("file:///C:/Windows/System32/calc.exe").is_err());
    }

    /// 主题快照只接受白名单变量，防止被攻破的前端往外壳注任意 CSS。
    #[test]
    fn theme_var_allowlist_covers_shell_tokens_only() {
        assert!(THEME_VAR_ALLOWLIST.contains(&"--accent-rgb"));
        assert!(THEME_VAR_ALLOWLIST.contains(&"--btn-cut"));
        assert!(!THEME_VAR_ALLOWLIST.contains(&"--custom-injected"));
        assert_eq!(THEME_VAR_ALLOWLIST.len(), 45);
    }
}
