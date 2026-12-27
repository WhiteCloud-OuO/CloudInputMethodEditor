//! 词库与用户自造词管理：第三方词库导入 / 移除，自造词列表 / 新增修改 / 删除。

use std::path::{Path, PathBuf};

use cloudime_core::dictionary::import::import as import_word_bank;
use cloudime_learning::user_word_bank::{self, BankWord, WordLanguage};
use cloudime_platform::WordBank;
use serde_json::{Value, json};

use super::common::{limit_of, required};
use crate::tools::WordBankRequest;
use crate::workspace::{UserWordError, Workspace};

/// 能自动交给 `cloudime-dict-convert import` 转换的格式。
const CONVERT_FORMATS: [&str; 8] = ["qj", "tsv", "txt", "yaml", "yml", "scel", "bcd", "bdict"];

/// 执行一个词库操作；返回 `(结果, 是否需要刷新查询引擎)`。
pub fn execute(workspace: &Workspace, request: WordBankRequest) -> Result<(Value, bool), String> {
    match request.action.trim() {
        "list" => list(workspace).map(|value| (value, false)),
        "import" => import(workspace, &request).map(|value| (value, true)),
        "remove" => remove(workspace, &request).map(|value| (value, true)),
        "list_user_words" => list_user_words(workspace, &request).map(|value| (value, false)),
        "save_user_word" => save_user_word(workspace, &request).map(|value| (value, false)),
        "remove_user_word" => remove_user_word(workspace, &request).map(|value| (value, false)),
        other => Err(format!("未知操作：{other}")),
    }
}

fn list(workspace: &Workspace) -> Result<Value, String> {
    let bank = workspace.word_bank();
    let imported: Vec<Value> = bank
        .imported()
        .into_iter()
        .map(|entry| {
            json!({
                "file": entry.file,
                "name": entry.name,
                "entries": entry.entries,
                "license": entry.license,
                "broken": entry.broken,
            })
        })
        .collect();
    let config = workspace.load_config()?;
    let user_words = user_word_bank::load(&workspace.user_word_path(&config))
        .map(|words| words.len())
        .unwrap_or(0);
    Ok(json!({
        "bank_dir": bank.dir.display().to_string(),
        "imported": imported,
        "user_word_count": user_words,
    }))
}

fn import(workspace: &Workspace, request: &WordBankRequest) -> Result<Value, String> {
    let source = PathBuf::from(required(request.source_path.as_deref(), "source_path")?);
    if !source.is_file() {
        return Err(format!("词库文件不存在：{}", source.display()));
    }
    let bank = workspace.word_bank();
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut converted = false;
    let (db, cleanup) = if extension == "db" {
        (source.clone(), None)
    } else if CONVERT_FORMATS.contains(&extension.as_str()) {
        converted = true;
        let (dir, out) = convert_to_db(workspace, &bank, &source)?;
        (out, Some(dir))
    } else {
        return Err(format!(
            "{} 不是支持的词库格式（.db / .qj / .tsv / .txt / Rime .yaml / 搜狗 .scel / 百度 .bcd）",
            source.display()
        ));
    };
    let file_name = db
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_owned();
    if WordBank::is_builtin(&file_name) {
        if let Some(dir) = cleanup {
            let _ = std::fs::remove_dir_all(dir);
        }
        return Err(format!(
            "{} 与内置词库同名，请改名后再导入",
            source.display()
        ));
    }
    let result = import_word_bank(&db, &bank.dir);
    if let Some(dir) = cleanup {
        let _ = std::fs::remove_dir_all(dir);
    }
    let imported = result.map_err(|error| format!("导入失败：{error}"))?;
    let file = imported
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_owned();
    Ok(json!({
        "file": file,
        "name": imported.name,
        "entries": imported.entries,
        "converted": converted,
        "path": imported.path.display().to_string(),
    }))
}

