//! 候选窗口的定位锚点：组句范围 / 选区在屏幕上的矩形；拿不到时按 TSF 组合矩形、IMM32 CANDIDATEFORM、
//! Win32 光标逐级降级，再找系统 IME 小窗、沿用同窗口上次的位置，最后才退到鼠标。

use std::cell::Cell;
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, LogicalToPhysicalPointForPerMonitorDPI};
use windows::Win32::UI::TextServices::{
    ITfContext, ITfRange, TF_ANCHOR_END, TF_ANCHOR_START, TF_DEFAULT_SELECTION, TF_SELECTION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GUITHREADINFO, GetClassNameW, GetCursorPos, GetGUIThreadInfo, GetWindowRect,
    GetWindowThreadProcessId, IsChild, IsWindowVisible,
};
use windows::core::BOOL;

use cloudime_platform::protocol::ScreenRect;

use super::imm32;
use crate::com::log;

thread_local! {
    /// 同一窗口上一次量到的有效光标矩形。
    ///
    /// 游戏这类宿主在每段组合的**第一个键**会报 1×0 的假矩形（Civ VI 报的是屏幕右下角），
    /// 第二个键起才给得出真实位置。这时沿用同一窗口上次的有效位置，比退回鼠标稳：
    /// 鼠标在全屏游戏里常被锁在屏幕中央或根本不代表输入位置。
    /// 按进程隔离（DLL 在每个宿主进程里各有一份），换了窗口或放久了就作废。
    static LAST_VALID: Cell<Option<(HWND, RECT, Instant)>> = const { Cell::new(None) };

    /// 这一段组合正在等系统 IME 小窗出现；期间先不报位置，免得候选窗先闪到鼠标处。
    static WAITING_CICERO: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// 上次有效锚点的有效期：超过它就不再复用，免得切到同一窗口的另一个输入框时还摆在旧位置。
const LAST_VALID_TTL: Duration = Duration::from_secs(10);

/// 等系统 IME 小窗出现的最长时间；超过就退回鼠标。Civ VI 实测小窗在首键后约 250ms 出现。
const WAIT_CICERO: Duration = Duration::from_millis(500);

/// `range` 的屏幕矩形，拿不到（有些应用给全零 / 空矩形）时先用同窗口上次的有效位置，最后才退回鼠标。
pub(crate) fn anchor_rect(context: &ITfContext, ec: u32, range: &ITfRange) -> ScreenRect {
    match range_rect(context, ec, range) {
        Some(rect) => {
            remember(context, rect);
            to_screen(rect)
        }
        None => to_screen(fallback_rect(context)),
    }
}

/// 候选锚点结果：`retry` 表示本拍没量到可信矩形、用的是回退位置，需要轮询隔拍补量。
pub(crate) struct CandidateAnchor {
    /// 本拍可用的锚点；`None` = 仍在等系统 IME 小窗，先不报位置。
    pub rect: Option<ScreenRect>,

    /// 是否要在下一拍开只读会话补量可信矩形。
    pub retry: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnchorSource {
    Composition,
    Caret,
    CompositionStart,
    CompositionRect,
    ImmCandidateForm,
    GuiCaret,
}

impl AnchorSource {
    fn label(self) -> &'static str {
        match self {
            Self::Composition => "组句范围",
            Self::Caret => "选区插入点",
            Self::CompositionStart => "组合起点",
            Self::CompositionRect => "组合整体矩形",
            Self::ImmCandidateForm => "IMM32 CANDIDATEFORM",
            Self::GuiCaret => "Win32 光标",
        }
    }
}

fn log_source(source: AnchorSource, rect: RECT) {
    log::log(&format!(
        "候选锚点：来源={} l={} t={} r={} b={}",
        source.label(),
        rect.left,
        rect.top,
        rect.right,
        rect.bottom
    ));
}

/// 一次编辑会话里从 TSF 取到的原始矩形（物理像素，尚未降级改写）。
struct RawProbe {
    caret: Option<RECT>,
    comp_start: Option<RECT>,
    comp_rect: Option<RECT>,
    comp_rect_error: Option<windows::core::Error>,
}

fn raw_text_ext(context: &ITfContext, ec: u32, range: &ITfRange) -> windows::core::Result<RECT> {
    let view = unsafe { context.GetActiveView() }?;
    let mut rect = RECT::default();
    let mut clipped = BOOL(0);
    unsafe { view.GetTextExt(ec, range, &mut rect, &mut clipped)? };
    Ok(to_physical(rect, unsafe { view.GetWnd().ok() }))
}

fn raw_caret_rect(context: &ITfContext, ec: u32) -> Option<RECT> {
    let range = selection_range(context, ec)?;
    unsafe { range.Collapse(ec, TF_ANCHOR_END) }.ok()?;
    raw_text_ext(context, ec, &range).ok()
}

fn probe_tsf(context: &ITfContext, ec: u32, range: Option<&ITfRange>) -> RawProbe {
    let caret = raw_caret_rect(context, ec);
    let (comp_start, comp_rect, comp_rect_error) = match range {
        Some(range) => {
            let comp_start = unsafe { range.Clone() }.ok().and_then(|start| {
                unsafe { start.Collapse(ec, TF_ANCHOR_START) }.ok()?;
                raw_text_ext(context, ec, &start).ok()
            });
            match raw_text_ext(context, ec, range) {
                Ok(rect) => (comp_start, Some(rect), None),
                Err(error) => (comp_start, None, Some(error)),
            }
        }
        None => (None, None, None),
    };
    RawProbe {
        caret,
        comp_start,
        comp_rect,
        comp_rect_error,
    }
}

fn view_screen_ext(context: &ITfContext) -> Option<RECT> {
    let view = unsafe { context.GetActiveView() }.ok()?;
    let rect = unsafe { view.GetScreenExt() }.ok()?;
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return None;
    }
    Some(to_physical(rect, unsafe { view.GetWnd().ok() }))
}

