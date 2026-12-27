//! 用户短语管理：列表、保存（新增 / 编辑）、删除、导入合并与导出。

use std::collections::HashSet;
use std::path::PathBuf;

use cloudime_core::CustomPhrase;
use cloudime_core::custom_phrase::{DEFAULT_POSITION, MAX_POSITION, MIN_POSITION};
use serde_json::{Value, json};

use super::common::{limit_of, required};
use crate::tools::PhraseRequest;
use crate::workspace::Workspace;

/// 执行一个短语操作；短语库改动由 Server 按文件 mtime 自动热加载，不需要重装查询引擎。
pub fn execute(workspace: &Workspace, request: PhraseRequest) -> Result<(Value, bool), String> {
    match request.action.trim() {
        "list" => list(workspace, &request).map(|value| (value, false)),
        "save" => save(workspace, &request).map(|value| (value, false)),
        "remove" => remove(workspace, &request).map(|value| (value, false)),
        "import" => import(workspace, &request).map(|value| (value, false)),
        "export" => export(workspace, &request).map(|value| (value, false)),
        other => Err(format!("未知操作：{other}")),
    }
}

fn load_user(workspace: &Workspace) -> Result<Vec<CustomPhrase>, String> {
    workspace
        .phrase_store()
        .load(false)
        .map_err(|error| format!("读取短语库失败：{error}"))
}

fn list(workspace: &Workspace, request: &PhraseRequest) -> Result<Value, String> {
    let phrases = load_user(workspace)?;
    let query = request
        .query
        .as_deref()
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .map(str::to_lowercase);
    let matched: Vec<&CustomPhrase> = phrases
        .iter()
        .filter(|phrase| match &query {
            Some(query) => {
                phrase.text.to_lowercase().contains(query)
                    || phrase.code.to_lowercase().contains(query)
                    || phrase
                        .title
                        .as_deref()
                        .is_some_and(|title| title.to_lowercase().contains(query))
            }
            None => true,
        })
        .collect();
    let total_matched = matched.len();
    let offset = request.offset.unwrap_or(0).min(total_matched);
    let limit = limit_of(request.limit, 100, 1000);
    let items: Vec<Value> = matched
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|phrase| {
            json!({
                "code": phrase.code,
                "text": phrase.text,
                "title": phrase.title,
                "position": phrase.position,
            })
        })
        .collect();
    Ok(json!({
        "path": workspace.phrase_store().path.display().to_string(),
        "total": phrases.len(),
        "matched": total_matched,
        "items": items,
    }))
}

fn save(workspace: &Workspace, request: &PhraseRequest) -> Result<Value, String> {
    let code = required(request.code.as_deref(), "code")?
        .trim()
        .to_ascii_lowercase();
    let text = required(request.text.as_deref(), "text")?.to_owned();
    let title = request
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_owned);
    let position = request
        .position
        .unwrap_or(DEFAULT_POSITION)
        .clamp(MIN_POSITION, MAX_POSITION);
    let mut phrases = load_user(workspace)?;
    let mut action = "added";
    match (request.old_code.as_deref(), request.old_text.as_deref()) {
        (Some(old_code), Some(old_text)) => {
            let old_code = old_code.trim().to_ascii_lowercase();
            let Some(index) = phrases
                .iter()
                .position(|phrase| phrase.code == old_code && phrase.text == old_text)
            else {
                return Err(format!(
                    "找不到要修改的短语（输入码 {old_code}，内容 {old_text}）"
                ));
            };
            phrases[index] = CustomPhrase {
                code: code.clone(),
                text: text.clone(),
                title: title.clone(),
                position,
            };
            action = "updated";
        }
        (None, None) => phrases.push(CustomPhrase {
            code: code.clone(),
            text: text.clone(),
            title: title.clone(),
            position,
        }),
        _ => return Err("编辑短语时 old_code 与 old_text 要一起给".to_owned()),
    }
    let total = phrases.len();
    workspace
        .phrase_store()
        .save_user(&phrases)
        .map_err(|error| format!("保存短语失败：{error}"))?;
    Ok(json!({
        "action": action,
        "total": total,
        "phrase": {
            "code": code,
            "text": text,
            "title": title,
            "position": position,
        }
    }))
}

fn remove(workspace: &Workspace, request: &PhraseRequest) -> Result<Value, String> {
    let code = required(request.code.as_deref(), "code")?
        .trim()
        .to_ascii_lowercase();
    let text = required(request.text.as_deref(), "text")?;
    let mut phrases = load_user(workspace)?;
    let before = phrases.len();
    phrases.retain(|phrase| !(phrase.code == code && phrase.text == text));
    if phrases.len() == before {
        return Err(format!("找不到短语（输入码 {code}，内容 {text}）"));
    }
    let total = phrases.len();
    workspace
        .phrase_store()
        .save_user(&phrases)
        .map_err(|error| format!("删除短语失败：{error}"))?;
    Ok(json!({
        "removed": before - total,
        "total": total,
    }))
}

fn import(workspace: &Workspace, request: &PhraseRequest) -> Result<Value, String> {
    let source = PathBuf::from(required(request.source_path.as_deref(), "source_path")?);
    if !source.is_file() {
        return Err(format!("短语库文件不存在：{}", source.display()));
    }
    let incoming = cloudime_platform::PhraseStore::import_file(&source)
        .map_err(|error| format!("导入短语失败：{error}"))?;
    let mut phrases = load_user(workspace)?;
    let mut seen: HashSet<(String, String)> = phrases
        .iter()
        .map(|phrase| (phrase.code.clone(), phrase.text.clone()))
        .collect();
    let mut added = 0usize;
    let mut skipped = 0usize;
    for phrase in incoming {
        if seen.insert((phrase.code.clone(), phrase.text.clone())) {
            phrases.push(phrase);
            added += 1;
        } else {
            skipped += 1;
        }
    }
    if added > 0 {
        workspace
            .phrase_store()
            .save_user(&phrases)
            .map_err(|error| format!("导入短语失败：{error}"))?;
    }
    Ok(json!({
        "added": added,
        "skipped": skipped,
        "total": phrases.len(),
    }))
}

fn export(workspace: &Workspace, request: &PhraseRequest) -> Result<Value, String> {
    let destination = PathBuf::from(required(request.destination.as_deref(), "destination")?);
    let phrases = load_user(workspace)?;
    if phrases.is_empty() {
        return Err("没有可导出的短语".to_owned());
    }
    cloudime_platform::PhraseStore::export_user(&destination, &phrases)
        .map_err(|error| format!("导出短语失败：{error}"))?;
    Ok(json!({
        "destination": destination.display().to_string(),
        "entries": phrases.len(),
    }))
}
