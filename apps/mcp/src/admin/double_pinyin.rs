//! 双键拼音方案、辅助码表与辅助码条目管理（`InputSchemes\DoubleKeysPinyin\`）。

use std::path::{Path, PathBuf};

use cloudime_platform::InputScheme;
use cloudime_platform::input_schemes::{
    self as schemes, AuxiliaryCodes, MODES, mode_key, mode_label, mode_of,
};
use serde_json::{Value, json};

use super::common::{limit_of, required, safe_file_name, write_text};
use crate::tools::DoublePinyinRequest;
use crate::workspace::Workspace;

/// 执行一个双键拼音操作；返回 `(结果, 是否需要刷新查询引擎)`。
pub fn execute(
    workspace: &Workspace,
    request: DoublePinyinRequest,
) -> Result<(Value, bool), String> {
    match request.action.trim() {
        "list_schemes" => list_schemes(workspace).map(|value| (value, false)),
        "get_scheme" => get_scheme(workspace, &request).map(|value| (value, false)),
        "save_scheme" => save_scheme(workspace, &request).map(|value| (value, false)),
        "delete_scheme" => delete_scheme(workspace, &request).map(|value| (value, false)),
        "select_scheme" => select_scheme(workspace, &request).map(|value| (value, false)),
        "set_auxiliary_using" => {
            set_auxiliary_using(workspace, &request).map(|value| (value, false))
        }
        "set_auxiliary_mode" => set_auxiliary_mode(workspace, &request).map(|value| (value, false)),
        "set_mixture_input" => set_mixture_input(workspace, &request).map(|value| (value, false)),
        "set_candidate_auxiliary" => {
            set_candidate_auxiliary(workspace, &request).map(|value| (value, false))
        }
        "set_key_map_reference" => {
            set_key_map_reference(workspace, &request).map(|value| (value, false))
        }
        "set_key_map_hotkey" => set_key_map_hotkey(workspace, &request).map(|value| (value, false)),
        "apply" => apply(workspace).map(|value| (value, false)),
        "list_auxiliary" => list_auxiliary(workspace).map(|value| (value, false)),
        "import_auxiliary" => import_auxiliary(workspace, &request).map(|value| (value, false)),
        "delete_auxiliary" => delete_auxiliary(workspace, &request).map(|value| (value, false)),
        "select_auxiliary" => select_auxiliary(workspace, &request).map(|value| (value, false)),
        "list_auxiliary_entries" => {
            list_auxiliary_entries(workspace, &request).map(|value| (value, false))
        }
        "save_auxiliary_entry" => {
            save_auxiliary_entry(workspace, &request).map(|value| (value, false))
        }
        "remove_auxiliary_entry" => {
            remove_auxiliary_entry(workspace, &request).map(|value| (value, false))
        }
        other => Err(format!("未知操作：{other}")),
    }
}

fn prepare_dir(workspace: &Workspace) -> Result<PathBuf, String> {
    let dir = workspace.double_keys_dir();
    schemes::ensure_sample(&dir).map_err(|error| format!("准备双键拼音方案目录失败：{error}"))?;
    Ok(dir)
}

fn list_schemes(workspace: &Workspace) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let entries = schemes::list(&dir);
    let current = schemes::resolve_current(&dir, &entries);
    let rows: Vec<Value> = entries
        .iter()
        .map(|entry| {
            let valid = entry.scheme.is_ok();
            let using = entry
                .scheme
                .as_ref()
                .map(|scheme| scheme.using_auxiliary_codes)
                .unwrap_or(false);
            let word_bank = entry
                .scheme
                .as_ref()
                .ok()
                .and_then(|scheme| scheme.word_bank.as_ref())
                .map(|path| path.display().to_string());
            json!({
                "id": entry.id,
                "name": entry.label(),
                "valid": valid,
                "problems": entry.problems(),
                "using_auxiliary_codes": using,
                "word_bank": word_bank,
                "path": entry.path.display().to_string(),
            })
        })
        .collect();
    let config = json!({
        "scheme": current,
        "auxiliary": schemes::read_auxiliary(&dir),
        "mixture_input": schemes::read_mixture_input(&dir),
        "candidate_auxiliary": schemes::read_candidate_auxiliary(&dir),
        "auxiliary_mode": mode_key(schemes::read_auxiliary_mode(&dir)),
        "key_map_reference": schemes::read_key_map_reference(&dir).key(),
        "key_map_hotkey": schemes::read_key_map_hotkey(&dir).value(),
    });
    Ok(json!({
        "dir": dir.display().to_string(),
        "schemes": rows,
        "config": config,
    }))
}

