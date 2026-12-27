//! HTTP 重定向策略。

/// 脚本请求的重定向策略。
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Redirect {
    /// 跟随重定向（缺省；跨源时 reqwest 会丢掉 Authorization 等敏感头）。
    #[default]
    Follow,

    /// 不跟随重定向，3xx 原样作为结果返回。
    Manual,
}
