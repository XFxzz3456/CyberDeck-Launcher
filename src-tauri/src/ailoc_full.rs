//! 全类型汉化覆盖层（P1 归档内文本 / P2 脚本类文本）。
//!
//! 设计基线：`docs/ARCH-FULL-LOCALIZATION-2026-11-08.md` §5.1。五条硬约束：
//! 1. 覆盖只认 `deployed_files` 清单里的目标，绝不按文件名猜游戏目录路径；
//! 2. 写入前把原文件原子备份到 `data_dir/ai-loc-backups/<modId>/`；
//! 3. 独立 `full-manifest.json` 登记 target / backup / size / mtime / 指纹，不动 state schema；
//! 4. 恢复前比对 size / mtime，被外部改过就拒绝自动恢复并告警；
//! 5. 覆盖清单在计划页 warnings 里回显，由既有勾选门确认后才执行。
//!
//! staging 母本**永不修改**：所有译文产物只写游戏目录（有备份）或独立 overlay 目录。
//! CLI 参数在 WolvenKit 版本间有差异，全部走「多形态尝试 + 产物校验」，失败只记
//! warning，不阻断其它载体，也不留下半成品。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use walkdir::WalkDir;

use crate::installer::file_stamp;
use crate::schema::{AiLocCoverage, AppResult, DeployedFile, LinkType, ModEntry};
use crate::store::{now_iso, safe_join, Store};

const MAX_CARRIER_FILES: usize = 24;
const MAX_TEXTS: usize = 400;
const MAX_TEXT_CHARS: usize = 1200;
const MANIFEST_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CarrierKind {
    Archive,
    Lua,
    Reds,
    /// 独立 .inkwidget 资源（不在 .archive 内），按文本载体处理。
    InkWidget,
    /// TweakXL 的 .tweak / .yaml / .yml 表驱动文案。
    Tweak,
}

#[derive(Debug, Clone)]
pub struct Carrier {
    pub rel: String,
    pub kind: CarrierKind,
}

/// 只读扫描：P1/P2 能处理的载体（`.archive` / `.lua` / `.reds`）。
pub fn collect_carriers(staging: &Path) -> Vec<Carrier> {
    let mut out = Vec::new();
    if !staging.is_dir() {
        return out;
    }
    for item in WalkDir::new(staging)
        .max_depth(8)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !item.file_type().is_file() || out.len() >= MAX_CARRIER_FILES {
            continue;
        }
        let ext = item
            .path()
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let kind = match ext.as_str() {
            "archive" => CarrierKind::Archive,
            "lua" => CarrierKind::Lua,
            "reds" | "redscript" => CarrierKind::Reds,
            "inkwidget" => CarrierKind::InkWidget,
            "tweak" | "yaml" | "yml" => CarrierKind::Tweak,
            _ => continue,
        };
        let rel = item
            .path()
            .strip_prefix(staging)
            .unwrap_or(item.path())
            .to_string_lossy()
            .replace('\\', "/");
        out.push(Carrier { rel, kind });
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    out
}

pub fn has_carriers(staging: &Path) -> bool {
    !collect_carriers(staging).is_empty()
}

/// 覆盖型目标：只认部署清单里已登记的对应文件。
fn deployed_target<'a>(entry: &'a ModEntry, carrier: &Carrier) -> Option<&'a DeployedFile> {
    let name = Path::new(&carrier.rel)
        .file_name()?
        .to_string_lossy()
        .to_ascii_lowercase();
    entry.deployed_files.iter().find(|file| {
        Path::new(&file.relative_path)
            .file_name()
            .map(|item| item.to_string_lossy().to_ascii_lowercase() == name)
            .unwrap_or(false)
    })
}

/// 计划页回显：将被覆盖的相对路径清单（只读，不写任何文件）。
pub fn planned_overlays(entry: &ModEntry, staging: &Path) -> Vec<String> {
    collect_carriers(staging)
        .into_iter()
        .filter(|carrier| carrier.kind != CarrierKind::Archive)
        .filter_map(|carrier| deployed_target(entry, &carrier).map(|file| file.relative_path.clone()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Audit visible literals independently of the narrower automatic rewrite rules.
pub fn scan_menu_coverage(entry: &ModEntry, staging: &Path, game_root: Option<&Path>) -> Vec<AiLocCoverage> {
    static MENU: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r#"(?i)@runtimeProperty\("ModSettings\.(mod|category|displayName|description|displayValues\.[^"]+)"\s*,\s*"((?:\\.|[^"\\])*)""#,
            r#"|\b(ImGui\.(?:Begin|Text|TextWrapped|Button|Checkbox|SetTooltip)\(\s*|\w+\.addTab\(\s*"[^"]*"\s*,\s*)(?:"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)')"#,
            r#"|\b(modDisplayName|titleIsEnabled|titleIsDisabled|titleIsPreGame|title|tooltips|header\d*)\s*=\s*(?:"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)')"#,
        )).expect("menu coverage regex")
    });
    let mut files = BTreeMap::new();
    let script = |path: &Path| path.extension().and_then(|ext| ext.to_str())
        .is_some_and(|ext| ["lua", "reds", "redscript"].iter().any(|kind| ext.eq_ignore_ascii_case(kind)));
    let mut deployed_sources = BTreeSet::new();
    if let Some(root) = game_root {
        for file in &entry.deployed_files {
            if let Ok(path) = safe_join(root, &file.relative_path) {
                if script(&path) && path.is_file() && crate::store::is_within(root, &path) {
                    files.insert(file.relative_path.clone(), (path, true));
                    if let Ok(source) = fs::canonicalize(&file.source) {
                        deployed_sources.insert(source);
                    }
                }
            }
        }
    }
    for item in WalkDir::new(staging).max_depth(12).into_iter().filter_map(Result::ok) {
        let path = item.path();
        if item.file_type().is_file() && script(path)
            && !fs::canonicalize(path).is_ok_and(|path| deployed_sources.contains(&path))
        {
            if let Ok(relative) = path.strip_prefix(staging) {
                files.entry(relative.to_string_lossy().replace('\\', "/"))
                    .or_insert_with(|| (path.to_owned(), false));
            }
        }
    }
    let mut rows = Vec::new();
    for (file, (path, deployed)) in files {
        if !fs::metadata(&path).is_ok_and(|meta| meta.len() <= 2 * 1024 * 1024) {
            continue;
        }
        let Ok(raw) = fs::read_to_string(path) else { continue };
        for (line, value) in raw.lines().enumerate() {
            let value = value.trim_start();
            if value.starts_with("--") || value.starts_with("//") {
                continue;
            }
            for captures in MENU.captures_iter(value) {
                let Some(text) = [2, 4, 5, 7, 8].into_iter().find_map(|index| captures.get(index)) else { continue };
                if text.as_str().trim().is_empty() {
                    continue;
                }
                rows.push(AiLocCoverage {
                    source_file: file.clone(),
                    location: (line + 1).to_string(),
                    text: text.as_str().chars().take(500).collect(),
                    deployed,
                });
                if rows.len() == 1200 {
                    return rows;
                }
            }
        }
    }
    rows
}

