//! 通用 HTTP 请求层（同步包装）：用 reqwest + 单线程 tokio，认证支持 Basic / Bearer / Digest / NTLM。

mod auth;

use std::time::Duration;

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Method};

use crate::Auth;

/// 已读完响应体的响应。
pub(crate) struct Received {
    /// HTTP 状态码。
    pub(crate) status: u16,

    /// 最终响应 URL。
    pub(crate) url: reqwest::Url,

    /// 原始响应头。
    pub(crate) headers: HeaderMap,

    /// 原始响应体字节。
    pub(crate) body: Vec<u8>,

    /// 读响应体失败时的说明。
    pub(crate) error: Option<String>,
}

impl Received {
    /// 取一个响应头（大小写不敏感，同名多个值用 `, ` 连接）。
    pub(crate) fn header(&self, name: &str) -> Option<String> {
        let values: Vec<String> = self
            .headers
            .get_all(name)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .map(str::to_owned)
            .collect();
        (!values.is_empty()).then(|| values.join(", "))
    }
}

/// 发一次请求（调用线程自己负责后台线程）。
pub(crate) fn request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout: Duration,
    auth: Option<&Auth>,
) -> Result<Received, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("起 tokio 运行时失败：{error}"))?;
    runtime.block_on(async move { send(method, url, headers, body, timeout, auth).await })
}

async fn send(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout: Duration,
    auth: Option<&Auth>,
) -> Result<Received, String> {
    let method = Method::from_bytes(method.as_bytes())
        .map_err(|error| format!("HTTP 方法不合法：{error}"))?;
    let mut builder = Client::builder()
        .timeout(timeout)
        .user_agent("cloudime-settings")
        .redirect(reqwest::redirect::Policy::none());
    if matches!(auth, Some(Auth::Ntlm { .. })) {
        builder = builder.http1_only();
    }
    let client = builder
        .build()
        .map_err(|error| format!("建 HTTP 客户端失败：{error}"))?;
    match auth {
        None => send_once(&client, &method, url, headers, body, None).await,
        Some(Auth::Basic { username, password }) => {
            let authorization = auth::basic_header(username, password);
            send_once(&client, &method, url, headers, body, Some(&authorization)).await
        }
        Some(Auth::Bearer { token }) => {
            let authorization = auth::bearer_header(token);
            send_once(&client, &method, url, headers, body, Some(&authorization)).await
        }
        Some(Auth::Digest { username, password }) => {
            auth::digest::send(&client, &method, url, headers, body, username, password).await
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
                url,
                headers,
                body,
                username,
                password,
                domain,
                workstation,
            )
            .await
        }
    }
}

pub(crate) async fn send_once(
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
    let status = response.status().as_u16();
    let final_url = response.url().clone();
    let response_headers = response.headers().clone();
    match response.bytes().await {
        Ok(body) => Ok(Received {
            status,
            url: final_url,
            headers: response_headers,
            body: body.to_vec(),
            error: None,
        }),
        Err(error) => Ok(Received {
            status,
            url: final_url,
            headers: response_headers,
            body: Vec::new(),
            error: Some(format!("读响应体失败：{error}")),
        }),
    }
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

pub(crate) fn same_origin(left: &reqwest::Url, right: &reqwest::Url) -> bool {
    left.scheme() == right.scheme()
        && left.host_str() == right.host_str()
        && left.port_or_known_default() == right.port_or_known_default()
}
