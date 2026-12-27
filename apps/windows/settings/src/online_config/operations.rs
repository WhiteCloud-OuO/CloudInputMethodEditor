//! 在线配置的后台操作：列远端 zip、导出并推送、下载并导入应用、同步比较。
//!
//! 这些函数都在后台线程里调，不碰 UI；网络 / 文件系统失败用中文原因返回。

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use cloudime_backup::Paths as BackupPaths;
use cloudime_webdav::{Entry, ErrorKind, PutCondition};

use super::state::{self, StateEntry, SyncState};
use super::webdav_config;

/// 一次推送的结果。
pub(crate) struct PushSummary {
    pub(crate) file: String,
    pub(crate) target: String,
    pub(crate) files: usize,
    pub(crate) bytes: usize,
    pub(crate) state_error: Option<String>,
}

/// 一次拉取并应用的结果。
pub(crate) struct PullSummary {
    pub(crate) file: String,
    pub(crate) files: usize,
    pub(crate) restart_error: Option<String>,
    pub(crate) state_error: Option<String>,
}

/// 同步比较后的决定。
pub(crate) enum SyncDecision {
    /// 无需同步。
    None(String),
    /// 本地有修改、远端没变：推送本地到远端同名文件。
    Push(Entry),
    /// 远端有变化、本地没改：拉取并应用远端文件。
    Pull(Entry),
    /// 两边都有修改（或没有同步基线）：询问是否用远端覆盖本地。
    Conflict { entry: Entry, message: String },
}

/// 列表里远端配置文件的一项（已过滤非 zip / 目录）。
#[derive(Debug, Clone)]
pub(crate) struct RemoteFile {
    pub(crate) entry: Entry,
    pub(crate) filename: String,
    pub(crate) size: Option<u64>,
}

/// 列出远端目录里的 `.zip` 配置备份；目录不存在时自动创建。
pub(crate) fn list_files() -> Result<Vec<RemoteFile>, String> {
    let (client, remote_dir) = webdav_config::load_client_and_dir()?;
    let entries = match client.list(&remote_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind == ErrorKind::NotFound => {
            client.mkdir_p(&remote_dir).map_err(|error| {
                if error.kind == ErrorKind::NotFound {
                    "远端目录不存在且无法自动创建（请检查 WebDAV 地址与权限）".to_owned()
                } else {
                    format!("创建远端目录失败：{error}")
                }
            })?;
            Vec::new()
        }
        Err(error) => return Err(format!("获取远端列表失败：{error}")),
    };
    let mut files: Vec<RemoteFile> = entries
        .into_iter()
        .filter(|entry| {
            !entry.is_collection
                && entry.name.to_ascii_lowercase().ends_with(".zip")
                && !entry.name.starts_with('.')
        })
        .map(|entry| RemoteFile {
            filename: entry.name.clone(),
            size: entry.content_length,
            entry,
        })
        .collect();
    files.sort_by(|left, right| {
        let left_time = left
            .entry
            .last_modified
            .as_deref()
            .map(http_date_seconds)
            .unwrap_or(0);
        let right_time = right
            .entry
            .last_modified
            .as_deref()
            .map(http_date_seconds)
            .unwrap_or(0);
        right_time.cmp(&left_time).then_with(|| {
            left.filename
                .to_lowercase()
                .cmp(&right.filename.to_lowercase())
        })
    });
    Ok(files)
}

/// 校验推送文件名：单个文件名，自动补 `.zip`。
pub(crate) fn normalize_zip_filename(value: &str) -> Result<String, String> {
    let name = value.trim();
    if name.is_empty() {
        return Err("文件名不能为空".to_owned());
    }
    if name.contains(['/', '\\', ':', '\0', '\r', '\n']) || name == "." || name == ".." {
        return Err("文件名只能是单个文件名，不能带路径或控制字符".to_owned());
    }
    let name = if name.to_ascii_lowercase().ends_with(".zip") {
        name.to_owned()
    } else {
        format!("{name}.zip")
    };
    if name.len() <= 4 {
        return Err("文件名不能为空".to_owned());
    }
    Ok(name)
}

