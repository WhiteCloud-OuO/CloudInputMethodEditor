//! 经管道修改用户自造词时的两类失败。

/// 设置页 / MCP 改自造词的结果：服务没在跑，还是服务明确拒绝了修改。
pub enum UserWordError {
    /// 连不上服务（管道不存在 / 打不开）：调用方自己改文件。
    Unreachable(String),

    /// 服务回了失败（词条不存在、权重不合法等）。
    Rejected(String),
}

impl UserWordError {
    /// 给用户看的原因。
    pub fn message(&self) -> &str {
        match self {
            Self::Unreachable(message) | Self::Rejected(message) => message,
        }
    }
}