fn point_inside(x: i32, y: i32, rect: RECT) -> bool {
    x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom
}

/// 量候选锚点并返回来源；量不到返回 `None`（由调用方的回退链接手）。
fn measure_candidate_source(
    context: &ITfContext,
    ec: u32,
    range: Option<&ITfRange>,
) -> Option<(RECT, AnchorSource)> {
    let probe = probe_tsf(context, ec, range);
    let has_comp_start = probe.comp_start.is_some();
    let has_comp_rect = probe.comp_rect.is_some();
    let comp_start_rect = probe.comp_start.unwrap_or_default();
    let comp_rect_rect = probe.comp_rect.unwrap_or_default();
    let host_default_pos = probe.caret.is_some_and(|caret| {
        imm32::is_host_default_position(
            caret,
            has_comp_start,
            comp_start_rect,
            has_comp_rect,
            comp_rect_rect,
        )
    });
    if host_default_pos {
        imm32::note_host_default_position(context);
    } else if imm32::shows_laid_out_composition(
        probe.caret.is_some(),
        probe.caret.unwrap_or_default(),
        has_comp_rect,
        comp_rect_rect,
    ) {
        imm32::note_laid_out_composition(context);
    }

    let screen_ext = view_screen_ext(context);
    let caret_unusable = probe.caret.is_none_or(|rect| rect.bottom <= rect.top);
    let mut chosen: Option<(RECT, AnchorSource)> = None;

    // 主路径：组句整体矩形 → 选区插入点（原有 TSF 行为）。
    if range.is_some() {
        if let Some(rect) = probe.comp_rect.filter(|rect| has_layout(*rect)) {
            chosen = Some((rect, AnchorSource::Composition));
        } else {
            if let Some(error) = probe.comp_rect_error {
                if error.code().0 == TS_E_NOLAYOUT {
                    log::log("候选锚点：GetTextExt 返回 TS_E_NOLAYOUT，布局未算完");
                } else {
                    log::log(&format!("候选锚点：GetTextExt 失败：{error}"));
                }
            } else if let Some(rect) = probe.comp_rect {
                log::log(&format!(
                    "候选锚点：GetTextExt 给的是无效矩形 l={} t={} r={} b={}",
                    rect.left, rect.top, rect.right, rect.bottom
                ));
            }
            if let Some(rect) = probe.caret.filter(|rect| has_layout(*rect)) {
                log::log("候选锚点：组句范围量不到，改用选区插入点");
                chosen = Some((rect, AnchorSource::Caret));
            }
        }
    } else if let Some(rect) = probe.caret.filter(|rect| has_layout(*rect)) {
        chosen = Some((rect, AnchorSource::Caret));
    }

    // 一级降级：caret 无效而组合起点有效时，用组合起点当锚点。
    if chosen.is_none()
        && caret_unusable
        && let Some(rect) = probe.comp_start.filter(|rect| rect.bottom > rect.top)
    {
        let inside = screen_ext.is_none_or(|ext| point_inside(rect.left, rect.top, ext));
        if !inside {
            log::log(&format!(
                "候选锚点：组合起点 ({},{}) 落在 GetScreenExt 之外，判为垃圾坐标，不采信",
                rect.left, rect.top
            ));
        } else {
            log::log("候选锚点：caret 无效，降级用组合起点");
            chosen = Some((rect, AnchorSource::CompositionStart));
        }
    }

    // 二级降级：组合整体矩形宽度有效、高度为 0 时补行高（按 DPI，显示区下沿截断）。
    if chosen.is_none() && caret_unusable {
        let comp_inside = probe
            .comp_rect
            .zip(screen_ext)
            .is_some_and(|(rect, ext)| point_inside(rect.left, rect.top, ext));
        let width = probe.comp_rect.map_or(0, |rect| rect.right - rect.left);
        if host_default_pos && probe.comp_rect.is_some() {
            log::log("候选锚点：组合整体矩形与选区、组合起点全同，是宿主默认位置，二级降级不采信");
        }
        if imm32::allow_composition_rect_fallback(
            host_default_pos,
            screen_ext.is_some(),
            probe.comp_rect.is_some(),
            width,
            comp_inside,
        ) {
            let mut rect = probe.comp_rect.unwrap_or_default();
            let dpi = view_window(context).map_or(0, |hwnd| unsafe { GetDpiForWindow(hwnd) });
            imm32::fill_missing_rect_height(
                &mut rect,
                imm32::host_default_caret_height(dpi),
                screen_ext,
            );
            log::log("候选锚点：caret 与组合起点均不可用，二级降级用组合整体矩形");
            chosen = Some((rect, AnchorSource::CompositionRect));
        }
    }

    // 三级降级：只在宿主默认位置指纹命中、或 TSF 根本量不到插入点时探测 `CANDIDATEFORM`。
    if chosen.is_none()
        && caret_unusable
        && (host_default_pos || probe.caret.is_none())
        && let Some(rect) =
            imm32::candidate_form_rect(context, host_default_pos, view_window(context))
    {
        chosen = Some((rect, AnchorSource::ImmCandidateForm));
    }

    // 最后：Win32 GUI 光标兜底（IMM32 指纹命中时跳过，Java 的系统光标恒在客户区原点）。
    if chosen.is_none()
        && let Some(rect) = gui_caret_rect(context)
    {
        chosen = Some((rect, AnchorSource::GuiCaret));
    }

    chosen.map(|(rect, source)| {
        log_source(source, rect);
        (rect, source)
    })
}