fn convert_to_db(
    workspace: &Workspace,
    bank: &WordBank,
    source: &Path,
) -> Result<(PathBuf, PathBuf), String> {
    let converter = workspace.root.join("cloudime-dict-convert.exe");
    if !converter.is_file() {
        return Err(format!(
            "找不到词库转换工具 {}（安装目录里应随包带上）",
            converter.display()
        ));
    }
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "cloudime-mcp-import-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).map_err(|error| format!("建临时目录失败：{error}"))?;
    let stem = source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("import");
    let out = dir.join(format!("{stem}.db"));
    let mut command = std::process::Command::new(&converter);
    command
        .arg("import")
        .arg(source)
        .arg("--out")
        .arg(&out)
        .env("NO_COLOR", "1");
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let lookup = bank.dir.join("Dict.db");
    if matches!(extension.as_str(), "tsv" | "txt" | "yaml" | "yml") && lookup.is_file() {
        command.arg("--lookup").arg(&lookup);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = match command.output() {
        Ok(output) => output,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!("启动词库转换工具失败：{error}"));
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("转换工具没有给出原因")
            .to_owned();
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!("转换失败：{reason}"));
    }
    if !out.is_file() {
        let _ = std::fs::remove_dir_all(&dir);
        return Err("转换工具没有写出 .db".to_owned());
    }
    Ok((dir, out))
}

fn remove(workspace: &Workspace, request: &WordBankRequest) -> Result<Value, String> {
    let file = required(request.file.as_deref(), "file")?;
    let bank = workspace.word_bank();
    if WordBank::is_builtin(file) {
        return Err(format!("「{file}」是内置词库，不能移除"));
    }
    let Some((stem, name, path)) = bank.files().into_iter().find(|(_, name, _)| name == file)
    else {
        return Err(format!("找不到词库「{file}」"));
    };
    let removed = bank.dir.join("removed");
    std::fs::create_dir_all(&removed).map_err(|error| format!("移除「{stem}」失败：{error}"))?;
    let target = removed.join(&name);
    std::fs::rename(&path, &target).map_err(|error| format!("移除「{stem}」失败：{error}"))?;
    Ok(json!({
        "file": name,
        "removed_to": target.display().to_string(),
    }))
}

fn list_user_words(workspace: &Workspace, request: &WordBankRequest) -> Result<Value, String> {
    let config = workspace.load_config()?;
    let path = workspace.user_word_path(&config);
    let words =
        user_word_bank::load(&path).map_err(|error| format!("读取用户自造词库失败：{error}"))?;
    let query = request
        .query
        .as_deref()
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .map(str::to_lowercase);
    let mut rows: Vec<Value> = words
        .into_iter()
        .filter(|(text, word)| match &query {
            Some(query) => {
                text.to_lowercase().contains(query) || word.pinyin.to_lowercase().contains(query)
            }
            None => true,
        })
        .map(|(text, word)| {
            json!({
                "text": text,
                "pinyin": word.pinyin,
                "language": language_key(word.language),
                "weight": word.weight(),
                "auto": word.auto,
            })
        })
        .collect();
    rows.sort_by(|left, right| {
        let left_key = (
            left["pinyin"].as_str().unwrap_or_default().to_lowercase(),
            left["text"].as_str().unwrap_or_default().to_owned(),
        );
        let right_key = (
            right["pinyin"].as_str().unwrap_or_default().to_lowercase(),
            right["text"].as_str().unwrap_or_default().to_owned(),
        );
        left_key.cmp(&right_key)
    });
    let matched = rows.len();
    let offset = request.offset.unwrap_or(0).min(matched);
    let limit = limit_of(request.limit, 100, 1000);
    let page: Vec<Value> = rows.into_iter().skip(offset).take(limit).collect();
    Ok(json!({
        "path": path.display().to_string(),
        "matched": matched,
        "items": page,
    }))
}