fn find_scheme_path(dir: &Path, id: &str) -> Result<PathBuf, String> {
    let name = safe_file_name(id, "id")?;
    if !name.is_empty() {
        let path = dir.join(&name);
        if path.is_file() {
            return Ok(path);
        }
    }
    let entries = schemes::list(dir);
    let stem = Path::new(&name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(&name);
    entries
        .iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(stem))
        .map(|entry| entry.path.clone())
        .ok_or_else(|| format!("找不到双键拼音方案「{id}」"))
}

fn new_scheme_path(dir: &Path, id: &str) -> Result<PathBuf, String> {
    let name = safe_file_name(id, "id")?;
    let extension = Path::new(&name)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("toml") => Ok(dir.join(&name)),
        Some("ini") => Ok(dir.join(&name)),
        _ if name.contains('.') => Err("方案文件名后缀只认 .toml / .ini".to_owned()),
        _ => {
            // 已有同名 .ini 时沿用它的后缀，避免另写一份 .toml 把它盖掉。
            let entries = schemes::list(dir);
            entries
                .iter()
                .find(|entry| entry.id.eq_ignore_ascii_case(&name))
                .map(|entry| entry.path.clone())
                .or_else(|| Some(dir.join(format!("{name}.toml"))))
                .ok_or_else(|| "方案路径为空".to_owned())
        }
    }
}

fn get_scheme(workspace: &Workspace, request: &DoublePinyinRequest) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let path = find_scheme_path(&dir, required(request.id.as_deref(), "id")?)?;
    let content = std::fs::read_to_string(&path)
        .map_err(|error| format!("读取方案 {} 失败：{error}", path.display()))?;
    let id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_owned();
    match schemes::load(&path) {
        Ok(scheme) => Ok(json!({
            "id": id,
            "path": path.display().to_string(),
            "content": content,
            "valid": true,
            "name": scheme.name,
            "version": scheme.version,
            "using_auxiliary_codes": scheme.using_auxiliary_codes,
        })),
        Err(errors) => Ok(json!({
            "id": id,
            "path": path.display().to_string(),
            "content": content,
            "valid": false,
            "problems": errors.iter().map(ToString::to_string).collect::<Vec<_>>(),
        })),
    }
}

fn save_scheme(workspace: &Workspace, request: &DoublePinyinRequest) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let id = required(request.id.as_deref(), "id")?;
    let content = required(request.content.as_deref(), "content")?;
    let path = new_scheme_path(&dir, id)?;
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("toml");
    let temp = dir.join(format!(
        ".validate-{}-{}.{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0),
        extension
    ));
    write_text(&temp, content)?;
    let validated = schemes::load(&temp);
    let _ = std::fs::remove_file(&temp);
    if let Err(errors) = validated {
        return Err(format!(
            "方案文件不合法：{}",
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("；")
        ));
    }
    write_text(&path, content)?;
    let (restarted, restart_error) = finish_scheme_change(workspace, true)?;
    let id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_owned();
    Ok(json!({
        "id": id,
        "path": path.display().to_string(),
        "restarted": restarted,
        "restart_error": restart_error,
    }))
}

