//! 2077 性能体检与受控预设（A+B）。
//!
//! 数据源是 `%LOCALAPPDATA%\CD Projekt Red\Cyberpunk 2077\UserSettings.json`
//! —— 这是 2.x 玩家实际设置值所在（41 组 / `data[].options[].value`）。
//! 旧方案写 `engine/config/.../user.ini` 的隐藏键在 2.31 已不存在，不碰。
//!
//! 安全约束（沿用 modsettings.rs 的成熟模式）：
//! - 路径写死，前端不能传任意路径；拒绝符号链接；限制文件大小；
//! - 写入前整文件备份 `.bak`，一键回滚；
//! - 只 patch 目标 key 的 `value`，不整文件覆盖、不动 version 和其它组。

use crate::schema::{AppResult, CommandError};
use crate::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const BACKUP_SUFFIX: &str = ".cyberdeck-perf.bak";

/// 性能相关的一组设置（组名 + 键 + 当前值 + 默认值 + 说明）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfOption {
    pub group: String,
    pub key: String,
    pub value: String,
    pub default_value: Option<String>,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfView {
    pub path: String,
    pub exists: bool,
    pub version: Option<u64>,
    pub options: Vec<PerfOption>,
    pub warnings: Vec<String>,
    pub backup_exists: bool,
    /// 当前生效的预设（来自启动器独立记录，不写游戏 schema）。
    pub active_preset: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfApplyResult {
    pub view: PerfView,
    pub changed: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PerfPreset {
    /// 流畅优先：SSD 流送、DRS 稳帧、轻负载、关光追。
    Smooth,
    /// 画质优先：保留较高画质，仅开 SSD 流送与 Reflex。
    Quality,
}

impl PerfPreset {
    pub fn id(self) -> &'static str {
        match self {
            PerfPreset::Smooth => "smooth",
            PerfPreset::Quality => "quality",
        }
    }
}

/// 每个预设要改的键（组名, 键名, 目标值）。只写游戏官方支持的键。
fn preset_patches(preset: PerfPreset) -> Vec<(&'static str, &'static str, &'static str)> {
    match preset {
        PerfPreset::Smooth => vec![
            ("/gameplay/performance", "HDDMode", "SSD"),
            ("/gameplay/performance", "SlowHDD", "false"),
            ("/gameplay/performance", "CrowdDensity", "Medium"),
            ("/graphics/presets", "DynamicResolutionScaling", "true"),
            ("/graphics/presets", "DRS_TargetFPS", "60"),
            ("/graphics/presets", "DLSS", "Performance"),
            ("/graphics/presets", "TextureQuality", "Medium"),
            ("/graphics/raytracing", "RayTracing", "false"),
            ("/graphics/advanced", "ScreenSpaceReflectionsQuality", "Medium"),
            ("/graphics/advanced", "AmbientOcclusion", "Medium"),
            ("/graphics/advanced", "LODPreset", "Medium"),
        ],
        PerfPreset::Quality => vec![
            ("/gameplay/performance", "HDDMode", "SSD"),
            ("/gameplay/performance", "SlowHDD", "false"),
            ("/graphics/presets", "DynamicResolutionScaling", "false"),
            ("/graphics/presets", "DLSS", "Quality"),
            ("/graphics/presets", "TextureQuality", "High"),
        ],
    }
}

/// 只读白名单：体检面板展示的键。
const VIEW_KEYS: &[(&str, &str)] = &[
    ("/gameplay/performance", "HDDMode"),
    ("/gameplay/performance", "SlowHDD"),
    ("/gameplay/performance", "CrowdDensity"),
    ("/graphics/presets", "DLSS"),
    ("/graphics/presets", "FrameGeneration"),
    ("/graphics/presets", "TextureQuality"),
    ("/graphics/presets", "DynamicResolutionScaling"),
    ("/graphics/presets", "DRS_TargetFPS"),
    ("/graphics/presets", "ResolutionScaling"),
    ("/graphics/raytracing", "RayTracing"),
    ("/graphics/raytracing", "RayTracedPathTracing"),
    ("/graphics/advanced", "ScreenSpaceReflectionsQuality"),
    ("/graphics/advanced", "AmbientOcclusion"),
    ("/graphics/advanced", "VolumetricCloudsQuality"),
    ("/graphics/advanced", "LODPreset"),
    ("/video/display", "MaximumFPS_OnOff"),
    ("/video/display", "MaximumFPS_Value"),
    ("/video/display", "ReflexMode"),
];

fn local_appdata() -> AppResult<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| {
            CommandError::new(
                "PERF_PATH",
                "找不到 LOCALAPPDATA，无法定位 2077 用户设置。",
            )
        })
}