/// 导出当前配置备份 zip 并推送到远端文件名；`existing` 给了就按远端同名的当前 ETag 条件覆盖。
pub(crate) fn push_new(filename: &str, existing: Option<&Entry>) -> Result<PushSummary, String> {
    let (client, remote_dir) = webdav_config::load_client_and_dir()?;
    let target = if remote_dir.is_empty() {
        filename.to_owned()
    } else {
        format!("{remote_dir}/{filename}")
    };
    if !remote_dir.is_empty() {
        client
            .mkdir_p(&remote_dir)
            .map_err(|error| format!("创建远端目录失败：{error}"))?;
    }
    push_to(&client, &target, filename, existing)
}

/// 把当前配置备份推送到列表里已有的远端文件路径（同步用）。
pub(crate) fn push_existing(entry: &Entry) -> Result<PushSummary, String> {
    let client = webdav_config::load_client()?;
    let parent = entry
        .path
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .unwrap_or("");
    if !parent.is_empty() {
        client
            .mkdir_p(parent)
            .map_err(|error| format!("创建远端目录失败：{error}"))?;
    }
    push_to(&client, &entry.path, &entry.name, Some(entry))
}

fn push_to(
    client: &cloudime_webdav::Client,
    target: &str,
    filename: &str,
    existing: Option<&Entry>,
) -> Result<PushSummary, String> {
    let (bytes, files, local_hash) = export_zip()?;
    let condition = match existing {
        Some(entry) if entry.etag.as_deref().is_some_and(|etag| !etag.is_empty()) => {
            PutCondition::IfMatch(entry.etag.clone().unwrap_or_default())
        }
        Some(_) => PutCondition::None,
        None => PutCondition::IfNoneMatch,
    };
    let put = client.put(target, &bytes, condition).map_err(|error| {
        if error.status == Some(412) || error.kind == ErrorKind::Conflict {
            format!("远端文件已变化或已存在，没有覆盖：{error}")
        } else {
            format!("推送失败：{error}")
        }
    })?;
    // 有些服务器 PUT 不回 ETag，补一次 PROPFIND 拿标准元数据。
    let remote = client.stat(target).ok().flatten().unwrap_or(put);
    let revision = remote_revision(
        remote.etag.as_deref(),
        remote.last_modified.as_deref(),
        remote.content_length,
    );
    let state_error = update_state(|state| {
        state.files.insert(
            target.to_owned(),
            StateEntry {
                etag: revision,
                last_modified: remote.last_modified.clone().unwrap_or_default(),
                content_length: remote.content_length.unwrap_or(bytes.len() as u64),
                local_hash,
                synced_at: now_text(),
            },
        );
    });
    Ok(PushSummary {
        file: filename.to_owned(),
        target: target.to_owned(),
        files,
        bytes: bytes.len(),
        state_error,
    })
}