/// 量组句范围 / 选区插入点，返回物理像素矩形；量不到返回 `None`。
fn measure_candidate(context: &ITfContext, ec: u32, range: Option<&ITfRange>) -> Option<RECT> {
    measure_candidate_source(context, ec, range).map(|(rect, _)| rect)
}

/// 异步只读会话里量一次候选锚点。
pub(crate) fn measured_candidate(
    context: &ITfContext,
    ec: u32,
    range: Option<&ITfRange>,
) -> Option<ScreenRect> {
    measure_candidate(context, ec, range)
        .map(to_screen)
        .filter(|rect| plausible(*rect))
}

/// 候选窗锚点：量到有效矩形 / 本段先前锚点 / 系统 IME 小窗 / 上次位置就返回；
/// 都拿不到时先等小窗出现（`rect = None`，由轮询定时器补报），等超过 [`WAIT_CICERO`] 才退回鼠标。
pub(crate) fn candidate_anchor(
    context: &ITfContext,
    ec: u32,
    range: Option<&ITfRange>,
    remembered: Option<ScreenRect>,
) -> CandidateAnchor {
    let host = super::host_anchor::immersive_window(context);
    if let Some(rect) = measure_candidate(context, ec, range) {
        let screen = to_screen(rect);
        let trusted = plausible(screen)
            && host.is_none_or(|host| super::host_anchor::inside_host(host, screen));
        if trusted {
            remember(context, rect);
            return CandidateAnchor {
                rect: Some(screen),
                retry: false,
            };
        }
        log::log("候选锚点：量到的矩形不在系统界面宿主窗口内，先不采信");
    }
    if let Some(rect) = remembered {
        clear_pending_candidate();
        log::log("候选锚点：来源=本段锚点");
        return CandidateAnchor {
            rect: Some(rect),
            retry: true,
        };
    }
    if let Some(host) = host
        && let Some(rect) = super::host_anchor::estimated_rect(context, ec, host)
    {
        clear_pending_candidate();
        log::log("候选锚点：来源=系统界面宿主估算");
        return CandidateAnchor {
            rect: Some(rect),
            retry: true,
        };
    }
    let window = view_window(context);
    if let Some(rect) = cicero_rect() {
        clear_pending_candidate();
        let rect = to_physical(rect, window);
        log::log(&format!(
            "候选锚点：来源=CiceroUIWndFrame l={} t={} r={} b={}",
            rect.left, rect.top, rect.right, rect.bottom
        ));
        return CandidateAnchor {
            rect: Some(to_screen(rect)),
            retry: true,
        };
    }
    if let Some(rect) = reusable_last(context) {
        clear_pending_candidate();
        log::log(&format!(
            "候选锚点：来源=上次位置 l={} t={} r={} b={}",
            rect.left, rect.top, rect.right, rect.bottom
        ));
        return CandidateAnchor {
            rect: Some(to_screen(rect)),
            retry: true,
        };
    }
    // 都没有：先别报位置，等系统 IME 小窗出现（轮询定时器每 80ms 补一次）。
    let expired = WAITING_CICERO.with(|waiting| match waiting.get() {
        Some(at) => at.elapsed() >= WAIT_CICERO,
        None => {
            waiting.set(Some(Instant::now()));
            log::log("候选锚点：量不到组句矩形，等系统 IME 小窗出现");
            false
        }
    });
    if expired {
        clear_pending_candidate();
        let mouse = to_physical(mouse_anchor(), window);
        log::log(&format!(
            "候选锚点：来源=鼠标 l={} t={} r={} b={}",
            mouse.left, mouse.top, mouse.right, mouse.bottom
        ));
        return CandidateAnchor {
            rect: Some(to_screen(mouse)),
            retry: false,
        };
    }
    CandidateAnchor {
        rect: None,
        retry: false,
    }
}