// ── P1：CR2W 可读 JSON ──────────────────────────────────────────────────────

/// 抽出 onscreens / subtitles 条目里的可见文本，返回 `(JSON pointer, 原文)`。
/// `primaryKey` / `secondaryKey` / `stringId` 一律不动，改了文本就找不到归属。
pub fn cr2w_texts(value: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(entries) = value
        .pointer("/Data/RootChunk/root/Data/entries")
        .and_then(|item| item.as_array())
    else {
        return out;
    };
    for (index, entry) in entries.iter().enumerate() {
        for field in ["femaleVariant", "maleVariant"] {
            if let Some(text) = entry.get(field).and_then(|item| item.as_str()) {
                if !text.trim().is_empty() {
                    out.push((
                        format!("/Data/RootChunk/root/Data/entries/{index}/{field}"),
                        text.to_string(),
                    ));
                }
            }
        }
    }
    out
}

/// 把译文写回指针位置；未翻出来的保持原文。
pub fn apply_cr2w_texts(value: &mut Value, translated: &[(String, Option<String>)]) {
    for (pointer, text) in translated {
        if let Some(text) = text {
            if let Some(slot) = value.pointer_mut(pointer) {
                *slot = Value::String(text.clone());
            }
        }
    }
}

fn run_cli(cli: &Path, args: &[String]) -> Result<(), String> {
    let out = Command::new(cli)
        .args(args)
        .output()
        .map_err(|err| err.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let tail = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Err(format!(
        "退出码 {:?}：{}",
        out.status.code(),
        tail.chars().take(300).collect::<String>()
    ))
}

fn snapshot(dir: &Path) -> BTreeSet<PathBuf> {
    fs::read_dir(dir)
        .map(|list| {
            list.flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_file())
                .collect()
        })
        .unwrap_or_default()
}

fn newest_new_file(dir: &Path, before: &BTreeSet<PathBuf>, json_only: bool) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && !before.contains(path))
        .filter(|path| {
            !json_only
                || path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext.eq_ignore_ascii_case("json"))
                    .unwrap_or(false)
        })
        .collect();
    found.sort();
    found.pop()
}

/// CR2W → 可读 JSON。WolvenKit 8.x 用 `convert serialize`，旧版用 `export`。
fn serialize_cr2w(cli: &Path, file: &Path, out_dir: &Path) -> Result<(PathBuf, Value), String> {
    let before = snapshot(out_dir);
    let mut last = String::new();
    for args in [
        vec![
            "convert".to_string(),
            "serialize".to_string(),
            "-p".to_string(),
            file.to_string_lossy().to_string(),
            "-o".to_string(),
            out_dir.to_string_lossy().to_string(),
        ],
        vec![
            "export".to_string(),
            "-p".to_string(),
            file.to_string_lossy().to_string(),
            "-o".to_string(),
            out_dir.to_string_lossy().to_string(),
        ],
    ] {
        if let Err(err) = run_cli(cli, &args) {
            last = err;
            continue;
        }
        if let Some(path) = newest_new_file(out_dir, &before, true) {
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                    if !cr2w_texts(&value).is_empty() {
                        return Ok((path, value));
                    }
                }
            }
        }
    }
    Err(format!("无法把 CR2W 序列化成可读 JSON：{last}"))
}

/// 可读 JSON → CR2W。`convert deserialize` / `import --keep` 两种形态。
fn deserialize_cr2w(cli: &Path, file: &Path, out_dir: &Path) -> Result<PathBuf, String> {
    let before = snapshot(out_dir);
    let mut last = String::new();
    for args in [
        vec![
            "convert".to_string(),
            "deserialize".to_string(),
            "-p".to_string(),
            file.to_string_lossy().to_string(),
            "-o".to_string(),
            out_dir.to_string_lossy().to_string(),
        ],
        vec![
            "import".to_string(),
            "-p".to_string(),
            file.to_string_lossy().to_string(),
            "-o".to_string(),
            out_dir.to_string_lossy().to_string(),
            "--keep".to_string(),
        ],
    ] {
        if let Err(err) = run_cli(cli, &args) {
            last = err;
            continue;
        }
        if let Some(path) = newest_new_file(out_dir, &before, false) {
            return Ok(path);
        }
    }
    Err(format!("无法把译文转回 CR2W：{last}"))
}

fn unbundle(cli: &Path, archive: &Path, out_dir: &Path) -> Result<(), String> {
    let args = vec![
        "unbundle".to_string(),
        "-p".to_string(),
        archive.to_string_lossy().to_string(),
        "-o".to_string(),
        out_dir.to_string_lossy().to_string(),
    ];
    run_cli(cli, &args)
}

fn pack(cli: &Path, source: &Path, output: &Path) -> Result<(), String> {
    let _ = fs::remove_file(output);
    let mut last = String::new();
    for args in [
        vec![
            "pack".to_string(),
            "-p".to_string(),
            source.to_string_lossy().to_string(),
            "-o".to_string(),
            output.to_string_lossy().to_string(),
        ],
        vec![
            "pack".to_string(),
            source.to_string_lossy().to_string(),
            "-o".to_string(),
            output.to_string_lossy().to_string(),
        ],
    ] {
        if let Err(err) = run_cli(cli, &args) {
            last = err;
            continue;
        }
        if output.is_file() {
            return Ok(());
        }
    }
    Err(format!("打包未产出 .archive：{last}"))
}

