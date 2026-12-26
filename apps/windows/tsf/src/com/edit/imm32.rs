//! IMM32→TSF 兼容层（CUAS）宿主的专项适配：宿主默认位置指纹、`CANDIDATEFORM` 探测与
//! `IMN_OPENCANDIDATE` / `IMN_CLOSECANDIDATE` 补发。
//!
//! 传统程序经 CUAS 接到 TSF 时，Java AWT / 部分自绘宿主只通过 `ImmSetCandidateWindow` 报位置，
//! 且要收到 `IMN_OPENCANDIDATE` 才会回写；TSF 的 `GetTextExt` 往往三次都返回同一个退化矩形。
//! 这里先识别这种指纹，再采信宿主经 IMM32 给的位置，并只在已证实的线程补发通知。

use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::Ime::{
    CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_EXCLUDE, CFS_POINT, COMPOSITIONFORM, IMN_CLOSECANDIDATE,
    IMN_OPENCANDIDATE, ImmGetCandidateWindow, ImmGetCompositionWindow, ImmGetContext,
    ImmReleaseContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::TextServices::ITfContext;
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, PostMessageW, WM_IME_NOTIFY};

use super::anchor::to_physical;
use crate::com::log;

/// 宿主未排版时用来补行高的基准高度；按宿主窗口 DPI 换算。
const DEFAULT_CARET_HEIGHT: i32 = 20;

