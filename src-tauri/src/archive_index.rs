//! 归档内部资源冲突扫描（按需触发，不进 `get_diagnostics` 常规路径）。
//!
//! `installer::collect_conflicts` 只比目标相对路径：两个 `.archive` 落在游戏
//! 不同文件名下、内部却含同名资源时检测不到。这里复用项目已有的 WolvenKit
//! CLI（.NET 外部工具，可选安装、不随包分发）解包暂存母本，汇总内部资源路径
//! 后两两比对。只读 staging、只写系统临时目录，扫描结束即清理。

use crate::schema::{AppResult, CommandError};
use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use walkdir::WalkDir;

const MAX_ARCHIVES: usize = 12;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveConflict {
    /// 归档内部资源路径（小写、正斜杠）。
    pub resource: String,
    pub mod_ids: Vec<String>,
    pub mod_names: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveScanResult {
    pub scanned: usize,
    pub skipped: usize,
    pub conflicts: Vec<ArchiveConflict>,
    pub warnings: Vec<String>,
}

fn unbundle(cli: &Path, archive: &Path, out_dir: &Path) -> Result<(), String> {
    let output = Command::new(cli)
        .arg("unbundle")
        .arg("-p")
        .arg(archive)
        .arg("-o")
        .arg(out_dir)
        .output()
        .map_err(|err| format!("无法启动 WolvenKit CLI：{err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else if !stdout.trim().is_empty() {
            stdout.trim()
        } else {
            "未知错误"
        };
        return Err(detail.to_string());
    }
    Ok(())
}

/// 扫描所有暂存的 `.archive`，返回内部资源被两个以上 mod 占用的清单。
pub fn scan(store: &Store) -> AppResult<ArchiveScanResult> {
    let data = store.snapshot_data();
    let cli = crate::wolvenkit::resolve_cli_path(&data.settings).map_err(|err| {
        CommandError::new(
            "WOLVENKIT_CLI_MISSING",
            format!(
                "扫描归档内部资源需要 WolvenKit CLI：{}。可在设置里指定路径，或执行 dotnet tool install -g wolvenkit.cli 安装。",
                err.message
            ),
        )
    })?;

    let staging = store.staging_dir();
    let temp_root = std::env::temp_dir().join(format!(
        "cdl-archive-scan-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let _ = fs::create_dir_all(&temp_root);

    let mut result = ArchiveScanResult {
        scanned: 0,
        skipped: 0,
        conflicts: Vec::new(),
        warnings: Vec::new(),
    };
    let mut resources: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();

    for entry in &data.mods {
        let mod_dir = staging.join(&entry.id);
        if !mod_dir.is_dir() {
            continue;
        }
        for item in WalkDir::new(&mod_dir)
            .max_depth(4)
            .into_iter()
            .filter_map(Result::ok)
        {
            if !item.file_type().is_file() {
                continue;
            }
            if !item
                .path()
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("archive"))
                .unwrap_or(false)
            {
                continue;
            }
            if result.scanned >= MAX_ARCHIVES {
                result.skipped += 1;
                continue;
            }
            let out = temp_root.join(format!("a{}", result.scanned));
            if let Err(err) = unbundle(&cli, item.path(), &out) {
                result.warnings.push(format!(
                    "解包失败 {}：{err}",
                    item.file_name().to_string_lossy()
                ));
                continue;
            }
            result.scanned += 1;
            let mut paths = BTreeSet::new();
            for file in WalkDir::new(&out)
                .into_iter()
                .filter_map(Result::ok)
                .filter(|item| item.file_type().is_file())
            {
                let rel = file
                    .path()
                    .strip_prefix(&out)
                    .unwrap_or(file.path())
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                paths.insert(rel);
            }
            for rel in paths {
                resources
                    .entry(rel)
                    .or_default()
                    .push((entry.id.clone(), entry.name.clone()));
            }
        }
    }

    let _ = fs::remove_dir_all(&temp_root);

    for (resource, owners) in resources {
        if owners.len() < 2 {
            continue;
        }
        let mut mod_ids: Vec<String> = owners.iter().map(|item| item.0.clone()).collect();
        mod_ids.sort();
        mod_ids.dedup();
        if mod_ids.len() < 2 {
            continue;
        }
        let mut mod_names: Vec<String> = owners.iter().map(|item| item.1.clone()).collect();
        mod_names.sort();
        mod_names.dedup();
        result.conflicts.push(ArchiveConflict {
            resource,
            mod_ids,
            mod_names,
        });
    }
    result
        .conflicts
        .sort_by(|left, right| left.resource.cmp(&right.resource));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_conflict_requires_two_distinct_mods() {
        let owners = vec![
            ("m1".to_string(), "甲".to_string()),
            ("m1".to_string(), "甲".to_string()),
        ];
        let mut ids: Vec<String> = owners.iter().map(|item| item.0.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 1, "同一 mod 内部重复不算冲突");
    }
}