// ── P2：脚本类显示文本 ─────────────────────────────────────────────────────

/// 只取「显示类赋值」的字符串，避免把用于逻辑比较的键翻成中文。
fn display_regex(kind: CarrierKind) -> &'static Regex {
    if kind == CarrierKind::Reds {
        &REDS_DISPLAY_RE
    } else {
        // Lua / InkWidget / TweakXL 都以 `key = "text"` 或 `key: "text"` 形式出现。
        &INI_DISPLAY_RE
    }
}

/// 两条都是编译期常量，用 LazyLock 只编译一次，避免每次调用都 expect。
static REDS_DISPLAY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\blet\s+\w*(text|label|message|title|desc|name|caption)\w*\s*=\s*(?:"([^"\\]*)"|'([^'\\]*)')"#).expect("静态 reds 正则应可编译")
});
static INI_DISPLAY_RE: LazyLock<Regex> = LazyLock::new(|| {
    // `=` 覆盖 Lua/ini，`=` 或 `:` 覆盖 TweakXL yaml、inkwidget 序列化文本。
    Regex::new(r#"(?i)\b(label|name|title|text|description|tooltip|hint|category|option|display|caption|button)\s*[:=]\s*(?:"([^"\\]*)"|'([^'\\]*)')"#).expect("静态 ini 正则应可编译")
});

/// 代码里把文本当判断键的位置：`== "x"` / `~= "x"` / `!= "x"` /
/// `Equals(a, "x")` / `case "x"` / `StrCmp(a, "x")`。
///
/// 这类字面量一旦被翻成中文，比较就永远不成立 —— 菜单会空、选项会串。
/// 所以同一文件里既是「显示文本」又是「比较键」的，宁可整条不翻（见 `display_strings`）。
static COMPARE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"(?:==|~=|!=)\s*(?:"([^"\\]*)"|'([^'\\]*)')"#,
        r#"|\bEquals\s*\(\s*[^,()]+,\s*(?:"([^"\\]*)"|'([^'\\]*)')"#,
        r#"|\bcase\s+(?:"([^"\\]*)"|'([^'\\]*)')"#,
        r#"|\bStrCmp\s*\(\s*[^,()]+,\s*(?:"([^"\\]*)"|'([^'\\]*)')"#,
    ))
    .expect("静态比较正则应可编译")
});

/// 格式化占位符：`{int_0}` 这类花括号占位、`%d` / `%1$s` 这类 printf 占位。
static PLACEHOLDER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\{[^{}\s]*\}|%[0-9]+\$[sdif]|%[0-9]*[sdif]"#).expect("静态占位符正则应可编译")
});

/// 只取同一文件内「被当作比较键」的字面量。跨文件刻意不做：同一个词在不同文件里
/// 常常毫无关系（一个是设置项标签，一个是游戏传来的地区名）。
fn comparison_literals(content: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for caps in COMPARE_RE.captures_iter(content) {
        for index in 1..caps.len() {
            if let Some(matched) = caps.get(index) {
                let text = matched.as_str();
                if !text.is_empty() {
                    out.insert(text.to_string());
                }
            }
        }
    }
    out
}

/// 占位符多重集（排序后），用于翻译前后比对。
fn placeholder_tokens(text: &str) -> Vec<String> {
    let mut out: Vec<String> = PLACEHOLDER_RE
        .find_iter(text)
        .map(|item| item.as_str().to_string())
        .collect();
    out.sort();
    out
}

/// 译文必须与原文携带完全相同的占位符多重集，重复次数也要一致。
fn placeholders_preserved(source: &str, translated: &str) -> bool {
    placeholder_tokens(source) == placeholder_tokens(translated)
}

fn usable_text(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.chars().count() < 3 || trimmed.chars().count() > MAX_TEXT_CHARS {
        return false;
    }
    if trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\n')
    {
        return false;
    }
    // 占位符本身可以翻，但必须能被识别出来：否则 `%APPDATA%`、孤立的 `{` 会被
    // 当普通文字改坏（2026-11-16 借鉴 Cyberpunk-Mod-Translator 的占位符校验）。
    if (trimmed.contains('%') || trimmed.contains('{')) && placeholder_tokens(trimmed).is_empty() {
        return false;
    }
    if trimmed.chars().any(|ch| matches!(ch, '\u{3400}'..='\u{9fff}')) {
        return false;
    }
    trimmed.chars().any(|ch| ch.is_alphabetic())
}

pub fn display_strings(content: &str, kind: CarrierKind) -> Vec<String> {
    let re = display_regex(kind);
    // 同一文件里被代码用来比较的字面量：跳过不翻，避免判断失配（菜单空白 / 选项串位）。
    let guarded = comparison_literals(content);
    let mut out = Vec::new();
    for caps in re.captures_iter(content) {
        let text = caps
            .get(2)
            .or_else(|| caps.get(3))
            .map(|item| item.as_str())
            .unwrap_or("");
        if usable_text(text) && !guarded.contains(text) {
            out.push(text.to_string());
        }
    }
    out.sort();
    out.dedup();
    out
}

/// 因为同时出现在比较位置而被跳过的显示文本，按字典序去重。
/// 供界面展示「这条为什么没翻」，也供单测锁定行为。
pub fn skipped_comparison_texts(content: &str, kind: CarrierKind) -> Vec<String> {
    let re = display_regex(kind);
    let guarded = comparison_literals(content);
    let mut out: Vec<String> = Vec::new();
    for caps in re.captures_iter(content) {
        let text = caps
            .get(2)
            .or_else(|| caps.get(3))
            .map(|item| item.as_str())
            .unwrap_or("");
        if usable_text(text) && guarded.contains(text) {
            out.push(text.to_string());
        }
    }
    out.sort();
    out.dedup();
    out
}

/// 只替换匹配到的键值里的引号内容，其它位置不动。
pub fn rewrite_display_strings(
    content: &str,
    kind: CarrierKind,
    map: &BTreeMap<String, String>,
) -> (String, usize) {
    let re = display_regex(kind);
    let mut count = 0usize;
    let out = re.replace_all(content, |caps: &regex::Captures| {
        let whole = caps.get(0).map(|item| item.as_str()).unwrap_or("");
        let original = caps
            .get(2)
            .or_else(|| caps.get(3))
            .map(|item| item.as_str())
            .unwrap_or("");
        let Some(translated) = map.get(original) else {
            return whole.to_string();
        };
        let Some(start) = whole.find(original) else {
            return whole.to_string();
        };
        count += 1;
        format!(
            "{}{}{}",
            &whole[..start],
            translated,
            &whole[start + original.len()..]
        )
    });
    (out.into_owned(), count)
}

