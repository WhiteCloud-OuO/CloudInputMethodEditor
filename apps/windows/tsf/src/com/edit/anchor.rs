//! 候选窗口的定位锚点：组句范围 / 选区在屏幕上的矩形；拿不到时先找系统 IME 小窗，再沿用同窗口上次的位置，最后才退到鼠标。

use std::cell::Cell;
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::UI::HiDpi::LogicalToPhysicalPointForPerMonitorDPI;
use windows::Win32::UI::TextServices::{
    ITfContext, ITfRange, TF_ANCHOR_END, TF_DEFAULT_SELECTION, TF_SELECTION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetCursorPos, GetWindowRect, GetWindowThreadProcessId,
    IsWindowVisible,
};
use windows::core::BOOL;

use cloudime_platform::protocol::ScreenRect;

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

/// 量组句范围 / 选区插入点，返回物理像素矩形；量不到返回 `None`。
fn measure_candidate(context: &ITfContext, ec: u32, range: Option<&ITfRange>) -> Option<RECT> {
    match range {
        Some(range) => match range_rect(context, ec, range) {
            Some(rect) => Some(rect),
            None => {
                // Firefox 等宿主对组句范围不给 `GetTextExt`，但选区插入点仍然量得到；
                // 组句范围量不到时先退到选区末端，别直接掉到鼠标。
                let rect = caret_rect(context, ec);
                if rect.is_some() {
                    log::log("候选锚点：组句范围量不到，改用选区插入点");
                }
                rect
            }
        },
        None => caret_rect(context, ec),
    }
}

/// 异步只读会话里量一次候选锚点（组句范围优先，其次选区插入点）。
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
        log::log("候选锚点：量不到组句矩形，沿用本段锚点");
        return CandidateAnchor {
            rect: Some(rect),
            retry: true,
        };
    }
    if let Some(host) = host
        && let Some(rect) = super::host_anchor::estimated_rect(context, ec, host)
    {
        clear_pending_candidate();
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
            "候选锚点：量不到组句矩形，用 CiceroUIWndFrame l={} t={} r={} b={}",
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
            "候选锚点：量不到组句矩形，沿用上次位置 l={} t={} r={} b={}",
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
            "候选锚点：等不到系统 IME 小窗，退回鼠标 l={} t={} r={} b={}",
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
            "候选锚点：系统 IME 小窗已出现，补报 l={} t={} r={} b={}",
            rect.left, rect.top, rect.right, rect.bottom
        ));
        return Some(to_screen(rect));
    }
    if since.elapsed() >= WAIT_CICERO {
        clear_pending_candidate();
        let mouse = to_physical(mouse_anchor(), window);
        log::log(&format!(
            "候选锚点：等不到系统 IME 小窗，补报鼠标 l={} t={} r={} b={}",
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

fn caret_rect(context: &ITfContext, ec: u32) -> Option<RECT> {
    let range = selection_range(context, ec)?;
    let _ = unsafe { range.Collapse(ec, TF_ANCHOR_END) };
    range_rect(context, ec, &range)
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
    if let Some(rect) = cicero_rect() {
        let rect = to_physical(rect, window);
        log::log(&format!(
            "候选锚点：量不到组句矩形，用 CiceroUIWndFrame l={} t={} r={} b={}",
            rect.left, rect.top, rect.right, rect.bottom
        ));
        return rect;
    }
    if let Some(rect) = reusable_last(context) {
        log::log(&format!(
            "候选锚点：量不到组句矩形，沿用上次位置 l={} t={} r={} b={}",
            rect.left, rect.top, rect.right, rect.bottom
        ));
        return rect;
    }
    let mouse = to_physical(mouse_anchor(), window);
    // 游戏这类宿主常常报不出真实光标位置；记下坐标，下次排查「候选窗为什么在屏幕角上」时一眼能对上。
    log::log(&format!(
        "候选锚点：量不到组句矩形，退回鼠标 l={} t={} r={} b={}",
        mouse.left, mouse.top, mouse.right, mouse.bottom
    ));
    mouse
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
    let mut rect = RECT::default();
    let mut clipped = BOOL(0);
    let view = match unsafe { context.GetActiveView() } {
        Ok(view) => view,
        Err(error) => {
            log::log(&format!("候选锚点：GetActiveView 失败：{error}"));
            return None;
        }
    };
    match unsafe { view.GetTextExt(ec, range, &mut rect, &mut clipped) } {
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
    let physical = to_physical(rect, unsafe { view.GetWnd().ok() });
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