fn delete_scheme(workspace: &Workspace, request: &DoublePinyinRequest) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let path = find_scheme_path(&dir, required(request.id.as_deref(), "id")?)?;
    let entries = schemes::list(&dir);
    let remaining_valid = entries
        .iter()
        .filter(|entry| entry.path != path && entry.scheme.is_ok())
        .count();
    if remaining_valid == 0 {
        return Err("至少保留一份可用的双键拼音方案".to_owned());
    }
    std::fs::remove_file(&path)
        .map_err(|error| format!("删除方案 {} 失败：{error}", path.display()))?;
    let entries = schemes::list(&dir);
    let current = schemes::resolve_current(&dir, &entries);
    let (restarted, restart_error) = finish_scheme_change(workspace, true)?;
    Ok(json!({
        "deleted": path.file_name().and_then(|name| name.to_str()).unwrap_or_default(),
        "current": current,
        "restarted": restarted,
        "restart_error": restart_error,
    }))
}

fn select_scheme(workspace: &Workspace, request: &DoublePinyinRequest) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let id = required(request.id.as_deref(), "id")?;
    let entries = schemes::list(&dir);
    let entry = entries
        .iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(id))
        .ok_or_else(|| format!("找不到双键拼音方案「{id}」"))?;
    if let Err(errors) = &entry.scheme {
        return Err(format!(
            "方案「{}」读不出来：{}",
            entry.id,
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("；")
        ));
    }
    schemes::set_current(&dir, &entry.id)
        .map_err(|error| format!("写 use_input_scheme.cfg 失败：{error}"))?;
    let (restarted, restart_error) = finish_scheme_change(workspace, true)?;
    Ok(json!({
        "scheme": entry.id,
        "restarted": restarted,
        "restart_error": restart_error,
    }))
}

fn current_scheme_entry(dir: &Path) -> Result<schemes::SchemeEntry, String> {
    let entries = schemes::list(dir);
    let current = schemes::resolve_current(dir, &entries)
        .ok_or_else(|| "双键拼音方案目录里没有方案".to_owned())?;
    entries
        .into_iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(&current))
        .ok_or_else(|| format!("找不到当前方案「{current}」"))
}

fn set_auxiliary_using(
    workspace: &Workspace,
    request: &DoublePinyinRequest,
) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let enabled = request
        .enabled
        .ok_or_else(|| "缺少参数 enabled".to_owned())?;
    let entry = current_scheme_entry(&dir)?;
    schemes::set_using_auxiliary_codes(&entry.path, enabled)
        .map_err(|error| format!("写方案文件失败：{error}"))?;
    let mut auxiliary = schemes::read_auxiliary(&dir);
    if enabled && auxiliary.is_none() {
        auxiliary = schemes::list_auxiliary(&dir).into_iter().next();
        if let Some(name) = &auxiliary {
            schemes::set_auxiliary(&dir, Some(name))
                .map_err(|error| format!("写 use_input_scheme.cfg 失败：{error}"))?;
        }
    }
    let (restarted, restart_error) = finish_scheme_change(workspace, false)?;
    Ok(json!({
        "scheme": entry.id,
        "using_auxiliary_codes": enabled,
        "auxiliary": auxiliary,
        "restarted": restarted,
        "restart_error": restart_error,
    }))
}

fn set_auxiliary_mode(
    workspace: &Workspace,
    request: &DoublePinyinRequest,
) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let mode = mode_of(required(request.mode.as_deref(), "mode")?);
    schemes::set_auxiliary_mode(&dir, mode)
        .map_err(|error| format!("写 use_input_scheme.cfg 失败：{error}"))?;
    let (restarted, restart_error) = finish_scheme_change(workspace, false)?;
    Ok(json!({
        "auxiliary_mode": mode_key(mode),
        "label": mode_label(mode),
        "restarted": restarted,
        "restart_error": restart_error,
    }))
}

fn set_mixture_input(
    workspace: &Workspace,
    request: &DoublePinyinRequest,
) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let enabled = request
        .enabled
        .ok_or_else(|| "缺少参数 enabled".to_owned())?;
    schemes::set_mixture_input(&dir, enabled)
        .map_err(|error| format!("写 use_input_scheme.cfg 失败：{error}"))?;
    let (restarted, restart_error) = finish_scheme_change(workspace, false)?;
    Ok(json!({
        "mixture_input": enabled,
        "restarted": restarted,
        "restart_error": restart_error,
    }))
}