fn settings_path() -> AppResult<PathBuf> {
    Ok(local_appdata()?
        .join("CD Projekt Red")
        .join("Cyberpunk 2077")
        .join("UserSettings.json"))
}

fn backup_path() -> AppResult<PathBuf> {
    Ok(local_appdata()?
        .join("CD Projekt Red")
        .join("Cyberpunk 2077")
        .join(format!("UserSettings.json{}", BACKUP_SUFFIX)))
}

fn state_path(store: &Store) -> PathBuf {
    store.data_dir.join("game-perf-state.json")
}

fn read_state(store: &Store) -> Option<String> {
    let raw = fs::read_to_string(state_path(store)).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    value.get("activePreset")?.as_str().map(str::to_string)
}

fn write_state(store: &Store, preset: Option<&str>) {
    let value = serde_json::json!({ "activePreset": preset });
    let _ = fs::write(state_path(store), serde_json::to_string_pretty(&value).unwrap_or_default());
}

fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn find_group<'a>(data: &'a [Value], group: &str) -> Option<&'a Value> {
    data.iter().find(|item| {
        item.get("group_name")
            .and_then(Value::as_str)
            .map(|name| name == group)
            .unwrap_or(false)
    })
}

fn find_option<'a>(group: &'a Value, key: &str) -> Option<&'a Value> {
    group.get("options")?.as_array()?.iter().find(|item| {
        item.get("name")
            .and_then(Value::as_str)
            .map(|name| name == key)
            .unwrap_or(false)
    })
}

/// 把字符串值按原类型写回 option.value（避免把 bool / number 写成字符串）。
fn coerce_value(original: &Value, text: &str) -> Value {
    match original.get("value") {
        Some(Value::Bool(_)) => Value::Bool(matches!(text.to_ascii_lowercase().as_str(), "true" | "1" | "yes")),
        Some(Value::Number(_)) => text
            .parse::<f64>()
            .map(Value::from)
            .unwrap_or_else(|_| Value::String(text.to_string())),
        _ => {
            // 没有 value（新键）：按目标文本解析成 bool / number，否则字符串。
            if matches!(text.to_ascii_lowercase().as_str(), "true" | "false") {
                Value::Bool(text.eq_ignore_ascii_case("true"))
            } else if let Ok(n) = text.parse::<f64>() {
                Value::from(n)
            } else {
                Value::String(text.to_string())
            }
        }
    }
}

fn build_view(store: &Store, root: &Path) -> AppResult<PerfView> {
    let path = settings_path()?;
    let backup = backup_path()?;
    let mut view = PerfView {
        path: path.to_string_lossy().to_string(),
        exists: false,
        version: None,
        options: Vec::new(),
        warnings: Vec::new(),
        backup_exists: backup.is_file(),
        active_preset: read_state(store),
    };
    if !path.is_file() {
        view.warnings.push(
            "还没找到 2077 用户设置。先启动一次游戏并在设置里改任意项，再回来体检。".to_string(),
        );
        return Ok(view);
    }
    let meta = fs::symlink_metadata(&path).map_err(|e| {
        CommandError::new("PERF_INSPECT", format!("无法检查 UserSettings.json：{e}"))
    })?;
    if meta.file_type().is_symlink() {
        return Err(CommandError::new(
            "PERF_UNSAFE",
            "UserSettings.json 是符号链接，拒绝读取/修改。",
        ));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(CommandError::new(
            "PERF_TOO_LARGE",
            "UserSettings.json 过大，拒绝解析。",
        ));
    }
    let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if !canonical.starts_with(&canonical_root) && !canonical.starts_with(local_appdata()?) {
        return Err(CommandError::new(
            "PERF_UNSAFE",
            "设置文件解析到了预期目录之外，拒绝操作。",
        ));
    }
    let raw = fs::read_to_string(&canonical).map_err(|e| {
        CommandError::new("PERF_READ", format!("无法读取 UserSettings.json：{e}"))
    })?;
    let json: Value = serde_json::from_str(&raw).map_err(|e| {
        CommandError::new("PERF_PARSE", format!("UserSettings.json 不是有效 JSON：{e}"))
    })?;
    view.exists = true;
    view.version = json.get("version").and_then(Value::as_u64);
    let data = json.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
    for (group, key) in VIEW_KEYS {
        if let Some(value) = find_group(&data, group).and_then(|g| find_option(g, key)) {
            if let Some(text) = value.get("value").and_then(value_text) {
                view.options.push(PerfOption {
                    group: group.to_string(),
                    key: key.to_string(),
                    value: text,
                    default_value: value.get("default_value").and_then(value_text),
                    kind: value
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                        .to_string(),
                });
            }
        }
    }
    Ok(view)
}

