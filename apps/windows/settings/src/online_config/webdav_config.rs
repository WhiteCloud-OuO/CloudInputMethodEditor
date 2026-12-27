//! 在线配置的 WebDAV 参数：读写用户数据目录下的 `webdav.toml`。
//!
//! 与脚本的 WebDAV 配置（`Scripts\…\saved\webdav.json`）完全隔离。保存时保留同文件里的
//! 自定义 `[headers]` 表、`auth.domain` / `auth.workstation` 与未知字段 / 注释。
//! 凭据只留在本机文件里，不写日志。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use cloudime_webdav::{Auth, Client, Config};
use toml_edit::{DocumentMut, Item, value};

/// 文件名（放在 `%APPDATA%\CloudIME` 下）。
pub const FILE: &str = "webdav.toml";

/// 同步状态文件名（与参数同目录）。
pub const STATE_FILE: &str = "webdav-state.json";

/// 表单与配置文件里对应的字段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WebDavForm {
    pub(crate) base_url: String,
    pub(crate) remote_dir: String,
    pub(crate) port: String,
    pub(crate) timeout_ms: String,
    pub(crate) auth_scheme: String,
    pub(crate) auth_username: String,
    pub(crate) auth_secret: String,
}

impl Default for WebDavForm {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            remote_dir: String::new(),
            port: String::new(),
            timeout_ms: "15000".to_owned(),
            auth_scheme: "none".to_owned(),
            auth_username: String::new(),
            auth_secret: String::new(),
        }
    }
}

/// 用户数据目录（与 `config.toml` 同目录）。
pub(crate) fn data_dir() -> PathBuf {
    crate::config::path()
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `webdav.toml` 的完整路径。
pub(crate) fn path() -> PathBuf {
    data_dir().join(FILE)
}

/// 同步状态文件的完整路径。
pub(crate) fn state_path() -> PathBuf {
    data_dir().join(STATE_FILE)
}

/// 读 `webdav.toml` 到表单；文件不存在给缺省表单，文件读不懂返回原因。
pub(crate) fn load_form() -> Result<WebDavForm, String> {
    let path = path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(WebDavForm::default());
        }
        Err(error) => return Err(format!("读 {} 失败：{error}", path.display())),
    };
    if text.trim().is_empty() {
        return Ok(WebDavForm::default());
    }
    let document: DocumentMut = text
        .parse()
        .map_err(|error| format!("{} 解析失败：{error}", path.display()))?;
    let table = document.as_table();
    let string =
        |key: &str| -> Option<String> { table.get(key).and_then(Item::as_str).map(str::to_owned) };
    let auth = table
        .get("auth")
        .and_then(Item::as_table_like)
        .map(|auth| {
            let get = |key: &str| -> Option<String> {
                auth.get(key).and_then(Item::as_str).map(str::to_owned)
            };
            let scheme = get("scheme")
                .map(|scheme| scheme.trim().to_ascii_lowercase())
                .filter(|scheme| !scheme.is_empty())
                .unwrap_or_else(|| "none".to_owned());
            let username = get("username").unwrap_or_default();
            let secret = if scheme == "bearer" {
                get("token").unwrap_or_default()
            } else {
                get("password").unwrap_or_default()
            };
            (scheme, username, secret)
        })
        .unwrap_or_else(|| ("none".to_owned(), String::new(), String::new()));
    let port = table
        .get("port")
        .map(|item| match item {
            Item::Value(toml_edit::Value::Integer(number)) => number.value().to_string(),
            Item::Value(toml_edit::Value::String(text)) => text.value().trim().to_owned(),
            _ => String::new(),
        })
        .unwrap_or_default();
    let timeout_ms = table
        .get("timeout_ms")
        .map(|item| match item {
            Item::Value(toml_edit::Value::Integer(number)) => number.value().to_string(),
            Item::Value(toml_edit::Value::String(text)) => text.value().trim().to_owned(),
            _ => String::new(),
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "15000".to_owned());
    Ok(WebDavForm {
        base_url: string("base_url").unwrap_or_default(),
        remote_dir: string("remote_dir").unwrap_or_default(),
        port,
        timeout_ms,
        auth_scheme: auth.0,
        auth_username: auth.1,
        auth_secret: auth.2,
    })
}

