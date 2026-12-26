//! 编辑会话：TSF 不允许直接改文档，要经 `RequestEditSession` 申请、在回调里拿着 edit cookie 读写。
//! 写组句 / 上屏在 [`update`]，读光标前文与输入框私密判定（本地整句模型 / 密码框）在 [`surrounding`]，
//! 候选窗口的定位锚点在 [`anchor`]，系统界面宿主里的锚点在 [`host_anchor`]。

mod anchor;
mod caret;
mod host_anchor;
mod imm32;
mod pairing;
mod surrounding;
mod transitory;
mod update;

pub(crate) use self::anchor::{
    candidate_anchor, clear_pending_candidate, measured_candidate, pending_candidate,
    retry_pending_candidate, view_window,
};
pub(crate) use self::caret::{request_candidate_anchor_now, request_caret_now};
pub(crate) use self::host_anchor::{immersive_window, inside_host};
pub(crate) use self::imm32::{composition_ended, composition_started};
pub(crate) use self::pairing::request_pair_backspace;
pub(crate) use self::surrounding::{InputContext, input_context, request_surrounding_now};
pub(crate) use self::update::request_update;
