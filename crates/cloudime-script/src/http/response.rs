//! 把 reqwest 响应读成传输层结果。

use std::collections::BTreeMap;

use reqwest::header::HeaderMap;

use super::Outcome;

/// 已经读完响应体的响应（认证握手还要看状态码、URL 与响应头）。
pub(crate) struct Received {
    /// HTTP 状态码。
    pub(crate) status: u16,

    /// 最终响应 URL（跟随重定向后是最后一跳）。
    pub(crate) url: reqwest::Url,

    /// 原始响应头。
    pub(crate) headers: HeaderMap,

    /// 原始响应体字节；读体失败时为空。
    pub(crate) body: Vec<u8>,

    /// 读响应体失败时的说明。
    pub(crate) error: Option<String>,
}

/// 读完一个 `reqwest::Response`（必须把体读完，连接才会回到连接池复用）。
pub(crate) async fn read(response: reqwest::Response) -> Received {
    let status = response.status().as_u16();
    let url = response.url().clone();
    let headers = response.headers().clone();
    match response.bytes().await {
        Ok(body) => Received {
            status,
            url,
            headers,
            body: body.to_vec(),
            error: None,
        },
        Err(error) => Received {
            status,
            url,
            headers,
            body: Vec::new(),
            error: Some(format!("读响应体失败：{error}")),
        },
    }
}

impl Received {
    /// 响应头转成「小写名字 → 值」列表；同名多值按 HTTP 语义用 `, ` 连接。
    fn header_list(&self) -> Vec<(String, String)> {
        let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for name in self.headers.keys() {
            let values = self
                .headers
                .get_all(name)
                .iter()
                .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
                .collect::<Vec<_>>();
            grouped.insert(name.as_str().to_ascii_lowercase(), values);
        }
        grouped
            .into_iter()
            .map(|(name, values)| (name, values.join(", ")))
            .collect()
    }

    /// 转成发给 Lua 的结果。
    pub(crate) fn into_outcome(self) -> Outcome {
        let headers = self.header_list();
        Outcome {
            status: Some(self.status),
            headers,
            body: self.body,
            error: self.error,
        }
    }
}