/// 下载远端 zip 并走现有「导入配置」流程：先 flush 学习数据，再导入，最后重启输入法服务。
pub(crate) fn pull_remote(entry: &Entry) -> Result<PullSummary, String> {
    let client = webdav_config::load_client()?;
    let download = client
        .get(&entry.path)
        .map_err(|error| format!("下载远端配置失败：{error}"))?;
    let archive_hash = cloudime_backup::fingerprint_archive_bytes(&download.body)
        .map_err(|error| format!("远端文件不是有效的配置备份 zip：{error}"))?;
    let temp = temp_zip_path();
    std::fs::write(&temp, &download.body)
        .map_err(|error| format!("保存临时配置包失败：{error}"))?;
    crate::server::flush_learning();
    let imported = cloudime_backup::import(&temp);
    let _ = std::fs::remove_file(&temp);
    let summary = imported.map_err(|error| format!("导入配置失败：{error}"))?;
    let restart_error = crate::server::restart().err();
    let remote = client.stat(&entry.path).ok().flatten();
    let revision = remote
        .as_ref()
        .map(|remote| {
            remote_revision(
                remote.etag.as_deref(),
                remote.last_modified.as_deref(),
                remote.content_length,
            )
        })
        .unwrap_or_else(|| {
            remote_revision(
                download.etag.as_deref().or(entry.etag.as_deref()),
                download
                    .last_modified
                    .as_deref()
                    .or(entry.last_modified.as_deref()),
                Some(download.body.len() as u64),
            )
        });
    let last_modified = remote
        .as_ref()
        .and_then(|remote| remote.last_modified.clone())
        .or(download.last_modified)
        .or_else(|| entry.last_modified.clone())
        .unwrap_or_default();
    let content_length = remote
        .as_ref()
        .and_then(|remote| remote.content_length)
        .unwrap_or(download.body.len() as u64);
    // 导入后以本机实际内容指纹记基线（通常与远端归档指纹一致；本地短语库重新落盘后也一定对得上）。
    let local_hash =
        cloudime_backup::fingerprint_local(&BackupPaths::current()).unwrap_or(archive_hash);
    let state_error = update_state(|state| {
        state.files.insert(
            entry.path.clone(),
            StateEntry {
                etag: revision,
                last_modified,
                content_length,
                local_hash,
                synced_at: now_text(),
            },
        );
    });
    Ok(PullSummary {
        file: entry.name.clone(),
        files: summary.files,
        restart_error,
        state_error,
    })
}

/// 比较本机当前配置与选中的远端文件，决定同步方向或报冲突。
pub(crate) fn sync_check(entry: &Entry) -> Result<SyncDecision, String> {
    let client = webdav_config::load_client()?;
    let remote = client
        .stat(&entry.path)
        .map_err(|error| format!("查询远端文件失败：{error}"))?
        .ok_or_else(|| "远端文件不存在，可能已被删除，请刷新列表。".to_owned())?;
    let remote_version = remote_revision(
        remote.etag.as_deref(),
        remote.last_modified.as_deref(),
        remote.content_length,
    );
    let local_hash = cloudime_backup::fingerprint_local(&BackupPaths::current())?;
    let state_path = webdav_config::state_path();
    let state = state::load(&state_path)?;
    let Some(state_entry) = state.files.get(&entry.path) else {
        // 没有同步基线：先看两边内容是否其实一样；一样就只补记基线。
        let download = client
            .get(&entry.path)
            .map_err(|error| format!("下载远端配置失败：{error}"))?;
        let remote_hash = cloudime_backup::fingerprint_archive_bytes(&download.body)
            .map_err(|error| format!("远端文件不是有效的配置备份 zip：{error}"))?;
        if remote_hash == local_hash {
            let state_error = update_state(|state| {
                state.files.insert(
                    entry.path.clone(),
                    StateEntry {
                        etag: remote_version,
                        last_modified: remote.last_modified.clone().unwrap_or_default(),
                        content_length: remote.content_length.unwrap_or(download.body.len() as u64),
                        local_hash: remote_hash,
                        synced_at: now_text(),
                    },
                );
            });
            let mut message = "无需同步：本地配置与远端文件内容一致。".to_owned();
            if let Some(error) = state_error {
                message.push_str(&format!("（同步基线写入失败：{error}）"));
            }
            return Ok(SyncDecision::None(message));
        }
        return Ok(SyncDecision::Conflict {
            entry: remote,
            message: "没有同步基线，且本地配置与远端文件内容不同，未覆盖本地配置。".to_owned(),
        });
    };
    let local_changed = state_entry.local_hash != local_hash;
    let remote_changed = state_entry.etag != remote_version;
    if !local_changed && !remote_changed {
        return Ok(SyncDecision::None(
            "无需同步：本地配置与远端文件没有变化。".to_owned(),
        ));
    }
    if local_changed && !remote_changed {
        return Ok(SyncDecision::Push(remote));
    }
    if !local_changed && remote_changed {
        return Ok(SyncDecision::Pull(remote));
    }
    Ok(SyncDecision::Conflict {
        entry: remote,
        message: "本地配置与远端文件都有修改，未覆盖本地配置。".to_owned(),
    })
}

