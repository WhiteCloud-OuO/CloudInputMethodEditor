//! 按键转发给 Server 之后要做的事：Server 交互在引擎借用里做完，放掉借用再按这个枚举走编辑会话。

/// Server 对一次按键的回应结果（尚未落到文档）。预检时先算出来，`OnKeyDown` 再落地。
pub(super) struct QueryOutcome {
    pub(super) next: Next,
    pub(super) want_caret: bool,
    pub(super) frame_updated: bool,
}

/// 一次按键转发给 Server 后、放掉引擎借用要做的事。
pub(super) enum Next {
    /// 把上屏文本 / 组句拼音行写进文档。
    Document {
        /// 本次要立即上屏的文本。
        commit: Option<String>,

        /// 组句拼音行；空串表示收组句。
        preedit: String,

        /// 上屏后把光标再挪几个字符（成对补全：负数是停到括号中间，正数是跳过补好的右半边）。
        caret_shift: i16,

        /// 上屏前先删掉光标前这么多个字符（符号映射的两键规则把上一个键的输出换掉）。
        delete_before: u16,

        /// 上屏前先删掉光标后这么多个字符（U 模式 Delete）。
        delete_after: u16,

        /// 这个键吃不吃。
        consumed: bool,

        /// 这一键不需要写文档 / 上报光标（Server 回的帧完全没变、也没上屏或删字）；
        /// 用来让无效按键不触发 `report_caret`，避免候选窗口位置跟着动。
        skip_update: bool,
    },

    /// 转发出错、已断连：放行本键。
    Abort,
}
