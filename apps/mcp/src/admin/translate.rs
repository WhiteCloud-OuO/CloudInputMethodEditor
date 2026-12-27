//! 本地翻译词典（`LocalDictionary`）管理：清单、选择、导入 / 新建 / 删除，以及 `.db` 词条增删改。

use std::path::PathBuf;

use cloudime_platform::Config;
use cloudime_translate::{
    Glossary, Manifest, Sense, create_database, delete_database_entry, list_database_entries,
    remove_file, save_database_entry, upsert,
};
use serde_json::{Value, json};

use super::common::{limit_of, required, safe_file_name};
use crate::tools::{TranslateDictionaryRequest, TranslateSense};
use crate::workspace::Workspace;

/// 执行一个翻译词典操作；词典文件与配置改动由 Server 按目录快照 / 配置 mtime 热加载。
pub fn execute(
    workspace: &Workspace,
    request: TranslateDictionaryRequest,
) -> Result<(Value, bool), String> {
    match request.action.trim() {
        "list" => list(workspace).map(|value| (value, false)),
        "select" => select(workspace, &request).map(|value| (value, false)),
        "import" => import(workspace, &request).map(|value| (value, false)),
        "create" => create(workspace, &request).map(|value| (value, false)),
        "remove" => remove(workspace, &request).map(|value| (value, false)),
        "list_entries" => list_entries(workspace, &request).map(|value| (value, false)),
        "save_entry" => save_entry(workspace, &request).map(|value| (value, false)),
        "remove_entry" => remove_entry(workspace, &request).map(|value| (value, false)),
        other => Err(format!("未知操作：{other}")),
    }
}

fn manifest_dirs(workspace: &Workspace) -> Vec<PathBuf> {
    vec![
        workspace.local_dictionary_dir.clone(),
        workspace.root.join("LocalDictionary"),
    ]
}

fn manifest(workspace: &Workspace) -> Manifest {
    Manifest::load_layered(manifest_dirs(workspace))
}

fn resolve_path(workspace: &Workspace, file: &str) -> Result<(String, PathBuf), String> {
    let file = safe_file_name(file, "file")?;
    let manifest = manifest(workspace);
    if !manifest.items().iter().any(|item| item.file == file) {
        return Err(format!("词典清单里没有「{file}」"));
    }
    let path = manifest.path_of(&file);
    if !path.is_file() {
        return Err(format!("词典文件不存在：{}", path.display()));
    }
    Ok((file, path))
}

fn list(workspace: &Workspace) -> Result<Value, String> {
    let config = workspace.load_config()?;
    let manifest = manifest(workspace);
    let user_dir = &workspace.local_dictionary_dir;
    let bundled_dir = workspace.root.join("LocalDictionary");
    let items: Vec<Value> = manifest
        .items()
        .iter()
        .map(|item| {
            let user_path = user_dir.join(&item.file);
            let bundled_path = bundled_dir.join(&item.file);
            let (source, path) = if user_path.is_file() {
                ("user", Some(user_path))
            } else if bundled_path.is_file() {
                ("bundled", Some(bundled_path))
            } else {
                ("missing", None)
            };
            let (entries, broken) = match path.as_deref().map(Glossary::open) {
                Some(Ok(glossary)) => (Some(glossary.len()), false),
                Some(Err(_)) => (None, true),
                None => (None, false),
            };
            json!({
                "name": item.name,
                "file": item.file,
                "source": source,
                "entries": entries,
                "broken": broken,
            })
        })
        .collect();
    Ok(json!({
        "current": config.translate.dictionary,
        "enabled": config.translate.enabled,
        "need_times": config.translate.need_times(),
        "items": items,
    }))
}

fn select(workspace: &Workspace, request: &TranslateDictionaryRequest) -> Result<Value, String> {
    let file = required(request.file.as_deref(), "file")?;
    let (file, _) = resolve_path(workspace, file)?;
    Config::set_value(&workspace.config_path(), "translate", "dictionary", &file)
        .map_err(|error| format!("写配置失败：{error}"))?;
    Ok(json!({"current": file}))
}

