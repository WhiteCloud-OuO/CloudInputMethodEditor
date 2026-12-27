//! HTTP Digest 认证：收到 401 challenge 后计算摘要并重发一次。

use digest_auth::{AuthContext, HttpMethod};

use crate::http::auth::challenge;
use crate::http::response::Received;
use crate::http::{same_origin, send_once};

/// 发一次 Digest 请求：先不带认证，401 时按第一个能响应的 Digest challenge 重发一次。
pub(crate) async fn send(
    client: &reqwest::Client,
    method: &reqwest::Method,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    username: &str,
    password: &str,
) -> Result<Received, String> {
    let original = reqwest::Url::parse(url).map_err(|error| format!("URL 不合法：{error}"))?;
    let first = send_once(client, method, url, headers, body, None).await?;
    if first.status != 401 || first.error.is_some() {
        return Ok(first);
    }
    // 跨源重定向后的 challenge 不能用凭据回发。
    if !same_origin(&original, &first.url) {
        return Ok(first);
    }
    let mut uri = first.url.path().to_owned();
    if let Some(query) = first.url.query() {
        uri.push('?');
        uri.push_str(query);
    }
    let context = AuthContext::new_with_method(
        username,
        password,
        uri,
        Some(body),
        HttpMethod::from(method.as_str().to_owned()),
    );
    for value in challenge::with_scheme(&first.headers, "digest") {
        let Ok(mut prompt) = digest_auth::parse(&value) else {
            continue;
        };
        let Ok(answer) = prompt.respond(&context) else {
            continue;
        };
        let authorization = answer.to_string();
        return send_once(
            client,
            method,
            first.url.as_str(),
            headers,
            body,
            Some(&authorization),
        )
        .await;
    }
    Ok(first)
}