/// 两个矩形四个角全同。别用 `EqualRect`（它把任意两个空矩形判成相等，指纹会失效）。
pub(crate) fn same_rect(a: RECT, b: RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

/// 这一帧是不是宿主在说「本 context 没有插入点可报」：选区、组合起点、组合整体三者全同且高为 0。
pub(crate) fn is_host_default_position(
    caret: RECT,
    has_comp_start: bool,
    comp_start: RECT,
    has_comp_rect: bool,
    comp_rect: RECT,
) -> bool {
    caret.bottom <= caret.top
        && has_comp_start
        && has_comp_rect
        && same_rect(caret, comp_start)
        && same_rect(caret, comp_rect)
}

/// 这一帧是不是宿主确实在排版：选区有高度，组合矩形有宽有高、与选区不同且覆盖选区。
pub(crate) fn shows_laid_out_composition(
    caret_ok: bool,
    caret: RECT,
    has_comp_rect: bool,
    comp_rect: RECT,
) -> bool {
    caret_ok
        && caret.bottom > caret.top
        && has_comp_rect
        && comp_rect.right > comp_rect.left
        && comp_rect.bottom > comp_rect.top
        && !same_rect(caret, comp_rect)
        && caret.left >= comp_rect.left
        && caret.left <= comp_rect.right
        && caret.top < comp_rect.bottom
        && caret.bottom > comp_rect.top
}

/// `CANDIDATEFORM::dwStyle` 说的是不是「候选窗该放在 `ptCurrentPos`」。
pub(crate) fn is_candidate_form_positioned(style: u32) -> bool {
    style == CFS_POINT || style == CFS_CANDIDATEPOS || style == CFS_EXCLUDE
}

/// 宿主经 IMM32 设的候选窗落点能否当锚点采信：只在默认位置指纹命中时考虑，且失败关闭。
pub(crate) fn accept_candidate_form_point(
    host_says_no_caret: bool,
    got_form: bool,
    style: u32,
    x: i32,
    y: i32,
    screen_ext: Option<RECT>,
) -> bool {
    let Some(ext) = screen_ext else {
        return false;
    };
    host_says_no_caret
        && got_form
        && is_candidate_form_positioned(style)
        && x >= ext.left
        && x <= ext.right
        && y >= ext.top
        && y <= ext.bottom
}

/// 二级降级（拿组合整体矩形当锚点）能不能走。
pub(crate) fn allow_composition_rect_fallback(
    host_default_pos: bool,
    has_screen_ext: bool,
    has_comp_rect: bool,
    comp_rect_width: i32,
    comp_rect_inside_screen_ext: bool,
) -> bool {
    !host_default_pos
        && has_screen_ext
        && has_comp_rect
        && comp_rect_width > 0
        && comp_rect_inside_screen_ext
}

/// 按宿主视角的 DPI 估算行高；96 DPI 为 20 像素。
pub(crate) fn host_default_caret_height(dpi: u32) -> i32 {
    let dpi = if dpi == 0 { 96 } else { dpi };
    i32::try_from((i64::from(DEFAULT_CARET_HEIGHT) * i64::from(dpi) + 48) / 96)
        .unwrap_or(DEFAULT_CARET_HEIGHT)
}

/// 组合整体矩形高度为 0 时补行高；显示区下沿更近时用下沿截断，保证高度为正。
pub(crate) fn fill_missing_rect_height(
    rect: &mut RECT,
    line_height: i32,
    screen_ext: Option<RECT>,
) {
    if rect.bottom > rect.top {
        return;
    }
    let line_height = line_height.max(1);
    let mut bottom = rect.top.saturating_add(line_height);
    if let Some(ext) = screen_ext
        && ext.bottom > rect.top
        && ext.bottom < bottom
    {
        bottom = ext.bottom;
    }
    rect.bottom = bottom;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImmNudge {
    None,
    Open,
    OpenThenClose,
    Close,
}

/// 线程级 IMM32 状态机：只在已证实为「TSF 报不出插入点」的线程补发通知。
#[derive(Debug, Default)]
struct ImmThreadState {
    open_candidate_host: bool,
    gui_caret_unreliable: bool,
}

impl ImmThreadState {
    fn note_host_default_position(&mut self) -> ImmNudge {
        self.gui_caret_unreliable = true;
        if self.open_candidate_host {
            ImmNudge::None
        } else {
            self.open_candidate_host = true;
            ImmNudge::Open
        }
    }

    fn note_laid_out_composition(&mut self) -> ImmNudge {
        if self.open_candidate_host {
            self.open_candidate_host = false;
            ImmNudge::Close
        } else {
            ImmNudge::None
        }
    }

    fn composition_started(&self) -> ImmNudge {
        if self.open_candidate_host {
            ImmNudge::Open
        } else {
            ImmNudge::None
        }
    }

    fn composition_ended(&self) -> ImmNudge {
        if self.open_candidate_host {
            ImmNudge::OpenThenClose
        } else {
            ImmNudge::None
        }
    }
}

thread_local! {
    /// 每个 TSF 线程（窗口 / 输入框共享）一份；`Deactivate` 时进程退出线程自然清掉。
    static STATE: RefCell<ImmThreadState> = RefCell::new(ImmThreadState::default());
}

/// 观测到宿主默认位置指纹：首次置位并立刻补发 OPEN，让当前这次组合也能拿到位置。
pub(crate) fn note_host_default_position(context: &ITfContext) {
    let nudge = STATE.with(|state| state.borrow_mut().note_host_default_position());
    if nudge == ImmNudge::Open {
        log::log(
            "本线程判定为 IMM32 宿主（TSF 报不出插入点），此后每次组合起止补发 IMN_OPENCANDIDATE",
        );
        post_nudge(context, nudge, "首次识别");
    }
}

/// 观测到正常排版的组合矩形：解除判定，补一条 CLOSE 配对，并继续认为 GUI caret 不可信。
pub(crate) fn note_laid_out_composition(context: &ITfContext) {
    let nudge = STATE.with(|state| state.borrow_mut().note_laid_out_composition());
    if nudge != ImmNudge::None {
        log::log("本线程出现正常排版的组合矩形，解除 IMM32 宿主判定");
        post_nudge(context, nudge, "正常排版组合矩形");
    }
}

/// 组合开始时调用：已证实的宿主才补发。
pub(crate) fn composition_started(context: &ITfContext) {
    let nudge = STATE.with(|state| state.borrow().composition_started());
    if nudge != ImmNudge::None {
        post_nudge(context, nudge, "组合开始");
    }
}

/// 组合结束 / 上屏时调用：让宿主按上屏后的光标刷新 `CANDIDATEFORM`，并紧跟 CLOSE 配对。
pub(crate) fn composition_ended(context: &ITfContext) {
    let nudge = STATE.with(|state| state.borrow().composition_ended());
    if nudge != ImmNudge::None {
        post_nudge(context, nudge, "组合结束/上屏");
    }
}

/// 出现过宿主默认位置指纹的线程，系统 GUI caret 不可信（Java 恒在窗口客户区原点）。
pub(crate) fn gui_caret_unreliable() -> bool {
    STATE.with(|state| state.borrow().gui_caret_unreliable)
}

fn focus_window(context: &ITfContext) -> Option<HWND> {
    let focus = unsafe { GetFocus() };
    if !focus.is_invalid() {
        return Some(focus);
    }
    unsafe { context.GetActiveView().ok()?.GetWnd().ok() }.filter(|hwnd| !hwnd.is_invalid())
}

fn post_nudge(context: &ITfContext, nudge: ImmNudge, reason: &str) {
    let Some(hwnd) = focus_window(context) else {
        log::log(&format!("IMN 补发（{reason}）没有焦点窗口，跳过"));
        return;
    };
    let open = matches!(nudge, ImmNudge::Open | ImmNudge::OpenThenClose);
    let close = matches!(nudge, ImmNudge::Close | ImmNudge::OpenThenClose);
    let mut posted_open = false;
    let mut posted_close = false;
    if open {
        posted_open = unsafe {
            PostMessageW(
                Some(hwnd),
                WM_IME_NOTIFY,
                WPARAM(IMN_OPENCANDIDATE as usize),
                LPARAM(1),
            )
        }
        .is_ok();
    }
    if close {
        posted_close = unsafe {
            PostMessageW(
                Some(hwnd),
                WM_IME_NOTIFY,
                WPARAM(IMN_CLOSECANDIDATE as usize),
                LPARAM(1),
            )
        }
        .is_ok();
    }
    log::log(&format!(
        "IMN 补发（{reason}）hwnd={:#x} open={posted_open} close={posted_close}",
        hwnd.0 as isize
    ));
}

/// 采信宿主经 IMM32 `CANDIDATEFORM` 报的候选窗落点；失败返回 `None`。
pub(crate) fn candidate_form_rect(
    context: &ITfContext,
    host_says_no_caret: bool,
    view_window: Option<HWND>,
) -> Option<RECT> {
    let hwnd = view_window.filter(|hwnd| !hwnd.is_invalid())?;
    let view = unsafe { context.GetActiveView() }.ok()?;
    let screen_ext = unsafe { view.GetScreenExt() }
        .ok()
        .filter(|rect| rect.right > rect.left && rect.bottom > rect.top);
    let himc = unsafe { ImmGetContext(hwnd) };
    if himc.is_invalid() {
        if host_says_no_caret {
            log::log(&format!(
                "候选锚点：IMM32 probe hwnd={:#x} 无 IMC（宿主未开 IMM32 上下文）",
                hwnd.0 as isize
            ));
        }
        return None;
    }
    let mut candidate = CANDIDATEFORM {
        dwIndex: 0,
        dwStyle: 0,
        ptCurrentPos: POINT::default(),
        rcArea: RECT::default(),
    };
    let mut composition = COMPOSITIONFORM::default();
    let got_candidate = unsafe { ImmGetCandidateWindow(himc, 0, &mut candidate) }.as_bool();
    let got_composition = unsafe { ImmGetCompositionWindow(himc, &mut composition) }.as_bool();
    let _ = unsafe { ImmReleaseContext(hwnd, himc) };

    let mut candidate_screen = candidate.ptCurrentPos;
    let mut composition_screen = composition.ptCurrentPos;
    let _ = unsafe { ClientToScreen(hwnd, &mut candidate_screen) };
    let _ = unsafe { ClientToScreen(hwnd, &mut composition_screen) };
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let mut candidate_root = candidate.ptCurrentPos;
    if !root.is_invalid() {
        let _ = unsafe { ClientToScreen(root, &mut candidate_root) };
    }
    if host_says_no_caret {
        log::log(&format!(
            "候选锚点：IMM32 probe hwnd={:#x} root={:#x} cand={got_candidate} style={:#010X} client=({},{}) screen=({},{}) viaRoot=({},{}) area=({},{},{},{}) | comp={got_composition} style={:#010X} client=({},{}) screen=({},{})",
            hwnd.0 as isize,
            root.0 as isize,
            candidate.dwStyle,
            candidate.ptCurrentPos.x,
            candidate.ptCurrentPos.y,
            candidate_screen.x,
            candidate_screen.y,
            candidate_root.x,
            candidate_root.y,
            candidate.rcArea.left,
            candidate.rcArea.top,
            candidate.rcArea.right,
            candidate.rcArea.bottom,
            composition.dwStyle,
            composition.ptCurrentPos.x,
            composition.ptCurrentPos.y,
            composition_screen.x,
            composition_screen.y,
        ));
    }
    if !accept_candidate_form_point(
        host_says_no_caret,
        got_candidate,
        candidate.dwStyle,
        candidate_screen.x,
        candidate_screen.y,
        screen_ext,
    ) {
        return None;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let height = host_default_caret_height(dpi);
    let raw = RECT {
        left: candidate_screen.x,
        top: candidate_screen.y.saturating_sub(height),
        right: candidate_screen.x.saturating_add(1),
        bottom: candidate_screen.y,
    };
    let physical = to_physical(raw, Some(hwnd));
    log::log(&format!(
        "候选锚点：PLACE 来源=IMM32 CANDIDATEFORM l={} t={} r={} b={}",
        physical.left, physical.top, physical.right, physical.bottom
    ));
    Some(physical)
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::RECT;

    use super::{
        ImmNudge, ImmThreadState, accept_candidate_form_point, allow_composition_rect_fallback,
        fill_missing_rect_height, host_default_caret_height, is_candidate_form_positioned,
        is_host_default_position, same_rect, shows_laid_out_composition,
    };
    use windows::Win32::UI::Input::Ime::{
        CFS_CANDIDATEPOS, CFS_DEFAULT, CFS_EXCLUDE, CFS_POINT, CFS_RECT,
    };

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn host_default_position_requires_three_identical_zero_height_rects() {
        let corner = rect(1919, 1039, 1920, 1039);
        assert!(is_host_default_position(corner, true, corner, true, corner));
        let tall = rect(1919, 1020, 1920, 1039);
        assert!(!is_host_default_position(tall, true, tall, true, tall));
        assert!(!is_host_default_position(
            corner,
            true,
            rect(473, 189, 473, 217),
            true,
            corner
        ));
        assert!(!is_host_default_position(
            corner, false, corner, true, corner
        ));
        assert!(!is_host_default_position(
            corner, true, corner, false, corner
        ));
        assert!(!same_rect(rect(0, 0, 0, 0), rect(1, 0, 1, 0)));
    }

    #[test]
    fn laid_out_composition_is_recognized() {
        let caret = rect(100, 100, 102, 120);
        let comp = rect(100, 100, 180, 120);
        assert!(shows_laid_out_composition(true, caret, true, comp));
        assert!(!shows_laid_out_composition(false, caret, true, comp));
        assert!(!shows_laid_out_composition(true, caret, false, comp));
        assert!(!shows_laid_out_composition(
            true,
            caret,
            true,
            rect(100, 100, 100, 120)
        ));
        assert!(!shows_laid_out_composition(true, caret, true, caret));
        assert!(!shows_laid_out_composition(
            true,
            rect(200, 100, 202, 120),
            true,
            comp
        ));
    }

    #[test]
    fn candidate_form_accepts_only_positioned_styles_inside_screen_ext() {
        let ext = Some(rect(0, 0, 1920, 1080));
        for style in [CFS_POINT, CFS_CANDIDATEPOS, CFS_EXCLUDE] {
            assert!(is_candidate_form_positioned(style));
            assert!(accept_candidate_form_point(
                true, true, style, 100, 200, ext
            ));
        }
        assert!(!is_candidate_form_positioned(CFS_DEFAULT));
        assert!(!is_candidate_form_positioned(CFS_RECT));
        assert!(accept_candidate_form_point(
            true, true, CFS_POINT, 1920, 1080, ext
        ));
        assert!(!accept_candidate_form_point(
            false, true, CFS_POINT, 100, 200, ext
        ));
        assert!(!accept_candidate_form_point(
            true, false, CFS_POINT, 100, 200, ext
        ));
        assert!(!accept_candidate_form_point(
            true, true, CFS_POINT, -1, 200, ext
        ));
        assert!(!accept_candidate_form_point(
            true, true, CFS_POINT, 100, 1081, ext
        ));
        assert!(!accept_candidate_form_point(
            true, true, CFS_POINT, 100, 200, None
        ));
    }

    #[test]
    fn composition_rect_fallback_requires_screen_ext_width_and_not_default_pos() {
        assert!(allow_composition_rect_fallback(false, true, true, 80, true));
        assert!(!allow_composition_rect_fallback(true, true, true, 80, true));
        assert!(!allow_composition_rect_fallback(
            false, false, true, 80, true
        ));
        assert!(!allow_composition_rect_fallback(
            false, true, false, 80, true
        ));
        assert!(!allow_composition_rect_fallback(false, true, true, 0, true));
        assert!(!allow_composition_rect_fallback(
            false, true, true, 80, false
        ));
    }

    #[test]
    fn missing_height_uses_dpi_line_height_and_screen_bottom() {
        assert_eq!(host_default_caret_height(0), 20);
        assert_eq!(host_default_caret_height(96), 20);
        assert_eq!(host_default_caret_height(144), 30);
        assert_eq!(host_default_caret_height(192), 40);

        let mut synthesized = rect(100, 100, 300, 100);
        fill_missing_rect_height(&mut synthesized, 20, Some(rect(0, 0, 1920, 1080)));
        assert_eq!(synthesized.bottom, 120);

        let mut near_bottom = rect(100, 1075, 300, 1075);
        fill_missing_rect_height(&mut near_bottom, 20, Some(rect(0, 0, 1920, 1080)));
        assert_eq!(near_bottom.bottom, 1080);

        let mut existing = rect(100, 100, 300, 130);
        fill_missing_rect_height(&mut existing, 20, None);
        assert_eq!(existing.bottom, 130);
    }

    #[test]
    fn imm_state_machine_pairs_open_and_close_and_handles_layout_recovery() {
        let mut state = ImmThreadState::default();
        assert_eq!(state.composition_started(), ImmNudge::None);
        assert_eq!(state.note_host_default_position(), ImmNudge::Open);
        assert!(state.gui_caret_unreliable);
        assert_eq!(state.note_host_default_position(), ImmNudge::None);
        assert_eq!(state.composition_started(), ImmNudge::Open);
        assert_eq!(state.composition_ended(), ImmNudge::OpenThenClose);
        assert_eq!(state.note_laid_out_composition(), ImmNudge::Close);
        assert_eq!(state.note_laid_out_composition(), ImmNudge::None);
        assert!(
            state.gui_caret_unreliable,
            "GUI caret 不可信标记保留到激活结束"
        );
        assert_eq!(state.composition_started(), ImmNudge::None);
        assert_eq!(state.composition_ended(), ImmNudge::None);
    }

    #[test]
    fn imm_state_is_per_thread() {
        use super::STATE;

        STATE.with(|state| {
            let mut state = state.borrow_mut();
            *state = ImmThreadState::default();
            assert_eq!(state.note_host_default_position(), ImmNudge::Open);
        });
        let other = std::thread::spawn(|| {
            STATE.with(|state| {
                let state = state.borrow();
                (state.open_candidate_host, state.gui_caret_unreliable)
            })
        })
        .join()
        .unwrap();
        assert_eq!(other, (false, false));
    }
}