pub fn inspect(store: &Store) -> AppResult<PerfView> {
    // 游戏目录只用于路径归属校验；设置本身在 LOCALAPPDATA。
    let data = store.snapshot_data();
    let root = data
        .game_dir
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(local_appdata_fallback);
    build_view(store, &root)
}

fn local_appdata_fallback() -> PathBuf {
    local_appdata().unwrap_or_else(|_| PathBuf::from("."))
}

/// 应用预设：整文件备份 → 只 patch 目标 key.value → 写回 → 刷新视图。
pub fn apply(store: &Store, preset: PerfPreset) -> AppResult<PerfApplyResult> {
    let path = settings_path()?;
    if !path.is_file() {
        return Err(CommandError::new(
            "PERF_MISSING",
            "还没有 UserSettings.json，先启动一次游戏。",
        ));
    }
    let meta = fs::symlink_metadata(&path).map_err(|e| {
        CommandError::new("PERF_INSPECT", format!("无法检查 UserSettings.json：{e}"))
    })?;
    if meta.file_type().is_symlink() {
        return Err(CommandError::new("PERF_UNSAFE", "设置文件是符号链接，拒绝写入。"));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(CommandError::new("PERF_TOO_LARGE", "设置文件过大，拒绝修改。"));
    }
    let backup = backup_path()?;
    if let Ok(bmeta) = fs::symlink_metadata(&backup) {
        if bmeta.file_type().is_symlink() {
            return Err(CommandError::new("PERF_UNSAFE", "备份文件是符号链接，拒绝写入。"));
        }
    }
    let raw = fs::read_to_string(&path).map_err(|e| {
        CommandError::new("PERF_READ", format!("无法读取 UserSettings.json：{e}"))
    })?;
    let mut json: Value = serde_json::from_str(&raw).map_err(|e| {
        CommandError::new("PERF_PARSE", format!("UserSettings.json 不是有效 JSON：{e}"))
    })?;
    let Some(data) = json.get_mut("data").and_then(Value::as_array_mut) else {
        return Err(CommandError::new("PERF_PARSE", "UserSettings.json 缺少 data 数组。"));
    };

    let mut changed = Vec::new();
    for (group_name, key, target) in preset_patches(preset) {
        let Some(group) = find_group_mut(data, group_name) else { continue };
        let Some(options) = group.get_mut("options").and_then(Value::as_array_mut) else { continue };
        let Some(option) = options.iter_mut().find(|item| {
            item.get("name").and_then(Value::as_str) == Some(key)
        }) else { continue };
        let obj = match option {
            Value::Object(map) => map,
            _ => continue,
        };
        let current = obj.get("value").and_then(value_text).unwrap_or_default();
        if current.eq_ignore_ascii_case(target) {
            continue;
        }
        let new_value = coerce_value(&Value::Object(obj.clone()), target);
        obj.insert("value".to_string(), new_value);
        changed.push(format!("{} · {} → {}", group_name, key, target));
    }

    if changed.is_empty() {
        write_state(store, Some(preset.id()));
        let root = store
            .snapshot_data()
            .game_dir
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(local_appdata_fallback);
        return Ok(PerfApplyResult {
            view: build_view(store, &root)?,
            changed,
        });
    }

    fs::copy(&path, &backup).map_err(|e| {
        CommandError::new("PERF_BACKUP", format!("写前备份失败，已停止修改：{e}"))
    })?;
    let mut out = serde_json::to_string_pretty(&json)
        .map_err(|e| CommandError::new("PERF_WRITE", format!("序列化失败：{e}")))?;
    out.push('\n');
    // 原地写：保留文件身份，不制造硬链接/软链漂移。
    fs::write(&path, out.as_bytes()).map_err(|e| {
        CommandError::new(
            "PERF_WRITE",
            format!("写入 UserSettings.json 失败（原文件已备份）：{e}"),
        )
    })?;
    write_state(store, Some(preset.id()));
    let root = store
        .snapshot_data()
        .game_dir
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(local_appdata_fallback);
    Ok(PerfApplyResult {
        view: build_view(store, &root)?,
        changed,
    })
}

