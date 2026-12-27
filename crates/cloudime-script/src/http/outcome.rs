//! 一次 HTTP 请求的结果。

/// 发给 Lua 的传输结果。
pub(crate) struct Outcome {
    /// HTTP 状态码；连都没连上时 `None`。
    pub(crate) status: Option<u16>,

    /// 响应头：名字统一小写，同名多值用 `, ` 连接。
    pub(crate) headers: Vec<(String, String)>,

    /// 原始响应体字节（不按 UTF-8 转换）。
    pub(crate) body: Vec<u8>,

    /// 出错的说明（连不上 / 超时 / 读不出体）；成功时 `None`。
    pub(crate) error: Option<String>,
}

impl Outcome {
    /// 连响应都没拿到时的失败结果。
    pub(crate) fn failed(error: String) -> Self {
        Self {
            status: None,
            headers: Vec::new(),
            body: Vec::new(),
            error: Some(error),
        }
    }
}