fn set_candidate_auxiliary(
    workspace: &Workspace,
    request: &DoublePinyinRequest,
) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let enabled = request
        .enabled
        .ok_or_else(|| "缺少参数 enabled".to_owned())?;
    schemes::set_candidate_auxiliary(&dir, enabled)
        .map_err(|error| format!("写 use_input_scheme.cfg 失败：{error}"))?;
    let (restarted, restart_error) = finish_scheme_change(workspace, false)?;
    Ok(json!({
        "candidate_auxiliary": enabled,
        "restarted": restarted,
        "restart_error": restart_error,
    }))
}

fn set_key_map_reference(
    workspace: &Workspace,
    request: &DoublePinyinRequest,
) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let raw = required(request.mode.as_deref(), "mode")?;
    let mode = match raw.trim().to_ascii_lowercase().as_str() {
        "off" => schemes::KeyMapReference::Off,
        "hotkey" => schemes::KeyMapReference::Hotkey,
        "always" => schemes::KeyMapReference::Always,
        other => return Err(format!("不认识的键位映射参考方式：{other}")),
    };
    schemes::set_key_map_reference(&dir, mode)
        .map_err(|error| format!("写 use_input_scheme.cfg 失败：{error}"))?;
    let (restarted, restart_error) = finish_scheme_change(workspace, false)?;
    Ok(json!({
        "key_map_reference": mode.key(),
        "restarted": restarted,
        "restart_error": restart_error,
    }))
}

fn set_key_map_hotkey(
    workspace: &Workspace,
    request: &DoublePinyinRequest,
) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let raw = required(request.hotkey.as_deref(), "hotkey")?;
    let hotkey = schemes::KeyMapHotkey::of(raw);
    schemes::set_key_map_hotkey(&dir, hotkey)
        .map_err(|error| format!("写 use_input_scheme.cfg 失败：{error}"))?;
    let (restarted, restart_error) = finish_scheme_change(workspace, false)?;
    Ok(json!({
        "key_map_hotkey": hotkey.value(),
        "restarted": restarted,
        "restart_error": restart_error,
    }))
}

fn apply(workspace: &Workspace) -> Result<Value, String> {
    let (restarted, restart_error) = finish_scheme_change(workspace, true)?;
    Ok(json!({
        "restarted": restarted,
        "restart_error": restart_error,
    }))
}

fn finish_scheme_change(
    workspace: &Workspace,
    restart: bool,
) -> Result<(bool, Option<String>), String> {
    workspace.touch_input_scheme()?;
    if !restart {
        return Ok((false, None));
    }
    let config = workspace.load_config()?;
    if config.input.input_schemes != InputScheme::DualKeyPinyin {
        return Ok((false, None));
    }
    Ok(match workspace.restart_server() {
        Ok(()) => (true, None),
        Err(error) => (false, Some(error)),
    })
}

fn list_auxiliary(workspace: &Workspace) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let files = schemes::list_auxiliary(&dir);
    let current = schemes::read_auxiliary(&dir);
    let mode = schemes::read_auxiliary_mode(&dir);
    let using = current_scheme_entry(&dir)
        .ok()
        .and_then(|entry| entry.scheme.ok())
        .map(|scheme| scheme.using_auxiliary_codes)
        .unwrap_or(false);
    let modes: Vec<Value> = MODES
        .iter()
        .map(|mode| json!({"key": mode_key(*mode), "label": mode_label(*mode)}))
        .collect();
    Ok(json!({
        "dir": dir.join("AuxiliaryCodes").display().to_string(),
        "files": files,
        "current": current,
        "using_auxiliary_codes": using,
        "auxiliary_mode": mode_key(mode),
        "modes": modes,
        "mixture_input": schemes::read_mixture_input(&dir),
        "candidate_auxiliary": schemes::read_candidate_auxiliary(&dir),
    }))
}

