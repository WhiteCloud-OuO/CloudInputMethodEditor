//! 文本服务对象 [`TextService`]：每线程一个，实现 `ITfTextInputProcessor`（激活 / 停用，[`processor`]）、
//! `ITfKeyEventSink`（收键，[`key_sink`]）与显示属性提供者（[`display`]）。
//! 连 Server 在 [`connection`]，中英模式在 [`mode`]，往文档写字在 [`document`]。

mod connection;
mod display;
mod document;
mod key_sink;
mod launch;
mod menu;
mod mode;
mod next;
mod processor;

pub(crate) use launch::install_dir;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_SPACE;
use windows::Win32::UI::TextServices::{
    ITfDisplayAttributeProvider, ITfKeyEventSink, ITfLangBarItemButton, ITfSource,
    ITfTextInputProcessor, ITfTextInputProcessorEx, ITfThreadMgr, ITfUIElementMgr,
};
use windows::core::{ComObject, GUID, implement};

use cloudime_platform::protocol::{InputMode, InputSettings};

use super::composition::Shared;
use super::key::KeyTap;
use super::mode::ModeState;
use super::mode::sink::Advice;
use super::poll::PollTimer;
use super::uielement::ActiveElement;
use crate::client::EngineClient;
use crate::client::pipe::PipeStream;

/// 连 Server 的会话客户端，与编辑会话 / 轮询定时器共享（STA 单线程）。连不上时为 `None`，键照样放行。
pub(crate) type SharedClient = Rc<RefCell<Option<EngineClient<PipeStream>>>>;

/// 智能符号空格按住的阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpaceHold {
    /// 还没到 1000ms，等松开或者定时器。
    Pending(Instant),
    /// 按住满 1000ms，定时器已经把普通空格补上了；等真正的 key up 收尾，不再重复上屏。
    Fired,
}

/// 空格按住多久之后直接补一个普通空格（不等松开）。
pub(crate) const SPACE_HOLD: Duration = Duration::from_millis(1000);

/// 连不上 Server 后隔多久再试（每次尝试都在应用的 UI 线程上，不能每键都试）。
const RECONNECT_INTERVAL: Duration = Duration::from_secs(2);

/// 一个 TSF 文本服务实例（每线程一个）。
#[implement(
    ITfTextInputProcessor,
    ITfTextInputProcessorEx,
    ITfKeyEventSink,
    ITfDisplayAttributeProvider
)]
pub struct TextService {
    /// 激活时拿到的线程管理器，停用时用它反注册。
    thread_mgr: RefCell<Option<ITfThreadMgr>>,

    /// TSF 分配的 client id。
    client_id: Cell<u32>,

    /// 引擎层。
    engine: SharedClient,

    /// 跨按键存活的组句状态。
    pub(crate) shared: Rc<Shared>,

    /// 云联想轮询定时器；挂失败时为 `None`，退化为只在按键时收重排结果。
    poll_timer: RefCell<Option<PollTimer>>,

    /// UIElement 管理器（激活时从线程管理器 QI）；拿不到就不支持 UI-less。
    pub(crate) ui_element_mgr: RefCell<Option<ITfUIElementMgr>>,

    /// 当前活着的候选元素（UI-less / opt-in 宿主）。
    pub(crate) ui_element: RefCell<Option<ActiveElement>>,

    /// 上次连 Server 失败的时间，按 [`RECONNECT_INTERVAL`] 退避。
    last_connect_failure: Cell<Option<Instant>>,

    /// 刚由输入法自己 `SendInput` 重放回应用的那个虚拟键码：下一次 `OnTestKeyDown` 见到它**不能再吃**
    /// （否则应用还是拿不到）。别的键先到就把标记作废（那次重放没回来）。见 `key_sink.rs::replay_to_app`。
    replaying: Cell<Option<u32>>,

    /// 上一次空格按下被输入法吃掉（智能符号等松开再决定）：只有这种空格才需要把 key up 转给 Server。
    /// `Pending` = 还没到 1000ms；`Fired` = 已经由轮询定时器补了普通空格，等真正的 key up 来收尾。
    space_hold: Cell<Option<SpaceHold>>,

    /// 候选窗口显示时吞掉的 Menu 键（VK_APPS）按下：松开那一拍也要吞掉，避免应用弹出上下文菜单。
    menu_key_swallowed: Cell<bool>,

    /// 中 / 英模式（单击选中的切换键翻转，见 `InputSettings`），与语言栏按钮共用。
    mode_state: Rc<ModeState>,

    /// 登记在系统语言栏上的中 / 英按钮；停用时反注册。
    mode_button: RefCell<Option<ITfLangBarItemButton>>,

    /// 「输入法开 / 关」compartment 的事件回调；停用时撤掉。
    mode_sinks: RefCell<Advice>,

    /// 线程焦点通知（source + cookie），见 [`super::focus`]；停用时撤掉。
    focus_sink: RefCell<Option<(ITfSource, u32)>>,

