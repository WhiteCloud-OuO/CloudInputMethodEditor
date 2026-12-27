//! 同步模态对话框的共用宿主。
//!
//! 内置对话框的 `show` 都是同步阻塞的：在当前独立窗口的 UI 上下文里建一块 owned window，
//! 跑嵌套消息循环等按钮点击，期间挡住所有者。这个模块只负责这套壳子，具体内容由调用方
//! 生成 [`Document`] 并给出「区域名 → 返回下标」的映射。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, IsWindowEnabled, SetFocus,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, GetWindowRect, IsWindow, IsWindowVisible, KillTimer, MSG,
    PostMessageW, PostQuitMessage, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetTimer,
    SetWindowPos, TranslateMessage, WM_APP, WM_CHAR, WM_IME_CHAR, WM_IME_COMPOSITION,
    WM_IME_ENDCOMPOSITION, WM_IME_NOTIFY, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER,
};

use cloud_ui_render::Document;

use crate::auxiliary_window_template::{
    AuxiliaryWindowTemplate, DialogOptions, PanelAction, PanelEvent,
};
use crate::current::CurrentWindow;
use crate::view::Theme;

/// 按钮点击后叫醒嵌套消息循环的自定义消息。
const WAKE: u32 = WM_APP + 0x62;

/// 对话框按钮悬停过渡的定时器。
const ANIM_TIMER: usize = 0x51;

/// 对话框高度动画（出现 / 收起）的定时器。
const HEIGHT_TIMER: usize = 0x52;

/// 过渡帧间隔（毫秒）。
const ANIM_FRAME_MS: u32 = 16;

/// 对话框高度动画：窗口外框高度在 `from` / `to`（物理像素，含阴影留白）之间插值。
struct HeightAnimation {
    started: Instant,
    from: f32,
    to: f32,
    /// 窗口宽度（不变）。
    width: i32,
    /// 动画结束是否关窗（关闭前的收起）。
    closing: bool,
}

/// 对话框内容的非按钮事件处理器（行点击 / 滚轮 / 悬停）。
type RegionEvents = Box<dyn FnMut(&PanelEvent, &DialogHandle)>;

/// 每帧推进悬停动画并重画；返回 `true` 表示还要继续。
type Animator = Box<dyn FnMut(&DialogHandle) -> bool>;

/// 对话框内控件对一条消息的处理结果。
pub(super) enum FilterAction {
    /// 不是控件的事，继续派发。
    Pass,
    /// 已被控件消化，不再派发。
    Consumed,
    /// 结束对话框并返回这个结果。
    Finish(i32),
}

/// 对话框内的自绘控件：拦消息、消费消息、或直接结束对话框。
type MessageFilter = Box<dyn FnMut(&MSG) -> FilterAction>;

/// 对话框内容的更新入口：换文档后重新渲染并贴图。
///
/// 辅助窗口模板是分层的、没有 `WM_PAINT` 重绘路径，内容变了必须再走一次
/// `show_centered` 才会重新出图。
pub(super) struct DialogHandle {
    template: Rc<AuxiliaryWindowTemplate>,
    owner: HWND,
    result: Arc<AtomicI32>,
}

impl DialogHandle {
    /// 换掉对话框内容并立即重画。
    pub(super) fn set_document(&self, document: Document) {
        self.template.set_document(document);
        self.refresh();
    }

    /// 结束对话框并返回结果（双击行之类不走按钮的出口）。
    pub(super) fn finish(&self, value: i32) {
        self.result.store(value, Ordering::SeqCst);
        unsafe {
            let _ = PostMessageW(Some(self.template.hwnd()), WAKE, WPARAM(0), LPARAM(0));
        }
    }

    /// 启动悬停过渡定时器；重复调用无副作用。
    pub(super) fn start_animation(&self) {
        unsafe {
            let _ = SetTimer(Some(self.template.hwnd()), ANIM_TIMER, ANIM_FRAME_MS, None);
        }
    }

    /// 按当前所有者矩形重新居中并贴图。
    pub(super) fn refresh(&self) {
        let mut owner = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.owner, &mut owner);
        }
        self.template
            .show_centered(owner, cloud_ui_types::LayoutMode::Vertical);
    }
}