fn find_group_mut<'a>(data: &'a mut [Value], group: &str) -> Option<&'a mut Value> {
    data.iter_mut().find(|item| {
        item.get("group_name")
            .and_then(Value::as_str)
            .map(|name| name == group)
            .unwrap_or(false)
    })
}

/// 回滚到启动器写前的备份（整文件恢复）。
pub fn revert(store: &Store) -> AppResult<PerfView> {
    let backup = backup_path()?;
    if !backup.is_file() {
        return Err(CommandError::new(
            "PERF_NO_BACKUP",
            "还没有性能预设的备份，无需恢复。",
        ));
    }
    let bmeta = fs::symlink_metadata(&backup).map_err(|e| {
        CommandError::new("PERF_INSPECT", format!("无法检查备份：{e}"))
    })?;
    if bmeta.file_type().is_symlink() {
        return Err(CommandError::new("PERF_UNSAFE", "备份是符号链接，拒绝恢复。"));
    }
    let path = settings_path()?;
    let raw = fs::read_to_string(&backup).map_err(|e| {
        CommandError::new("PERF_READ", format!("无法读取备份：{e}"))
    })?;
    // 恢复前先校验备份是合法 JSON，避免把坏文件写回游戏。
    let _: Value = serde_json::from_str(&raw)
        .map_err(|e| CommandError::new("PERF_PARSE", format!("备份不是有效 JSON：{e}")))?;
    fs::write(&path, raw.as_bytes()).map_err(|e| {
        CommandError::new("PERF_WRITE", format!("恢复 UserSettings.json 失败：{e}"))
    })?;
    write_state(store, None);
    let root = store
        .snapshot_data()
        .game_dir
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(local_appdata_fallback);
    build_view(store, &root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn coerce_keeps_boolean_and_number_types() {
        let flag = json!({ "value": false });
        assert_eq!(coerce_value(&flag, "true"), Value::Bool(true));
        let num = json!({ "value": 60 });
        assert_eq!(coerce_value(&num, "65"), json!(65.0));
    }

    #[test]
    fn preset_has_no_legacy_engine_ini_keys() {
        for (group, _, _) in preset_patches(PerfPreset::Smooth) {
            assert!(group.starts_with('/'), "组名必须是 UserSettings 组");
        }
    }

    #[test]
    fn view_keys_are_all_known_groups() {
        for (group, _) in VIEW_KEYS {
            assert!(group.starts_with('/'));
        }
    }
}

#[cfg(test)]
mod real_file_tests {
    use super::*;

    #[test]
    fn real_user_settings_are_parsed_when_present() {
        let path = match settings_path() {
            Ok(p) => p,
            Err(_) => return,
        };
        if !path.is_file() {
            return;
        }
        // 只读解析真实文件，确认 VIEW_KEYS 能命中本机 2.31 的数据。
        let raw = match fs::read_to_string(&path) {
            Ok(v) => v,
            Err(_) => return,
        };
        let json: Value = serde_json::from_str(&raw).expect("真实 UserSettings.json 应可解析");
        let data = json.get("data").and_then(Value::as_array).unwrap();
        let mut hits = 0;
        for (group, key) in VIEW_KEYS {
            if find_group(data, group).and_then(|g| find_option(g, key)).is_some() {
                hits += 1;
            }
        }
        assert!(hits >= 10, "体检项命中太少：{hits}");
    }
}
