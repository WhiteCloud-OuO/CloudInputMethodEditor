//! 形码方案、导入词库与码表条目管理（`InputSchemes\ShapeCode\`）。

use std::path::{Path, PathBuf};

use cloudime_platform::input_schemes::{
    self as schemes, ShapeEntry, ShapeLeaf, list_shapes, shape_bank_files, shape_banks_dir,
};
use serde_json::{Value, json};

use super::common::{limit_of, relative_file, required, safe_file_name, write_text};
use crate::tools::ShapeCodeRequest;
use crate::workspace::Workspace;

/// 执行一个形码操作；返回 `(结果, 是否需要刷新查询引擎)`。
pub fn execute(workspace: &Workspace, request: ShapeCodeRequest) -> Result<(Value, bool), String> {
    match request.action.trim() {
        "list_schemes" => list_schemes(workspace).map(|value| (value, false)),
        "select_scheme" => select_scheme(workspace, &request).map(|value| (value, false)),
        "list_banks" => list_banks(workspace, &request).map(|value| (value, false)),
        "import_bank" => import_bank(workspace, &request).map(|value| (value, false)),
        "remove_bank" => remove_bank(workspace, &request).map(|value| (value, false)),
        "list_entries" => list_entries(workspace, &request).map(|value| (value, false)),
        "save_entry" => save_entry(workspace, &request).map(|value| (value, false)),
        "remove_entry" => remove_entry(workspace, &request).map(|value| (value, false)),
        other => Err(format!("未知操作：{other}")),
    }
}

fn list_schemes(workspace: &Workspace) -> Result<Value, String> {
    let dir = workspace.shape_code_dir();
    let entries = list_shapes(&dir);
    if entries.is_empty() {
        return Err(format!("形码方案目录里没有方案：{}", dir.display()));
    }
    let current = schemes::resolve_shape_current(&dir, &entries);
    let current_leaf = current.as_deref().and_then(|id| {
        entries
            .iter()
            .find(|entry| entry.id.eq_ignore_ascii_case(id))
            .and_then(|entry| schemes::resolve_shape_leaf_current(&entry.dir, entry))
    });
    let schemes: Vec<Value> = entries.iter().map(entry_json).collect();
    Ok(json!({
        "dir": dir.display().to_string(),
        "current": current,
        "current_leaf": current_leaf,
        "schemes": schemes,
    }))
}

fn entry_json(entry: &ShapeEntry) -> Value {
    let leaves: Vec<Value> = entry.leaves.iter().map(leaf_json).collect();
    json!({
        "id": entry.id,
        "name": entry.name,
        "grouped": entry.grouped,
        "usable": entry.is_usable(),
        "leaves": leaves,
    })
}

fn leaf_json(leaf: &ShapeLeaf) -> Value {
    let banks: Vec<String> = shape_bank_files(&leaf.dir)
        .into_iter()
        .filter_map(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
        })
        .collect();
    json!({
        "id": leaf.id,
        "name": leaf.label(),
        "valid": leaf.scheme.is_ok(),
        "problems": leaf.problems(),
        "banks": banks,
    })
}

struct Resolved {
    top_id: String,
    entry_dir: PathBuf,
    leaf_id: String,
    leaf_dir: PathBuf,
}