/// 对话框统一使用浅色主题。
pub(super) fn theme() -> Theme {
    Theme::default()
}

/// 对话框遇到非法状态时异常终止程序（不是 panic）。
pub(super) fn abort_with(message: &str) -> ! {
    tracing::error!(message, "对话框非法状态，程序将异常终止");
    std::process::abort();
}

/// 一块同步阻塞的模态对话框；`Drop` 时恢复所有者。
pub(super) struct BlockingPanel {
    template: Rc<AuxiliaryWindowTemplate>,
    result: Arc<AtomicI32>,
    owner: HWND,
    owner_was_enabled: bool,
    /// 打开之前线程里的焦点窗口；关闭时还给所有者。
    previous_focus: Option<HWND>,
    /// 非按钮点击 / 滚轮：事件线程只入队，`pump_value` 里再交给 `on_event`。
    pending: Arc<Mutex<VecDeque<PanelEvent>>>,
    /// 处理行点击 / 滚轮（可更新对话框内容）；只在 UI 线程的 `pump_value` 里调用。
    on_event: RefCell<Option<RegionEvents>>,
    /// 消息过滤器：对话框内的自绘控件先拦键鼠 / IME / 光标计时。
    filter: RefCell<Option<MessageFilter>>,
    /// 悬停过渡动画：定时器每帧回调一次。
    animator: RefCell<Option<Animator>>,
    /// 窗口高度动画时长；`None` = 不启用。
    height_duration: Option<Duration>,
    /// 正在跑的高度动画。
    height_animation: RefCell<Option<HeightAnimation>>,
    /// 窗口位图四周的阴影留白（物理像素）。
    height_margin: i32,
}

impl BlockingPanel {
    /// 打开对话框，并把非按钮点击 / 滚轮交给 `on_event`。
    ///
    /// `button` 返回 `Some` 时关闭对话框、把该值作为结果；返回 `None` 的点击与滚轮
    /// 排进队列，在 [`pump_value`](Self::pump_value) 里交给 `on_event`，可以更新文档后继续等。
    /// `animation` = 窗口高度动画时长（毫秒）；`None` 不启用。
    pub(super) fn open_with(
        current: &CurrentWindow,
        document: Document,
        button: fn(&str) -> Option<i32>,
        on_event: impl FnMut(&PanelEvent, &DialogHandle) + 'static,
        animation: Option<u32>,
    ) -> windows::core::Result<Self> {
        Self::open_inner(
            current,
            document,
            button,
            Some(Box::new(on_event)),
            animation,
        )
    }

