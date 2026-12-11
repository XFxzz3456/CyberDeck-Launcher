use crate::schema::{AppResult, AppStateData, CommandError};
use std::collections::HashSet;
use std::fs;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

pub struct Store {
    pub data_dir: PathBuf,
    pub state_file: PathBuf,
    pub backups_dir: PathBuf,
    /// 全局状态。
    ///
    /// **全部取锁点都用 `unwrap_or_else(|e| e.into_inner())`，不传播中毒**：中毒只说明
    /// 「上一次持锁时 panic 了」，而这里装的是纯数据（Vec / HashMap / String），panic
    /// 不会把它变成非法状态。反过来，一旦拒绝继续，一次偶发 panic 就会让后续所有命令
    /// 连锁 panic，应用永久不可用（2026-11-10 自检 P1-4）。宁可带着可能有半截修改的
    /// 状态继续跑，也不要让用户只能重装。
    pub data: Mutex<AppStateData>,
    /// 暂存区位置可被用户改动（设置页「更改位置」），所以不能是普通字段。
    /// 单独一把锁：绝不与 `data` 的锁嵌套持有，避免与其他模块的加锁顺序打架。
    staging_dir: Arc<RwLock<PathBuf>>,
    /// 本次启动是否从损坏的状态文件恢复过；值是保留的 `.broken-*.json` 路径。
    /// 只用于告知用户「模组怎么突然没了」——不参与任何业务判断。
    recovered_from: Option<String>,
}

/// 校验一个候选暂存目录：**必须已存在**且能写，才认。
///
/// 刻意不在校验里 `create_dir_all`：状态文件里存的是绝对路径，启动器目录一旦被
/// 改名/搬走（如 2026-10-28 的 `CyberDeck-Launcher-0.7.0-release` → `release`），
/// 这条路径就永久失效。若这里自动建目录，会把**整套旧目录树原地复建**，
/// 结果新旧两份数据目录并存——这正是「模组突然变少」那类事故的成因。
/// 失效时由调用方回落到 `data_dir/staging`，并把实际生效位置写回状态。
fn usable_staging_dir(candidate: &str, fallback: &Path) -> Result<PathBuf, String> {
    if candidate.trim().is_empty() {
        return Ok(fallback.to_path_buf());
    }
    let dir = PathBuf::from(candidate.trim());
    if !dir.is_dir() {
        return Err(format!("{} 不存在", dir.display()));
    }
    let probe = dir.join(".cdl-write-probe");
    match fs::write(&probe, b"probe") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            Ok(dir)
        }
        Err(err) => Err(format!("{} 不可写：{err}", dir.display())),
    }
}