/// 轮询定时器每拍调用：等到小窗就返回它的锚点；等超时则退回鼠标。`None` = 继续等。
pub(crate) fn retry_pending_candidate(context: &ITfContext) -> Option<ScreenRect> {
    let since = WAITING_CICERO.with(Cell::get)?;
    let window = view_window(context);
    if let Some(rect) = cicero_rect() {
        clear_pending_candidate();
        let rect = to_physical(rect, window);
        log::log(&format!(
            "候选锚点：来源=CiceroUIWndFrame 补报 l={} t={} r={} b={}",
            rect.left, rect.top, rect.right, rect.bottom
        ));
        return Some(to_screen(rect));
    }
    if since.elapsed() >= WAIT_CICERO {
        clear_pending_candidate();
        let mouse = to_physical(mouse_anchor(), window);
        log::log(&format!(
            "候选锚点：来源=鼠标 补报 l={} t={} r={} b={}",
            mouse.left, mouse.top, mouse.right, mouse.bottom
        ));
        return Some(to_screen(mouse));
    }
    None
}

/// 有没有正在等系统 IME 小窗。
pub(crate) fn pending_candidate() -> bool {
    WAITING_CICERO.with(|waiting| waiting.get().is_some())
}

/// 放弃等待（组句结束 / 量到有效矩形）。
pub(crate) fn clear_pending_candidate() {
    WAITING_CICERO.with(|waiting| waiting.set(None));
}

/// 插入点（没有选区时是光标，有选区时是选区终点）的屏幕矩形。脚本要「光标位置」时用它。
pub(crate) fn insertion_rect(context: &ITfContext, ec: u32) -> ScreenRect {
    match selection_range(context, ec) {
        Some(range) => {
            // 有选区时插入符在终点（与编辑器的习惯一致）
            let _ = unsafe { range.Collapse(ec, TF_ANCHOR_END) };
            anchor_rect(context, ec, &range)
        }
        None => to_screen(fallback_rect(context)),
    }
}

