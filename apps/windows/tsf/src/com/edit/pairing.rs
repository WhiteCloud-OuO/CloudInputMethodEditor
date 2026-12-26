//! 空对成对符号退格双删：刚补完一对空括号时按下单次退格，核对光标前后正是这一对后
//! 一次补发 `VK_BACK + VK_DELETE`，连补上的右半边一起删掉。
//!
//! 系统自带的记事本这类宿主在没组句时不把 `VK_BACK` 送到 `OnTestKeyDown`，所以由瞬态
//! 退格保留键把这一键引到这里；核对不上（光标挪走了、有选区）就只补发普通退格。
//! 宿主读不到光标后文时只在补完 2 秒内的短窗口里双删，防光标已被鼠标挪走。

use std::mem::ManuallyDrop;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::Duration;

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_BACK, VK_DELETE};
use windows::Win32::UI::TextServices::{
    ITfContext, ITfEditSession, ITfEditSession_Impl, TF_DEFAULT_SELECTION, TF_ES_READ, TF_SELECTION,
};
use windows::core::{Error, Result, implement};

use crate::com::composition::{Shared, inject_edit_keys};
use crate::com::log::log;

use super::transitory::{NextChar, is_transitory, next_char_probe};

/// 宿主读不到光标后文时，补全成对符号后允许空对退格双删的短窗口。
const BLIND_BACKSPACE_TTL: Duration = Duration::from_secs(2);

/// 光标探测结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Probe {
    /// 空选区；`prev` 为 `None` 表示读不到前一个字。
    Empty { prev: Option<char>, next: NextChar },
    /// 有非空选区：原生退格语义，不双删。
    NotEmpty,
    /// 取不到选区或无法确认是否为空。
    Unavailable,
}

/// 探测插入点前后的字符。
fn probe_caret(context: &ITfContext, ec: u32) -> Probe {
    let mut selection = [TF_SELECTION::default()];
    let mut fetched = 0u32;
    if unsafe { context.GetSelection(ec, TF_DEFAULT_SELECTION, &mut selection, &mut fetched) }
        .is_err()
        || fetched == 0
    {
        return Probe::Unavailable;
    }
    let Some(range) = (unsafe { ManuallyDrop::take(&mut selection[0].range) }) else {
        return Probe::Unavailable;
    };
    match unsafe { range.IsEmpty(ec) } {
        Ok(empty) if !empty.as_bool() => return Probe::NotEmpty,
        Ok(_) => {}
        Err(_) => return Probe::Unavailable,
    }
    Probe::Empty {
        prev: probe_prev_char(&range, ec),
        next: if is_transitory(context) {
            next_char_probe()
        } else {
            probe_next_char(&range, ec)
        },
    }
}

/// 探测插入点前的一个字。
fn probe_prev_char(range: &windows::Win32::UI::TextServices::ITfRange, ec: u32) -> Option<char> {
    let probe = unsafe { range.Clone() }.ok()?;
    let mut shifted = 0i32;
    unsafe { probe.ShiftStart(ec, -1, &mut shifted, std::ptr::null()) }.ok()?;
    if shifted != -1 {
        return None;
    }
    let mut buf = [0u16; 1];
    let mut fetched = 0u32;
    unsafe { probe.GetText(ec, 0, &mut buf, &mut fetched) }.ok()?;
    if fetched != 1 {
        return None;
    }
    char::from_u32(u32::from(buf[0]))
}

/// 探测插入点后的一个字。
fn probe_next_char(range: &windows::Win32::UI::TextServices::ITfRange, ec: u32) -> NextChar {
    let probe = match unsafe { range.Clone() } {
        Ok(probe) => probe,
        Err(_) => return NextChar::Unavailable,
    };
    let mut shifted = 0i32;
    if unsafe { probe.ShiftEnd(ec, 1, &mut shifted, std::ptr::null()) }.is_err() {
        return NextChar::Unavailable;
    }
    if shifted != 1 {
        return NextChar::AtEnd;
    }
    let mut buf = [0u16; 1];
    let mut fetched = 0u32;
    if unsafe { probe.GetText(ec, 0, &mut buf, &mut fetched) }.is_err() || fetched != 1 {
        return NextChar::Unavailable;
    }
    char::from_u32(u32::from(buf[0])).map_or(NextChar::Unavailable, NextChar::Char)
}

