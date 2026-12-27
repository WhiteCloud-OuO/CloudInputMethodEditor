//! 设置页「管理在线配置」用的同步 WebDAV 客户端。
//!
//! 只覆盖配置备份需要的动作：`PROPFIND` 列表 / 查询、`GET` 下载、`PUT` 上传、`MKCOL` 建目录；
//! 认证支持 none / Basic / Bearer / Digest / NTLM（与脚本的 WebDAV 客户端同一套挑战处理）。
//! 请求体与响应体按原始字节透传；重定向固定 manual，3xx 作为错误返回。

mod auth;
mod error;
mod http;
mod xml;

use std::collections::BTreeMap;
use std::time::Duration;

use reqwest::Url;

pub use auth::Auth;
pub use error::{Error, ErrorKind};

const PROPFIND_BODY: &str = concat!(
    r#"<?xml version="1.0" encoding="utf-8"?>"#,
    r#"<D:propfind xmlns:D="DAV:"><D:prop>"#,
    r#"<D:resourcetype/><D:getetag/><D:getlastmodified/>"#,
    r#"<D:getcontentlength/><D:displayname/>"#,
    r#"</D:prop></D:propfind>"#
);

/// 客户端配置（凭据只在内存里，不实现 Debug）。
pub struct Config {
    /// WebDAV 根地址（`http://` 或 `https://`，不能带查询串 / 片段）。
    pub base_url: String,

    /// 覆盖端口号；`None` 用 URL 里的端口或协议默认端口。
    pub port: Option<u16>,

    /// 单次请求超时（毫秒）。
    pub timeout_ms: u32,

    /// 每个请求都带上的自定义请求头。
    pub headers: BTreeMap<String, String>,

    /// 可选认证。
    pub auth: Option<Auth>,
}

/// 远端目录 / 文件的一项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// 相对 `base_url` 的路径（`/` 分隔，已解码；根目录自身为空串）。
    pub path: String,

    /// 显示名（`displayname`，没有就取路径最后一段）。
    pub name: String,

    /// 是不是目录（集合）。
    pub is_collection: bool,

    /// 服务器返回的 ETag（原样，含引号）。
    pub etag: Option<String>,

    /// 服务器返回的 `getlastmodified` 原始文本。
    pub last_modified: Option<String>,

    /// 文件大小（字节）。
    pub content_length: Option<u64>,
}

/// 下载结果。
pub struct Download {
    /// 响应体原始字节。
    pub body: Vec<u8>,

    /// 响应头里的 ETag。
    pub etag: Option<String>,

    /// 响应头里的 Last-Modified。
    pub last_modified: Option<String>,
}

/// 上传前置条件：防误覆盖。
pub enum PutCondition {
    /// 无条件覆盖。
    None,

    /// 文件不存在才创建（`If-None-Match: *`）。
    IfNoneMatch,

    /// 只有当前 ETag 仍是它才覆盖（`If-Match`）。
    IfMatch(String),
}

/// WebDAV 客户端。
pub struct Client {
    base: String,
    base_path: String,
    timeout: Duration,
    headers: Vec<(String, String)>,
    auth: Option<Auth>,
}

