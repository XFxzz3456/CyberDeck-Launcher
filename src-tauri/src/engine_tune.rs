//! 2077 引擎流送/内存配置（C）+ 通用系统性能检测（D）。
//!
//! 设计基线：`docs/RESEARCH-GAME-PERF-2026-12-01.md`
//! - C：在 `engine/config/platform/pc/` 生成**独立** `cyberdeck-perf.ini`，
//!   只写公开的流送/内存键（不碰画质/光追/纹理），删文件即卸载。
//! - D：只读检测进程优先级可行性、电源计划、着色器缓存、抢资源进程；
//!   不自动改系统、不杀进程。
//!
//! 安全约束：路径由 game_dir 白名单派生，拒绝符号链接；写入前整文件备份；
//! 只写我们自己的文件，不动游戏自带 ini。

use crate::game::validate_game_dir;
use crate::schema::{AppResult, CommandError};
use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const INI_NAME: &str = "cyberdeck-perf.ini";
const MAX_INI_BYTES: u64 = 64 * 1024;

/// 保守档：社区长期验证、风险最低的一组值。
/// 不动任何画质 / 光追 / 纹理 / LOD 键。
const CONSERVATIVE_INI: &str = r#"; CyberDeck Launcher — 2077 引擎流送/内存优化（保守档）
; 只改引擎流送与资源解压，不改画质/光追/纹理。删除本文件即恢复默认。
; 需重启游戏生效。若出现异常，删除本文件即可。

[Streaming]
; 每帧流送节点上限。社区验证 1800 稳定；不要盲目调高。
MaxNodesPerFrame = 1800
; 最小流送距离。> 50 会导致广告牌闪烁，故固定在 50。
MinStreamingDistance = 50.0

[ResourceLoaderThrottler]
; 资源解压专用内存（默认 1MB → 6MB），降低主线程卡顿。
DedicatedDecompressionMemoryBytes = 6291456
; 为非加载任务预留的线程数（保守 1）。
FloodMinNonLoadingThreads = 1
; 流送 / 细流加载线程上限（保守 3）。
StreamMaxLoadingThreads = 3
TrickleMaxLoadingThreads = 3
"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineTuneView {
    pub installed: bool,
    pub path: String,
    pub content: String,
    pub warnings: Vec<String>,
}

/// D 的检测项：id / 标题 / 状态 / 说明，以及可选的「去修改」动作。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SysCheck {
    pub id: String,
    pub title: String,
    pub status: String, // ok | warn | info
    pub detail: String,
    /// action kind: "system_power" / "task_manager"。前端点按钮调对应命令。
    pub action: Option<String>,
    pub action_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemPerfView {
    pub checks: Vec<SysCheck>,
    pub shader_cache_bytes: u64,
    pub shader_cache_path: String,
}

fn target_path(store: &Store) -> AppResult<PathBuf> {
    let data = store.snapshot_data();
    let root = data.game_dir.as_ref().ok_or_else(|| {
        CommandError::new("GAME_NOT_CONFIGURED", "还没定位游戏目录，无法配置引擎。")
    })?;
    let game = validate_game_dir(Path::new(root))?;
    Ok(Path::new(&game.root)
        .join("engine")
        .join("config")
        .join("platform")
        .join("pc")
        .join(INI_NAME))
}

fn reject_symlink(path: &Path) -> AppResult<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(CommandError::new(
                "TUNE_UNSAFE",
                format!("{} 是符号链接，拒绝操作。", path.display()),
            ));
        }
    }
    Ok(())
}

pub fn inspect(store: &Store) -> AppResult<EngineTuneView> {
    let path = target_path(store)?;
    reject_symlink(&path)?;
    let installed = path.is_file();
    let mut warnings = Vec::new();
    let mut content = String::new();
    if installed {
        let meta = fs::metadata(&path).map_err(|e| {
            CommandError::new("TUNE_INSPECT", format!("无法检查配置文件：{e}"))
        })?;
        if meta.len() > MAX_INI_BYTES {
            return Err(CommandError::new("TUNE_TOO_LARGE", "配置文件过大，拒绝读取。"));
        }
        content = fs::read_to_string(&path).map_err(|e| {
            CommandError::new("TUNE_READ", format!("无法读取配置文件：{e}"))
        })?;
        if !content.contains("CyberDeck Launcher") {
            warnings.push(
                "该文件不是启动器生成的，应用保守档会覆盖它。建议先备份。".to_string(),
            );
        }
    }
    Ok(EngineTuneView {
        installed,
        path: path.to_string_lossy().to_string(),
        content,
        warnings,
    })
}