    /// 单击中英切换键切中英的判定。
    key_tap: KeyTap,

    /// 语言 profile 通知挂上后的 cookie；挂一次就够（见 [`super::profile`]）。
    profile_cookie: Cell<Option<u32>>,

    /// Ctrl + Alt + Space 切换键当前是否已登记为保留键（`InputSettings::switch_mode` 勾了它时才有）。
    switch_preserved: Cell<bool>,

    /// 两个固定内置热键（Ctrl + Alt + . 简繁、Ctrl + Alt + , 标点）是否已登记为保留键。
    hotkeys_preserved: Cell<bool>,

    /// 刚补完一对空成对符号时的瞬态退格保留键是否已登记。
    pair_backspace_preserved: Cell<bool>,

    /// 当前登记成 TSF 保留键的脚本组合热键（GUID + 虚拟键码）。
    script_preserved: RefCell<Vec<ScriptPreservedKey>>,

    /// 脚本组合热键是否已经按当前设置登记过。`apply_input_settings` 的设置去重不能连这次登记一起跳过：
    /// 实例刚建、`thread_mgr` 还没就绪时可能先应用过一次设置，之后再收到相同设置就只该补登记。
    script_hotkeys_synced: Cell<bool>,

    /// 上一次应用过的按键行为设置；与 Server 下发的一致时就不重复应用
    /// （每一拍 `SyncMode` 都带着它，见 [`TextService_Impl::apply_input_settings`]）。
    pub(crate) input_settings: RefCell<Option<InputSettings>>,

    /// 「不处于输入状态时自动禁用输入法」当前是不是我们关掉的：只放回自己关掉的，
    /// 用户手动 Ctrl + Space 禁用的不碰（见 [`TextService_Impl::sync_auto_disable`]）。
    auto_disabled: Cell<bool>,

    /// 这次切模式是谁引发的：只进日志，用于定位「我没动它自己切了中英」（见 [`TextService_Impl::switch_mode`]）。
    switch_source: Cell<&'static str>,

    /// `OnTestKeyDown` 预检数字 / 标点：Server 回 Consumed 时缓存结果给 `OnKeyDown` 应用，
    /// 回 Passthrough 时在 Test 阶段直接放行、不替应用插入。见 `key_sink.rs::preflight_direct`。
    pending_preflight: RefCell<Option<next::QueryOutcome>>,

    /// 上一次在 Test 阶段放行的按键消息指纹 `(vk, lparam, GetMessageTime)`：
    /// WinForms / `msctf` 可能对同一条 `WM_KEYDOWN` 调两次 `OnTestKeyDown`，靠它避免重复问 Server。
    last_passthrough_key: Cell<Option<(u32, isize, i32)>>,
}

thread_local! {
    /// 本线程当前激活的文本服务，供 compartment 回调 / 轮询定时器切模式。`Activate` 设、`Deactivate` 清。
    static ACTIVE: RefCell<Option<ComObject<TextService>>> = const { RefCell::new(None) };

    /// Server 要不要整篇文本快照（`ServerMessage::ModeSync` 的 `want_document`）：下一次起组句时读一份。
    static WANT_DOCUMENT: Cell<bool> = const { Cell::new(false) };
}

/// 已登记的脚本全局热键；`OnPreservedKey` 按 GUID 找回虚拟键码。
#[derive(Clone, Copy)]
struct ScriptPreservedKey {
    guid: GUID,
    modifiers: u16,
    key: u32,
}

/// Server 在一次同步里请我们下次带上整篇文本（脚本要用 `cloudime.text.*`）。
pub(super) fn on_document_request(want: bool) {
    WANT_DOCUMENT.with(|cell| cell.set(want));
}

/// 组句 / 成对补全状态变了，同步瞬态退格保留键的登记。
pub(super) fn on_pair_backspace_changed() {
    with_active(TextService_Impl::sync_pair_backspace_preserved_key);
}

/// 现在要不要读整篇：起组句时问一次（读了就随光标前文一起送走）。
pub(super) fn want_document() -> bool {
    WANT_DOCUMENT.with(Cell::get)
}

pub(super) fn with_active(f: impl FnOnce(&TextService_Impl)) {
    let service = ACTIVE.with(|active| active.borrow().clone());
    if let Some(service) = service {
        f(&service);
    }
}

/// 本线程此刻的焦点状态：在不在可输入文本区域、Caps Lock 亮不亮。轮询取模式时顺路带给 Server
/// （状态切换提示据此判断「在不在输入状态」、以及给「中 / 英」按钮选「A」图标）。
pub(super) fn text_focus_state() -> (bool, bool) {
    let mut in_text_input = false;
    with_active(|service| {
        in_text_input = service
            .thread_mgr
            .borrow()
            .as_ref()
            .is_some_and(crate::com::context::in_text_input);
    });
    (in_text_input, crate::com::key::event::caps_lock_on())
}