impl Store {
    /// 当前生效的暂存区位置（可能在运行期被改过）。
    pub fn staging_dir(&self) -> PathBuf {
        self.staging_dir
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 切换暂存区位置。调用方负责先把文件搬过去、并同步 `data.staging_dir`。
    pub fn set_staging_dir(&self, next: PathBuf) {
        *self.staging_dir.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = next;
    }

    pub fn load(data_dir: PathBuf) -> AppResult<Self> {
        fs::create_dir_all(&data_dir).map_err(|e| {
            CommandError::new(
                "DATA_DIR",
                format!("无法创建数据目录 {}：{e}", data_dir.display()),
            )
        })?;
        let state_file = data_dir.join("launcher-state.json");
        // 默认位置；状态文件里若有合法的自定义位置，会覆盖它（见下）。
        let default_staging = data_dir.join("staging");
        let backups_dir = data_dir.join("backups");
        fs::create_dir_all(&default_staging).map_err(|e| {
            CommandError::new(
                "STAGING_DIR",
                format!("无法创建暂存目录 {}：{e}", default_staging.display()),
            )
        })?;
        fs::create_dir_all(&backups_dir).map_err(|e| {
            CommandError::new(
                "BACKUP_DIR",
                format!("无法创建备份目录 {}：{e}", backups_dir.display()),
            )
        })?;

        let mut recovered_from: Option<String> = None;
        // 万一上次保存在「写临时文件」和「rename」之间被打断，正式文件会不存在。
        // 这时退到最近一次成功保存的 `.bak`，而不是把「空库」当成新装环境——
        // 空库会让所有已部署模组失去 deployed_files，用户看到的是"模组全没了"。
        let backup_file = state_file.with_extension("json.bak");
        if !state_file.is_file() && backup_file.is_file() {
            match fs::copy(&backup_file, &state_file) {
                Ok(_) => eprintln!("State file missing; restored from {backup_file:?}"),
                Err(err) => eprintln!("State file missing and .bak restore failed: {err}"),
            }
        }
        let data = if state_file.exists() {
            match fs::read_to_string(&state_file) {                Ok(raw) => match serde_json::from_str::<AppStateData>(&raw) {
                    Ok(mut parsed) => {
                        parsed.schema_version = crate::schema::APP_SCHEMA_VERSION;
                        // 用户在设置页改过位置就沿用；目录丢了或不可写则退回默认位置，
                        // 并把实际生效的位置写回状态，避免"界面显示 A、实际用 B"。
                        parsed.staging_dir = match usable_staging_dir(
                            parsed.staging_dir.trim(),
                            &default_staging,
                        ) {
                            Ok(dir) => dir.to_string_lossy().to_string(),
                            Err(reason) => {
                                eprintln!(
                                    "Staging dir {:?} unusable ({reason}); fallback to {}",
                                    parsed.staging_dir,
                                    default_staging.display()
                                );
                                default_staging.to_string_lossy().to_string()
                            }
                        };
                        sanitize_loaded_state(&mut parsed);
                        parsed
                    }
                    Err(err) => {
                        // Never destroy the user's file silently. Keep it for recovery.
                        let broken = state_file.with_extension(format!(
                            "broken-{}.json",
                            chrono::Utc::now().format("%Y%m%d-%H%M%S")
                        ));
                        let _ = fs::rename(&state_file, &broken);
                        eprintln!("State file could not be parsed ({err}); moved to {broken:?}");
                        // 记下来：界面必须告诉用户"模组没被删，是文件读不出来被挪走了"，
                        // 否则用户只会看到列表突然空了，然后以为启动器弄丢了数据。
                        recovered_from = Some(broken.to_string_lossy().to_string());
                        AppStateData::new(default_staging.to_string_lossy().to_string())
                    }
                },
                Err(err) => {
                    eprintln!("Could not read state file: {err}");
                    AppStateData::new(default_staging.to_string_lossy().to_string())
                }
            }
        } else {
            AppStateData::new(default_staging.to_string_lossy().to_string())
        };

        // 老状态文件没有播放集：按当前启用情况补一个 Default（随下面的 save_locked 落盘）。
        let mut data = data;
        crate::profiles::ensure_default_profile(&mut data);

        let store = Self {
            data_dir,
            state_file,
            staging_dir: Arc::new(RwLock::new(PathBuf::from(
                data.staging_dir.clone(),
            ))),
            backups_dir,
            data: Mutex::new(data),
            recovered_from,
        };
        store.save_locked(&store.snapshot_data())?;
        Ok(store)
    }

    pub fn snapshot_data(&self) -> AppStateData {
        self.data.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    /// 本次启动是否从损坏的状态文件恢复过（返回保留的 `.broken-*.json` 路径）。
    pub fn recovered_from(&self) -> Option<&str> {
        self.recovered_from.as_deref()
    }

    /// 原子落盘：写临时文件 → fsync → `rename` 覆盖目标。
    ///
    /// 2026-11-04 修（原实现是真丢库级的隐患）：旧版本先 `remove_file(state_file)`
    /// 再 `rename(temp → state_file)`。这两步之间只要进程被杀、断电、或 rename 因
    /// 杀软锁文件而失败，用户的 `launcher-state.json` 就**彻底没了**；而
    /// `deployed_files` 是卸载的唯一依据，丢了等于整套模组再也卸不干净。
    ///
    /// Windows 上 `fs::rename` 走 `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`，本身
    /// 就是「替换」语义，所以「先删旧文件」既没有必要，也是唯一会造成不可恢复
    /// 数据丢失的一步。另外每次保存前留一份 `launcher-state.json.bak`。
    pub fn save(&self, data: &AppStateData) -> AppResult<()> {
        if let Some(parent) = self.state_file.parent() {
            fs::create_dir_all(parent)?;
        }
        let raw = serde_json::to_string_pretty(data)
            .map_err(|e| CommandError::new("STATE_SERIALIZE", e.to_string()))?;

        // 并发保存（设置防抖 + 下载队列 + 部署线程可能同时落盘）时各线程必须用自己的
        // 临时文件，否则一个线程 rename 成功会把另一个线程还没 rename 的临时文件搬走。
        static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp = self.state_file.with_extension(format!(
            "json.tmp-{}-{seq}",
            std::process::id()
        ));

        let write_error = |e: std::io::Error| {
            CommandError::new(
                "STATE_WRITE",
                format!("无法写临时状态文件 {}：{e}", temp.display()),
            )
        };
        let written = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&temp)?;
            file.write_all(raw.as_bytes())?;
            // 只写进页缓存的话，断电后可能出现「文件在、内容空」——那比没有更糟。
            file.sync_all()
        })();
        if let Err(err) = written {
            // 半截临时文件不留在用户的 data 目录里。
            let _ = fs::remove_file(&temp);
            return Err(write_error(err));
        }