fn import(workspace: &Workspace, request: &TranslateDictionaryRequest) -> Result<Value, String> {
    let source = PathBuf::from(required(request.source_path.as_deref(), "source_path")?);
    if !source.is_file() {
        return Err(format!("词典文件不存在：{}", source.display()));
    }
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension != "qj" && extension != "db" {
        return Err(format!(
            "不支持的词典格式「.{extension}」（只支持 .qj 与 .db）"
        ));
    }
    Glossary::open(&source).map_err(|error| format!("词典文件不合法：{error}"))?;
    let file = match request.file.as_deref() {
        Some(file) => {
            let name = safe_file_name(file, "file")?;
            if !name.to_ascii_lowercase().ends_with(".qj")
                && !name.to_ascii_lowercase().ends_with(".db")
            {
                return Err("目标文件名必须以 .qj 或 .db 结尾".to_owned());
            }
            name
        }
        None => source
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
            .ok_or_else(|| "源词典没有可用文件名".to_owned())?,
    };
    let target = workspace.local_dictionary_dir.join(&file);
    let overwrite = request.overwrite.unwrap_or(true);
    if target.exists() && !overwrite {
        return Err(format!("目标词典已存在：{}", target.display()));
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("创建词典目录失败：{error}"))?;
    }
    let same = source
        .canonicalize()
        .ok()
        .zip(target.canonicalize().ok())
        .is_some_and(|(left, right)| left == right);
    if !same {
        std::fs::copy(&source, &target).map_err(|error| format!("复制词典失败：{error}"))?;
    }
    let name = request
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            source
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_owned)
        })
        .ok_or_else(|| "缺少词典名 name".to_owned())?;
    upsert(&workspace.local_dictionary_dir, &name, &file)
        .map_err(|error| format!("写词典清单失败：{error}"))?;
    if request.select.unwrap_or(false) {
        Config::set_value(&workspace.config_path(), "translate", "dictionary", &file)
            .map_err(|error| format!("写配置失败：{error}"))?;
    }
    Ok(json!({
        "name": name,
        "file": file,
        "path": target.display().to_string(),
        "selected": request.select.unwrap_or(false),
    }))
}

fn create(workspace: &Workspace, request: &TranslateDictionaryRequest) -> Result<Value, String> {
    let name = required(request.name.as_deref(), "name")?.to_owned();
    let file = match request.file.as_deref() {
        Some(file) => {
            let name = safe_file_name(file, "file")?;
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".db") {
                name
            } else if std::path::Path::new(&name).extension().is_some() {
                return Err("新建词典只支持 .db 文件".to_owned());
            } else {
                format!("{name}.db")
            }
        }
        None => {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_millis())
                .unwrap_or(0);
            format!("custom-{unique}.db")
        }
    };
    if file.to_ascii_lowercase().ends_with(".qj") {
        return Err("新建词典只生成可编辑的 .db".to_owned());
    }
    let target = workspace.local_dictionary_dir.join(&file);
    create_database(&target).map_err(|error| format!("新建词典失败：{error}"))?;
    upsert(&workspace.local_dictionary_dir, &name, &file)
        .map_err(|error| format!("写词典清单失败：{error}"))?;
    if request.select.unwrap_or(false) {
        Config::set_value(&workspace.config_path(), "translate", "dictionary", &file)
            .map_err(|error| format!("写配置失败：{error}"))?;
    }
    Ok(json!({
        "name": name,
        "file": file,
        "path": target.display().to_string(),
        "selected": request.select.unwrap_or(false),
    }))
}