/// 校验并规范化表单；通过后返回可写回的值。
pub(crate) fn validate(mut form: WebDavForm) -> Result<WebDavForm, String> {
    form.base_url = form.base_url.trim().to_owned();
    let lower_url = form.base_url.to_ascii_lowercase();
    if form.base_url.is_empty()
        || !(lower_url.starts_with("http://") || lower_url.starts_with("https://"))
    {
        return Err("WebDAV 地址必须以 http:// 或 https:// 开头".to_owned());
    }
    if form.base_url.contains(['?', '#']) {
        return Err("WebDAV 地址不能带查询串或片段".to_owned());
    }
    form.remote_dir = normalize_remote_dir(&form.remote_dir)?;
    form.port = form.port.trim().to_owned();
    if !form.port.is_empty() {
        let port = form
            .port
            .parse::<u16>()
            .ok()
            .filter(|port| *port >= 1)
            .ok_or_else(|| "端口号必须是 1–65535 的整数".to_owned())?;
        form.port = port.to_string();
    }
    form.timeout_ms = form.timeout_ms.trim().to_owned();
    if form.timeout_ms.is_empty() {
        form.timeout_ms = "15000".to_owned();
    }
    let timeout = form
        .timeout_ms
        .parse::<u32>()
        .ok()
        .filter(|timeout| (1..=30000).contains(timeout))
        .ok_or_else(|| "超时必须是 1–30000 的整数".to_owned())?;
    form.timeout_ms = timeout.to_string();
    form.auth_scheme = form.auth_scheme.trim().to_ascii_lowercase();
    if form.auth_scheme.is_empty() {
        form.auth_scheme = "none".to_owned();
    }
    form.auth_username = form.auth_username.trim().to_owned();
    if form.auth_scheme == "none" && !form.auth_username.is_empty() && !form.auth_secret.is_empty()
    {
        form.auth_scheme = "basic".to_owned();
    }
    match form.auth_scheme.as_str() {
        "none" => {
            if !form.auth_username.is_empty() || !form.auth_secret.is_empty() {
                return Err(
                    "填写了用户名 / 密码时请选择认证方式（basic / bearer / digest / ntlm）"
                        .to_owned(),
                );
            }
        }
        "basic" | "digest" | "ntlm" => {
            if form.auth_username.is_empty() {
                return Err(format!("认证方式 {} 需要用户名", form.auth_scheme));
            }
            if form.auth_secret.is_empty() {
                return Err(format!("认证方式 {} 需要密码", form.auth_scheme));
            }
        }
        "bearer" => {
            if form.auth_secret.is_empty() {
                return Err("Bearer 认证需要 Token".to_owned());
            }
        }
        other => {
            return Err(format!(
                "认证方式只能是 none / basic / bearer / digest / ntlm（收到 {other}）"
            ));
        }
    }
    Ok(form)
}

fn normalize_remote_dir(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.contains(['\0', '\r', '\n']) {
        return Err("远端目录不能包含控制字符".to_owned());
    }
    if value.contains('\\') {
        return Err("远端目录必须用 / 分隔，不能包含反斜杠".to_owned());
    }
    let mut segments = Vec::new();
    for segment in value.split('/') {
        if segment.is_empty() {
            continue;
        }
        if segment == "." || segment == ".." {
            return Err("远端目录不能包含 . 或 .. 段".to_owned());
        }
        segments.push(segment);
    }
    Ok(segments.join("/"))
}

/// 校验并写入 `webdav.toml`；保留 `[headers]`、认证附加字段、未知字段与注释。
pub(crate) fn save(form: &WebDavForm) -> Result<WebDavForm, String> {
    save_to(&path(), form)
}