fn auxiliary_path(dir: &Path, file: &str) -> Result<(String, PathBuf), String> {
    let name = safe_file_name(file, "file")?;
    let extension = Path::new(&name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension != "tsv" && extension != "txt" {
        return Err("辅助码表只支持 .tsv / .txt".to_owned());
    }
    if !schemes::list_auxiliary(dir)
        .iter()
        .any(|known| known == &name)
    {
        return Err(format!("辅助码表不存在：{name}"));
    }
    Ok((name.clone(), dir.join("AuxiliaryCodes").join(name)))
}

fn import_auxiliary(workspace: &Workspace, request: &DoublePinyinRequest) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let name = safe_file_name(required(request.file.as_deref(), "file")?, "file")?;
    let extension = Path::new(&name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension != "tsv" && extension != "txt" {
        return Err("辅助码表只支持 .tsv / .txt".to_owned());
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
            .map_err(|error| format!("读源辅助码表 {source} 失败：{error}"))?,
        (Some(_), Some(_)) => return Err("content 与 source_path 只能给一个".to_owned()),
        (None, None) => return Err("缺少 content 或 source_path".to_owned()),
    };
    let codes = AuxiliaryCodes::parse(&text);
    if codes.is_empty() {
        return Err("辅助码表里没有有效的「词 + 制表符 + 码」行".to_owned());
    }
    let target = dir.join("AuxiliaryCodes").join(&name);
    if target.exists() && !request.overwrite.unwrap_or(true) {
        return Err(format!("辅助码表已存在：{name}"));
    }
    write_text(&target, &text)?;
    workspace.touch_input_scheme()?;
    Ok(json!({
        "file": name,
        "words": codes.len(),
        "path": target.display().to_string(),
    }))
}

fn delete_auxiliary(workspace: &Workspace, request: &DoublePinyinRequest) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let (name, path) = auxiliary_path(&dir, required(request.file.as_deref(), "file")?)?;
    std::fs::remove_file(&path).map_err(|error| format!("删除辅助码表「{name}」失败：{error}"))?;
    let cleared = schemes::read_auxiliary(&dir).as_deref() == Some(name.as_str());
    if cleared {
        schemes::set_auxiliary(&dir, None)
            .map_err(|error| format!("写 use_input_scheme.cfg 失败：{error}"))?;
    }
    workspace.touch_input_scheme()?;
    Ok(json!({
        "deleted": name,
        "cleared_selection": cleared,
    }))
}

fn select_auxiliary(workspace: &Workspace, request: &DoublePinyinRequest) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let file = match request
        .file
        .as_deref()
        .map(str::trim)
        .filter(|file| !file.is_empty())
    {
        Some(file) => {
            let name = safe_file_name(file, "file")?;
            if !schemes::list_auxiliary(&dir)
                .iter()
                .any(|known| known == &name)
            {
                return Err(format!("辅助码表不存在：{name}"));
            }
            Some(name)
        }
        None => None,
    };
    schemes::set_auxiliary(&dir, file.as_deref())
        .map_err(|error| format!("写 use_input_scheme.cfg 失败：{error}"))?;
    workspace.touch_input_scheme()?;
    Ok(json!({
        "auxiliary": file,
        "auxiliary_mode": mode_key(schemes::read_auxiliary_mode(&dir)),
    }))
}

fn parse_aux_line(raw: &str) -> Option<(String, String)> {
    let line = raw.trim().trim_start_matches('\u{feff}');
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (word, code) = line.split_once('\t')?;
    let word = word.trim();
    let code = code.trim().to_uppercase();
    if word.is_empty()
        || code.is_empty()
        || code.chars().count() > 4
        || !code.chars().all(|ch| ch.is_ascii_uppercase())
    {
        return None;
    }
    Some((word.to_owned(), code))
}

fn read_auxiliary_file(
    dir: &Path,
    file: &str,
) -> Result<(String, PathBuf, Vec<String>, String), String> {
    let (name, path) = auxiliary_path(dir, file)?;
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("读取辅助码表 {name} 失败：{error}"))?;
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    Ok((name, path, lines, text))
}