/// 用户点了语言栏的中 / 英按钮（见 [`ModeButton`](crate::com::mode::ModeButton)）：中英翻转；
/// 禁用时（图标是「禁」）点一下回到中文。
pub(super) fn toggle_mode() {
    with_active(|service| {
        service.switch_source.set("语言栏中 / 英按钮");
        let next = if service.mode_state.disabled() || service.mode_state.english() {
            InputMode::Chinese
        } else {
            InputMode::English
        };
        service.set_mode(next);
    });
}

/// 右键点了语言栏的中 / 英按钮：在 `point`（屏幕坐标）弹菜单。
pub(super) fn show_indicator_menu(point: POINT) {
    with_active(|service| service.show_indicator_menu(point));
}

/// 「输入法开 / 关」compartment 变了（见 [`sink`](crate::com::mode::sink)）：系统的 Ctrl + Space。
pub(super) fn on_keyboard_open_changed() {
    with_active(TextService_Impl::sync_from_keyboard_open);
}

/// 本线程得到 / 失去了键盘焦点（见 [`super::focus`]）。
pub(super) fn on_thread_focus(foreground: bool) {
    with_active(|service| service.set_thread_focus(foreground));
}

/// 轮询发现前台会话没连着 Server（见 [`super::poll`]）：补连一次。
pub(super) fn on_reconnect_tick() {
    with_active(|service| {
        service.ensure_connected();
    });
}

/// 轮询取到了 Server 的全局状态（见 [`super::poll`]）；与当前相同就不动。
pub(super) fn on_mode_sync(mode: InputMode) {
    with_active(|service| service.adopt_mode(mode));
}

/// 轮询在前台的一拍、模式已跟上 Server：转换模式不一致就写回，别让系统恢复的旧值改掉任务栏指示。
pub(super) fn on_indicator_tick() {
    with_active(TextService_Impl::restore_indicator);
}

/// 轮询取回了 Server 下发的按键行为设置（见 [`super::poll`]）：切换键 / 内置英文模式改了就地应用。
pub(super) fn on_input_settings(input: InputSettings) {
    with_active(|service| service.apply_input_settings(input));
}

impl TextService {
    #[allow(clippy::new_without_default)] // 有 lock_module 副作用
    pub fn new() -> Self {
        crate::com::lock_module();
        let engine: SharedClient = Rc::new(RefCell::new(None));
        Self {
            thread_mgr: RefCell::new(None),
            client_id: Cell::new(0),
            shared: Shared::new(engine.clone()),
            engine,
            poll_timer: RefCell::new(None),
            ui_element_mgr: RefCell::new(None),
            ui_element: RefCell::new(None),
            last_connect_failure: Cell::new(None),
            replaying: Cell::new(None),
            space_hold: Cell::new(None),
            menu_key_swallowed: Cell::new(false),
            mode_state: ModeState::new(),
            mode_button: RefCell::new(None),
            mode_sinks: RefCell::new(Vec::new()),
            focus_sink: RefCell::new(None),
            key_tap: KeyTap::default(),
            switch_source: Cell::new("未标注"),
            profile_cookie: Cell::new(None),
            switch_preserved: Cell::new(false),
            hotkeys_preserved: Cell::new(false),
            pair_backspace_preserved: Cell::new(false),
            script_preserved: RefCell::new(Vec::new()),
            script_hotkeys_synced: Cell::new(false),
            input_settings: RefCell::new(None),
            auto_disabled: Cell::new(false),
            pending_preflight: RefCell::new(None),
            last_passthrough_key: Cell::new(None),
        }
    }
}

impl Drop for TextService {
    fn drop(&mut self) {
        crate::com::unlock_module();
    }
}

impl TextService_Impl {
    /// 空格按住满 1000ms：不再等松开，马上把普通空格补上（给 Server 发一次 `pressed=false`）。
    /// 由轮询定时器每 80ms 看一眼；`Fired` 之后真正的 key up 只收尾、不会再上屏。
    pub(crate) fn flush_held_space(&self) {
        let Some(SpaceHold::Pending(at)) = self.space_hold.get() else {
            return;
        };
        if at.elapsed() < SPACE_HOLD {
            return;
        }
        let mut event = self.key_event(u32::from(VK_SPACE.0));
        event.pressed = false;
        let response = {
            let Ok(mut guard) = self.engine.try_borrow_mut() else {
                return;
            };
            let Some(client) = guard.as_mut() else {
                return;
            };
            // 先记「已补」再发：同一线程不会插进 key up；发送失败也在下面断开，不会重复补。
            self.space_hold.set(Some(SpaceHold::Fired));
            client.key(event)
        };
        match response {
            Ok(response) => self.apply_poll_commit(&response.frame, response.commit),
            Err(error) => {
                crate::com::log::log(&format!("长按空格补空格失败，断开，下一键重连: {error}"));
                *self.engine.borrow_mut() = None;
                self.shared.end_composing();
            }
        }
    }

    /// 进程内候选窗的高亮滑动动画走一拍。
    pub(crate) fn animate_in_process_candidates(&self) {
        self.shared.animate_in_process_candidates();
    }
}