fn resolve_scheme(
    workspace: &Workspace,
    scheme: Option<&str>,
    leaf: Option<&str>,
) -> Result<Resolved, String> {
    let dir = workspace.shape_code_dir();
    let entries = list_shapes(&dir);
    if entries.is_empty() {
        return Err(format!("形码方案目录里没有方案：{}", dir.display()));
    }
    let top_id = match scheme.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => entries
            .iter()
            .find(|entry| entry.id.eq_ignore_ascii_case(id))
            .map(|entry| entry.id.clone())
            .ok_or_else(|| format!("找不到形码方案「{id}」"))?,
        None => schemes::resolve_shape_current(&dir, &entries)
            .ok_or_else(|| "还没有当前形码方案".to_owned())?,
    };
    let entry = entries
        .iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(&top_id))
        .ok_or_else(|| format!("找不到形码方案「{top_id}」"))?;
    let leaf_id = match leaf.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => entry
            .leaves
            .iter()
            .find(|leaf| leaf.id.eq_ignore_ascii_case(id))
            .map(|leaf| leaf.id.clone())
            .ok_or_else(|| format!("方案「{top_id}」下没有子方案「{id}」"))?,
        None => schemes::resolve_shape_leaf_current(&entry.dir, entry)
            .ok_or_else(|| format!("方案「{top_id}」没有可用的子方案"))?,
    };
    let leaf = entry
        .leaves
        .iter()
        .find(|leaf| leaf.id.eq_ignore_ascii_case(&leaf_id))
        .ok_or_else(|| format!("方案「{top_id}」下没有子方案「{leaf_id}」"))?;
    Ok(Resolved {
        top_id: entry.id.clone(),
        entry_dir: entry.dir.clone(),
        leaf_id: leaf.id.clone(),
        leaf_dir: leaf.dir.clone(),
    })
}

fn select_scheme(workspace: &Workspace, request: &ShapeCodeRequest) -> Result<Value, String> {
    let scheme = required(request.scheme.as_deref(), "scheme")?;
    let resolved = resolve_scheme(workspace, Some(scheme), request.leaf.as_deref())?;
    let dir = workspace.shape_code_dir();
    if request
        .leaf
        .as_deref()
        .map(str::trim)
        .is_some_and(|id| !id.is_empty())
    {
        schemes::set_shape_leaf_current(&resolved.entry_dir, &resolved.leaf_id)
            .map_err(|error| format!("写 config.toml 失败：{error}"))?;
    }
    // 选择逻辑先写子方案再写顶层，避免中间状态落到另一个叶子。
    let top_id = resolved.top_id.clone();
    let leaf_id = resolved.leaf_id.clone();
    schemes::set_shape_current(&dir, &top_id)
        .map_err(|error| format!("写 use_input_scheme.cfg 失败：{error}"))?;
    workspace.touch_input_scheme()?;
    Ok(json!({
        "scheme": top_id,
        "leaf": leaf_id,
    }))
}

fn resolve_table_path(leaf_dir: &Path, file: Option<&str>) -> Result<PathBuf, String> {
    let file = file.unwrap_or("table.tsv");
    let relative = relative_file(file, "file")?;
    let extension = relative
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension != "tsv" && extension != "txt" {
        return Err("码表文件只支持 .tsv / .txt".to_owned());
    }
    Ok(leaf_dir.join(relative))
}

fn list_banks(workspace: &Workspace, request: &ShapeCodeRequest) -> Result<Value, String> {
    let resolved = resolve_scheme(
        workspace,
        request.scheme.as_deref(),
        request.leaf.as_deref(),
    )?;
    let banks: Vec<String> = shape_bank_files(&resolved.leaf_dir)
        .into_iter()
        .filter_map(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
        })
        .collect();
    Ok(json!({
        "scheme": resolved.top_id,
        "leaf": resolved.leaf_id,
        "dir": shape_banks_dir(&resolved.leaf_dir).display().to_string(),
        "banks": banks,
    }))
}

fn import_bank(workspace: &Workspace, request: &ShapeCodeRequest) -> Result<Value, String> {
    let resolved = resolve_scheme(
        workspace,
        request.scheme.as_deref(),
        request.leaf.as_deref(),
    )?;
    let name = safe_file_name(required(request.name.as_deref(), "name")?, "name")?;
    let extension = Path::new(&name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension != "tsv" && extension != "txt" {
        return Err("形码导入词库只支持 .tsv / .txt".to_owned());
    }
    let text = match (
        request.content.as_deref(),
        request
            .source_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty()),
    ) {
        (Some(content), None) => content.to_owned(),
        (None, Some(source)) => std::fs::read_to_string(source)
            .map_err(|error| format!("读源词表 {source} 失败：{error}"))?,
        (Some(_), Some(_)) => return Err("content 与 source_path 只能给一个".to_owned()),
        (None, None) => return Err("缺少 content 或 source_path".to_owned()),
    };
    let entries = parse_shape_lines(&text);
    if entries.is_empty() {
        return Err("词表里没有「编码 + 制表符 + 文字」的有效行".to_owned());
    }
    let banks = shape_banks_dir(&resolved.leaf_dir);
    let target = banks.join(&name);
    if target.exists() && !request.overwrite.unwrap_or(true) {
        return Err(format!("词库文件已存在：{}", target.display()));
    }
    write_text(&target, &text)?;
    workspace.touch_input_scheme()?;
    Ok(json!({
        "scheme": resolved.top_id,
        "leaf": resolved.leaf_id,
        "file": name,
        "entries": entries.len(),
        "path": target.display().to_string(),
    }))
}