    fn open_inner<F>(
        current: &CurrentWindow,
        document: Document,
        button: F,
        on_event: Option<RegionEvents>,
        animation: Option<u32>,
    ) -> windows::core::Result<Self>
    where
        F: Fn(&str) -> Option<i32> + Send + 'static,
    {
        // 先记下焦点：建模板 / 禁用所有者都会让原点窗口先丢掉焦点，关闭时要还回去。
        let previous_focus = unsafe { GetFocus() };
        let previous_focus = (!previous_focus.0.is_null()).then_some(previous_focus);
        let template = Rc::new(AuxiliaryWindowTemplate::dialog(
            current.painter.clone(),
            current.hwnd,
            DialogOptions { mask: false },
        )?);
        template.attach();
        // 模态辅助窗口无论所有者是否置顶都置顶；所有者原本置顶时由 `set_modal(true)` 暂存并取消，
        // 对话框销毁时恢复（见 `docs/design/windows.md` §4.1）。
        // 拖拽时这些独立顶层窗口要跟着所有者一起挪（蒙版）。
        template.set_owner_followers(current.followers.clone());
        // 背景 / 圆角由对话框文档自己画；关掉模板底色，避免两套圆角在边缘叠出亮边。
        template.set_background(false);
        template.set_document(document);
        template.set_focused(true);
        template.set_modal(true);

        // `i32::MIN` = 还没选；按钮结果可以是 0.. / -1（取消）。
        let result = Arc::new(AtomicI32::new(i32::MIN));
        let pending = Arc::new(Mutex::new(VecDeque::new()));
        let forward = on_event.is_some();
        let dialog_hwnd = Arc::new(AtomicIsize::new(template.hwnd().0 as isize));
        template.set_events(Box::new({
            let result = Arc::clone(&result);
            let pending = Arc::clone(&pending);
            let dialog_hwnd = Arc::clone(&dialog_hwnd);
            move |event: PanelEvent| {
                let wake = || {
                    let hwnd = HWND(dialog_hwnd.load(Ordering::SeqCst) as *mut _);
                    unsafe {
                        let _ = PostMessageW(Some(hwnd), WAKE, WPARAM(0), LPARAM(0));
                    }
                };
                if event.action == PanelAction::Click
                    && let Some(index) = event.region.as_deref().and_then(&button)
                {
                    result.store(index, Ordering::SeqCst);
                    wake();
                    return;
                }
                if forward
                    && matches!(
                        event.action,
                        PanelAction::Click
                            | PanelAction::Wheel
                            | PanelAction::Hover
                            | PanelAction::Leave
                    )
                {
                    pending
                        .lock()
                        .expect("对话框事件队列被毒化")
                        .push_back(event);
                    wake();
                }
            }
        }));

        let mut owner = RECT::default();
        unsafe {
            let _ = GetWindowRect(current.hwnd, &mut owner);
        }
        let owner_was_enabled = unsafe { IsWindowEnabled(current.hwnd).as_bool() };
        if owner_was_enabled {
            unsafe {
                let _ = EnableWindow(current.hwnd, false);
            }
        }
        let height_duration =
            animation.map(|millis| Duration::from_millis(u64::from(millis.max(1))));
        let height_margin = template.shadow_margin();
        let height_animation = if height_duration.is_some() {
            // 先排版 / 贴好整帧但不显示，压到 1 点客户区再显示，然后由定时器展开。
            // 动画期间不画阴影（留白照旧），展开结束再补画。
            template.set_shadow_hidden(true);
            template.prepare_centered(owner, cloud_ui_types::LayoutMode::Vertical);
            let hwnd = template.hwnd();
            let mut rect = RECT::default();
            unsafe {
                let _ = GetWindowRect(hwnd, &mut rect);
            }
            let width = (rect.right - rect.left).max(1);
            let target = (rect.bottom - rect.top).max(1);
            let start = height_margin * 2 + 1;
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    width,
                    start,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            template.reveal();
            unsafe {
                let _ = SetTimer(Some(hwnd), HEIGHT_TIMER, ANIM_FRAME_MS, None);
            }
            Some(HeightAnimation {
                started: Instant::now(),
                from: start as f32,
                to: target as f32,
                width,
                closing: false,
            })
        } else {
            template.show_centered(owner, cloud_ui_types::LayoutMode::Vertical);
            None
        };
        // 键盘焦点要落在对话框上：自绘编辑框在嵌套循环里直接读键鼠 / IME 消息。
        unsafe {
            let _ = SetFocus(Some(template.hwnd()));
        }
        Ok(Self {
            template,
            result,
            owner: current.hwnd,
            owner_was_enabled,
            previous_focus,
            pending,
            on_event: RefCell::new(on_event),
            filter: RefCell::new(None),
            animator: RefCell::new(None),
            height_duration,
            height_animation: RefCell::new(height_animation),
            height_margin,
        })
    }

    /// 装一个消息过滤器（对话框内的自绘编辑框用）。
    pub(super) fn set_filter(&self, filter: MessageFilter) {
        *self.filter.borrow_mut() = Some(filter);
    }

    /// 装悬停过渡动画：定时器每帧调用一次，返回 `false` 时停止。
    pub(super) fn set_animator(&self, animator: impl FnMut(&DialogHandle) -> bool + 'static) {
        *self.animator.borrow_mut() = Some(Box::new(animator));
    }

    /// 卸掉消息过滤器；对话框内的编辑器要在恢复所有者焦点之前先析构。
    pub(super) fn clear_filter(&self) {
        *self.filter.borrow_mut() = None;
    }

