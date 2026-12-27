//! 在线配置同步状态：`%APPDATA%\CloudIME\webdav-state.json`。
//!
//! 按远端相对路径记上次同步的 ETag、大小与本机配置内容指纹；与脚本记事本的状态完全隔离。

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// 整个状态文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SyncState {
    #[serde(default = "default_version")]
    pub(crate) version: u32,
    #[serde(default)]
    pub(crate) files: BTreeMap<String, StateEntry>,
}

impl Default for SyncState {
    fn default() -> Self {
        Self {
            version: 1,
            files: BTreeMap::new(),
        }
    }
}

fn default_version() -> u32 {
    1
}

/// 单个远端文件的同步基线。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StateEntry {
    #[serde(default)]
    pub(crate) etag: String,
    #[serde(default)]
    pub(crate) last_modified: String,
    #[serde(default)]
    pub(crate) content_length: u64,
    #[serde(default)]
    pub(crate) local_hash: String,
    #[serde(default)]
    pub(crate) synced_at: String,
}

/// 读状态；文件不在或为空返回缺省状态。
pub(crate) fn load(path: &Path) -> Result<SyncState, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SyncState::default());
        }
        Err(error) => return Err(format!("读 {} 失败：{error}", path.display())),
    };
    if text.trim().is_empty() {
        return Ok(SyncState::default());
    }
    serde_json::from_str(&text).map_err(|error| format!("{} 解析失败：{error}", path.display()))
}

/// 写状态（先写临时文件再改名）。
pub(crate) fn save(path: &Path, state: &SyncState) -> Result<(), String> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(|error| format!("创建数据目录失败：{error}"))?;
    }
    let temporary = path.with_file_name(format!(
        ".{}.tmp-{}",
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        std::process::id()
    ));
    let text = serde_json::to_string_pretty(state)
        .map_err(|error| format!("生成同步状态失败：{error}"))?;
    std::fs::write(&temporary, format!("{text}\n"))
        .map_err(|error| format!("写 {} 失败：{error}", temporary.display()))?;
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("保存 {} 失败：{error}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_entries_and_missing_file_is_default() {
        let dir = std::env::temp_dir().join(format!(
            "cloudime-online-state-{}-roundtrip",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("webdav-state.json");
        assert!(load(&path).unwrap().files.is_empty());
        let mut state = SyncState::default();
        state.files.insert(
            "configs/a.zip".to_owned(),
            StateEntry {
                etag: "\"abc\"".to_owned(),
                last_modified: "Sun, 27 Dec 2026 04:00:00 GMT".to_owned(),
                content_length: 123,
                local_hash: "deadbeef".to_owned(),
                synced_at: "2026-12-27 12:00:00".to_owned(),
            },
        );
        save(&path, &state).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.version, 1);
        assert_eq!(loaded.files["configs/a.zip"].etag, "\"abc\"");
        assert_eq!(loaded.files["configs/a.zip"].local_hash, "deadbeef");
        let _ = std::fs::remove_dir_all(dir);
    }
}