fn list_auxiliary_entries(
    workspace: &Workspace,
    request: &DoublePinyinRequest,
) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let (name, _, _, text) = read_auxiliary_file(&dir, required(request.file.as_deref(), "file")?)?;
    let query = request
        .query
        .as_deref()
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .map(str::to_lowercase);
    let entries: Vec<(String, String)> = text
        .lines()
        .filter_map(parse_aux_line)
        .filter(|(word, code)| match &query {
            Some(query) => {
                word.to_lowercase().contains(query) || code.to_lowercase().contains(query)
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
        .map(|(word, code)| json!({"word": word, "code": code}))
        .collect();
    Ok(json!({
        "file": name,
        "matched": matched,
        "entries": rows,
    }))
}

fn save_auxiliary_entry(
    workspace: &Workspace,
    request: &DoublePinyinRequest,
) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let (name, path, mut lines, _) =
        read_auxiliary_file(&dir, required(request.file.as_deref(), "file")?)?;
    let word = required(request.word.as_deref(), "word")?;
    let code = validate_aux_code(required(request.code.as_deref(), "code")?)?;
    if word
        .chars()
        .any(|ch| ch == '\t' || ch == '\n' || ch == '\r')
    {
        return Err("词不能包含制表符或换行".to_owned());
    }
    let old_word = request
        .old_word
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let old_code = request
        .old_code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(validate_aux_code)
        .transpose()?;
    if old_word.is_some() != old_code.is_some() {
        return Err("old_word 与 old_code 要一起给".to_owned());
    }
    let (target_word, target_code) = match (old_word, old_code.as_deref()) {
        (Some(old_word), Some(old_code)) => (old_word.to_owned(), old_code.to_owned()),
        _ => (word.to_owned(), code.clone()),
    };
    let mut found = None;
    for (index, raw) in lines.iter().enumerate() {
        if let Some((line_word, line_code)) = parse_aux_line(raw)
            && line_word == target_word
            && line_code == target_code
        {
            found = Some(index);
            break;
        }
    }
    let rendered = format!("{word}\t{code}");
    let action = match found {
        Some(index) => {
            lines[index] = rendered;
            "updated"
        }
        None => {
            if old_word.is_some() {
                return Err(format!("找不到要修改的条目：{target_word}\t{target_code}"));
            }
            if lines
                .iter()
                .filter_map(|raw| parse_aux_line(raw))
                .any(|(line_word, line_code)| line_word == word && line_code == code)
            {
                return Err(format!("条目已存在：{word}\t{code}"));
            }
            lines.push(rendered);
            "added"
        }
    };
    let mut output = lines.join("\n");
    output.push('\n');
    write_text(&path, &output)?;
    workspace.touch_input_scheme()?;
    Ok(json!({
        "action": action,
        "file": name,
        "word": word,
        "code": code,
    }))
}

fn remove_auxiliary_entry(
    workspace: &Workspace,
    request: &DoublePinyinRequest,
) -> Result<Value, String> {
    let dir = prepare_dir(workspace)?;
    let (name, path, lines, _) =
        read_auxiliary_file(&dir, required(request.file.as_deref(), "file")?)?;
    let word = required(request.word.as_deref(), "word")?;
    let code = request
        .code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(validate_aux_code)
        .transpose()?;
    let mut removed = 0usize;
    let kept: Vec<String> = lines
        .into_iter()
        .filter(|raw| match parse_aux_line(raw) {
            Some((line_word, line_code))
                if line_word == word && code.as_deref().is_none_or(|code| code == line_code) =>
            {
                removed += 1;
                false
            }
            _ => true,
        })
        .collect();
    if removed == 0 {
        return Err(format!("找不到辅助码条目：{word}"));
    }
    let mut output = kept.join("\n");
    if !output.is_empty() {
        output.push('\n');
    }
    write_text(&path, &output)?;
    workspace.touch_input_scheme()?;
    Ok(json!({
        "file": name,
        "word": word,
        "removed": removed,
    }))
}

fn validate_aux_code(code: &str) -> Result<String, String> {
    let code = code.trim().to_uppercase();
    if code.is_empty()
        || code.chars().count() > 4
        || !code.chars().all(|ch| ch.is_ascii_alphabetic())
    {
        return Err(format!("辅助码须为 1–4 位英文字母：{code}"));
    }
    Ok(code)
}