fn export_zip() -> Result<(Vec<u8>, usize, String), String> {
    let temp = temp_zip_path();
    let summary = cloudime_backup::export(&temp)?;
    let fingerprint = cloudime_backup::fingerprint_archive(&temp)?;
    let bytes = std::fs::read(&temp).map_err(|error| format!("读导出配置失败：{error}"))?;
    let _ = std::fs::remove_file(&temp);
    Ok((bytes, summary.files, fingerprint))
}

fn update_state(update: impl FnOnce(&mut SyncState)) -> Option<String> {
    let path = webdav_config::state_path();
    let result = (|| -> Result<(), String> {
        let mut state = state::load(&path)?;
        state.version = 1;
        update(&mut state);
        state::save(&path, &state)
    })();
    result.err()
}

fn remote_revision(
    etag: Option<&str>,
    last_modified: Option<&str>,
    content_length: Option<u64>,
) -> String {
    match etag.map(str::trim).filter(|etag| !etag.is_empty()) {
        Some(etag) => etag.to_owned(),
        None => format!(
            "{}|{}",
            last_modified.unwrap_or(""),
            content_length
                .map(|length| length.to_string())
                .unwrap_or_default()
        ),
    }
}

fn now_text() -> String {
    jiff::Zoned::now().strftime("%Y-%m-%d %H:%M:%S").to_string()
}

fn temp_zip_path() -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "cloudime-online-config-{}-{unique}.zip",
        std::process::id()
    ))
}

/// 粗略把 WebDAV 的 RFC 1123 时间转成秒数，用于按修改时间倒序排列表；
/// 解析不了的返回 0（排在最后）。
fn http_date_seconds(text: &str) -> i64 {
    let mut parts = text.split_whitespace();
    let _weekday = parts.next();
    let day = parts.next().and_then(|value| value.parse::<u32>().ok());
    let month = parts.next().and_then(month_number);
    let year = parts.next().and_then(|value| value.parse::<i64>().ok());
    let time = parts.next();
    let (Some(day), Some(month), Some(year), Some(time)) = (day, month, year, time) else {
        return 0;
    };
    let mut clock = time.split(':');
    let hour = clock.next().and_then(|value| value.parse::<i64>().ok());
    let minute = clock.next().and_then(|value| value.parse::<i64>().ok());
    let second = clock.next().and_then(|value| value.parse::<i64>().ok());
    let (Some(hour), Some(minute), Some(second)) = (hour, minute, second) else {
        return 0;
    };
    let days = days_from_civil(year, month, day);
    days * 86_400 + hour * 3_600 + minute * 60 + second
}

fn month_number(text: &str) -> Option<u32> {
    match text.get(..3)?.to_ascii_lowercase().as_str() {
        "jan" => Some(1),
        "feb" => Some(2),
        "mar" => Some(3),
        "apr" => Some(4),
        "may" => Some(5),
        "jun" => Some(6),
        "jul" => Some(7),
        "aug" => Some(8),
        "sep" => Some(9),
        "oct" => Some(10),
        "nov" => Some(11),
        "dec" => Some(12),
        _ => None,
    }
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let month = i64::from(month);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_push_filenames() {
        assert_eq!(
            normalize_zip_filename(" config-a ").unwrap(),
            "config-a.zip"
        );
        assert_eq!(normalize_zip_filename("a.ZIP").unwrap(), "a.ZIP");
        assert!(normalize_zip_filename("").is_err());
        assert!(normalize_zip_filename("a/b.zip").is_err());
        assert!(normalize_zip_filename("..").is_err());
    }

    #[test]
    fn sorts_http_dates_and_formats_revision() {
        let jan = http_date_seconds("Mon, 01 Jan 2026 00:00:00 GMT");
        let dec = http_date_seconds("Sun, 27 Dec 2026 04:00:00 GMT");
        assert!(dec > jan);
        assert!(jan > 0);
        assert_eq!(remote_revision(Some("\"abc\""), None, None), "\"abc\"");
        assert_eq!(remote_revision(None, Some("date"), Some(12)), "date|12");
    }
}
