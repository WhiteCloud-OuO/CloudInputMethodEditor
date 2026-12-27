//! 一次通用 HTTP 请求的参数。

use std::time::Duration;

use super::Auth;
use super::Redirect;

/// 发一次请求需要的全部参数（由 Lua 层校验后填好）。
pub(crate) struct Request {
    /// 合法的 HTTP 方法 token（如 GET / PUT / PROPFIND）。
    pub(crate) method: String,

    /// 完整 URL。
    pub(crate) url: String,

    /// 请求头（名字 / 值已校验）。
    pub(crate) headers: Vec<(String, String)>,

    /// 原始请求体字节。
    pub(crate) body: Vec<u8>,

    /// 响应时间限制。
    pub(crate) timeout: Duration,

    /// 重定向策略。
    pub(crate) redirect: Redirect,

    /// 可选的认证配置。
    pub(crate) auth: Option<Auth>,
}