        // 上一版留一份副本：万一下面 rename 被中断，还有一个「上一次成功保存」的库能救。
        // 复制失败不阻断本次保存（备份是加分项，不是前置条件）。
        let backup = self.state_file.with_extension("json.bak");
        if self.state_file.is_file() {
            let _ = fs::copy(&self.state_file, &backup);
        }

        if let Err(rename_error) = fs::rename(&temp, &self.state_file) {
            // 杀软 / 文件筛选器会短暂锁住目标文件。此时退回复制，**仍然不删目标文件**：
            // `fs::copy` 是原地截断覆盖，失败最多是这次没写成，绝不会把旧库清空。
            fs::copy(&temp, &self.state_file).map_err(|copy_error| {
                CommandError::new(
                    "STATE_WRITE",
                    format!(
                        "无法写入启动器状态文件 {}：{rename_error}；复制回退也失败：{copy_error}",
                        self.state_file.display()
                    ),
                )
            })?;
            let _ = fs::remove_file(&temp);
        }
        Ok(())
    }

    pub fn save_locked(&self, data: &AppStateData) -> AppResult<()> {
        self.save(data)
    }

    pub fn backup_root(&self, stamp: &str) -> PathBuf {
        self.backups_dir.join(format!("snapshot-{stamp}"))
    }
}

fn sanitize_loaded_state(state: &mut AppStateData) {
    for entry in &mut state.mods {
        // Vortex 托管条目（P4 重建）刻意不登记 deployed_files：物理文件由 Vortex
        // 部署，启动器不能拿「清单为空」推断它没启用，否则每次启动都会把 225 个
        // 模组全部强制禁用。
        if entry.enabled && entry.deployed_files.is_empty() && entry.origin != "vortex" {
            entry.enabled = false;
        }
        // 展示名清洗是后加的能力，老库里的 name 还是 `!!!!_vbr_2.0_skin` 这种原始
        // 文件名。只回填「名字来自文件名、且用户没手改过」的条目：info.json /
        // Nexus / manual 三种来源一律不动，否则会把玩家改好的名字洗回机器名。
        if entry.raw_name.is_none()
            && matches!(entry.metadata_source.as_str(), "filename" | "adopted" | "")
        {
            let polished = crate::modname::polish(&entry.name);
            if polished != entry.name {
                entry.raw_name = Some(entry.name.clone());
                entry.name = polished;
            }
        }
    }
    prune_stale_load_order(state);
}