fn remove(workspace: &Workspace, request: &TranslateDictionaryRequest) -> Result<Value, String> {
    let file = safe_file_name(required(request.file.as_deref(), "file")?, "file")?;
    let user_path = workspace.local_dictionary_dir.join(&file);
    if !user_path.is_file() {
        let bundled = workspace.root.join("LocalDictionary").join(&file);
        if bundled.is_file() {
            return Err(format!("「{file}」是随包词典，不能删除"));
        }
        return Err(format!("用户词典目录里没有「{file}」"));
    }
    std::fs::remove_file(&user_path).map_err(|error| format!("删除词典文件失败：{error}"))?;
    remove_file(&workspace.local_dictionary_dir, &file)
        .map_err(|error| format!("删除词典失败：{error}"))?;
    let version = workspace
        .local_dictionary_dir
        .join(format!("{file}.version"));
    let _ = std::fs::remove_file(version);
    let remaining = manifest(workspace);
    let fallback = remaining
        .items()
        .first()
        .map(|item| item.file.clone())
        .unwrap_or_default();
    let config = workspace.load_config()?;
    let switched = config.translate.dictionary == file;
    if switched {
        Config::set_value(
            &workspace.config_path(),
            "translate",
            "dictionary",
            &fallback,
        )
        .map_err(|error| format!("写配置失败：{error}"))?;
    }
    Ok(json!({
        "removed": file,
        "switched_to": switched.then_some(fallback),
    }))
}

fn list_entries(
    workspace: &Workspace,
    request: &TranslateDictionaryRequest,
) -> Result<Value, String> {
    let file = required(request.file.as_deref(), "file")?;
    let (file, path) = resolve_path(workspace, file)?;
    if let Some(word) = request
        .word
        .as_deref()
        .map(str::trim)
        .filter(|word| !word.is_empty())
    {
        let glossary = Glossary::open(&path).map_err(|error| format!("打开词典失败：{error}"))?;
        let senses = glossary.lookup(word).unwrap_or_default();
        let entries = if senses.is_empty() {
            Vec::new()
        } else {
            vec![json!({"word": word, "translations": senses})]
        };
        return Ok(json!({
            "file": file,
            "total": entries.len(),
            "entries": entries,
        }));
    }
    if !path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("db"))
    {
        return Err("只有 .db 词典支持按关键字列出全部词条；查单个词请给 word".to_owned());
    }
    let offset = request.offset.unwrap_or(0);
    let limit = limit_of(request.limit, 50, 500);
    let (total, entries) = list_database_entries(&path, request.query.as_deref(), offset, limit)
        .map_err(|error| format!("读取词典词条失败：{error}"))?;
    let entries: Vec<Value> = entries
        .into_iter()
        .map(|(word, senses)| json!({"word": word, "translations": senses}))
        .collect();
    Ok(json!({
        "file": file,
        "total": total,
        "entries": entries,
    }))
}

fn save_entry(
    workspace: &Workspace,
    request: &TranslateDictionaryRequest,
) -> Result<Value, String> {
    let (file, path) = resolve_path(workspace, required(request.file.as_deref(), "file")?)?;
    if !path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("db"))
    {
        return Err("只能修改 .db 词典的词条（.qj 是只读容器）".to_owned());
    }
    let word = required(request.word.as_deref(), "word")?;
    let translations = request
        .translations
        .as_ref()
        .filter(|items| !items.is_empty())
        .ok_or_else(|| "缺少 translations（至少一条释义）".to_owned())?;
    let senses: Vec<Sense> = translations.iter().map(sense_of).collect();
    save_database_entry(
        &path,
        request.old_word.as_deref(),
        word,
        &senses,
        request.pinyin.as_deref(),
    )
    .map_err(|error| format!("保存词条失败：{error}"))?;
    Ok(json!({
        "file": file,
        "word": word,
        "translations": senses,
    }))
}

fn remove_entry(
    workspace: &Workspace,
    request: &TranslateDictionaryRequest,
) -> Result<Value, String> {
    let (file, path) = resolve_path(workspace, required(request.file.as_deref(), "file")?)?;
    if !path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("db"))
    {
        return Err("只能修改 .db 词典的词条（.qj 是只读容器）".to_owned());
    }
    let word = required(request.word.as_deref(), "word")?;
    let removed =
        delete_database_entry(&path, word).map_err(|error| format!("删除词条失败：{error}"))?;
    if !removed {
        return Err(format!("词典里没有词条「{word}」"));
    }
    Ok(json!({"file": file, "word": word, "removed": true}))
}

fn sense_of(input: &TranslateSense) -> Sense {
    Sense {
        pos: input.pos.clone(),
        text: input.text.clone(),
        reading: input.reading.clone(),
    }
}
