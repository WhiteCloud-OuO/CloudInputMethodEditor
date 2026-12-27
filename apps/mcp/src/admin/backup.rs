//! 配置备份导出 / 导入：与设置页共用 `cloudime-backup`，导入后可选重启输入法服务并刷新本进程词库。

use std::path::PathBuf;

use serde_json::{Value, json};

use super::common::required;
use crate::tools::{BackupExportRequest, BackupImportRequest};
use crate::workspace::{Workspace, backup_paths};

/// 导出配置备份。
pub fn export(
    workspace: &Workspace,
    request: BackupExportRequest,
) -> Result<(Value, bool), String> {
    let destination = PathBuf::from(required(Some(&request.destination), "destination")?);
    let summary = cloudime_backup::export_to(&destination, &backup_paths(workspace))?;
    Ok((
        json!({
            "path": destination.display().to_string(),
            "files": summary.files,
        }),
        false,
    ))
}

/// 导入配置备份；先让 Server 把学习数据落盘，再覆盖用户数据，最后按需重启服务。
pub fn import(
    workspace: &Workspace,
    request: BackupImportRequest,
) -> Result<(Value, bool), String> {
    let source = PathBuf::from(required(Some(&request.source), "source")?);
    workspace.flush_learning();
    let summary = cloudime_backup::import_from(&source, &backup_paths(workspace))?;
    let mut restarted = false;
    let mut restart_error = None;
    if request.restart.unwrap_or(true) {
        match workspace.restart_server() {
            Ok(()) => restarted = true,
            Err(error) => restart_error = Some(error),
        }
    }
    Ok((
        json!({
            "files": summary.files,
            "restarted": restarted,
            "restart_requested": request.restart.unwrap_or(true),
            "restart_error": restart_error,
        }),
        true,
    ))
}
