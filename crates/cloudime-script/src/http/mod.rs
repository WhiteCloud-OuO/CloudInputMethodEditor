//! 脚本发起的 HTTP：一次性线程里跑（与 `cloudime-update` 同一套 reqwest + 单线程 tokio），
//! 派发线程只做「收结果 → 调回调」—— **请求本身不阻塞输入**。
//!
//! 脚本那边是 `cloudime.http_get` / `cloudime.http_post` / `cloudime.http_request`：
//! 时限都是**必须给**的响应时间限制，超时才回来的结果由 [`super::Runtime::poll_requests`] 直接丢掉。
//! 请求体 / 响应体全程按原始字节透传；Basic / Bearer / Digest / NTLM 认证在这一层处理。

mod auth;
mod outcome;
mod redirect;
mod request;
mod response;
#[cfg(test)]
mod tests;

pub(super) use auth::Auth;
pub(super) use outcome::Outcome;
pub(super) use redirect::Redirect;
pub(super) use request::Request;

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Method};

use crate::http::response::Received;

/// 发一次请求（调用方自己起线程）。`request.timeout` 是脚本给的响应时间限制：
/// 到了还没回来就由 reqwest 掐掉，这里给出 `error`。
pub(super) fn request(request: Request) -> Outcome {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return Outcome::failed(format!("起 tokio 运行时失败：{error}")),
    };
    runtime.block_on(async move { send(request).await })
}

async fn send(request: Request) -> Outcome {
    let Request {
        method,
        url,
        headers,
        body,
        timeout,
        redirect,
        auth,
    } = request;
    let method = match Method::from_bytes(method.as_bytes()) {
        Ok(method) => method,
        Err(error) => return Outcome::failed(format!("HTTP 方法不合法：{error}")),
    };
    let mut builder = Client::builder()
        .timeout(timeout)
        // 脚本自己的请求：只报一个笼统的 UA，没有别的标识
        .user_agent("cloudime-script")
        .redirect(match redirect {
            Redirect::Follow => reqwest::redirect::Policy::default(),
            Redirect::Manual => reqwest::redirect::Policy::none(),
        });
    if matches!(&auth, Some(Auth::Ntlm { .. })) {
        // NTLM 要求同一连接完成握手，固定走 HTTP/1.1 最稳。
        builder = builder.http1_only();
    }
    let client = match builder.build() {
        Ok(client) => client,
        Err(error) => return Outcome::failed(format!("建 HTTP 客户端失败：{error}")),
    };
    let result = match auth {
        None => send_once(&client, &method, &url, &headers, &body, None).await,
        Some(Auth::Basic { username, password }) => {
            let authorization = auth::basic_header(&username, &password);
            send_once(
                &client,
                &method,
                &url,
                &headers,
                &body,
                Some(&authorization),
            )
            .await
        }
        Some(Auth::Bearer { token }) => {
            let authorization = auth::bearer_header(&token);
            send_once(
                &client,
                &method,
                &url,
                &headers,
                &body,
                Some(&authorization),
            )
            .await
        }
        Some(Auth::Digest { username, password }) => {
            auth::digest::send(
                &client, &method, &url, &headers, &body, &username, &password,
            )
            .await
        }
        Some(Auth::Ntlm {
            username,
            password,
            domain,
            workstation,
        }) => {
            auth::ntlm::send(
                &client,
                &method,
                &url,
                &headers,
                &body,
                &username,
                &password,
                &domain,
                &workstation,
            )
            .await
        }
    };
    match result {
        Ok(response) => response.into_outcome(),
        Err(error) => Outcome::failed(error),
    }
}

/// 发一次请求并读完响应体；`authorization` 给了就追加 Authorization 头。
pub(super) async fn send_once(
    client: &Client,
    method: &Method,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    authorization: Option<&str>,
) -> Result<Received, String> {
    let header_map = build_headers(headers)?;
    let mut request = client
        .request(method.clone(), url)
        .headers(header_map)
        .body(body.to_vec());
    if let Some(authorization) = authorization {
        let value = HeaderValue::from_str(authorization)
            .map_err(|_| "认证头不合法（不能包含换行等控制字符）".to_owned())?;
        request = request.header(AUTHORIZATION, value);
    }
    let response = request.send().await.map_err(|error| error.to_string())?;
    Ok(crate::http::response::read(response).await)
}

fn build_headers(headers: &[(String, String)]) -> Result<HeaderMap, String> {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| format!("表头名字不合法：{name}"))?;
        let value = HeaderValue::from_str(value).map_err(|_| format!("表头 {name} 的值不合法"))?;
        map.append(name, value);
    }
    Ok(map)
}

/// 两个 URL 是否同源（scheme / host / port）。
/// 跨源重定向后认证层不能再把凭据送过去。
pub(super) fn same_origin(left: &reqwest::Url, right: &reqwest::Url) -> bool {
    left.scheme() == right.scheme()
        && left.host_str() == right.host_str()
        && left.port_or_known_default() == right.port_or_known_default()
}

/// 方法 token 是否合法。
pub(super) fn check_method(method: &str) -> Result<(), String> {
    Method::from_bytes(method.as_bytes())
        .map(|_| ())
        .map_err(|_| format!("HTTP 方法不合法：{method}"))
}

/// 表头能不能用（名字 / 值不合规时给脚本一条清楚的错，而不是在后台线程里 panic）。
pub(super) fn check_headers(headers: &[(String, String)]) -> Result<(), String> {
    for (name, value) in headers {
        if HeaderName::from_bytes(name.as_bytes()).is_err() {
            return Err(format!("表头名字不合法：{name}"));
        }
        if HeaderValue::from_str(value).is_err() {
            return Err(format!("表头 {name} 的值不合法"));
        }
    }
    Ok(())
}

/// 认证配置自身是否合法（Bearer token 最终要能放进 Authorization 头）。
fn check_auth(auth: &Auth) -> Result<(), String> {
    match auth {
        Auth::Bearer { token } => HeaderValue::from_str(&auth::bearer_header(token))
            .map(|_| ())
            .map_err(|_| "auth.token 不合法（不能包含换行等控制字符）".to_owned()),
        _ => Ok(()),
    }
}

/// 校验通用请求参数；Lua 层先调它，错了当场报 Lua 错而不是等后台线程失败。
pub(super) fn check_request(request: &Request) -> Result<(), String> {
    check_method(&request.method)?;
    check_headers(&request.headers)?;
    if request.auth.is_some()
        && request
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("authorization"))
    {
        return Err("auth 和 headers 里不能同时给 Authorization".to_owned());
    }
    if let Some(auth) = &request.auth {
        check_auth(auth)?;
    }
    Ok(())
}