    /// 面板模板；给需要在其上摆宿主窗口的对话框用。
    pub(super) fn template(&self) -> &Rc<AuxiliaryWindowTemplate> {
        &self.template
    }

    /// 对话框是否真的显示出来了；没显示时调用方不必建输入宿主。
    pub(super) fn is_visible(&self) -> bool {
        unsafe { IsWindowVisible(self.template.hwnd()).as_bool() }
    }

    /// 跑嵌套消息循环直到按钮返回 / 窗口销毁，返回按钮结果（取消 / 关闭为 `-1`）。
    pub(super) fn pump_value(&self) -> i32 {
        if !self.is_visible() {
            return -1;
        }
        let mut message = MSG::default();
        loop {
            let value = self.result.load(Ordering::SeqCst);
            if value != i32::MIN && !self.begin_close_animation() {
                return value;
            }
            if self.drain_pending() {
                continue;
            }
            let received = unsafe { GetMessageW(&mut message, None, 0, 0) };
            if !received.as_bool() {
                if received.0 == 0 {
                    // 把外层的 quit 还回去，别让应用以为消息循环已经结束。
                    unsafe { PostQuitMessage(0) };
                }
                return -1;
            }
            if message.message == WM_TIMER && message.wParam.0 == ANIM_TIMER {
                // 高度动画期间不跑悬停过渡：重画文档会把整帧重新贴回窗口、把高度顶回去。
                if self.height_animation.borrow().is_some() {
                    continue;
                }
                let mut animator = self.animator.borrow_mut();
                if let Some(run) = animator.as_mut() {
                    let keep = run(&DialogHandle {
                        template: Rc::clone(&self.template),
                        owner: self.owner,
                        result: Arc::clone(&self.result),
                    });
                    if !keep {
                        unsafe {
                            let _ = KillTimer(Some(self.template.hwnd()), ANIM_TIMER);
                        }
                    }
                }
                continue;
            }
            if message.message == WM_TIMER && message.wParam.0 == HEIGHT_TIMER {
                self.advance_height_animation();
                continue;
            }
            // 高度动画期间屏蔽输入：鼠标 / 键盘 / IME / 光标都不派给模板和自绘控件。
            if self.height_animation.borrow().is_some() && is_anim_input(message.message) {
                continue;
            }
            // 对话框内的自绘编辑框先处理键鼠 / IME / 光标计时。
            let action = self
                .filter
                .borrow_mut()
                .as_mut()
                .map_or(FilterAction::Pass, |filter| filter(&message));
            match action {
                FilterAction::Pass => unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                },
                FilterAction::Consumed => continue,
                FilterAction::Finish(value) => {
                    self.result.store(value, Ordering::SeqCst);
                    continue;
                }
            }
            if !unsafe { IsWindow(Some(self.template.hwnd())) }.as_bool() {
                return -1;
            }
            self.drain_pending();
        }
    }

    /// 把排队的点击 / 滚轮交给调用方；处理过事件返回 `true`。
    fn drain_pending(&self) -> bool {
        let mut handled = false;
        loop {
            let event = self
                .pending
                .lock()
                .expect("对话框事件队列被毒化")
                .pop_front();
            let Some(event) = event else {
                return handled;
            };
            handled = true;
            if let Some(handler) = self.on_event.borrow_mut().as_mut() {
                handler(
                    &event,
                    &DialogHandle {
                        template: Rc::clone(&self.template),
                        owner: self.owner,
                        result: Arc::clone(&self.result),
                    },
                );
            }
        }
    }

    /// 老接口：只关心 0–255 的按钮下标；取消 / 关闭都按 0 返回。
    pub(super) fn pump(&self) -> u8 {
        let value = self.pump_value();
        if (0..=i32::from(u8::MAX)).contains(&value) {
            value as u8
        } else {
            0
        }
    }

    /// 开始收起动画；返回 `true` 表示窗口先别销毁，等动画跑完。
    fn begin_close_animation(&self) -> bool {
        if self.height_duration.is_none() {
            return false;
        }
        if let Some(animation) = &*self.height_animation.borrow()
            && animation.closing
        {
            return true;
        }
        let hwnd = self.template.hwnd();
        // 收起动画也先去掉阴影；正在展开时阴影已经是透明的，不用再重画。
        if self.height_animation.borrow().is_none() {
            self.template.set_shadow_hidden(true);
            let mut owner = RECT::default();
            unsafe {
                let _ = GetWindowRect(self.owner, &mut owner);
            }
            self.template
                .show_centered(owner, cloud_ui_types::LayoutMode::Vertical);
        }
        let mut rect = RECT::default();
        unsafe {
            let _ = GetWindowRect(hwnd, &mut rect);
        }
        let current = (rect.bottom - rect.top).max(1) as f32;
        let target = self.height_margin as f32 * 2.0 + 1.0;
        if current <= target + 0.5 {
            return false;
        }
        *self.height_animation.borrow_mut() = Some(HeightAnimation {
            started: Instant::now(),
            from: current,
            to: target,
            width: (rect.right - rect.left).max(1),
            closing: true,
        });
        unsafe {
            let _ = SetTimer(Some(hwnd), HEIGHT_TIMER, ANIM_FRAME_MS, None);
        }
        true
    }

    /// 推进高度动画一帧：只改窗口高度，贴图还是打开时那张整帧，按窗口裁。
    fn advance_height_animation(&self) {
        let Some(duration) = self.height_duration else {
            return;
        };
        let hwnd = self.template.hwnd();
        let mut slot = self.height_animation.borrow_mut();
        let Some(animation) = slot.as_mut() else {
            unsafe {
                let _ = KillTimer(Some(hwnd), HEIGHT_TIMER);
            }
            return;
        };
        let total = duration.as_secs_f32().max(f32::EPSILON);
        let t = (animation.started.elapsed().as_secs_f32() / total).clamp(0.0, 1.0);
        let eased = if animation.closing {
            ease_in_out_cubic(t)
        } else {
            ease_out_cubic(t)
        };
        let height = animation.from + (animation.to - animation.from) * eased;
        set_window_height(hwnd, animation.width, height.round() as i32);
        if t >= 1.0 {
            let closing = animation.closing;
            *slot = None;
            unsafe {
                let _ = KillTimer(Some(hwnd), HEIGHT_TIMER);
            }
            if !closing {
                // 展开结束：恢复阴影并重画这一帧（留白没变，窗口几何不跳）。
                self.template.set_shadow_hidden(false);
                let mut owner = RECT::default();
                unsafe {
                    let _ = GetWindowRect(self.owner, &mut owner);
                }
                self.template
                    .show_centered(owner, cloud_ui_types::LayoutMode::Vertical);
            }
        }
    }
}