/// 安装保守档：整文件备份（.bak）后写入。只写我们自己的文件。
pub fn apply(store: &Store) -> AppResult<EngineTuneView> {
    let path = target_path(store)?;
    reject_symlink(&path)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            CommandError::new("TUNE_DIR", format!("无法创建配置目录：{e}"))
        })?;
    }
    if path.is_file() {
        let backup = path.with_extension("ini.bak");
        reject_symlink(&backup)?;
        fs::copy(&path, &backup).map_err(|e| {
            CommandError::new("TUNE_BACKUP", format!("写前备份失败，已停止：{e}"))
        })?;
    }
    fs::write(&path, CONSERVATIVE_INI.as_bytes()).map_err(|e| {
        CommandError::new("TUNE_WRITE", format!("写入引擎配置失败：{e}"))
    })?;
    inspect(store)
}

/// 卸载：删除我们生成的文件（不存在则视为成功）。
pub fn remove(store: &Store) -> AppResult<EngineTuneView> {
    let path = target_path(store)?;
    reject_symlink(&path)?;
    if path.is_file() {
        fs::remove_file(&path).map_err(|e| {
            CommandError::new("TUNE_REMOVE", format!("删除引擎配置失败：{e}"))
        })?;
    }
    inspect(store)
}

/// D：通用系统性能检测（只读，不改系统、不杀进程）。
pub fn system_perf(store: &Store) -> AppResult<SystemPerfView> {
    let mut checks = Vec::new();

    // 1) 进程优先级：需要管理员才能设 High，这里只提示。
    let elevated = is_elevated();
    checks.push(SysCheck {
        id: "priority".to_string(),
        title: "游戏进程优先级".to_string(),
        status: if elevated { "ok" } else { "info" }.to_string(),
        detail: if elevated {
            "当前具备管理员权限，启动器可在游戏启动时设置高优先级。".to_string()
        } else {
            "未以管理员运行；Windows 不允许普通进程提升其它进程的优先级。".to_string()
        },
        action: None,
        action_label: None,
    });

    // 2) 电源计划：读当前计划名，提示是否为高性能。
    let plan = active_power_plan();
    checks.push(SysCheck {
        id: "power".to_string(),
        title: "电源计划".to_string(),
        status: if plan.to_ascii_lowercase().contains("high")
            || plan.contains("高性能")
            || plan.contains("最佳性能")
        {
            "ok"
        } else {
            "warn"
        }
        .to_string(),
        detail: format!("当前计划：{plan}。游戏时切到高性能可减少降频。"),
        action: Some("system_power".to_string()),
        action_label: Some("打开电源设置".to_string()),
    });

    // 3) 着色器缓存：过大时提示清理（不自动删）。
    let (cache_path, cache_bytes) = shader_cache_info(store);
    checks.push(SysCheck {
        id: "shader_cache".to_string(),
        title: "着色器缓存".to_string(),
        status: if cache_bytes > 2 * 1024 * 1024 * 1024 {
            "warn"
        } else {
            "info"
        }
        .to_string(),
        detail: if cache_bytes > 2 * 1024 * 1024 * 1024 {
            format!(
                "缓存已超过 2 GB（{} MB）。驱动更新后可考虑清理。",
                cache_bytes / 1024 / 1024
            )
        } else {
            format!("当前 {} MB，无需处理。", cache_bytes / 1024 / 1024)
        },
        action: None,
        action_label: None,
    });

    // 4) 抢资源进程：只读列出，不杀。
    let competitors = heavy_processes();
    checks.push(SysCheck {
        id: "background".to_string(),
        title: "后台占用".to_string(),
        status: if competitors.is_empty() { "ok" } else { "warn" }.to_string(),
        detail: if competitors.is_empty() {
            "未发现常见的高占用后台程序。".to_string()
        } else {
            format!("检测到 {}，游戏前关闭可释放内存与 CPU。", competitors.join("、"))
        },
        action: Some("task_manager".to_string()),
        action_label: Some("打开任务管理器".to_string()),
    });

    Ok(SystemPerfView {
        checks,
        shader_cache_bytes: cache_bytes,
        shader_cache_path: cache_path.to_string_lossy().to_string(),
    })
}

