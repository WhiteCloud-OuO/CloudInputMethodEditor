//! 轮询定时器：没在组句、本线程在前台时，隔几拍向 Server 取一次全局中英模式（别的应用、悬浮状态条可能切过）。
//! 传输是一问一答。定时器挂在隐藏的消息窗口上，与按键同在 STA 消息泵上跑。回调上下文在 [`context`]。

mod context;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClassNameW, GetForegroundWindow,
    GetWindowThreadProcessId, HWND_MESSAGE, KillTimer, SetTimer, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_TIMER, WNDCLASSEXW,
};
use windows::core::{Error, PCWSTR, Result, w};

use self::context::PollContext;
use super::composition::Shared;
use super::edit::{clear_pending_candidate, pending_candidate, retry_pending_candidate};
use super::log::log;
use super::service::SharedClient;
use super::window_class::WindowClass;

const CLASS_NAME: PCWSTR = w!("CloudIMEPollWindow");
static CLASS: WindowClass = WindowClass::new();

const TIMER_ID: usize = 1;
const INTERVAL_MS: u32 = 80;

/// 没在组句时每几拍问一次状态条的切模式请求（320 ms 一次，点了状态条肉眼看不出延迟）。
/// 按键行为设置（切换键、内置英文模式）也跟着这一拍取回，所以设置改完同样是约 320 ms 生效。
const MODE_SYNC_EVERY: u32 = 4;

thread_local! {
    /// 本线程活着的定时器：消息窗口 → 回调上下文。查不到（已析构）就忽略这一拍。
    static TIMERS: RefCell<HashMap<isize, Rc<PollContext>>> = RefCell::new(HashMap::new());
}

/// 承载轮询定时器的隐藏消息窗口；`Drop` 里停表、销毁窗口、注销上下文。
pub(crate) struct PollTimer {
    hwnd: HWND,
}

impl PollTimer {
    /// 失败返回 `Err`，调用方降级为只在按键时收云结果。
    pub(crate) fn new(engine: SharedClient, shared: Rc<Shared>, client_id: u32) -> Result<Self> {
        CLASS.ensure(|| WNDCLASSEXW {
            lpfnWndProc: Some(wndproc),
            hInstance: super::dll_instance(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        })?;
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS_NAME,
                w!(""),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(super::dll_instance()),
                None,
            )?
        };
        let timer = Self { hwnd };
        if unsafe { SetTimer(Some(hwnd), TIMER_ID, INTERVAL_MS, None) } == 0 {
            return Err(Error::from(E_FAIL));
        }
        TIMERS.with(|timers| {
            timers.borrow_mut().insert(
                hwnd.0 as isize,
                Rc::new(PollContext {
                    engine,
                    shared,
                    client_id,
                    ticks: Cell::new(0),
                }),
            )
        });
        Ok(timer)
    }
}