/// 空对退格双删判定：读到后文时严格核对 `closer` 与前文 `opener`；确认到文档末尾不删；
/// 宿主读不到后文时仅在补完后的短窗口内双删。
fn should_delete_pair_closer(
    recent_left: bool,
    probe: Probe,
    opener: char,
    closer: char,
    within_blind_window: bool,
) -> bool {
    if recent_left {
        return true;
    }
    match probe {
        Probe::NotEmpty => false,
        Probe::Unavailable => within_blind_window,
        Probe::Empty { prev, next } => {
            let prev_matches = prev.is_none_or(|c| c == opener);
            match next {
                NextChar::Char(c) => c == closer && prev_matches,
                NextChar::AtEnd => false,
                NextChar::Unavailable => within_blind_window && prev_matches,
            }
        }
    }
}

/// 一次只读核对会话：决定双删还是按普通退格处理，然后补发按键。
#[implement(ITfEditSession)]
pub(crate) struct PairBackspaceSession {
    context: ITfContext,
    shared: Rc<Shared>,
    opener: char,
    closer: char,
}

impl ITfEditSession_Impl for PairBackspaceSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let result = catch_unwind(AssertUnwindSafe(|| {
            let recent_left = self.shared.take_recent_injected_left();
            let within_blind = self
                .shared
                .take_recent_pair_insert_within(BLIND_BACKSPACE_TTL);
            let probe = probe_caret(&self.context, ec);
            let delete_both = should_delete_pair_closer(
                recent_left,
                probe,
                self.opener,
                self.closer,
                within_blind,
            );
            if delete_both {
                if inject_edit_keys(&self.shared, &[(VK_BACK, false), (VK_DELETE, true)]) {
                    log("空对退格双删：补发退格 + 删除");
                } else {
                    log("空对退格双删：补发退格 + 删除失败");
                }
            } else {
                log("空对退格：光标前后对不上补全的一对，按普通退格处理");
                if !inject_edit_keys(&self.shared, &[(VK_BACK, false)]) {
                    log("空对退格：普通退格也没送进");
                }
            }
        }));
        if result.is_err() {
            log("空对退格编辑会话 panic（已兜住）");
            return Err(Error::from(E_FAIL));
        }
        Ok(())
    }
}

/// 申请只读会话核对并执行一次空对退格。
pub(crate) fn request_pair_backspace(
    context: &ITfContext,
    client_id: u32,
    shared: Rc<Shared>,
    opener: char,
    closer: char,
) -> Result<()> {
    let session = PairBackspaceSession {
        context: context.clone(),
        shared,
        opener,
        closer,
    };
    super::update::request(context, client_id, session.into(), TF_ES_READ)
}

#[cfg(test)]
mod tests {
    use super::{NextChar, Probe, should_delete_pair_closer};
    // `NextChar` 从 `transitory` 导入，测试只关心判定逻辑。

    #[test]
    fn deletes_pair_closer_only_when_matched_or_in_short_blind_window() {
        let empty = |prev, next| Probe::Empty { prev, next };
        assert!(should_delete_pair_closer(
            true,
            empty(Some('（'), NextChar::AtEnd),
            '（',
            '）',
            false
        ));
        assert!(should_delete_pair_closer(
            false,
            empty(Some('（'), NextChar::Char('）')),
            '（',
            '）',
            false
        ));
        assert!(!should_delete_pair_closer(
            false,
            empty(Some('（'), NextChar::Char('字')),
            '（',
            '）',
            true
        ));
        assert!(!should_delete_pair_closer(
            false,
            empty(Some('（'), NextChar::AtEnd),
            '（',
            '）',
            true
        ));
        assert!(should_delete_pair_closer(
            false,
            empty(Some('（'), NextChar::Unavailable),
            '（',
            '）',
            true
        ));
        assert!(!should_delete_pair_closer(
            false,
            empty(Some('（'), NextChar::Unavailable),
            '（',
            '）',
            false
        ));
        assert!(!should_delete_pair_closer(
            false,
            empty(Some('字'), NextChar::Char('）')),
            '（',
            '）',
            false
        ));
        assert!(!should_delete_pair_closer(
            false,
            Probe::NotEmpty,
            '（',
            '）',
            true
        ));
        assert!(should_delete_pair_closer(
            false,
            Probe::Unavailable,
            '（',
            '）',
            true
        ));
        assert!(!should_delete_pair_closer(
            false,
            Probe::Unavailable,
            '（',
            '）',
            false
        ));
    }
}