// ── 备份 / 恢复 ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupRecord {
    pub target: String,
    pub backup: String,
    pub size: Option<u64>,
    pub modified_time: Option<u64>,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BackupManifest {
    pub version: u32,
    pub mod_id: String,
    pub created_at: String,
    #[serde(default)]
    pub records: Vec<BackupRecord>,
}

fn sanitize(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "mod".to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

fn overlay_root(store: &Store, mod_id: &str) -> PathBuf {
    store
        .data_dir
        .join("ai-loc")
        .join(sanitize(mod_id))
        .join("full")
}

fn manifest_path(store: &Store, mod_id: &str) -> PathBuf {
    overlay_root(store, mod_id).join("full-manifest.json")
}

fn backup_dir(store: &Store, mod_id: &str) -> PathBuf {
    store
        .data_dir
        .join("ai-loc-backups")
        .join(sanitize(mod_id))
}

fn fingerprint(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn read_manifest(store: &Store, mod_id: &str) -> BackupManifest {
    fs::read_to_string(manifest_path(store, mod_id))
        .ok()
        .and_then(|raw| serde_json::from_str::<BackupManifest>(&raw).ok())
        .filter(|manifest| manifest.version == MANIFEST_VERSION)
        .unwrap_or_default()
}

fn write_manifest(store: &Store, manifest: &BackupManifest) -> AppResult<()> {
    let path = manifest_path(store, &manifest.mod_id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, serde_json::to_string_pretty(manifest).unwrap_or_default())?;
    Ok(())
}

/// 把译文写进游戏目录，**绝不写穿硬链接**。
///
/// CET / redscript 模组的脚本是硬链接部署的：游戏目录那份与暂存母本共享同一个
/// inode（`installer_tests` 里 `editing_mod_settings_keeps_hardlink_identity`
/// 就有 `hard_links == 1` 的断言）。以前这里用 `fs::write(target, …)`，
/// 那是**原地截断写**——中文会顺着硬链接一起写进 staging 母本，直接踩到本模块
/// 头部第 6 条红线「staging 母本永不修改」，而且 Mod 更新时新旧内容会混在一起。
///
/// 改成「同目录写临时文件 → rename 覆盖」：rename 之后目标路径指向新 inode，
/// 暂存副本的内容与 mtime 一个字都不动，语义正好是「只改游戏内副本」。
///
/// 刻意**不复用** `store::write_atomic`：它在 rename 失败时会退回
/// `fs::copy(temp, path)`（store.rs:394-406），而 copy 是往已存在的文件里写，
/// 又踩回写穿硬链接。这里宁可失败——原文件已经备份好了，失败只记 warning。
fn replace_breaking_links(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let stem = target
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "target".to_string());
    // 临时名必须唯一：同一目录可能同时有多个载体在写。
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(
        "{stem}.cyberdeck-loc-{}-{seq}.tmp",
        std::process::id()
    ));
    let written = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = written {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&temp, target) {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    Ok(())
}

/// 先备份、再覆盖。备份失败即返回错误，绝不写半截译文。
///
/// `game_root` 只用于一个目的：写完之后把部署清单里指向这个目标的 `HardLink`
/// 记录降成 `Copy`（见下方注释）。
fn backup_and_write(
    store: &Store,
    manifest: &mut BackupManifest,
    game_root: &Path,
    target: &Path,
    relative: &str,
    staging_rel: &str,
    content: &str,
) -> Result<DeployedFile, String> {
    let original = fs::read(target).map_err(|err| format!("读取原文件失败：{err}"))?;
    // 写之前判定：这个目标是不是我们硬链接部署进来的。
    let was_hardlink = crate::installer::hardlink_source_for(store, game_root, target).is_some();
    let dir = backup_dir(store, &manifest.mod_id);
    fs::create_dir_all(&dir).map_err(|err| format!("建备份目录失败：{err}"))?;
    let stamp = now_iso()
        .replace(':', "-")
        .replace('.', "-")
        .replace('T', "-")
        .replace('Z', "-");
    let file_name = Path::new(relative)
        .file_name()
        .and_then(|item| item.to_str())
        .unwrap_or("target");
    let backup = dir.join(format!("{file_name}.{stamp}.bak"));
    fs::write(&backup, &original).map_err(|err| format!("备份失败，已中止覆盖：{err}"))?;

    replace_breaking_links(target, content.as_bytes()).map_err(|err| {
        let _ = fs::remove_file(&backup);
        format!("写译文失败，已保留原文件：{err}")
    })?;
    if was_hardlink {
        // rename 换了 inode，部署清单里那条 HardLink 已经和现实不符。不降级的话
        // 禁用 / 卸载会因身份校验不过而拒绝删文件（installer.rs:3002-3005）。
        crate::installer::downgrade_hardlink_to_copy(store, game_root, target);
    }
    let (size, modified_time) = file_stamp(target);
    let record = BackupRecord {
        target: target.to_string_lossy().to_string(),
        backup: backup.to_string_lossy().to_string(),
        size,
        modified_time,
        fingerprint: fingerprint(String::from_utf8_lossy(&original).as_ref()),
    };
    manifest.records.push(record);
    Ok(DeployedFile {
        source: staging_rel.to_string(),
        target: target.to_string_lossy().to_string(),
        link_type: LinkType::Copy,
        relative_path: relative.to_string(),
        size,
        modified_time,
    })
}

/// 恢复被覆盖的原文件。返回「已恢复的 target」供撤销流程跳过删除。
/// 外部改动过（size / mtime 不符）则拒绝自动恢复并告警，备份文件保留。
pub fn restore(store: &Store, mod_id: &str) -> (BTreeSet<String>, Vec<String>) {
    let mut restored = BTreeSet::new();
    let mut warnings = Vec::new();
    let manifest = read_manifest(store, mod_id);
    if manifest.records.is_empty() {
        return (restored, warnings);
    }
    for record in &manifest.records {
        let target = PathBuf::from(&record.target);
        if !target.is_file() {
            warnings.push(format!("原文件已不在，跳过恢复：{}", record.target));
            continue;
        }
        let (size, modified_time) = file_stamp(&target);
        let changed = matches!((record.size, size), (Some(a), Some(b)) if a != b)
            || matches!((record.modified_time, modified_time), (Some(a), Some(b)) if a != b);
        if changed {
            warnings.push(format!(
                "译文文件在生成后被外部改动，拒绝自动恢复（备份仍在 {}）：{}",
                record.backup, record.target
            ));
            continue;
        }
        match fs::copy(&record.backup, &target) {
            Ok(_) => {
                restored.insert(record.target.clone());
            }
            Err(err) => warnings.push(format!("恢复失败 {}：{err}", record.target)),
        }
    }
    let _ = fs::remove_file(manifest_path(store, mod_id));
    let _ = fs::remove_dir_all(overlay_root(store, mod_id));
    (restored, warnings)
}

// ── 统一翻译 ───────────────────────────────────────────────────────────────

fn translate_all(
    store: &Store,
    mod_id: &str,
    texts: &[String],
) -> (BTreeMap<String, String>, String, Vec<String>) {
    let mut map = BTreeMap::new();
    let pairs: Vec<(String, String)> = texts
        .iter()
        .map(|text| (mod_id.to_string(), text.clone()))
        .collect();
    if let Ok(hits) = crate::glossary::lookup(store, &pairs) {
        for (text, hit) in texts.iter().zip(hits) {
            if let Some(hit) = hit {
                map.insert(text.clone(), hit);
            }
        }
    }
    let pending: Vec<String> = texts
        .iter()
        .filter(|text| !map.contains_key(*text))
        .cloned()
        .collect();
    let mut model = String::new();
    let mut errors = Vec::new();
    if !pending.is_empty() {
        match crate::ai::translate_locale_strings(store, &pending, mod_id) {
            Ok(batch) => {
                model = batch.model.clone();
                errors.extend(batch.errors.iter().cloned());
                for (text, hit) in pending.iter().zip(batch.texts.into_iter()) {
                    if let Some(hit) = hit.filter(|item| !item.trim().is_empty()) {
                        map.insert(text.clone(), hit.clone());
                        let _ = crate::glossary::record(store, mod_id, text, &hit, "ai");
                    }
                }
            }
            Err(err) => errors.push(err.message),
        }
    }
    (map, model, errors)
}

// ── 编排 ──────────────────────────────────────────────────────────────────

pub struct EmitOutcome {
    pub deployed: Vec<DeployedFile>,
    pub written: Vec<String>,
    pub translated: usize,
    pub model: String,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
}

struct ArchiveWork {
    carrier_rel: String,
    unbundle_dir: PathBuf,
    serialized: Vec<(PathBuf, PathBuf, Vec<(String, String)>)>,
}

/// 生成全部覆盖产物。只读 staging；只写 overlay 目录与「有备份的」游戏目录目标。
pub fn emit_overlays(
    store: &Store,
    entry: &ModEntry,
    game_root: &Path,
    staging: &Path,
) -> AppResult<EmitOutcome> {
    let carriers = collect_carriers(staging);
    let mut outcome = EmitOutcome {
        deployed: Vec::new(),
        written: Vec::new(),
        translated: 0,
        model: String::new(),
        warnings: Vec::new(),
        errors: Vec::new(),
    };
    if carriers.is_empty() {
        return Ok(outcome);
    }

    let root = overlay_root(store, &entry.id);
    let _ = fs::create_dir_all(&root);
    let cli = match crate::wolvenkit::resolve_cli_path(&store.snapshot_data().settings) {
        Ok(path) => Some(path),
        Err(err) => {
            outcome
                .warnings
                .push(format!("未检测到 WolvenKit CLI，P1 归档内文本跳过：{}", err.message));
            None
        }
    };

    let mut texts: Vec<String> = Vec::new();
    let mut archive_works: Vec<ArchiveWork> = Vec::new();
    let mut script_works: Vec<(Carrier, String)> = Vec::new();

    for carrier in &carriers {
        let source = staging.join(&carrier.rel);
        match carrier.kind {
            CarrierKind::Archive => {
                let Some(cli_path) = cli.as_ref() else { continue };
                let dir = root.join("unbundle").join(sanitize(&carrier.rel));
                let _ = fs::create_dir_all(&dir);
                if let Err(err) = unbundle(cli_path, &source, &dir) {
                    outcome
                        .warnings
                        .push(format!("解包失败 {}：{err}", carrier.rel));
                    continue;
                }
                let mut work = ArchiveWork {
                    carrier_rel: carrier.rel.clone(),
                    unbundle_dir: dir.clone(),
                    serialized: Vec::new(),
                };
                let mut cr2w_files: Vec<PathBuf> = WalkDir::new(&dir)
                    .into_iter()
                    .filter_map(Result::ok)
                    .filter(|item| item.file_type().is_file())
                    .filter(|item| {
                        item.path()
                            .extension()
                            .and_then(|ext| ext.to_str())
                            .map(|ext| ext.eq_ignore_ascii_case("json"))
                            .unwrap_or(false)
                    })
                    .map(|item| item.path().to_path_buf())
                    .collect();
                cr2w_files.sort();
                cr2w_files.truncate(8);
                for cr2w in cr2w_files {
                    let ser_dir = root.join("serialize").join(sanitize(&cr2w.to_string_lossy()));
                    let _ = fs::create_dir_all(&ser_dir);
                    match serialize_cr2w(cli_path, &cr2w, &ser_dir) {
                        Ok((readable, value)) => {
                            let pairs = cr2w_texts(&value);
                            for (_, text) in &pairs {
                                if usable_text(text) && !texts.contains(text) {
                                    texts.push(text.clone());
                                }
                            }
                            work.serialized.push((cr2w, readable, pairs));
                        }
                        Err(err) => outcome.warnings.push(format!(
                            "CR2W 序列化失败 {}：{err}",
                            cr2w.display()
                        )),
                    }
                }
                archive_works.push(work);
            }
            CarrierKind::Lua
            | CarrierKind::Reds
            | CarrierKind::InkWidget
            | CarrierKind::Tweak => {
                match fs::read_to_string(&source) {
                    Ok(content) => {
                        for text in display_strings(&content, carrier.kind) {
                            if !texts.contains(&text) {
                                texts.push(text);
                            }
                        }
                        // P0「待确认」态：这些文本既是显示文案又被代码当判断键，
                        // 已跳过不翻（翻了会让菜单判断失配）。显式回显让用户知道原因。
                        for text in skipped_comparison_texts(&content, carrier.kind) {
                            if outcome.warnings.len() < 40 {
                                outcome.warnings.push(format!(
                                    "[待确认] {} 中的「{}」同时用于代码判断，未翻译",
                                    carrier.rel, text
                                ));
                            }
                        }
                        script_works.push((carrier.clone(), content));
                    }
                    Err(err) => outcome
                        .warnings
                        .push(format!("读取脚本失败 {}：{err}", carrier.rel)),
                }
            }
        }
    }

    texts.truncate(MAX_TEXTS);
    let (mut map, model, errors) = translate_all(store, &entry.id, &texts);
    // 占位符保护：AI 把 {int_0} / %d 改坏的译文一律丢弃。宁可不翻，也不写坏文件。
    let broken: Vec<String> = map
        .iter()
        .filter(|(source, translated)| !placeholders_preserved(source.as_str(), translated.as_str()))
        .map(|(source, _)| source.clone())
        .collect();
    for source in broken {
        outcome.warnings.push(format!(
            "格式化占位符不一致，已跳过：{}",
            source.chars().take(40).collect::<String>()
        ));
        map.remove(&source);
    }
    outcome.model = model;
    outcome.errors = errors;
    outcome.translated = map.len();

    // P1：改写可读 JSON → 转回 CR2W → pack → 生成 .xl → 部署两个独立文件。
    for work in &archive_works {
        let Some(cli_path) = cli.as_ref() else { continue };
        let mut first_rel: Option<String> = None;
        for (cr2w, readable, pairs) in &work.serialized {
            let Ok(raw) = fs::read_to_string(readable) else { continue };
            let Ok(mut value) = serde_json::from_str::<Value>(&raw) else { continue };
            let translated: Vec<(String, Option<String>)> = pairs
                .iter()
                .map(|(pointer, text)| (pointer.clone(), map.get(text).cloned()))
                .collect();
            apply_cr2w_texts(&mut value, &translated);
            if fs::write(readable, serde_json::to_string_pretty(&value).unwrap_or_default()).is_err() {
                continue;
            }
            let back_dir = root.join("deserialize").join(sanitize(&readable.to_string_lossy()));
            let _ = fs::create_dir_all(&back_dir);
            match deserialize_cr2w(cli_path, readable, &back_dir) {
                Ok(converted) => {
                    // 回写失败不能算「已汉化」：以前 `let _ =` 把错误吞了，界面显示成功、
                    // 游戏里还是原文，用户只会怀疑是不是没生效（2026-11-10 自检 P1-6）。
                    if let Err(err) = fs::copy(&converted, cr2w) {
                        outcome
                            .warnings
                            .push(format!("译文回写失败 {}：{err}", cr2w.display()));
                        continue;
                    }
                    if first_rel.is_none() {
                        first_rel = cr2w
                            .strip_prefix(&work.unbundle_dir)
                            .ok()
                            .map(|path| path.to_string_lossy().replace('\\', "/"));
                    }
                }
                Err(err) => outcome.warnings.push(format!(
                    "译文转回 CR2W 失败 {}：{err}",
                    readable.display()
                )),
            }
        }
        let Some(rel) = first_rel else { continue };
        let archive_name = format!("{}-ai-loc-full.archive", sanitize(&entry.id));
        let packed = root.join(&archive_name);
        if let Err(err) = pack(cli_path, &work.unbundle_dir, &packed) {
            outcome
                .warnings
                .push(format!("归档打包失败 {}：{err}", work.carrier_rel));
            continue;
        }
        let xl_name = format!("{}.archive.xl", archive_name.trim_end_matches(".archive"));
        let xl_path = root.join(&xl_name);
        let xl = format!("localization:\n  onscreens:\n    zh-cn: {rel}\n");
        if fs::write(&xl_path, xl).is_err() {
            continue;
        }
        outcome.written.push(packed.to_string_lossy().to_string());
        outcome.written.push(xl_path.to_string_lossy().to_string());
        for (source, relative) in [
            (packed.clone(), format!("archive/pc/mod/{archive_name}")),
            (xl_path.clone(), format!("archive/pc/mod/{xl_name}")),
        ] {
            let target = safe_join(game_root, &relative)?;
            if target.exists() {
                outcome
                    .warnings
                    .push(format!("游戏目录已有同名文件，未覆盖：{relative}"));
                continue;
            }
            if let Some(parent) = target.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Err(err) = fs::copy(&source, &target) {
                outcome
                    .warnings
                    .push(format!("部署失败 {relative}：{err}"));
                continue;
            }
            let (size, modified_time) = file_stamp(&target);
            outcome.deployed.push(DeployedFile {
                source: source.to_string_lossy().to_string(),
                target: target.to_string_lossy().to_string(),
                link_type: LinkType::Copy,
                relative_path: relative,
                size,
                modified_time,
            });
        }
    }

    // P2：覆盖型写入，先备份再写，逐条登记。
    let mut manifest = BackupManifest {
        version: MANIFEST_VERSION,
        mod_id: entry.id.clone(),
        created_at: now_iso(),
        records: Vec::new(),
    };
    for (carrier, content) in &script_works {
        let Some(deployed) = deployed_target(entry, carrier) else {
            outcome.warnings.push(format!(
                "部署清单里找不到对应文件，未覆盖：{}",
                carrier.rel
            ));
            continue;
        };
        let (rewritten, count) = rewrite_display_strings(content, carrier.kind, &map);
        if count == 0 {
            continue;
        }
        let target = safe_join(game_root, &deployed.relative_path)?;
        if !target.is_file() {
            outcome
                .warnings
                .push(format!("游戏目录目标不存在，未覆盖：{}", deployed.relative_path));
            continue;
        }
        match backup_and_write(
            store,
            &mut manifest,
            game_root,
            &target,
            &deployed.relative_path,
            &carrier.rel,
            &rewritten,
        ) {
            Ok(file) => {
                outcome.written.push(target.to_string_lossy().to_string());
                outcome.deployed.push(file);
            }
            Err(err) => outcome
                .warnings
                .push(format!("覆盖失败 {}：{err}", carrier.rel)),
        }
    }
    if !manifest.records.is_empty() {
        write_manifest(store, &manifest)?;
    }
    if outcome.warnings.is_empty() && outcome.deployed.is_empty() {
        outcome
            .warnings
            .push("没有生成可用覆盖物（可能缺少可译文本、CLI 或部署清单目标）。".to_string());
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_inkwidget_and_tweakxl_carriers() {
        let root = std::env::temp_dir().join(format!(
            "cdl-carrier-test-{}-{}",
            std::process::id(),
            std::sync::atomic::AtomicU64::new(0).fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("r6/scripts")).unwrap();
        fs::write(root.join("r6/scripts/ui.inkwidget"), b"x").unwrap();
        fs::write(root.join("r6/scripts/items.tweak"), b"x").unwrap();
        fs::write(root.join("r6/scripts/locales.yaml"), b"x").unwrap();
        let carriers = collect_carriers(&root);
        let kinds: Vec<_> = carriers.iter().map(|c| c.kind).collect();
        assert!(kinds.contains(&CarrierKind::InkWidget));
        assert!(kinds.contains(&CarrierKind::Tweak));
        assert_eq!(kinds.iter().filter(|k| **k == CarrierKind::Tweak).count(), 2);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn comparison_key_texts_are_reported_as_pending() {
        let lua = r#"label = "Ready"
if mode == "Ready" then return end"#;
        let pending = skipped_comparison_texts(lua, CarrierKind::Lua);
        assert!(pending.contains(&"Ready".to_string()));
        assert!(!display_strings(lua, CarrierKind::Lua).contains(&"Ready".to_string()));
    }

    #[test]
    fn tweak_yaml_colon_style_texts_are_extracted() {
        let yaml = "label: \"Equip Slot\"\ntooltip: 'Use Item'\n";
        let texts = display_strings(yaml, CarrierKind::Tweak);
        assert!(texts.contains(&"Equip Slot".to_string()), "YAML 冒号风格应被提取");
        assert!(texts.contains(&"Use Item".to_string()));
    }


    #[test]
    fn cr2w_roundtrip_keeps_keys_and_replaces_only_variants() {
        let raw = r#"{"Data":{"RootChunk":{"root":{"Data":{"entries":[
            {"$type":"localizationPersistenceOnScreenEntry","primaryKey":123,
             "secondaryKey":"MyMod-Item","femaleVariant":"Samurai Mask","maleVariant":""}
        ]}}}}}"#;
        let value: Value = serde_json::from_str(raw).unwrap();
        let pairs = cr2w_texts(&value);
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].1, "Samurai Mask");
        let mut value = value;
        apply_cr2w_texts(&mut value, &[(pairs[0].0.clone(), Some("武士面具".to_string()))]);
        assert_eq!(
            value.pointer("/Data/RootChunk/root/Data/entries/0/femaleVariant"),
            Some(&Value::String("武士面具".to_string()))
        );
        assert_eq!(
            value.pointer("/Data/RootChunk/root/Data/entries/0/primaryKey"),
            Some(&serde_json::json!(123))
        );
        assert_eq!(
            value.pointer("/Data/RootChunk/root/Data/entries/0/secondaryKey"),
            Some(&Value::String("MyMod-Item".to_string()))
        );
    }

    #[test]
    fn lua_rewrite_only_touches_display_assignments() {
        let content = r#"
            label = "Show Minimap"
            key = "show_minimap"
            if setting == "show_minimap" then return end
            tooltip = 'Toggle the overlay'
        "#;
        let texts = display_strings(content, CarrierKind::Lua);
        assert!(texts.contains(&"Show Minimap".to_string()));
        assert!(texts.contains(&"Toggle the overlay".to_string()));
        assert!(!texts.contains(&"show_minimap".to_string()));
        let map = BTreeMap::from([
            ("Show Minimap".to_string(), "显示小地图".to_string()),
            ("Toggle the overlay".to_string(), "切换覆盖层".to_string()),
        ]);
        let (rewritten, count) = rewrite_display_strings(content, CarrierKind::Lua, &map);
        assert_eq!(count, 2);
        assert!(rewritten.contains("label = \"显示小地图\""));
        assert!(rewritten.contains("tooltip = '切换覆盖层'"));
        assert!(rewritten.contains("if setting == \"show_minimap\" then"));
    }

    #[test]
    fn lua_skips_text_used_as_comparison_key() {
        let content = r#"
            category = "Background"
            label = "Loading screen"
            if Equals(category, "Background") then return end
            tooltip = 'Toggle the overlay'
        "#;
        let texts = display_strings(content, CarrierKind::Lua);
        assert!(texts.contains(&"Loading screen".to_string()));
        assert!(texts.contains(&"Toggle the overlay".to_string()));
        assert!(!texts.contains(&"Background".to_string()));
        assert_eq!(
            skipped_comparison_texts(content, CarrierKind::Lua),
            vec!["Background".to_string()]
        );
    }

    #[test]
    fn lua_skips_text_compared_with_equality_operator() {
        let content = r#"
            label = "Show Minimap"
            if setting == "Show Minimap" then return end
        "#;
        assert!(!display_strings(content, CarrierKind::Lua).contains(&"Show Minimap".to_string()));
        assert_eq!(
            skipped_comparison_texts(content, CarrierKind::Lua),
            vec!["Show Minimap".to_string()]
        );
    }

    #[test]
    fn placeholder_tokens_count_repeats_and_ignore_bare_percent() {
        let tokens = placeholder_tokens("Deal {int_0} damage, {int_0} times, 30% chance");
        assert_eq!(tokens.iter().filter(|item| *item == "{int_0}").count(), 2);
        assert!(!tokens.iter().any(|item| item.contains('%')));
    }

    #[test]
    fn placeholders_preserved_requires_same_multiset() {
        assert!(placeholders_preserved("Hi {int_0}", "你好 {int_0}"));
        assert!(!placeholders_preserved("Hi {int_0}", "你好"));
        assert!(!placeholders_preserved("Hi %d", "你好 %s"));
        assert!(!placeholders_preserved("Hi {int_0} {int_0}", "你好 {int_0}"));
    }

    #[test]
    fn usable_text_allows_placeholders_but_rejects_env_vars() {
        assert!(usable_text("Deal {int_0} damage"));
        assert!(usable_text("You got %d items"));
        assert!(!usable_text("%APPDATA% is missing"));
        assert!(!usable_text("100% damage bonus"));
    }

    #[test]
    fn backup_then_restore_recovers_original_and_detects_external_change() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(".test-tmp")
            .join(format!("ailoc-full-{}", uuid::Uuid::new_v4().simple()));
        let _ = fs::create_dir_all(&root);
        let store = Store::load(root.join("data")).unwrap();

        let ok_target = root.join("ok.lua");
        fs::write(&ok_target, "label = \"Hello\"\n").unwrap();
        let mut ok_manifest = BackupManifest {
            version: MANIFEST_VERSION,
            mod_id: "ok".to_string(),
            created_at: now_iso(),
            records: Vec::new(),
        };
        let file = backup_and_write(
            &store,
            &mut ok_manifest,
            &root,
            &ok_target,
            "mods/ok/init.lua",
            "init.lua",
            "label = \"你好\"\n",
        )
        .unwrap();
        assert!(matches!(file.link_type, LinkType::Copy));
        assert_eq!(ok_manifest.records.len(), 1);
        assert!(PathBuf::from(&ok_manifest.records[0].backup).is_file());
        write_manifest(&store, &ok_manifest).unwrap();
        let (restored, warnings) = restore(&store, "ok");
        assert_eq!(restored.len(), 1, "{warnings:?}");
        assert_eq!(fs::read_to_string(&ok_target).unwrap(), "label = \"Hello\"\n");

        let changed_target = root.join("changed.lua");
        fs::write(&changed_target, "label = \"Hello\"\n").unwrap();
        let mut changed_manifest = BackupManifest {
            version: MANIFEST_VERSION,
            mod_id: "changed".to_string(),
            created_at: now_iso(),
            records: Vec::new(),
        };
        backup_and_write(
            &store,
            &mut changed_manifest,
            &root,
            &changed_target,
            "mods/changed/init.lua",
            "init.lua",
            "label = \"你好\"\n",
        )
        .unwrap();
        write_manifest(&store, &changed_manifest).unwrap();
        fs::write(&changed_target, "label = \"someone else edited this line\"\n").unwrap();
        let (restored, warnings) = restore(&store, "changed");
        assert!(restored.is_empty());
        assert!(warnings.iter().any(|item| item.contains("拒绝自动恢复")));
        assert!(PathBuf::from(&changed_manifest.records[0].backup).is_file());
        let _ = fs::remove_dir_all(&root);
    }

    /// R1 回归：写回必须断开硬链接，不能顺着链接把 staging 母本一起改掉。
    ///
    /// 旧实现是 `fs::write(target, …)`（原地截断写），CET 模组的脚本又是硬链接
    /// 部署的（游戏目录副本与暂存母本同一个 inode），于是「汉化一个 Mod」=
    /// 「把中文写进它的暂存目录」。表现是：撤销后内容回得去，但 Mod 一更新、
    /// 或清单丢了，母本里就永久留着中文。
    #[test]
    fn write_back_breaks_hardlink_and_keeps_staging_untouched() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(".test-tmp")
            .join(format!("ailoc-r1-{}", uuid::Uuid::new_v4().simple()));
        let _ = fs::create_dir_all(&root);

        // 母本（= staging 里的副本）与目标（= 游戏目录里那份）建成硬链接。
        let staging_copy = root.join("staging-init.lua");
        let original = "label = \"Enable feature\"\ntooltip = \"Turns it on\"\n";
        fs::write(&staging_copy, original).unwrap();
        let target = root.join("game-init.lua");
        if fs::hard_link(&staging_copy, &target).is_err() {
            // FAT32 / 权限受限的环境造不出硬链接：跳过，不要误报失败。
            println!("skip: 当前文件系统不支持硬链接，跳过 R1 回归");
            let _ = fs::remove_dir_all(&root);
            return;
        }
        #[cfg(windows)]
        assert!(
            crate::installer::same_file_identity(&staging_copy, &target),
            "夹具前提：两份必须是同一个文件对象"
        );

        let store = Store::load(root.join("data")).unwrap();
        let mut manifest = BackupManifest {
            version: MANIFEST_VERSION,
            mod_id: "r1".to_string(),
            created_at: now_iso(),
            records: Vec::new(),
        };
        let translated = "label = \"启用功能\"\ntooltip = \"打开它\"\n";
        // 用母本该有的内容算一份指纹，写完之后必须一模一样。
        let before_hash = fingerprint(original);
        let before_stamp = file_stamp(&staging_copy);

        let file = backup_and_write(
            &store,
            &mut manifest,
            &root,
            &target,
            "bin/x64/plugins/cyber_engine_tweaks/mods/TestMod/init.lua",
            "init.lua",
            translated,
        )
        .unwrap();

        // 1) 目标（游戏目录副本）已换成译文
        assert_eq!(fs::read_to_string(&target).unwrap(), translated);
        // 2) 母本内容指纹不变——这条是本用例的核心断言
        let after_source = fs::read_to_string(&staging_copy).unwrap();
        assert_eq!(
            fingerprint(&after_source),
            before_hash,
            "写回把 staging 母本改了：{after_source:?}"
        );
        assert_eq!(after_source, original);
        // 3) 母本 mtime 也不该被动过：写的是新 inode，原文没人碰
        assert_eq!(file_stamp(&staging_copy), before_stamp, "母本 mtime 被改动了");
        // 4) 硬链接确实断了，登记类型如实降为 Copy
        #[cfg(windows)]
        assert!(
            !crate::installer::same_file_identity(&staging_copy, &target),
            "写回之后链接应已断开"
        );
        assert!(matches!(file.link_type, LinkType::Copy));
        // 5) 备份仍是原文，回滚有据可依
        assert_eq!(manifest.records.len(), 1);
        assert_eq!(
            fs::read_to_string(&manifest.records[0].backup).unwrap(),
            original
        );

        let _ = fs::remove_dir_all(&root);
    }
}