impl Drop for PollTimer {
    fn drop(&mut self) {
        TIMERS.with(|timers| timers.borrow_mut().remove(&(self.hwnd.0 as isize)));
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_ID);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_TIMER {
        // 先 clone 出来放开表的借用。
        let context = TIMERS.with(|timers| timers.borrow().get(&(hwnd.0 as isize)).cloned());
        if let Some(context) = context {
            // 从消息泵调进来：panic 不能越过 FFI。
            let _ = catch_unwind(AssertUnwindSafe(|| poll_once(&context)));
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// 组句中拉重排结果；否则前台时隔几拍问一次切模式（顺路取回按键行为设置）。引擎正被按键处理借用时跳过这一拍；连接坏了断开。
fn poll_once(context: &PollContext) {
    let tick = context.ticks.get().wrapping_add(1);
    context.ticks.set(tick);
    // 智能符号空格按住满 1000ms 就补普通空格，不等松开；每拍看一眼。
    super::service::with_active(|service| service.flush_held_space());
    if !context.shared.composing() {
        clear_pending_candidate();
        context.shared.set_anchor_retry(false);
        // UIElement 的 Finalize 把上屏文本挂在这里：等这一拍再写文档，不在元素回调里开编辑会话。
        if let Some((frame, commit)) = context.shared.take_ui_commit() {
            super::service::with_active(|service| {
                service.apply_poll_commit(&frame, Some(commit));
            });
        }
        // 组句结束：UI-less 宿主那边的候选元素也收掉（Finalize / Abort 后最多晚一拍）。
        context.shared.hide_in_process_candidates();
        super::service::with_active(|service| service.sync_ui_element());
        if tick.is_multiple_of(MODE_SYNC_EVERY) && in_foreground(context) {
            sync_mode(context);
            super::service::on_indicator_tick();
            // 「不处于输入状态时自动禁用输入法」：跟着这一拍顺手看一眼焦点（改设置时也是这一拍生效）。
            super::service::with_active(|service| service.sync_auto_disable());
        }
        return;
    }
    // Firefox 的 GetTextExt 在按键编辑会话里返回 TF_E_NOLAYOUT、AutoCAD 返回屏幕角残片，
    // 布局完成后才量得到；先申请异步只读会话补量（成功后会直接摆候选窗）。
    // **必须在借引擎之前申请**：会话回调里要借引擎给 Server 发位置，这里正拿着借用就会把位置吞掉。
    let anchor_retry = context.shared.anchor_retry();
    let retry_allowed = !anchor_retry || context.shared.count_anchor_retry();
    if anchor_retry && !retry_allowed {
        context.shared.set_anchor_retry(false);
    }
    if (pending_candidate() || anchor_retry && retry_allowed)
        && let Some(active) = context.shared.last_context()
    {
        super::edit::request_candidate_anchor_now(
            &active,
            context.client_id,
            context.engine.clone(),
            context.shared.clone(),
        );
    }
    let Ok(mut guard) = context.engine.try_borrow_mut() else {
        return;
    };
    let Some(client) = guard.as_mut() else {
        return;
    };
    // 组句第一个键没量到光标（游戏常这样）时候选窗先不摆；等系统 IME 小窗出现，这一拍补报位置。
    if pending_candidate()
        && let Some(active) = context.shared.last_context()
        && let Some(rect) = retry_pending_candidate(&active)
    {
        let host = super::edit::view_window(&active).unwrap_or_default();
        let frame = context
            .shared
            .with_ui_frame(cloudime_platform::protocol::Frame::clone);
        if context
            .shared
            .sync_in_process_candidates(rect, host, &frame)
        {
            let _ = client.hide_candidates();
        } else {
            let _ = client.position_candidates(rect);
        }
    }
    let reply = match client.poll() {
        Ok(reply) => reply,
        Err(error) => {
            log(&format!("重排轮询失败，断开，下一键重连: {error}"));
            *guard = None;
            context.shared.end_composing();
            return;
        }
    };
    // 借出引擎的借用要先放掉：下面那个编辑会话会再用一次。
    drop(guard);
    // 脚本异步回来的帧（在线翻译 / 提示）不跟着按键走：拿这一拍轮询补画进程内候选窗。
    // 帧没变时窗口自己会跳过，不会每 80ms 白重绘。
    context.shared.refresh_in_process_candidates(&reply.frame);
    // 鼠标点了 Server 自绘的候选窗：要上屏的文本搭这一拍 `Poll` 回来。候选窗收不到按键，
    // 没有别的路能把它送进文档。
    if reply.commit.is_some() {
        super::service::with_active(|service| {
            service.apply_poll_commit(&reply.frame, reply.commit.clone());
        });
    } else {
        // 本地整句模型重排改了切分时，行内拼音跟着新帧更新，不用等下一键。
        super::service::with_active(|service| service.apply_poll_frame(&reply.frame));
    }
}

/// 本进程是不是在前台：当场看前台窗口属于谁，不只信线程焦点标记（后台进程的标记可能一直不清，
/// 它来取模式会让 Server 以为云朵输入法仍是当前输入法）。UWP 应用的前台窗口在 ApplicationFrameHost 进程，那时退回看标记。
fn in_foreground(context: &PollContext) -> bool {
    let window = unsafe { GetForegroundWindow() };
    if window.is_invalid() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid == unsafe { GetCurrentProcessId() } || (is_uwp_frame(window) && context.shared.foreground())
}

/// UWP 应用的框架窗口（类名 `ApplicationFrameWindow`）。
fn is_uwp_frame(window: HWND) -> bool {
    let mut name = [0u16; 32];
    let len = unsafe { GetClassNameW(window, &mut name) };
    usize::try_from(len)
        .is_ok_and(|len| String::from_utf16_lossy(&name[..len]) == "ApplicationFrameWindow")
}

/// 取一次全局中英模式，顺路取回 Server 下发的按键行为设置。切模式要落定组句、会借引擎，
/// 所以先放掉借用再切。
fn sync_mode(context: &PollContext) {
    let Ok(mut guard) = context.engine.try_borrow_mut() else {
        return;
    };
    let Some(client) = guard.as_mut() else {
        // 没连着（Server 起得晚 / 重启过）：不等下一键，这一拍就补连（自带退避）。
        drop(guard);
        super::service::on_reconnect_tick();
        return;
    };
    // 焦点状态（在不在可输入文本区域、Caps 亮不亮）顺路带给 Server：Server 侧的状态切换提示要用，
    // 而 Caps 的按键根本不经过 Server。
    let (in_text_input, caps) = super::service::text_focus_state();
    let reply = match client.sync_mode(in_text_input, caps) {
        Ok(reply) => reply,
        Err(error) => {
            log(&format!("同步中英模式失败，断开，下一键重连: {error}"));
            *guard = None;
            return;
        }
    };
    drop(guard);
    // 按键行为设置每一拍都带（DLL 不读配置文件），切换键与内置英文模式开关改完靠它生效。
    super::service::on_input_settings(reply.input);
    // 脚本要整篇文本（`cloudime.text.*`）：下一次起组句时读一份带上
    super::service::on_document_request(reply.want_document);
    if let Some(mode) = reply.mode {
        super::service::on_mode_sync(mode);
    }
}
