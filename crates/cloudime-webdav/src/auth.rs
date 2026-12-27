//! WebDAV 认证配置。
//!
//! 凭据只留在调用栈内存里；不实现 `Debug`，避免误把密码 / token 写进日志。

use crate::error::Error;

/// 认证方式。
pub enum Auth {
    /// HTTP Basic（用户名 / 密码）。
    Basic {
        /// 用户名。
        username: String,
        /// 密码。
        password: String,
    },

    /// Bearer Token。
    Bearer {
        /// Token。
        token: String,
    },

    /// HTTP Digest（收到 401 challenge 后计算摘要并重发一次）。
    Digest {
        /// 用户名。
        username: String,
        /// 密码。
        password: String,
    },

    /// NTLMv2（Type1 / Type2 / Type3 握手，同一客户端连接复用）。
    Ntlm {
        /// 用户名。
        username: String,
        /// 密码。
        password: String,
        /// 域（可空）。
        domain: String,
        /// 工作站名（可空）。
        workstation: String,
    },
}

impl Auth {
    pub(crate) fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Basic { username, password } | Self::Digest { username, password } => {
                if username.is_empty() {
                    return Err(Error::invalid("Basic / Digest 认证需要用户名"));
                }
                if password.is_empty() {
                    return Err(Error::invalid("Basic / Digest 认证需要密码"));
                }
            }
            Self::Bearer { token } => {
                if token.is_empty() {
                    return Err(Error::invalid("Bearer 认证需要 Token"));
                }
            }
            Self::Ntlm {
                username, password, ..
            } => {
                if username.is_empty() {
                    return Err(Error::invalid("NTLM 认证需要用户名"));
                }
                if password.is_empty() {
                    return Err(Error::invalid("NTLM 认证需要密码"));
                }
            }
        }
        Ok(())
    }
}
