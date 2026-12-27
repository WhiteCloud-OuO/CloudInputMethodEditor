//! `cloudime_config_get` / `cloudime_config_set`：读写 `config.toml`。
//!
//! 写之前按 `Config` 的缺省序列化结构校验节 / 键存在，再把新内容写到同目录临时文件解析一遍，
//! 确认 `Config::load` 能接受才覆盖原文件；写回走 `Config::set_value` 保留注释与顺序。

use std::fs;
use std::path::Path;

use cloudime_platform::{Config, ConfigError};
use serde_json::{Value, json};

use crate::tools::{ConfigGetRequest, ConfigSetRequest};
use crate::workspace::Workspace;

/// 读整份配置或其中一个节 / 键。
pub fn get(workspace: &Workspace, request: ConfigGetRequest) -> Result<Value, String> {
    let config = workspace.load_config()?;
    let full = serde_json::to_value(&config).map_err(|error| format!("序列化配置失败：{error}"))?;
    let selected = match (request.section.as_deref(), request.key.as_deref()) {
        (None, None) => full,
        (Some(section), key) => {
            let mut node = full;
            for part in section.split('.').filter(|part| !part.is_empty()) {
                node = node
                    .get(part)
                    .cloned()
                    .ok_or_else(|| format!("没有配置节 [{section}]"))?;
            }
            match key {
                Some(key) => node
                    .get(key)
                    .cloned()
                    .ok_or_else(|| format!("配置节 [{section}] 里没有 {key}"))?,
                None => node,
            }
        }
        (None, Some(_)) => return Err("指定 key 时也要指定 section".to_owned()),
    };
    Ok(json!({
        "path": workspace.config_path().display().to_string(),
        "value": selected,
    }))
}

/// 修改一个配置键。
pub fn set(workspace: &Workspace, request: ConfigSetRequest) -> Result<Value, String> {
    let section = request.section.trim().to_owned();
    let key = request.key.trim().to_owned();
    if section.is_empty() || key.is_empty() {
        return Err("section 与 key 都不能为空".to_owned());
    }
    if key.contains('.') {
        return Err("key 不能带点；子表请写进 section（如 candidate.pinyin_font）".to_owned());
    }
    if section.split('.').any(|part| part.is_empty()) {
        return Err(format!("配置节名不合法：{section}"));
    }
    let schema = serde_json::to_value(Config::default())
        .map_err(|error| format!("读取配置结构失败：{error}"))?;
    let mut node = &schema;
    for part in section.split('.') {
        node = node
            .get(part)
            .ok_or_else(|| format!("未知配置节 [{section}]"))?;
    }
    let expected = node
        .get(&key)
        .ok_or_else(|| format!("配置节 [{section}] 里没有键 {key}"))?;
    validate_shape(expected, &request.value, &format!("[{section}] {key}"))?;
    let value = json_to_toml_value(&request.value)?;
    let path = workspace.config_path();
    validate_candidate(&path, &section, &key, value.clone())?;
    Config::set_value(&path, &section, &key, value)
        .map_err(|error| format!("写配置失败：{error}"))?;
    Ok(json!({
        "path": path.display().to_string(),
        "section": section,
        "key": key,
        "value": request.value,
    }))
}

fn validate_shape(expected: &Value, actual: &Value, name: &str) -> Result<(), String> {
    match (expected, actual) {
        (Value::Array(_), Value::Array(_)) => Ok(()),
        (Value::Array(_), _) => Err(format!("{name} 需要数组")),
        (_, Value::Array(_)) => Err(format!("{name} 不是数组")),
        (Value::Bool(_), Value::Bool(_)) => Ok(()),
        (Value::Bool(_), _) => Err(format!("{name} 需要布尔值")),
        (Value::Number(_), Value::Number(_)) => Ok(()),
        (Value::Number(_), _) => Err(format!("{name} 需要数字")),
        (Value::String(_), Value::String(_)) => Ok(()),
        (Value::String(_), _) => Err(format!("{name} 需要字符串")),
        (Value::Object(_), Value::Object(_)) => Ok(()),
        (Value::Object(_), _) => Err(format!("{name} 需要对象")),
        _ => Err(format!("{name} 的类型不对")),
    }
}

fn json_to_toml_value(value: &Value) -> Result<toml_edit::Value, String> {
    match value {
        Value::Bool(flag) => Ok((*flag).into()),
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                Ok(integer.into())
            } else if let Some(float) = number.as_f64().filter(|float| float.is_finite()) {
                Ok(float.into())
            } else {
                Err(format!("不支持的配置数字：{number}"))
            }
        }
        Value::String(text) => Ok(text.as_str().into()),
        Value::Array(items) => {
            let mut array = toml_edit::Array::new();
            for item in items {
                array.push(json_to_toml_value(item)?);
            }
            Ok(toml_edit::Value::Array(array))
        }
        Value::Null => Err("配置值不能是 null".to_owned()),
        Value::Object(_) => Err("配置值不能是对象；嵌套设置请直接写对应子表与键".to_owned()),
    }
}

fn validate_candidate(
    path: &Path,
    section: &str,
    key: &str,
    value: toml_edit::Value,
) -> Result<(), String> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temp = path.with_file_name(format!(
        ".config-validate-{}-{unique}.toml",
        std::process::id()
    ));
    if path.is_file() {
        fs::copy(path, &temp).map_err(|error| format!("准备配置校验失败：{error}"))?;
    } else {
        let _ = fs::remove_file(&temp);
    }
    let result = (|| -> Result<(), String> {
        Config::set_value(&temp, section, key, value)
            .map_err(|error| format!("配置写入失败：{error}"))?;
        Config::load(&temp).map_err(|error| match error {
            ConfigError::Parse { source, .. } => format!("配置取值不合法：{source}"),
            other => format!("配置校验失败：{other}"),
        })?;
        Ok(())
    })();
    let _ = fs::remove_file(&temp);
    result
}