/// 当前选区的范围；`GetSelection` 移交所有权，由调用方释放。
pub(crate) fn selection_range(context: &ITfContext, ec: u32) -> Option<ITfRange> {
    let mut selection = [TF_SELECTION::default()];
    let mut fetched = 0u32;
    unsafe {
        context
            .GetSelection(ec, TF_DEFAULT_SELECTION, &mut selection, &mut fetched)
            .ok()?;
    }
    if fetched == 0 {
        return None;
    }
    unsafe { ManuallyDrop::take(&mut selection[0].range) }
}

/// 记下这次量到的有效矩形，供同窗口下一段组合的第一个键复用。
fn remember(context: &ITfContext, rect: RECT) {
    let Some(window) = view_window(context).filter(|hwnd| !hwnd.is_invalid()) else {
        return;
    };
    clear_pending_candidate();
    LAST_VALID.with(|last| last.set(Some((window, rect, Instant::now()))));
}

/// 同一窗口上次的有效矩形（换了窗口或放久了就不复用）。
fn reusable_last(context: &ITfContext) -> Option<RECT> {
    let window = view_window(context).filter(|hwnd| !hwnd.is_invalid())?;
    LAST_VALID.with(|last| match last.get() {
        Some((cached, rect, at)) if cached == window && at.elapsed() < LAST_VALID_TTL => Some(rect),
        _ => None,
    })
}

/// 量不到矩形时的退路：先找系统 IME 界面小窗（CiceroUIWndFrame），再复用同窗口上次的位置，最后才退回鼠标。
fn fallback_rect(context: &ITfContext) -> RECT {
    let window = view_window(context);
    if let Some(rect) = gui_caret_rect(context) {
        log_source(AnchorSource::GuiCaret, rect);
        return rect;
    }
    if let Some(rect) = cicero_rect() {
        let rect = to_physical(rect, window);
        log::log(&format!(
            "候选锚点：来源=CiceroUIWndFrame l={} t={} r={} b={}",
            rect.left, rect.top, rect.right, rect.bottom
        ));
        return rect;
    }
    if let Some(rect) = reusable_last(context) {
        log::log(&format!(
            "候选锚点：来源=上次位置 l={} t={} r={} b={}",
            rect.left, rect.top, rect.right, rect.bottom
        ));
        return rect;
    }
    let mouse = to_physical(mouse_anchor(), window);
    // 游戏这类宿主常常报不出真实光标位置；记下坐标，下次排查「候选窗为什么在屏幕角上」时一眼能对上。
    log::log(&format!(
        "候选锚点：来源=鼠标 l={} t={} r={} b={}",
        mouse.left, mouse.top, mouse.right, mouse.bottom
    ));
    mouse
}

/// Win32 GUI 光标兜底：只在 TSF / 组合矩形都失败、窗口校验通过时使用。
fn gui_caret_rect(context: &ITfContext) -> Option<RECT> {
    if imm32::gui_caret_unreliable() {
        log::log("候选锚点：IMM32 宿主不取 GUI 光标（恒为窗口原点），交由回退链");
        return None;
    }
    let view = unsafe { context.GetActiveView() }.ok()?;
    let view_hwnd = unsafe { view.GetWnd() }
        .ok()
        .filter(|hwnd| !hwnd.is_invalid())?;
    let thread_id = unsafe { GetWindowThreadProcessId(view_hwnd, None) };
    if thread_id == 0 {
        return None;
    }
    let mut info = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetGUIThreadInfo(thread_id, &mut info).ok()? };
    let caret_window = info.hwndCaret;
    if caret_window.is_invalid() || !caret_window_related(view_hwnd, caret_window) {
        return None;
    }
    let raw = info.rcCaret;
    if raw.bottom <= raw.top {
        return None;
    }
    let mut top_left = POINT {
        x: raw.left,
        y: raw.top,
    };
    let mut bottom_right = POINT {
        x: raw.right,
        y: raw.bottom,
    };
    let converted = unsafe {
        ClientToScreen(caret_window, &mut top_left).as_bool()
            && ClientToScreen(caret_window, &mut bottom_right).as_bool()
    };
    if !converted {
        return None;
    }
    let screen_rect = RECT {
        left: top_left.x,
        top: top_left.y,
        right: bottom_right.x,
        bottom: bottom_right.y,
    };
    let physical = to_physical(screen_rect, Some(caret_window));
    has_layout(physical).then_some(physical)
}