fn remove_bank(workspace: &Workspace, request: &ShapeCodeRequest) -> Result<Value, String> {
    let resolved = resolve_scheme(
        workspace,
        request.scheme.as_deref(),
        request.leaf.as_deref(),
    )?;
    let name = safe_file_name(required(request.name.as_deref(), "name")?, "name")?;
    let banks = shape_banks_dir(&resolved.leaf_dir);
    let path = banks.join(&name);
    if !path.is_file() {
        return Err(format!("当前方案没有导入词库「{name}」"));
    }
    let removed = banks.join("removed");
    std::fs::create_dir_all(&removed).map_err(|error| format!("建 removed 目录失败：{error}"))?;
    let target = removed.join(&name);
    std::fs::rename(&path, &target).map_err(|error| format!("移除「{name}」失败：{error}"))?;
    workspace.touch_input_scheme()?;
    Ok(json!({
        "scheme": resolved.top_id,
        "leaf": resolved.leaf_id,
        "file": name,
        "removed_to": target.display().to_string(),
    }))
}

fn parsed_line(raw: &str) -> Option<(String, String, u32)> {
    let line = raw.trim().trim_start_matches('\u{feff}');
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut fields = line.split('\t');
    let code = fields
        .next()
        .map(str::trim)
        .filter(|code| !code.is_empty())?;
    let text = fields
        .next()
        .map(str::trim)
        .filter(|text| !text.is_empty())?;
    let weight = match fields.next().map(str::trim) {
        Some(value) if !value.is_empty() => value.parse::<u32>().ok()?,
        _ => 1,
    };
    Some((code.to_owned(), text.to_owned(), weight))
}

fn parse_shape_lines(text: &str) -> Vec<(String, String, u32)> {
    text.lines().filter_map(parsed_line).collect()
}

fn list_entries(workspace: &Workspace, request: &ShapeCodeRequest) -> Result<Value, String> {
    let resolved = resolve_scheme(
        workspace,
        request.scheme.as_deref(),
        request.leaf.as_deref(),
    )?;
    let path = resolve_table_path(&resolved.leaf_dir, request.file.as_deref())?;
    if !path.is_file() {
        return Err(format!("码表文件不存在：{}", path.display()));
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("读码表 {} 失败：{error}", path.display()))?;
    let query = request
        .query
        .as_deref()
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .map(str::to_lowercase);
    let entries: Vec<(String, String, u32)> = parse_shape_lines(&text)
        .into_iter()
        .filter(|(code, text, _)| match &query {
            Some(query) => {
                code.to_lowercase().contains(query) || text.to_lowercase().contains(query)
            }
            None => true,
        })
        .collect();
    let matched = entries.len();
    let offset = request.offset.unwrap_or(0).min(matched);
    let limit = limit_of(request.limit, 100, 1000);
    let rows: Vec<Value> = entries
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|(code, text, weight)| json!({"code": code, "text": text, "weight": weight}))
        .collect();
    Ok(json!({
        "scheme": resolved.top_id,
        "leaf": resolved.leaf_id,
        "file": path.file_name().and_then(|name| name.to_str()).unwrap_or_default(),
        "matched": matched,
        "entries": rows,
    }))
}

