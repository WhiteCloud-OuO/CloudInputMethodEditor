//! 认证配置与认证流程。

mod challenge;
mod config;
pub(super) mod digest;
pub(super) mod ntlm;

pub(crate) use config::Auth;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// Basic 认证的 Authorization 头。
pub(super) fn basic_header(username: &str, password: &str) -> String {
    format!(
        "Basic {}",
        STANDARD.encode(format!("{username}:{password}"))
    )
}

/// Bearer 认证的 Authorization 头。
pub(super) fn bearer_header(token: &str) -> String {
    format!("Bearer {token}")
}
