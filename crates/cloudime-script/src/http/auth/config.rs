//! 认证配置。

/// 脚本请求可用的认证方式。
/// 凭据只留在请求栈内存里；不实现 `Debug`，避免误把密码 / token 写进日志。
pub(crate) enum Auth {
    /// HTTP Basic（用户名 / 密码）。
    Basic { username: String, password: String },

    /// Bearer token。
    Bearer { token: String },

    /// HTTP Digest（收到 401 challenge 后计算摘要并重发一次）。
    Digest { username: String, password: String },

    /// NTLM（Type1 / Type2 / Type3 握手，同一客户端连接复用）。
    Ntlm {
        username: String,
        password: String,
        domain: String,
        workstation: String,
    },
}