fn save_entry(workspace: &Workspace, request: &ShapeCodeRequest) -> Result<Value, String> {
    let resolved = resolve_scheme(
        workspace,
        request.scheme.as_deref(),
        request.leaf.as_deref(),
    )?;
    let path = resolve_table_path(&resolved.leaf_dir, request.file.as_deref())?;
    if !path.is_file() {
        return Err(format!("码表文件不存在：{}", path.display()));
    }
    let code = required(request.code.as_deref(), "code")?;
    let text = required(request.text.as_deref(), "text")?;
    validate_shape_entry(code, text)?;
    let weight = request.weight.unwrap_or(100);
    let old_code = request
        .old_code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let old_text = request
        .old_text
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if old_code.is_some() != old_text.is_some() {
        return Err("old_code 与 old_text 要一起给".to_owned());
    }
    let mut lines: Vec<String> = std::fs::read_to_string(&path)
        .map_err(|error| format!("读码表 {} 失败：{error}", path.display()))?
        .lines()
        .map(str::to_owned)
        .collect();
    let replaced = format!("{code}\t{text}\t{weight}");
    let mut replaced_index = None;
    let (target_code, target_text) = match (old_code, old_text) {
        (Some(old_code), Some(old_text)) => (old_code, old_text),
        _ => (code, text),
    };
    for (index, raw) in lines.iter().enumerate() {
        if let Some((line_code, line_text, _)) = parsed_line(raw)
            && line_code == target_code
            && line_text == target_text
        {
            replaced_index = Some(index);
            break;
        }
    }
    let action = match replaced_index {
        Some(index) => {
            lines[index] = replaced;
            "updated"
        }
        None => {
            if old_code.is_some() {
                return Err(format!("找不到要修改的条目：{target_code}\t{target_text}"));
            }
            lines.push(replaced);
            "added"
        }
    };
    let mut output = lines.join("\n");
    output.push('\n');
    write_text(&path, &output)?;
    workspace.touch_input_scheme()?;
    Ok(json!({
        "action": action,
        "file": path.file_name().and_then(|name| name.to_str()).unwrap_or_default(),
        "code": code,
        "text": text,
        "weight": weight,
    }))
}

fn remove_entry(workspace: &Workspace, request: &ShapeCodeRequest) -> Result<Value, String> {
    let resolved = resolve_scheme(
        workspace,
        request.scheme.as_deref(),
        request.leaf.as_deref(),
    )?;
    let path = resolve_table_path(&resolved.leaf_dir, request.file.as_deref())?;
    if !path.is_file() {
        return Err(format!("码表文件不存在：{}", path.display()));
    }
    let code = required(request.code.as_deref(), "code")?;
    let text = required(request.text.as_deref(), "text")?;
    let original = std::fs::read_to_string(&path)
        .map_err(|error| format!("读码表 {} 失败：{error}", path.display()))?;
    let mut removed = 0usize;
    let lines: Vec<String> = original
        .lines()
        .filter(|raw| match parsed_line(raw) {
            Some((line_code, line_text, _)) if line_code == code && line_text == text => {
                removed += 1;
                false
            }
            _ => true,
        })
        .map(str::to_owned)
        .collect();
    if removed == 0 {
        return Err(format!("找不到条目：{code}\t{text}"));
    }
    let mut output = lines.join("\n");
    if !output.is_empty() {
        output.push('\n');
    }
    write_text(&path, &output)?;
    workspace.touch_input_scheme()?;
    Ok(json!({
        "removed": removed,
        "file": path.file_name().and_then(|name| name.to_str()).unwrap_or_default(),
    }))
}

fn validate_shape_entry(code: &str, text: &str) -> Result<(), String> {
    if code.is_empty()
        || code
            .chars()
            .any(|ch| !ch.is_ascii_alphanumeric() && ch != '-' && ch != '_')
    {
        return Err(format!("编码不合法：{code}"));
    }
    if text
        .chars()
        .any(|ch| ch == '\t' || ch == '\n' || ch == '\r')
    {
        return Err("文字不能包含制表符或换行".to_owned());
    }
    Ok(())
}