/// 只改窗口高度（宽度与位置不动）。
fn set_window_height(hwnd: HWND, width: i32, height: i32) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            width.max(1),
            height.max(1),
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// 高度动画期间要吞掉的输入消息。
fn is_anim_input(message: u32) -> bool {
    matches!(
        message,
        WM_MOUSEMOVE
            | WM_MOUSELEAVE
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_LBUTTONDBLCLK
            | WM_RBUTTONDOWN
            | WM_RBUTTONUP
            | WM_MOUSEWHEEL
            | WM_SETCURSOR
            | WM_KEYDOWN
            | WM_KEYUP
            | WM_CHAR
            | WM_IME_CHAR
            | WM_IME_STARTCOMPOSITION
            | WM_IME_COMPOSITION
            | WM_IME_ENDCOMPOSITION
            | WM_IME_NOTIFY
            | WM_NCLBUTTONDOWN
            | WM_NCLBUTTONDBLCLK
    )
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn ease_in_out_cubic(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

impl Drop for BlockingPanel {
    fn drop(&mut self) {
        if self.owner_was_enabled {
            unsafe {
                let _ = EnableWindow(self.owner, true);
            }
        }
        if let Some(focus) = self.previous_focus
            && unsafe { IsWindow(Some(focus)) }.as_bool()
        {
            unsafe {
                let _ = SetFocus(Some(focus));
            }
        }
    }
}