impl Client {
    /// 校验配置并建立客户端；配置不合法时返回 [`ErrorKind::Invalid`]。
    pub fn new(config: Config) -> Result<Self, Error> {
        let base = config.base_url.trim().to_owned();
        if base.is_empty() {
            return Err(Error::invalid("WebDAV 地址不能为空"));
        }
        if base.contains(['?', '#']) {
            return Err(Error::invalid("WebDAV 地址不能带查询串或片段"));
        }
        let mut url = Url::parse(&base)
            .map_err(|error| Error::invalid(format!("WebDAV 地址不合法：{error}")))?;
        if url.scheme() != "http" && url.scheme() != "https" {
            return Err(Error::invalid("WebDAV 地址必须以 http:// 或 https:// 开头"));
        }
        if url.host_str().is_none() {
            return Err(Error::invalid("WebDAV 地址缺少主机名"));
        }
        if let Some(port) = config.port {
            url.set_port(Some(port))
                .map_err(|_| Error::invalid("覆盖端口失败"))?;
        }
        let base_path = decode_percent(url.path()).trim_end_matches('/').to_owned();
        let base = url.as_str().trim_end_matches('/').to_owned();
        if config.timeout_ms == 0 {
            return Err(Error::invalid("timeout_ms 必须大于 0"));
        }
        let mut headers = Vec::new();
        let mut has_authorization = false;
        for (name, value) in &config.headers {
            let name = name.trim();
            let value = value.trim();
            if name.is_empty() {
                return Err(Error::invalid("自定义请求头名字不能为空"));
            }
            if name.eq_ignore_ascii_case("authorization") {
                has_authorization = true;
            }
            validate_header(name, value)?;
            headers.push((name.to_owned(), value.to_owned()));
        }
        if has_authorization && config.auth.is_some() {
            return Err(Error::invalid(
                "认证配置和自定义请求头里的 Authorization 不能同时存在",
            ));
        }
        if let Some(auth) = &config.auth {
            auth.validate()?;
            if let Auth::Bearer { token } = auth {
                validate_header("Authorization", &format!("Bearer {token}"))?;
            }
        }
        Ok(Self {
            base,
            base_path,
            timeout: Duration::from_millis(u64::from(config.timeout_ms)),
            headers,
            auth: config.auth,
        })
    }

    /// 列出目录直接子项（不含目录自身）。
    pub fn list(&self, dir: &str) -> Result<Vec<Entry>, Error> {
        let relative = normalize_path(dir)?;
        let result = self.send(
            "PROPFIND",
            &relative,
            &[
                ("Depth".to_owned(), "1".to_owned()),
                (
                    "Content-Type".to_owned(),
                    "application/xml; charset=utf-8".to_owned(),
                ),
            ],
            PROPFIND_BODY.as_bytes(),
        )?;
        self.check_status("PROPFIND", &relative, &result)?;
        let mut entries = self.parse_entries(&result.body)?;
        entries.retain(|entry| entry.path != relative);
        Ok(entries)
    }

    /// 查一个路径的元数据（PROPFIND depth 0）；不存在返回 `Ok(None)`。
    pub fn stat(&self, path: &str) -> Result<Option<Entry>, Error> {
        let relative = normalize_path(path)?;
        let result = self.send(
            "PROPFIND",
            &relative,
            &[
                ("Depth".to_owned(), "0".to_owned()),
                (
                    "Content-Type".to_owned(),
                    "application/xml; charset=utf-8".to_owned(),
                ),
            ],
            PROPFIND_BODY.as_bytes(),
        )?;
        if result.status == 404 || result.status == 410 {
            return Ok(None);
        }
        self.check_status("PROPFIND", &relative, &result)?;
        let entries = self.parse_entries(&result.body)?;
        Ok(entries.into_iter().find(|entry| entry.path == relative))
    }

    /// 下载文件原始字节。
    pub fn get(&self, path: &str) -> Result<Download, Error> {
        let relative = normalize_path(path)?;
        let result = self.send("GET", &relative, &[], &[])?;
        self.check_status("GET", &relative, &result)?;
        let etag = result.header("etag");
        let last_modified = result.header("last-modified");
        Ok(Download {
            body: result.body,
            etag,
            last_modified,
        })
    }

    /// 上传文件；返回服务器给的 ETag / Last-Modified。
    pub fn put(&self, path: &str, body: &[u8], condition: PutCondition) -> Result<Entry, Error> {
        let relative = normalize_path(path)?;
        let mut headers = vec![("Content-Type".to_owned(), "application/zip".to_owned())];
        match condition {
            PutCondition::None => {}
            PutCondition::IfNoneMatch => {
                headers.push(("If-None-Match".to_owned(), "*".to_owned()));
            }
            PutCondition::IfMatch(etag) => {
                headers.push(("If-Match".to_owned(), etag));
            }
        }
        let result = self.send("PUT", &relative, &headers, body)?;
        self.check_status("PUT", &relative, &result)?;
        Ok(Entry {
            path: relative.clone(),
            name: last_segment(&relative).to_owned(),
            is_collection: false,
            etag: result.header("etag"),
            last_modified: result.header("last-modified"),
            content_length: Some(body.len() as u64),
        })
    }