fn save_to(path: &Path, form: &WebDavForm) -> Result<WebDavForm, String> {
    let form = validate(form.clone())?;
    let source = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("读 {} 失败：{error}", path.display())),
    };
    let mut document: DocumentMut = if source.trim().is_empty() {
        DocumentMut::new()
    } else {
        // 现有文件坏了时允许重新保存覆盖（打开窗口时已经提示过读不懂）；不要卡在旧文件上。
        source.parse().unwrap_or_else(|_| DocumentMut::new())
    };
    document["base_url"] = value(form.base_url.clone());
    document["remote_dir"] = value(form.remote_dir.clone());
    document["timeout_ms"] = value(form.timeout_ms.parse::<i64>().unwrap_or(15000));
    if form.port.is_empty() {
        document.as_table_mut().remove("port");
    } else {
        document["port"] = value(form.port.parse::<i64>().unwrap_or(0));
    }
    if !document.get("auth").is_some_and(Item::is_table) {
        document["auth"] = toml_edit::table();
    }
    {
        let auth = document["auth"].as_table_mut().expect("刚补成表");
        auth["scheme"] = value(form.auth_scheme.clone());
        match form.auth_scheme.as_str() {
            "basic" | "digest" | "ntlm" => {
                auth["username"] = value(form.auth_username.clone());
                auth["password"] = value(form.auth_secret.clone());
                auth.remove("token");
                if form.auth_scheme != "ntlm" {
                    auth.remove("domain");
                    auth.remove("workstation");
                }
            }
            "bearer" => {
                auth["token"] = value(form.auth_secret.clone());
                auth.remove("username");
                auth.remove("password");
                auth.remove("domain");
                auth.remove("workstation");
            }
            _ => {
                auth.remove("username");
                auth.remove("password");
                auth.remove("token");
                auth.remove("domain");
                auth.remove("workstation");
            }
        }
    }
    if !document.get("headers").is_some_and(Item::is_table) {
        document["headers"] = toml_edit::table();
    }
    let text = document.to_string();
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(|error| format!("创建数据目录失败：{error}"))?;
    }
    cloudime_core::storage::write_atomic_str(path, &text)
        .map_err(|error| format!("写 {} 失败：{error}", path.display()))?;
    Ok(form)
}