fn save_user_word(workspace: &Workspace, request: &WordBankRequest) -> Result<Value, String> {
    let text = required(request.text.as_deref(), "text")?.to_owned();
    let config = workspace.load_config()?;
    let path = workspace.user_word_path(&config);
    let words =
        user_word_bank::load(&path).map_err(|error| format!("读取用户自造词库失败：{error}"))?;
    let existing = words.get(&text).cloned();
    let language = match request.language.as_deref().map(str::trim) {
        Some("") | None => existing
            .as_ref()
            .map(|word| word.language)
            .unwrap_or(WordLanguage::Chinese),
        Some(value) => parse_language(value)?,
    };
    let pinyin = if language == WordLanguage::English {
        String::new()
    } else {
        request
            .pinyin
            .as_deref()
            .map(str::trim)
            .map(str::to_owned)
            .or_else(|| existing.as_ref().map(|word| word.pinyin.clone()))
            .unwrap_or_default()
    };
    if language == WordLanguage::Chinese && pinyin.is_empty() {
        return Err("中文自造词需要 pinyin（空格分隔音节）".to_owned());
    }
    if let Some(weight) = request.weight {
        validate_weight(weight)?;
    }
    let structural = existing.is_none()
        || existing
            .as_ref()
            .is_some_and(|word| word.language != language || word.pinyin != pinyin);
    if !structural && request.weight.is_some() {
        let weight = request.weight.unwrap_or_default();
        match workspace.user_word(&text, Some(weight)) {
            Ok(()) => {
                return Ok(json!({
                    "text": text,
                    "pinyin": pinyin,
                    "language": language_key(language),
                    "weight": weight,
                    "updated": true,
                    "restarted": false,
                }));
            }
            Err(UserWordError::Rejected(message)) => return Err(message),
            Err(error @ UserWordError::Unreachable(_)) => {
                tracing::debug!(reason = %error.message(), "连不上输入法服务，改为直接改自造词文件");
            }
        }
    }
    if !structural && request.weight.is_none() {
        let word = existing.expect("非结构性修改一定有旧词");
        return Ok(json!({
            "text": text,
            "pinyin": word.pinyin,
            "language": language_key(word.language),
            "weight": word.weight(),
            "updated": false,
        }));
    }
    // 先让 Server 把内存里的旧自造词落盘并清掉脏标记，再改文件、重启让它重新读。
    workspace.flush_learning();
    let mut words =
        user_word_bank::load(&path).map_err(|error| format!("读取用户自造词库失败：{error}"))?;
    let word = if structural {
        match existing {
            Some(word) => {
                let weight = request.weight.unwrap_or_else(|| word.weight());
                BankWord::new(language, pinyin.clone(), weight)
            }
            None => BankWord::new(language, pinyin.clone(), request.weight.unwrap_or(1000.0)),
        }
    } else {
        let mut word = words
            .get(&text)
            .cloned()
            .ok_or_else(|| format!("用户自造词库里没有「{text}」"))?;
        word.set_weight(request.weight.unwrap_or_else(|| word.weight()));
        word
    };
    let weight = word.weight();
    words.insert(text.clone(), word);
    user_word_bank::save(&path, &words)
        .map_err(|error| format!("保存用户自造词库失败：{error}"))?;
    let (restarted, restart_error) = match workspace.restart_server() {
        Ok(()) => (true, None),
        Err(error) => (false, Some(error)),
    };
    Ok(json!({
        "text": text,
        "pinyin": pinyin,
        "language": language_key(language),
        "weight": weight,
        "updated": true,
        "restarted": restarted,
        "restart_error": restart_error,
    }))
}

fn remove_user_word(workspace: &Workspace, request: &WordBankRequest) -> Result<Value, String> {
    let text = required(request.text.as_deref(), "text")?.to_owned();
    match workspace.user_word(&text, None) {
        Ok(()) => {
            return Ok(json!({"text": text, "removed": true, "source": "server"}));
        }
        Err(UserWordError::Rejected(message)) => return Err(message),
        Err(error @ UserWordError::Unreachable(_)) => {
            tracing::debug!(reason = %error.message(), "连不上输入法服务，改为直接改自造词文件");
        }
    }
    let config = workspace.load_config()?;
    let path = workspace.user_word_path(&config);
    let mut words =
        user_word_bank::load(&path).map_err(|error| format!("读取用户自造词库失败：{error}"))?;
    if words.remove(&text).is_none() {
        return Err(format!("用户自造词库里没有「{text}」"));
    }
    user_word_bank::save(&path, &words)
        .map_err(|error| format!("保存用户自造词库失败：{error}"))?;
    Ok(json!({"text": text, "removed": true, "source": "file"}))
}

fn parse_language(value: &str) -> Result<WordLanguage, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "chinese" | "中文" | "zh" => Ok(WordLanguage::Chinese),
        "english" | "英文" | "en" => Ok(WordLanguage::English),
        other => Err(format!(
            "不认识的语言「{other}」（只支持 chinese / english）"
        )),
    }
}

fn language_key(language: WordLanguage) -> &'static str {
    match language {
        WordLanguage::Chinese => "chinese",
        WordLanguage::English => "english",
    }
}

fn validate_weight(weight: f64) -> Result<(), String> {
    if weight.is_finite() && weight > 0.0 {
        Ok(())
    } else {
        Err("权重必须是大于 0 的数字".to_owned())
    }
}