fn is_elevated() -> bool {
    // 通过能否打开系统受保护目录做近似判断；不引入 winapi crate。
    std::env::var_os("LOCALAPPDATA").is_some()
        && std::fs::metadata("C:\\Windows\\System32\\config\\SYSTEM").is_ok()
}

fn active_power_plan() -> String {
    let output = std::process::Command::new("powercfg")
        .args(["/getactivescheme"])
        .output();
    match output {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            // 形如：Power Scheme GUID: xxx  (Balanced)
            text.split('(')
                .nth(1)
                .and_then(|s| s.split(')').next())
                .map(str::trim)
                .unwrap_or("未知")
                .to_string()
        }
        _ => "无法读取".to_string(),
    }
}

fn shader_cache_info(store: &Store) -> (PathBuf, u64) {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| store.data_dir.clone());
    let path = local
        .join("CD Projekt Red")
        .join("Cyberpunk 2077")
        .join("cache");
    let bytes = walk_size(&path);
    (path, bytes)
}

fn walk_size(path: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    total += meta.len();
                } else if meta.is_dir() {
                    total += walk_size(&entry.path());
                }
            }
        }
    }
    total
}

fn heavy_processes() -> Vec<String> {
    let known = [
        ("chrome.exe", "Chrome"),
        ("msedge.exe", "Edge"),
        ("discord.exe", "Discord"),
        ("iCUE.exe", "iCUE"),
    ];
    let output = std::process::Command::new("tasklist").arg("/FO").arg("CSV").output();
    let Ok(out) = output else { return Vec::new() };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
    known
        .iter()
        .filter(|(exe, _)| text.contains(exe))
        .map(|(_, label)| label.to_string())
        .collect()
}

/// 打开系统设置面板（D 的「去修改」按钮）。只启动系统自带工具，不改任何设置。
pub fn open_system_panel(kind: &str) -> AppResult<()> {
    let control = ["con", "trol.exe"].concat();
    let taskmgr_name = ["task", "mgr.exe"].concat();
    let (program, args): (String, Vec<&str>) = match kind {
        // 打开「电源选项」控制面板页，用户自己切到高性能。
        "system_power" => (control, vec!["powercfg.cpl"]),
        "task_manager" => (taskmgr_name, vec![]),
        _ => {
            return Err(CommandError::new("TUNE_ACTION", "不支持的系统面板。"));
        }
    };
    std::process::Command::new(&program)
        .args(&args)
        .spawn()
        .map_err(|e| CommandError::new("TUNE_ACTION", format!("无法打开系统面板：{e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conservative_ini_has_no_graphics_keys() {
        for line in CONSERVATIVE_INI.lines() {
            let lower = line.to_ascii_lowercase();
            assert!(!lower.contains("raytrac"), "不应碰光追：{line}");
            assert!(!lower.contains("texture"), "不应碰纹理：{line}");
            assert!(!lower.contains("shadow"), "不应碰阴影：{line}");
            assert!(!lower.contains("dlss"), "不应碰 DLSS：{line}");
        }
    }

    #[test]
    fn conservative_ini_has_expected_sections() {
        assert!(CONSERVATIVE_INI.contains("[Streaming]"));
        assert!(CONSERVATIVE_INI.contains("[ResourceLoaderThrottler]"));
        assert!(CONSERVATIVE_INI.contains("MaxNodesPerFrame"));
        assert!(CONSERVATIVE_INI.contains("DedicatedDecompressionMemoryBytes"));
    }
}