fn prune_stale_load_order(state: &mut AppStateData) {
    let known_archives: HashSet<String> = state.mods.iter().flat_map(|entry| {
        entry.planned_files.iter().chain(entry.deployed_files.iter().map(|file| &file.relative_path))
    }).filter_map(|path| normalize_rel(path)).map(|path| path.to_ascii_lowercase())
        .filter(|path| path.ends_with(".archive")).collect();
    let mut seen = HashSet::new();
    state.load_order.retain_mut(|path| {
        let Some(normalized) = normalize_rel(path) else { return false };
        let key = normalized.to_ascii_lowercase();
        if !known_archives.contains(&key) || !seen.insert(key) {
            return false;
        }
        *path = normalized;
        true
    });
}

pub fn normalize_rel(raw: &str) -> Option<String> {
    let normalized = raw.replace('\\', "/");
    let trimmed = normalized.trim_start_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let path = Path::new(trimmed);
    let mut parts: Vec<String> = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(value) => {
                let text = value.to_string_lossy().trim().to_string();
                if text.is_empty() || text == "." {
                    continue;
                }
                parts.push(text);
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

pub fn safe_join(root: &Path, relative: &str) -> AppResult<PathBuf> {
    let rel = normalize_rel(relative)
        .ok_or_else(|| CommandError::new("UNSAFE_PATH", format!("不安全的相对路径：{relative}")))?;
    let mut out = root.to_path_buf();
    for part in rel.split('/') {
        if part == ".." || part.contains(':') {
            return Err(CommandError::new(
                "UNSAFE_PATH",
                format!("拒绝包含路径穿越的条目：{relative}"),
            ));
        }
        out.push(part);
    }
    Ok(out)
}

pub fn is_within(root: &Path, candidate: &Path) -> bool {
    let root_norm = normalize_for_compare(root);
    let candidate_norm = normalize_for_compare(candidate);
    candidate_norm.starts_with(&root_norm) && candidate_norm != root_norm
}

fn normalize_for_compare(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let cleaned = if absolute.exists() {
        fs::canonicalize(&absolute).unwrap_or(absolute)
    } else {
        absolute
    };
    let text = cleaned.to_string_lossy();
    PathBuf::from(text.trim_start_matches(r"\\?\").to_lowercase())
}

pub fn sanitize_folder(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '-' | '_' | '.') {
            out.push(ch);
        } else if ch.is_alphanumeric() {
            out.push(ch);
        }
    }
    let trimmed = out.trim().trim_matches('.').trim().to_string();
    let collapsed = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    let result: String = collapsed.chars().take(64).collect();
    if result.is_empty() {
        fallback.to_string()
    } else {
        result
    }
}

/// 原子写一个小文件：同目录临时名 → `sync_all` → `rename` 覆盖。
///
/// `Store::save` 是主状态文件的专用实现（带 `.bak`、`broken-*` 兜底）；词表、快照、
/// 待同步队列这些「顺手一写」的文件以前直接 `fs::write`，断电或崩溃会留下半个 JSON：
/// 下次启动解析失败 → 被 `unwrap_or_default()` 当成空 → 用户看到「设置/队列凭空没了」。
/// 2026-11-10 自检 P1-5 统一走这里。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // 并发写同一个文件时各线程用各自临时名，避免互相把对方还没 rename 的文件搬走。
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let mut temp_os = path.as_os_str().to_owned();
    temp_os.push(format!(".tmp-{}-{seq}", std::process::id()));
    let temp = PathBuf::from(temp_os);

    let written = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = written {
        let _ = fs::remove_file(&temp);
        return Err(CommandError::new(
            "ATOMIC_WRITE",
            format!("无法写入 {}：{err}", path.display()),
        ));
    }
    if let Err(rename_err) = fs::rename(&temp, path) {
        // 杀软 / 网盘占用会让 rename 失败；退回到「就地覆盖」，至少不丢数据。
        if let Err(copy_err) = fs::copy(&temp, path) {
            let _ = fs::remove_file(&temp);
            return Err(CommandError::new(
                "ATOMIC_WRITE",
                format!(
                    "无法替换 {}：{rename_err}（回退复制也失败：{copy_err}）",
                    path.display()
                ),
            ));
        }
    }
    let _ = fs::remove_file(&temp);
    Ok(())
}

pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn now_stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cdl-store-{tag}-{}-{}",
            std::process::id(),
            now_stamp()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 状态文件坏了不能静默变空库：原文件必须被改名保留，并且这件事要能被界面读到。
    #[test]
    fn corrupt_state_is_preserved_and_reported() {
        let dir = temp_dir("corrupt");
        let state_file = dir.join("launcher-state.json");
        fs::write(&state_file, b"{ this is not json ").unwrap();

        let store = Store::load(dir.clone()).unwrap();

        let recovered = store.recovered_from().expect("必须记录恢复来源");
        let broken = PathBuf::from(recovered);
        assert!(broken.is_file(), "原文件应被改名保留在 {recovered}");
        assert_eq!(fs::read(&broken).unwrap(), b"{ this is not json ");
        assert!(store.snapshot_data().mods.is_empty());
        // 新状态文件已重建，坏文件不在了但副本还在。
        assert!(state_file.is_file());
        assert_ne!(broken, state_file);

        fs::remove_dir_all(&dir).ok();
    }

    /// 正常状态文件不该被误报成「恢复了」。
    #[test]
    fn healthy_state_is_not_flagged() {
        let dir = temp_dir("healthy");
        let store = Store::load(dir.clone()).unwrap();
        assert!(store.recovered_from().is_none());

        // 再加载一次同一份文件（现在文件已存在）也必须没有恢复标记。
        let again = Store::load(dir.clone()).unwrap();
        assert!(again.recovered_from().is_none());

        fs::remove_dir_all(&dir).ok();
    }

    /// 落盘必须是「替换」而不是「先删后建」：连续保存后正式文件是最新一版、
    /// `.bak` 是上一版、且不留半截临时文件。
    ///
    /// 回归的是旧实现里的 `remove_file(state_file)` —— 那一步与 rename 之间
    /// 失败就会把用户整个库清空（deployed_files 是卸载的唯一依据）。
    #[test]
    fn save_replaces_in_place_and_keeps_previous_version() {
        let dir = temp_dir("atomic");
        let store = Store::load(dir.clone()).unwrap();

        let mut first = store.snapshot_data();
        first.game_dir = Some("D:/Games/First".to_string());
        store.save(&first).unwrap();

        let mut second = first.clone();
        second.game_dir = Some("D:/Games/Second".to_string());
        store.save(&second).unwrap();

        let primary = fs::read_to_string(dir.join("launcher-state.json")).unwrap();
        let primary: AppStateData = serde_json::from_str(&primary).unwrap();
        assert_eq!(
            primary.game_dir.as_deref(),
            Some("D:/Games/Second"),
            "正式文件必须是本次写入的值"
        );

        let bak = fs::read_to_string(dir.join("launcher-state.json.bak")).unwrap();
        let bak: AppStateData = serde_json::from_str(&bak).unwrap();
        assert_eq!(
            bak.game_dir.as_deref(),
            Some("D:/Games/First"),
            ".bak 必须保留上一版，供中断后手工恢复"
        );

        let leftovers: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "临时文件不该留在数据目录：{leftovers:?}");

        fs::remove_dir_all(&dir).ok();
    }

    /// 正式文件缺失（保存中断在 rename 之前）时必须退到 `.bak`，而不是从空库启动。
    #[test]
    fn missing_state_file_restores_from_backup() {
        let dir = temp_dir("bakrestore");
        let store = Store::load(dir.clone()).unwrap();

        let mut data = store.snapshot_data();
        data.game_dir = Some("D:/Games/Kept".to_string());
        store.save(&data).unwrap(); // 第 1 次：正式文件 = Kept
        data.game_dir = Some("D:/Games/Newer".to_string());
        store.save(&data).unwrap(); // 第 2 次：.bak = Kept

        fs::remove_file(dir.join("launcher-state.json")).unwrap();
        let again = Store::load(dir.clone()).unwrap();

        assert_eq!(
            again.snapshot_data().game_dir.as_deref(),
            Some("D:/Games/Kept"),
            "正式文件丢了应从 .bak 恢复上一版的库，而不是当成新装环境"
        );
        assert!(dir.join("launcher-state.json").is_file());

        fs::remove_dir_all(&dir).ok();
    }
}