/// 从 `webdav.toml` 读出可直接建客户端的配置与规范化远端目录。
pub(crate) fn load_client_and_dir() -> Result<(Client, String), String> {
    let form = load_form()?;
    let form = validate(form)?;
    let remote_dir = form.remote_dir.clone();
    let path = path();
    let document: DocumentMut = std::fs::read_to_string(&path)
        .map_err(|error| format!("读 {} 失败：{error}", path.display()))?
        .parse()
        .map_err(|error| format!("{} 解析失败：{error}", path.display()))?;
    let mut headers = BTreeMap::new();
    if let Some(table) = document.get("headers").and_then(Item::as_table_like) {
        for (name, item) in table.iter() {
            let Some(value) = item.as_str() else {
                return Err(format!("自定义请求头 {name} 的值必须是字符串"));
            };
            headers.insert(name.to_owned(), value.to_owned());
        }
    }
    let auth = match form.auth_scheme.as_str() {
        "none" => None,
        "basic" => Some(Auth::Basic {
            username: form.auth_username.clone(),
            password: form.auth_secret.clone(),
        }),
        "bearer" => Some(Auth::Bearer {
            token: form.auth_secret.clone(),
        }),
        "digest" => Some(Auth::Digest {
            username: form.auth_username.clone(),
            password: form.auth_secret.clone(),
        }),
        "ntlm" => {
            let auth_table = document.get("auth").and_then(Item::as_table_like);
            let string = |key: &str| {
                auth_table
                    .and_then(|table| table.get(key))
                    .and_then(Item::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            Some(Auth::Ntlm {
                username: form.auth_username.clone(),
                password: form.auth_secret.clone(),
                domain: string("domain"),
                workstation: string("workstation"),
            })
        }
        _ => None,
    };
    let client = Client::new(Config {
        base_url: form.base_url,
        port: form.port.parse::<u16>().ok(),
        timeout_ms: form.timeout_ms.parse::<u32>().unwrap_or(15000),
        headers,
        auth,
    })
    .map_err(|error| error.to_string())?;
    Ok((client, remote_dir))
}

/// 从 `webdav.toml` 读出可直接建客户端的配置。
pub(crate) fn load_client() -> Result<Client, String> {
    load_client_and_dir().map(|(client, _)| client)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_like_the_script_window() {
        let auto_basic = validate(WebDavForm {
            base_url: " https://dav.example.com/root/ ".to_owned(),
            remote_dir: " /Configs//A/ ".to_owned(),
            auth_scheme: "none".to_owned(),
            auth_username: " user ".to_owned(),
            auth_secret: "pass".to_owned(),
            ..WebDavForm::default()
        })
        .unwrap();
        assert_eq!(auto_basic.base_url, "https://dav.example.com/root/");
        assert_eq!(auto_basic.remote_dir, "Configs/A");
        assert_eq!(auto_basic.auth_scheme, "basic");
        assert_eq!(auto_basic.auth_username, "user");
        assert_eq!(auto_basic.timeout_ms, "15000");

        assert!(validate(WebDavForm::default()).is_err());
        assert!(
            validate(WebDavForm {
                base_url: "https://dav.example.com/".to_owned(),
                timeout_ms: "0".to_owned(),
                ..WebDavForm::default()
            })
            .is_err()
        );
        assert!(
            validate(WebDavForm {
                base_url: "https://dav.example.com/".to_owned(),
                auth_scheme: "bearer".to_owned(),
                ..WebDavForm::default()
            })
            .is_err()
        );
    }

    #[test]
    fn save_preserves_headers_and_auth_extras() {
        let dir = std::env::temp_dir().join(format!(
            "cloudime-online-config-{}-headers",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("webdav.toml");
        std::fs::write(
            &config_path,
            "# 注释\nbase_url = \"https://old/\"\n\n[auth]\nscheme = \"ntlm\"\nusername = \"u\"\npassword = \"p\"\ndomain = \"DOMAIN\"\nworkstation = \"PC\"\n\n[headers]\nX-Token = \"secret\"\nX-Other = \"v\"\n\n[extra]\nkeep = 1\n",
        )
        .unwrap();
        let form = WebDavForm {
            base_url: "https://new/".to_owned(),
            remote_dir: "configs".to_owned(),
            auth_scheme: "basic".to_owned(),
            auth_username: "u2".to_owned(),
            auth_secret: "p2".to_owned(),
            ..WebDavForm::default()
        };
        // 先以 ntlm 保存看 domain/workstation 是否保留，再切 basic 看 headers/未知字段是否还在。
        let ntlm = WebDavForm {
            auth_scheme: "ntlm".to_owned(),
            auth_username: "u".to_owned(),
            auth_secret: "p".to_owned(),
            ..form.clone()
        };
        save_to(&config_path, &ntlm).unwrap();
        let text = std::fs::read_to_string(&config_path).unwrap();
        assert!(text.contains("domain = \"DOMAIN\""), "{text}");
        assert!(text.contains("workstation = \"PC\""), "{text}");
        assert!(text.contains("X-Token = \"secret\""), "{text}");
        assert!(text.contains("keep = 1"), "{text}");

        save_to(&config_path, &form).unwrap();
        let text = std::fs::read_to_string(&config_path).unwrap();
        assert!(text.contains("base_url = \"https://new/\""), "{text}");
        assert!(text.contains("remote_dir = \"configs\""), "{text}");
        assert!(text.contains("[headers]"), "{text}");
        assert!(text.contains("X-Token = \"secret\""), "{text}");
        assert!(text.contains("X-Other = \"v\""), "{text}");
        assert!(text.contains("[extra]"), "{text}");
        assert!(text.contains("keep = 1"), "{text}");
        assert!(text.contains("scheme = \"basic\""), "{text}");
        assert!(!text.contains("workstation"), "{text}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