    /// 创建目录（逐级 MKCOL）；已存在视为成功。
    pub fn mkdir_p(&self, dir: &str) -> Result<(), Error> {
        let relative = normalize_path(dir)?;
        if relative.is_empty() {
            return Ok(());
        }
        let mut prefix = String::new();
        for segment in relative.split('/') {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(segment);
            let result = self.send("MKCOL", &prefix, &[], &[])?;
            if (200..300).contains(&result.status) || result.status == 405 {
                continue;
            }
            return Err(self.failure("MKCOL", &prefix, &result));
        }
        Ok(())
    }

    fn parse_entries(&self, body: &[u8]) -> Result<Vec<Entry>, Error> {
        let root = xml::parse(&String::from_utf8_lossy(body))
            .map_err(|error| Error::xml(format!("PROPFIND 响应 XML 解析失败：{error}")))?;
        if root.local_name != "multistatus" {
            return Err(Error::xml(format!(
                "PROPFIND 响应根元素不是 multistatus（是 {}）",
                root.name
            )));
        }
        let mut entries = Vec::new();
        for response in root.children_named("response") {
            let Some(href) = response.child_text("href") else {
                return Err(Error::xml("multistatus 的 response 缺少 href"));
            };
            let mut entry = Entry {
                path: href_relative(&self.base_path, &href)?,
                name: String::new(),
                is_collection: false,
                etag: None,
                last_modified: None,
                content_length: None,
            };
            let propstats = response.children_named("propstat");
            let prop = if propstats.is_empty() {
                response.child("prop")
            } else {
                propstats.iter().find_map(|propstat| {
                    let status = propstat.child_text("status")?;
                    let code = parse_status_code(&status)?;
                    (200..300)
                        .contains(&code)
                        .then(|| propstat.child("prop"))
                        .flatten()
                })
            };
            if let Some(prop) = prop {
                for child in &prop.children {
                    match child.local_name.as_str() {
                        "getetag" => {
                            let value = child.text.trim();
                            if !value.is_empty() {
                                entry.etag = Some(value.to_owned());
                            }
                        }
                        "getlastmodified" => {
                            let value = child.text.trim();
                            if !value.is_empty() {
                                entry.last_modified = Some(value.to_owned());
                            }
                        }
                        "getcontentlength" => {
                            entry.content_length = child.text.trim().parse::<u64>().ok();
                        }
                        "displayname" => entry.name = child.text.clone(),
                        "resourcetype"
                            if child
                                .children
                                .iter()
                                .any(|child| child.local_name == "collection") =>
                        {
                            entry.is_collection = true;
                        }
                        _ => {}
                    }
                }
            }
            if entry.name.trim().is_empty() {
                entry.name = last_segment(&entry.path).to_owned();
                if entry.name.is_empty() {
                    entry.name = "/".to_owned();
                }
            }
            entry.name = entry.name.trim().to_owned();
            entries.push(entry);
        }
        Ok(entries)
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(String, String)],
        body: &[u8],
    ) -> Result<http::Received, Error> {
        let url = if path.is_empty() {
            format!("{}/", self.base)
        } else {
            format!("{}/{}", self.base, encode_relative_path(path))
        };
        let mut all_headers = self.headers.clone();
        all_headers.extend_from_slice(headers);
        http::request(
            method,
            &url,
            &all_headers,
            body,
            self.timeout,
            self.auth.as_ref(),
        )
        .map_err(|error| {
            let lower = error.to_lowercase();
            if lower.contains("timed out") || lower.contains("timeout") || error.contains("超时")
            {
                Error::timeout(error)
            } else {
                Error::network(error)
            }
        })
    }

    fn check_status(&self, method: &str, path: &str, result: &http::Received) -> Result<(), Error> {
        if (200..300).contains(&result.status) {
            return Ok(());
        }
        Err(self.failure(method, path, result))
    }

    fn failure(&self, method: &str, path: &str, result: &http::Received) -> Error {
        let status = result.status;
        let kind = match status {
            401 | 403 | 407 => ErrorKind::Auth,
            404 | 410 => ErrorKind::NotFound,
            405 | 409 | 412 | 423 => ErrorKind::Conflict,
            400 | 422 => ErrorKind::Invalid,
            _ => ErrorKind::Server,
        };
        let mut message = format!("WebDAV {method} /{path} 返回 HTTP {status}");
        match status {
            401 | 407 => message.push_str("（认证失败）"),
            403 => message.push_str("（没有权限）"),
            404 | 410 => message.push_str("（不存在）"),
            412 => message.push_str("（条件写入冲突）"),
            507 => message.push_str("（服务器存储空间不足）"),
            _ => {}
        }
        Error {
            kind,
            status: Some(status),
            message,
        }
    }
}