/// 光标窗口必须是当前 TSF 视图本身或其子窗口，防止标题栏 / 别的输入框的陈旧光标被当成锚点。
fn caret_window_related(view: HWND, caret: HWND) -> bool {
    view == caret || unsafe { IsChild(view, caret) }.as_bool()
}

/// 本进程里 TSF 桥接层的默认 IME 界面窗口（类名 `CiceroUIWndFrame`）。
///
/// 走 IMM32 桥接的宿主（Civ VI 这类游戏）在组合开始时会让系统在默认位置摆一个小窗显示编码；
/// 游戏报不出光标矩形时，把候选窗摆在这个小窗下方，比跟着鼠标跑更接近用户正在看的地方。
/// 只认**可见**的窗口：同一进程里常有还没显示 / 已经收起、停在默认位置（如 200,200）的隐藏实例，
/// 拿它们的矩形当锚点会把候选窗摆到莫名其妙的地方。
fn cicero_rect() -> Option<RECT> {
    struct Probe {
        pid: u32,
        best: Option<(i64, RECT)>,
    }

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` 是下面传进来的 `&mut Probe`，回调期间一直有效。
        let probe = unsafe { &mut *(lparam.0 as *mut Probe) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid != probe.pid || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return true.into();
        }
        let mut class = [0u16; 64];
        let len = unsafe { GetClassNameW(hwnd, &mut class) };
        if len <= 0 || !is_cicero(&class[..len as usize]) {
            return true.into();
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err()
            || rect.right <= rect.left
            || rect.bottom <= rect.top
        {
            return true.into();
        }
        let area = i64::from(rect.right - rect.left) * i64::from(rect.bottom - rect.top);
        keep_larger(&mut probe.best, area, rect);
        true.into()
    }

    let mut probe = Probe {
        pid: std::process::id(),
        best: None,
    };
    let lparam = LPARAM(std::ptr::from_mut(&mut probe).cast::<core::ffi::c_void>() as isize);
    unsafe {
        let _ = EnumWindows(Some(visit), lparam);
    }
    probe.best.map(|(_, rect)| rect)
}

/// 类名是不是 TSF 桥接层的默认 IME 界面窗口。
fn is_cicero(class: &[u16]) -> bool {
    class.iter().copied().eq("CiceroUIWndFrame".encode_utf16())
}

/// 同一个槽里只留面积更大的那个窗口。
fn keep_larger(slot: &mut Option<(i64, RECT)>, area: i64, rect: RECT) {
    if slot.is_none_or(|(best, _)| area > best) {
        *slot = Some((area, rect));
    }
}

/// `TS_E_NOLAYOUT`：应用声明这段文字的布局尚未算完。
const TS_E_NOLAYOUT: i32 = 0x8004_0206u32 as i32;

/// 这个矩形是否像一行文字：高必须为正，且宽高不能都不足 2 像素。
///
/// 有的宿主在布局未算完时会对折叠 / 空范围回屏幕角的高 0 矩形（如 `(2559,1399,2560,1399)`）
/// 或 1×1 的点；不先筛掉，补行高后会变成 1 像素宽、一行高的竖条，再也分不出真假。
pub(crate) fn has_layout(rect: RECT) -> bool {
    rect.bottom > rect.top && (rect.right - rect.left > 1 || rect.bottom - rect.top > 1)
}

/// [`has_layout`] 的屏幕矩形版本。
pub(crate) fn plausible(rect: ScreenRect) -> bool {
    has_layout(RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    })
}

fn range_rect(context: &ITfContext, ec: u32, range: &ITfRange) -> Option<RECT> {
    let view = match unsafe { context.GetActiveView() } {
        Ok(view) => view,
        Err(error) => {
            log::log(&format!("候选锚点：GetActiveView 失败：{error}"));
            return None;
        }
    };
    let mut raw = RECT::default();
    let mut clipped = BOOL(0);
    match unsafe { view.GetTextExt(ec, range, &mut raw, &mut clipped) } {
        Ok(()) => {}
        // 布局未算完不等于不支持 GetTextExt：Firefox 在组句刚建立那一拍会返回它，稍后恢复。
        // 调用方沿用本段锚点，再由轮询定时器隔一拍补量。
        Err(error) if error.code().0 == TS_E_NOLAYOUT => {
            log::log("候选锚点：GetTextExt 返回 TS_E_NOLAYOUT，布局未算完");
            return None;
        }
        Err(error) => {
            log::log(&format!("候选锚点：GetTextExt 失败：{error}"));
            return None;
        }
    }
    let physical = to_physical(raw, unsafe { view.GetWnd().ok() });
    if !has_layout(physical) {
        log::log(&format!(
            "候选锚点：GetTextExt 给的是无效矩形 l={} t={} r={} b={} clipped={}",
            physical.left,
            physical.top,
            physical.right,
            physical.bottom,
            clipped.as_bool()
        ));
        return None;
    }
    Some(physical)
}

/// 焦点输入框所属的窗口；拿不到为 `None`。
pub(crate) fn view_window(context: &ITfContext) -> Option<HWND> {
    unsafe { context.GetActiveView().ok()?.GetWnd().ok() }
}

/// 把宿主坐标系里的屏幕矩形换成物理像素。
///
/// TSF 的 `GetTextExt` / `GetCursorPos` 给的是**宿主进程**坐标空间里的屏幕坐标：宿主不是
/// Per-Monitor DPI aware 时那是它自己的逻辑坐标（相当于 96 DPI），而 Server 是 PerMonitorV2、
/// 按物理像素摆窗。混合 DPI 的多屏上不换算就会偏到别处（偏左 / 偏上或跑到另一块屏）。
/// `LogicalToPhysicalPointForPerMonitorDPI` 按宿主窗口的 DPI 上下文换算，对已 aware 的宿主是恒等。
pub(super) fn to_physical(rect: RECT, window: Option<HWND>) -> RECT {
    let Some(window) = window.filter(|hwnd| !hwnd.is_invalid()) else {
        return rect;
    };
    let mut top_left = POINT {
        x: rect.left,
        y: rect.top,
    };
    let mut bottom_right = POINT {
        x: rect.right,
        y: rect.bottom,
    };
    let converted = unsafe {
        LogicalToPhysicalPointForPerMonitorDPI(Some(window), &mut top_left).as_bool()
            && LogicalToPhysicalPointForPerMonitorDPI(Some(window), &mut bottom_right).as_bool()
    };
    if converted {
        RECT {
            left: top_left.x,
            top: top_left.y,
            right: bottom_right.x,
            bottom: bottom_right.y,
        }
    } else {
        rect
    }
}

fn mouse_anchor() -> RECT {
    let mut point = POINT::default();
    let _ = unsafe { GetCursorPos(&mut point) };
    RECT {
        left: point.x,
        top: point.y,
        right: point.x,
        bottom: point.y + 16,
    }
}

fn to_screen(rect: RECT) -> ScreenRect {
    ScreenRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

#[cfg(test)]
mod tests {
    use super::{has_layout, plausible};
    use cloudime_platform::protocol::ScreenRect;
    use windows::Win32::Foundation::RECT;

    fn screen(left: i32, top: i32, width: i32, height: i32) -> ScreenRect {
        ScreenRect {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    #[test]
    fn corner_rect_without_height_is_not_a_caret() {
        assert!(!has_layout(RECT {
            left: 2559,
            top: 1399,
            right: 2560,
            bottom: 1399,
        }));
        assert!(!plausible(screen(2559, 1399, 1, 0)));
    }

    #[test]
    fn one_pixel_point_is_not_a_caret() {
        assert!(!has_layout(RECT {
            left: 2559,
            top: 1399,
            right: 2560,
            bottom: 1400,
        }));
        assert!(!plausible(screen(2559, 1399, 1, 1)));
    }

    #[test]
    fn line_shaped_rects_pass() {
        assert!(plausible(screen(946, 821, 17, 17)));
        assert!(plausible(screen(50, 1359, 0, 19)));
        assert!(plausible(screen(100, 1063, 3, 1)));
    }
}
