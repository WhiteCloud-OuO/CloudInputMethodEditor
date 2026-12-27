//! WebDAV 客户端错误。

use std::fmt;

/// 错误类别（设置页按它决定提示方式 / 冲突重试）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// 配置或参数不合法。
    Invalid,

    /// 网络连接失败。
    Network,

    /// 请求超时。
    Timeout,

    /// 认证失败。
    Auth,

    /// 远端不存在。
    NotFound,

    /// 条件写入冲突 / 方法冲突。
    Conflict,

    /// 服务器返回错误状态。
    Server,

    /// PROPFIND 响应 XML 解析失败。
    XmlParse,
}

/// 一次 WebDAV 操作失败。
#[derive(Debug, Clone)]
pub struct Error {
    /// 错误类别。
    pub kind: ErrorKind,

    /// 服务器 HTTP 状态码（网络层失败为 `None`）。
    pub status: Option<u16>,

    /// 给用户看的原因。
    pub message: String,
}

impl Error {
    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Invalid,
            status: None,
            message: message.into(),
        }
    }

    pub(crate) fn network(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Network,
            status: None,
            message: message.into(),
        }
    }

    pub(crate) fn timeout(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Timeout,
            status: None,
            message: message.into(),
        }
    }

    pub(crate) fn xml(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::XmlParse,
            status: None,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for Error {}
