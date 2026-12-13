//! 索引 / 下载 / 安装为什么没成。

/// 释义表下载与安装错误。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("网络请求失败：{0}")]
    Http(#[from] reqwest::Error),

    #[error("索引不是合法 JSON：{0}")]
    Json(#[from] serde_json::Error),

    #[error("{0}")]
    Invalid(String),

    #[error("读写文件失败：{0}")]
    Io(#[from] std::io::Error),

    #[error("{0}")]
    Checksum(String),

    #[error("下载已取消")]
    Cancelled,
}