/// 暂存目录校验的回归测试：**失效路径必须被拒绝，而不是被就地重建**。
///
/// 背景：2026-10-28 把 `CyberDeck-Launcher-0.7.0-release` 改名为 `release` 后，
/// 状态文件里的 `stagingDir` 成了永久失效的绝对路径。早先的实现会
/// `create_dir_all` 把它建回来，于是旧 release 目录树复活、新旧两份数据并存。
#[cfg(test)]
mod staging_dir_tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cdl-staging-{tag}-{}-{}",
            std::process::id(),
            now_stamp()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_staging_dir_is_rejected_without_recreating_it() {
        let base = temp_dir("missing");
        let candidate = base.join("gone");
        let fallback = base.join("fallback");
        fs::create_dir_all(&fallback).unwrap();

        let result = usable_staging_dir(&candidate.to_string_lossy(), &fallback);
        assert!(result.is_err(), "不存在的暂存路径必须判为不可用");
        assert!(!candidate.exists(), "校验不得把失效路径重新创建出来");

        fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn existing_staging_dir_is_accepted() {
        let dir = temp_dir("ok");
        let result = usable_staging_dir(&dir.to_string_lossy(), &dir);
        assert!(result.is_ok(), "已存在且可写的目录应被接受");
        assert_eq!(result.unwrap(), dir);
        fs::remove_dir_all(&dir).ok();
    }

    /// schema 变更护栏：用**真实的** launcher-state.json 跑一次解析。
    ///
    /// 为什么不放进常规门禁：它依赖本机部署目录里的真实状态文件（属于环境，
    /// 不属于代码）。默认 `#[ignore]`，手工跑：
    ///   CDL_REAL_STATE=D:/用户/CyberDeck-Launcher/release/cyberdeck-data/launcher-state.json \
    ///     cargo test --lib real_state_parses -- --ignored --nocapture
    ///
    /// 断言口径（照 2026-10-26 丢库事故的复盘）：整个文件必须能解析、
    /// 模组条数必须与原文件一致、其它字段必须还在。只断言"新字段为空"是假阳性。
    #[test]
    #[ignore]
    fn real_state_parses() {
        let Ok(path) = std::env::var("CDL_REAL_STATE") else {
            println!("未设置 CDL_REAL_STATE，跳过");
            return;
        };
        let raw = fs::read_to_string(&path).expect("读不到状态文件");
        let value: serde_json::Value = serde_json::from_str(&raw).expect("状态文件不是合法 JSON");
        let expected = value
            .get("mods")
            .and_then(|mods| mods.as_array())
            .map(|mods| mods.len())
            .unwrap_or(0);
        let mut parsed: crate::schema::AppStateData =
            serde_json::from_str(&raw).expect("完整状态解析失败——改 schema 时破坏了兼容性");
        assert_eq!(parsed.mods.len(), expected, "模组条数必须完全一致");
        let original_order_count = parsed.load_order.len();
        prune_stale_load_order(&mut parsed);
        let clean_order = parsed.load_order.clone();
        prune_stale_load_order(&mut parsed);
        assert_eq!(parsed.load_order, clean_order);
        assert!(parsed.load_order.len() <= original_order_count);
        println!("加载顺序清理：{} → {}", original_order_count, parsed.load_order.len());
        println!(
            "解析成功：{} 条模组，其中汉化包 {} 条、已绑定父级 {} 条",
            parsed.mods.len(),
            parsed.mods.iter().filter(|item| item.is_translation).count(),
            parsed
                .mods
                .iter()
                .filter(|item| item.parent_mod_id.is_some())
                .count()
        );
    }

    /// 老库迁移：文件名来源的 name 会被清洗成展示名，人工命名 / info.json /
    /// Nexus 标题一律不动。判定放在 sanitize_loaded_state 里，因为它在每次
    /// Store::load 都会跑，天然幂等。
    #[test]
    fn legacy_file_names_are_polished_but_hand_set_names_are_kept() {
        fn sample(name: &str, metadata_source: &str) -> crate::schema::ModEntry {
            crate::schema::ModEntry {
                id: format!("mod-{name}"),
                raw_name: None,
                name: name.to_string(),
                version: None,
                author: None,
                category: "其他".to_string(),
                category_locked: false,
                description: String::new(),
                source_zip: None,
                nexus: None,
                staging_path: "Z:/__cdl_test_missing__".to_string(),
                cover_path: None,
                cover_cache_path: None,
                enabled: false,
                installed_at: "2026-10-01T00:00:00Z".to_string(),
                updated_at: None,
                size_bytes: 0,
                file_count: 0,
                layout: crate::schema::InstallLayout::Archive,
                mod_folder: None,
                metadata_source: metadata_source.to_string(),
                planned_files: Vec::new(),
                warnings: Vec::new(),
                deployed_files: Vec::new(),
                has_archive: false,
                has_redmod: false,
                has_cet: false,
                translated_name: None,
                translated_at: None,
                translated_by: None,
                managed: true,
                origin: "cyberdeck".to_string(),
                modpack_id: None,
                nexus_cover_url: None,
                is_translation: false,
                parent_mod_id: None,
                ai_loc: None,
                ai_fix: Vec::new(),
            }
        }

        let mut state = AppStateData::new("Z:/__cdl_test_staging__".to_string());
        state.mods.push(sample("!!!!_mime.archive", "filename"));
        state.mods.push(sample("#_scorpion_zenitex_core_dependency", "adopted"));
        state.mods.push(sample("!!!!_vbr_2.0_skin", "manual"));
        state.mods.push(sample("!!!!_redmod_name", "infoJson"));
        state.mods.push(sample("!!!!_nexus_name", "nexus"));

        sanitize_loaded_state(&mut state);

        assert_eq!(state.mods[0].name, "Mime");
        assert_eq!(
            state.mods[0].raw_name.as_deref(),
            Some("!!!!_mime.archive"),
            "原始文件名必须留档，详情页要能对上磁盘上的文件"
        );
        assert_eq!(state.mods[1].name, "Scorpion Zenitex Core Dependency");
        // 人工命名 / info.json / Nexus 标题是「真实标题」，绝不能被清洗覆盖。
        for index in 2..5 {
            assert_eq!(state.mods[index].raw_name, None);
        }
        assert_eq!(state.mods[2].name, "!!!!_vbr_2.0_skin");
        assert_eq!(state.mods[3].name, "!!!!_redmod_name");
        assert_eq!(state.mods[4].name, "!!!!_nexus_name");

        // 二次加载必须幂等：已经清洗过的条目不再重复加工。
        sanitize_loaded_state(&mut state);
        assert_eq!(state.mods[0].name, "Mime");
        assert_eq!(state.mods[2].name, "!!!!_vbr_2.0_skin");
    }
}
