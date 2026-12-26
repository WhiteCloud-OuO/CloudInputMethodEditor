//! 脚本要光标位置（`cloudime.caret()`）时的只读编辑会话：量一次插入点，报给 Server。
//!
//! 与读光标前文的会话一样必须**异步**（沉浸式应用上同步编辑会话会把宿主整个搞崩，见
//! [`super::update`] 文件头）。于是脚本拿到的是**这次按键处理完**的位置，正好是它要摆窗口的那个点。

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::UI::TextServices::{
    ITfContext, ITfEditSession, ITfEditSession_Impl, TF_ES_READ,
};
use windows::core::{Error, Result, implement};

use crate::com::composition::{Shared, position_candidates_now};
use crate::com::edit::anchor::{insertion_rect, measured_candidate};
use crate::com::log::log;
use crate::com::service::SharedClient;

thread_local! {
    /// 已经有一个「补量候选锚点」的异步会话在排队 / 执行；避免轮询每 80ms 堆一个。
    static CANDIDATE_ANCHOR_BUSY: Cell<bool> = const { Cell::new(false) };
}

/// 一次性的只读会话：量插入点，经引擎报给 Server。
#[implement(ITfEditSession)]
pub(crate) struct CaretSession {
    context: ITfContext,
    engine: SharedClient,
}

impl ITfEditSession_Impl for CaretSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        // 从框架的 C++ 调进来：panic 不能越过 FFI。
        let result = catch_unwind(AssertUnwindSafe(|| {
            let rect = insertion_rect(&self.context, ec);
            if let Ok(mut guard) = self.engine.try_borrow_mut()
                && let Some(client) = guard.as_mut()
                && let Err(error) = client.caret(rect)
            {
                log(&format!("上报光标位置失败: {error}"));
            }
        }));
        if result.is_err() {
            log("读光标位置的编辑会话 panic（已兜住）");
            return Err(Error::from(E_FAIL));
        }
        Ok(())
    }
}

/// 请求一个异步只读会话，量一次插入点（只有 Server 的 `want_caret` 时才调）。
pub(crate) fn request_caret_now(context: &ITfContext, client_id: u32, engine: SharedClient) {
    let session = CaretSession {
        context: context.clone(),
        engine,
    };
    if let Err(error) = super::update::request(context, client_id, session.into(), TF_ES_READ) {
        log(&format!("读光标位置的编辑会话没被受理: {error}"));
    }
}

/// 组句里同步量不到插入点（Firefox 的 `GetTextExt` 在按键编辑会话里返回 `TF_E_NOLAYOUT`）时，
/// 由轮询定时器申请一个异步只读会话；等宿主布局完成后量选区末端，再摆候选窗。
#[implement(ITfEditSession)]
pub(crate) struct CandidateAnchorSession {
    context: ITfContext,
    engine: SharedClient,
    shared: Rc<Shared>,
}

impl ITfEditSession_Impl for CandidateAnchorSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let result = catch_unwind(AssertUnwindSafe(|| {
            CANDIDATE_ANCHOR_BUSY.with(|busy| busy.set(false));
            if !self.shared.composing() {
                return;
            }
            let range = self
                .shared
                .composition()
                .and_then(|composition| unsafe { composition.GetRange() }.ok());
            let host = super::host_anchor::immersive_window(&self.context);
            let measured = measured_candidate(&self.context, ec, range.as_ref()).filter(|rect| {
                host.is_none_or(|host| super::host_anchor::inside_host(host, *rect))
            });
            match measured {
                Some(rect) => {
                    position_candidates_now(&self.shared, &self.engine, &self.context, rect);
                    self.shared.set_anchor(Some(rect));
                    self.shared.set_anchor_retry(false);
                    super::anchor::clear_pending_candidate();
                    log(&format!(
                        "候选锚点：异步会话量到可信矩形 l={} t={} r={} b={}",
                        rect.left, rect.top, rect.right, rect.bottom
                    ));
                }
                None => log("候选锚点：异步会话仍量不到可信矩形"),
            }
        }));
        if result.is_err() {
            log("补量候选锚点的编辑会话 panic（已兜住）");
            CANDIDATE_ANCHOR_BUSY.with(|busy| busy.set(false));
            return Err(Error::from(E_FAIL));
        }
        Ok(())
    }
}

/// 申请一次异步候选锚点补量；已有一个在排队时返回 `false`，避免轮询堆会话。
pub(crate) fn request_candidate_anchor_now(
    context: &ITfContext,
    client_id: u32,
    engine: SharedClient,
    shared: Rc<Shared>,
) -> bool {
    if CANDIDATE_ANCHOR_BUSY.with(|busy| busy.replace(true)) {
        return false;
    }
    let session = CandidateAnchorSession {
        context: context.clone(),
        engine,
        shared,
    };
    if let Err(error) = super::update::request(context, client_id, session.into(), TF_ES_READ) {
        CANDIDATE_ANCHOR_BUSY.with(|busy| busy.set(false));
        log(&format!("补量候选锚点的编辑会话没被受理: {error}"));
        return false;
    }
    true
}
