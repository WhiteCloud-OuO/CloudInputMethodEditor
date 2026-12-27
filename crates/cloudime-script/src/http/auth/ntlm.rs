//! NTLMv2 认证：Type1 → 401 Type2 challenge → Type3，全部走同一个 reqwest Client 以复用连接。

use std::time::{SystemTime, UNIX_EPOCH};

use negotiate_auth::{Entropy, Handshake, Identity, Scheme};

use crate::http::auth::challenge;
use crate::http::response::Received;
use crate::http::{same_origin, send_once};

/// 发一次 NTLM 请求：先送 Type1，401 拿到 Type2 后生成 Type3 在同一连接重发。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn send(
    client: &reqwest::Client,
    method: &reqwest::Method,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    username: &str,
    password: &str,
    domain: &str,
    workstation: &str,
) -> Result<Received, String> {
    let original = reqwest::Url::parse(url).map_err(|error| format!("URL 不合法：{error}"))?;

    let identity = Identity::with_domain(domain, username, password);
    let identity = if workstation.is_empty() {
        identity
    } else {
        identity.workstation(workstation)
    };
    let mut client_challenge = [0u8; 8];
    getrandom::fill(&mut client_challenge)
        .map_err(|error| format!("NTLM 随机数生成失败：{error}"))?;
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let mut handshake = Handshake::new(
        Scheme::Ntlm,
        identity,
        Entropy::from_unix_time(client_challenge, since_epoch),
    );
    let first_authorization = handshake
        .initial()
        .map_err(|error| format!("NTLM 握手初始化失败：{error}"))?;
    let first = send_once(
        client,
        method,
        url,
        headers,
        body,
        Some(&first_authorization),
    )
    .await?;
    if first.status != 401 || first.error.is_some() {
        return Ok(first);
    }
    // 跨源重定向后的 challenge 不能用 NTLM 凭据回发。
    if !same_origin(&original, &first.url) {
        return Ok(first);
    }
    let Some(challenge) = challenge::ntlm_challenge(&first.headers) else {
        return Ok(first);
    };
    let second_authorization = handshake
        .advance(&challenge)
        .map_err(|error| format!("NTLM 挑战处理失败：{error}"))?;
    send_once(
        client,
        method,
        first.url.as_str(),
        headers,
        body,
        Some(&second_authorization),
    )
    .await
}