fn validate_header(name: &str, value: &str) -> Result<(), Error> {
    if reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_err() {
        return Err(Error::invalid(format!("自定义请求头名字不合法：{name}")));
    }
    if reqwest::header::HeaderValue::from_str(value).is_err() {
        return Err(Error::invalid(format!("自定义请求头 {name} 的值不合法")));
    }
    Ok(())
}

fn normalize_path(path: &str) -> Result<String, Error> {
    if path.contains(['\0', '\r', '\n']) {
        return Err(Error::invalid("路径不能包含控制字符"));
    }
    if path.contains('\\') {
        return Err(Error::invalid("路径必须用 / 分隔，不能包含反斜杠"));
    }
    let mut segments = Vec::new();
    for segment in path.split('/') {
        if segment.is_empty() {
            continue;
        }
        if segment == "." || segment == ".." {
            return Err(Error::invalid("路径不能包含 . 或 .. 段"));
        }
        segments.push(segment);
    }
    Ok(segments.join("/"))
}

fn encode_relative_path(path: &str) -> String {
    let mut out = String::new();
    for byte in path.bytes() {
        if byte == b'/' {
            out.push('/');
        } else if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn decode_percent(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_digit(bytes[index + 1]), hex_digit(bytes[index + 2]))
        {
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn strip_query_fragment(text: &str) -> &str {
    let end = text.find(['?', '#']).unwrap_or(text.len());
    &text[..end]
}

fn href_relative(base_path: &str, href: &str) -> Result<String, Error> {
    let raw = href.trim();
    if raw.is_empty() {
        return Err(Error::xml("multistatus 的 href 是空的"));
    }
    let raw_path = if raw.starts_with("http://") || raw.starts_with("https://") {
        let url = Url::parse(raw).map_err(|_| Error::xml(format!("无法解析 href：{raw}")))?;
        url.path().to_owned()
    } else if raw.starts_with('/') {
        raw.to_owned()
    } else if base_path.is_empty() {
        format!("/{raw}")
    } else {
        format!("{base_path}/{raw}")
    };
    let raw_path = strip_query_fragment(&raw_path);
    let decoded = decode_percent(raw_path);
    let relative = if base_path.is_empty() {
        decoded.as_str()
    } else if decoded == base_path {
        ""
    } else if let Some(rest) = decoded.strip_prefix(&format!("{base_path}/")) {
        rest
    } else {
        decoded.as_str()
    };
    normalize_path(relative)
}

fn last_segment(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

fn parse_status_code(text: &str) -> Option<u16> {
    let text = text.trim();
    let code = text
        .strip_prefix("HTTP/")
        .and_then(|rest| rest.split_whitespace().nth(1))
        .or_else(|| text.split_whitespace().next())?;
    code.parse().ok()
}

#[cfg(test)]
mod tests;
