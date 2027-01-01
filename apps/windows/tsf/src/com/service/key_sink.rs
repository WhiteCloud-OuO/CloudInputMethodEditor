//! `ITfKeyEventSink`：所有键先经 `OnTestKeyDown` 判吃不吃（[`TextService_Impl::would_eat`]，与 Router 的分派对齐），
//! 吃的键在 `OnKeyDown` 里转发给 Server 并按结果更新文档；单击中英切换键（缺省单击 Shift，由
//! [`InputSettings`](cloudime_platform::protocol::InputSettings) 下发）的判定与保留键命中也在这里。
//! 上下文禁了键盘（密码框，见 [`context`](crate::com::context)）时没在组句的键一律放行。

use windows::Win32::Foundation::{FALSE, LPARAM, TRUE, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_APPS, VK_BACK, VK_CAPITAL, VK_ESCAPE, VK_INSERT, VK_SPACE,
};
use windows::Win32::UI::TextServices::{ITfContext, ITfKeyEventSink_Impl};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, GetMessageTime};
use windows::core::{BOOL, GUID, Interface, Ref, Result};

use std::time::Instant;

use cloudime_platform::protocol::{IndicatorCommand, KeyEvent, KeyOutcome, ScriptHotkey};

use super::SpaceHold;
use super::TextService_Impl;
use super::next::{Next, QueryOutcome};
use crate::com::composition::{Update, flush_pending_caret_shift, preedit_string};
use crate::com::key::event::{
    caps_lock_on, clear_caps_lock, ctrl_down, is_edit, is_letter, is_nav, shift_down,
    switch_shift_down, to_key_event,
};
use crate::com::key::preserved;
use crate::com::log::log;

impl ITfKeyEventSink_Impl for TextService_Impl {
    /// 失焦：把敲了一半的拼音原样落定。焦点本身交给
    /// [`TextService_Impl::set_thread_focus`]；切窗口时这条回调不触发，靠的是 [`crate::com::focus`]。
    fn OnSetFocus(&self, fforeground: BOOL) -> Result<()> {
        let foreground = fforeground.as_bool();
        if !foreground {
            self.menu_key_swallowed.set(false);
            self.commit_pending();
        }
        self.set_thread_focus(foreground);
        Ok(())
    }

    /// 所有键（含之后被吃掉的）都先经过这里，Shift 单击的判定放在这一层。
    fn OnTestKeyDown(&self, pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        let started = Instant::now();
        let vk = wparam.0 as u32;
        // 刚补发的退格 / 删除键：这是给应用自己的，别再吃一遍（否则会递归）。
        if self.shared.is_injected_key(vk as u16) {
            return Ok(FALSE);
        }
        self.drop_unclaimed_preflight(vk, lparam);
        if vk != u32::from(VK_BACK.0) && !is_modifier_key(vk) {
            self.shared.disarm_pair_backspace();
        }
        self.note_key_down(vk, lparam);
        if self.keyboard_disabled(&pic) {
            return Ok(FALSE);
        }
        if vk == u32::from(VK_APPS.0) && self.menu_key_swallow_active() {
            self.menu_key_swallowed.set(true);
            return Ok(TRUE);
        }
        if self.char_width_hotkey(vk) {
            return Ok(TRUE);
        }
        // 有 `key` 触发脚本（`script_wants_text`）或智能符号（`smart_symbols`）：**没在组句时每个按键**前
        // 现读一份光标前文（异步只读会话）。读发生在这一键之后，于是下一次按键时拿到的就是「上一键之后」的
        // 文档 —— 自动序号按 `Enter` 时 `cloudime.context` 里已经有刚敲的 `1.`；智能符号按空格时也能看到
        // 光标前那个字（挂在这一层是因为它对**所有**键都调，见上面注释）。
        // 组句里不另读：那份前文由起组句那次读写会话送，且组句期间不变。
        // 智能符号只在中文状态、正常接管的程序里需要，英文模式 / 名单程序不额外读。
        let event = self.key_event(vk);
        if let Some(eat) = self.preflight_direct(&pic, &event, lparam) {
            return Ok(eat.into());
        }
        let eat = self.would_eat(&event);
        let caret_changed = !eat
            && !self.raw_input()
            && !self.mode_state.disabled()
            && caret_invalidates_local_before(&event);
        if caret_changed && let Ok(context) = pic.ok() {
            self.notify_caret_changed(context.as_raw() as u64, vk);
        }
        let settings = self.input_settings.borrow();
        let input = settings.as_ref();
        let smart_text = input.is_some_and(|input| {
            input.smart_symbols
                && !input.raw_input
                && !self.mode_state.disabled()
                && !self.mode_state.english()
        });
        if !caret_changed
            && (smart_text || input.is_some_and(|input| input.script_wants_text))
            && !self.shared.composing()
            && let Ok(context) = pic.ok()
        {
            crate::com::edit::request_surrounding_now(
                context,
                self.client_id.get(),
                self.engine.clone(),
            );
        }
        crate::com::log::timing(format_args!(
            "时序 test_us={} vk={vk} eat={eat}",
            started.elapsed().as_micros()
        ));
        Ok(eat.into())
    }

    fn OnKeyDown(&self, pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        let started = Instant::now();
        let vk = wparam.0 as u32;
        if self.shared.take_injected_key(vk as u16) {
            return Ok(FALSE);
        }
        if vk != u32::from(VK_BACK.0) && !is_modifier_key(vk) {
            self.shared.disarm_pair_backspace();
        }
        self.note_key_down(vk, lparam);
        if self.keyboard_disabled(&pic) {
            return Ok(FALSE);
        }
        if vk == u32::from(VK_APPS.0) && self.menu_key_swallow_active() {
            self.menu_key_swallowed.set(true);
            return Ok(TRUE);
        }
        if self.char_width_hotkey(vk) {
            self.send_indicator(IndicatorCommand::ToggleCharWidthType);
            return Ok(TRUE);
        }
        // UI-less 标志在激活后才写进线程管理器：第一键发 Server 前先刷新，服务端才能从第一帧就收窗。
        self.sync_ui_less();
        let event = self.key_event(vk);
        if let Some(outcome) = self.pending_preflight.borrow_mut().take() {
            return Ok(self.apply_key_outcome(pic, &event, outcome).into());
        }
        // 只有「没组句时的智能符号空格」要靠松开那一拍决定出符号还是空格本身；
        // 组句里的空格在按下那一拍就已经选词上屏，不需要再转发 key up。
        let smart_space = vk == u32::from(VK_SPACE.0)
            && smart_space_key_for(
                &event,
                self.shared.composing(),
                self.shared.hides_inline_preedit(),
                self.input_settings
                    .borrow()
                    .as_ref()
                    .is_some_and(|input| input.smart_symbols),
            );
        let handled = self.handle_key(pic, event);
        // 空格按住：先记 Pending，轮询定时器满 1000ms 直接补普通空格（不等松开）。
        // 自动重复的 keydown 不重置计时；`Fired` 之后一直吃到真正的 key up。
        if vk == u32::from(VK_SPACE.0) {
            if smart_space && handled {
                if self.space_hold.get().is_none() {
                    self.space_hold
                        .set(Some(SpaceHold::Pending(Instant::now())));
                }
            } else {
                self.space_hold.set(None);
            }
        } else {
            self.space_hold.set(None);
        }
        crate::com::log::timing(format_args!(
            "时序 down_us={} vk={vk} handled={handled}",
            started.elapsed().as_micros()
        ));
        Ok(handled.into())
    }

    fn OnTestKeyUp(&self, _pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        let vk = wparam.0 as u32;
        self.last_passthrough_key.set(None);
        self.note_key_up(vk, lparam);
        // 成对补全的方向键如果被修饰键挡住，等键抬起再发（`Shift + 9` 打 `(` 的常见路径）。
        flush_pending_caret_shift(&self.shared);
        if vk == u32::from(VK_APPS.0) && self.menu_key_swallowed.get() {
            return Ok(TRUE);
        }
        // TSF 只在 `OnTestKeyUp` 答「吃」时才继续调 `OnKeyUp`：智能符号空格必须在这里认领，
        // 否则按下被吃掉、松开没人处理，空格就彻底没反应（真机踩过）。
        if vk == u32::from(VK_SPACE.0)
            && self.space_hold.get().is_some()
            && !self.raw_input()
            && !self.mode_state.disabled()
        {
            return Ok(TRUE);
        }
        Ok(FALSE)
    }

    fn OnKeyUp(&self, pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        let vk = wparam.0 as u32;
        self.last_passthrough_key.set(None);
        self.note_key_up(vk, lparam);
        flush_pending_caret_shift(&self.shared);
        if vk == u32::from(VK_APPS.0) && self.menu_key_swallowed.take() {
            return Ok(TRUE);
        }
        if vk == u32::from(VK_SPACE.0)
            && !self.raw_input()
            && !self.mode_state.disabled()
            && let Some(hold) = self.space_hold.take()
        {
            if let SpaceHold::Pending(_) = hold {
                // 没按满 1000ms：松开这一拍再决定是智能符号还是空格本身。
                let mut event = self.key_event(vk);
                event.pressed = false;
                let _ = self.forward_key(pic, event);
            }
            // `Fired`：定时器已经补过普通空格，这里只把 key up 收掉。
            return Ok(TRUE);
        }
        Ok(FALSE)
    }

    /// 保留键命中：Ctrl + Alt + Space 切中英，Ctrl + Alt + . 切简繁，Ctrl + Alt + , 切标点。
    /// 禁用时都不接管（按键还给应用）。
    fn OnPreservedKey(&self, pic: Ref<ITfContext>, rguid: *const GUID) -> Result<BOOL> {
        let guid = unsafe { *rguid };
        log(&format!("保留键命中 guid={guid:?}"));
        // 保留键可能吞掉第二个键（如 Ctrl + Alt + Space 里的 Space），按着的切换键抬起时不能算单击。
        self.key_tap.cancel();
        if self.keyboard_disabled(&pic) || self.mode_state.disabled() {
            return Ok(FALSE);
        }
        // 刚补完一对空成对符号时的瞬态退格：核对光标前后正是这一对就左右一起删，否则按普通退格。
        if guid == preserved::GUID_PAIR_BACKSPACE {
            self.shared.disarm_pair_backspace();
            let Some((opener, closer)) = self.shared.take_pair_chars() else {
                self.shared.clear_pair_insert();
                self.inject_single_backspace();
                return Ok(TRUE);
            };
            let Ok(context) = pic.ok() else {
                self.shared.clear_pair_insert();
                self.inject_single_backspace();
                return Ok(TRUE);
            };
            // 退格没经过 Server，顺手让它清掉 pending_close 与数字计数，免得下一次敲右半边被误判成跳过。
            self.notify_caret_changed(context.as_raw() as u64, u32::from(VK_BACK.0));
            if let Err(error) = crate::com::edit::request_pair_backspace(
                context,
                self.client_id.get(),
                self.shared.clone(),
                opener,
                closer,
            ) {
                log(&format!("请求空对退格会话失败: {error}"));
                self.shared.clear_pair_insert();
                self.inject_single_backspace();
            }
            return Ok(TRUE);
        }
        // 脚本全局热键：只在中文输入状态抢占；英文状态放行给应用。
        if let Some(hotkey) = self
            .script_preserved
            .borrow()
            .iter()
            .find(|hotkey| hotkey.guid == guid)
            .copied()
        {
            if self.mode_state.english() {
                return Ok(FALSE);
            }
            return Ok(self.handle_key(pic, self.key_event(hotkey.key)).into());
        }
        // 非全拼的 Ctrl+Alt+U：只在中文状态接管；全拼直接按 u，不走这个保留键。
        if matches!(guid, preserved::GUID_MODE_U | preserved::GUID_MODE_V) {
            if self.mode_state.english() || self.raw_input() {
                return Ok(FALSE);
            }
            let vk = if guid == preserved::GUID_MODE_U {
                u32::from(b'U')
            } else {
                u32::from(b'V')
            };
            return Ok(self.forward_key(pic, self.key_event(vk)).into());
        }
        if guid == preserved::GUID_SWITCH_MODE {
            self.switch_source.set("保留键 Ctrl + Alt + Space");
            self.set_english_mode(!self.mode_state.english());
            return Ok(true.into());
        }
        let command = if guid == preserved::GUID_TOGGLE_SIMP_TRAD {
            IndicatorCommand::ToggleSimpTrad
        } else if guid == preserved::GUID_TOGGLE_PUNCTUATION {
            IndicatorCommand::TogglePunctuation
        } else {
            return Ok(FALSE);
        };
        self.send_indicator(command);
        Ok(true.into())
    }
}

impl TextService_Impl {
    /// 候选窗口显示时把 Menu 键当辅助修饰键：吞掉它自己的按下 / 抬起，应用就不会弹出上下文菜单。
    /// 不在输入法接管状态（隐藏候选窗名单 / 禁用）时仍原样交给应用。
    fn menu_key_swallow_active(&self) -> bool {
        self.shared.composing() && !self.raw_input() && !self.mode_state.disabled()
    }

    /// 没在组句时看上下文有没有禁键盘（密码框）：禁了整键放行、不组句。组句中不看——那段组句是我们自己的，
    /// 应用要禁会先终止它。每键两次 compartment 读取，微秒级。
    fn keyboard_disabled(&self, pic: &Ref<ITfContext>) -> bool {
        if self.shared.composing() {
            return false;
        }
        let Ok(context) = pic.ok() else {
            return false;
        };
        let disabled = crate::com::context::keyboard_disabled(context);
        if disabled {
            log("上下文禁用键盘（密码框），放行");
        }
        disabled
    }

    pub(super) fn key_event(&self, vk: u32) -> KeyEvent {
        to_key_event(vk, self.mode_state.english())
    }

    fn note_key_down(&self, vk: u32, lparam: LPARAM) {
        let keys = self.mode_state.switch_keys();
        let side = self.mode_state.switch_shift_side();
        // 认着的切换键这一刻**物理按着**没有：`Shift + "` 里的 Shift 就是被当修饰键用的，
        // 抬起时不算单击（TSF 对修饰键的投递顺序不保证，光靠 tap 里「别的键一动就作废」会漏）。
        // Shift 只查配置选中的那一侧（`both` 时两侧任一）；未选中侧不参与单击判定。
        let switch_held = (keys.shift && switch_shift_down(side)) || (keys.control && ctrl_down());
        self.key_tap.key_down(vk, lparam, keys, side, switch_held);
    }

    fn note_key_up(&self, vk: u32, lparam: LPARAM) {
        if vk == u32::from(VK_CAPITAL.0) {
            self.mode_state.notify();
        }
        let keys = self.mode_state.switch_keys();
        let side = self.mode_state.switch_shift_side();
        // 切换键还物理按着的那次抬起是 TSF 的重复通知，不作数也不清标记（见 `KeyTap::key_up`）
        let switch_held = (keys.shift && switch_shift_down(side)) || (keys.control && ctrl_down());
        let tapped = self.key_tap.key_up(vk, lparam, keys, side, switch_held);
        if !tapped || self.mode_state.disabled() {
            return;
        }
        log(&format!("单击切换键（vk={vk}）切模式"));
        // Caps Lock 亮着时单击选中的切换键（缺省两侧 Shift）：先取消大写锁定，再切英文（与微软拼音一致）。
        if caps_lock_on() {
            self.switch_source.set("单击切换键（Caps 亮着）");
            clear_caps_lock();
            self.set_english_mode(true);
        } else {
            self.switch_source.set("单击切换键");
            self.set_english_mode(!self.mode_state.english());
        }
    }

    /// 内置热键 `Shift + Space`：翻转全角 / 半角字符（中英模式、组句中一律生效）。
    fn char_width_hotkey(&self, vk: u32) -> bool {
        vk == u32::from(VK_SPACE.0)
            && !self.raw_input()
            && !self.mode_state.disabled()
            && shift_down()
    }

    /// 这个键吃不吃，与 Router 的分派对齐；`OnTestKeyDown` 用，无副作用。判定见 [`eats_key`]。
    ///
    /// 带 Ctrl/Alt/Win 的组合一律归应用；
    /// 没在组句时字母只有「中文模式、Caps 灭、没按 Shift」才吃——英文模式与 Caps 亮着的字母归应用
    /// （英文模式纯直通，Caps 只管大小写）；Shift 敲的大写也吃，
    /// 让它起一段组句；
    /// 组句中功能键 / 方向键 / 可打印字符都吃；没在组句时数字 / 标点也先「测吃」送去转全角（中英各有一份开关），
    /// Server 不转的回 Passthrough 再放行。
    fn would_eat(&self, event: &KeyEvent) -> bool {
        // 刚由输入法自己重放回应用的那个键：不能再吃（否则应用还是拿不到）。
        // 别的键先到就把标记作废 —— 那次重放的键没回来（比如前台换了窗口），别误伤后面的同键按键。
        if is_replay(&self.replaying, event.virtual_key) {
            return false;
        }
        // 这个程序在「不显示候选框」名单里（`[candidate] program_list_of_hiding_candidate`），
        // 或者输入法被禁用（Ctrl + Space）：完全不接管
        if self.raw_input() || self.mode_state.disabled() {
            return false;
        }
        // 修饰键本身不吃（见 [`is_modifier_key`]）：这一拍与「Ctrl 组合要不要接管」无关。
        if is_modifier_key(event.virtual_key) {
            return false;
        }
        // 候选窗口显示时只按 Menu 的组合键由输入法接管：快速定位 / 快速以词定字（Server 再分派）。
        // Menu 本身已在 OnTestKeyDown / OnKeyDown 吞掉，应用看不到它按下，所以它带的键也不能漏给应用。
        if self.shared.composing() && event.modifiers.is_menu_only() {
            return true;
        }
        let settings = self.input_settings.borrow();
        let input = settings.as_ref();
        if smart_space_key(
            event,
            self.shared.composing(),
            input.is_some_and(|input| input.smart_symbols),
        ) {
            return true;
        }
        let shift_letter_compose = input.is_some_and(|input| input.shift_letter_compose);
        let full_width_chars = input.is_some_and(|input| input.full_width_chars);
        // 「为脚本提供全局热键」只在中文状态抢占：英文状态交给应用，别在按键 sink 里再吃掉。
        let script_global = input.is_some_and(|input| input.script_global_hotkeys);
        let script_key_allowed = !script_global || !event.modifiers.english_mode;
        // 脚本声明要的键（清单 `keys`）：没组句也先问一趟 Server —— 脚本不吃就重放回应用。
        // 只认**不带修饰键**的按键（见 [`wants_declared_key`]）：`Shift+Enter` 这类组合原样归应用。
        if script_key_allowed
            && input.is_some_and(|input| wants_declared_key(event, input.script_keys))
        {
            return true;
        }
        // 脚本在清单里声明的那几套修饰键（`combination_modifiers`）：组句与否都命中就送来问一趟，
        // 脚本不吃就回 Passthrough、按键原样归应用。一个组合键脚本都没有（`wanted` 为 0）时这条不生效。
        let wanted = input.map_or(0, |input| input.script_key_modifiers);
        if script_key_allowed && wants_script_key(event, wanted) {
            return true;
        }
        // 云输入候选上屏快捷键：只在组句里、精确匹配时送上来问一趟（Server 决定额外内容上有没有云候选）。
        if self.shared.composing() {
            let cloud: &[ScriptHotkey] = input.map_or(&[], |input| input.cloud_hotkeys.as_slice());
            if wants_cloud_commit_key(event, cloud) {
                return true;
            }
        }
        // 「键位映射参考」那套组合键（`InputSettings::key_map_modifiers` / `key_map_key`）：
        // `Ctrl+Alt` / `Alt+Shift` 那几套不在 `eats_key` 的 `ctrl_combo` 里，靠这一条在组句里送到 Server。
        let hotkey = input.map_or((0, 0), |input| (input.key_map_modifiers, input.key_map_key));
        eats_key(
            event,
            self.shared.composing(),
            shift_letter_compose,
            full_width_chars,
            hotkey,
        )
    }

    /// 把已经吃下、Server 又没接管的键**重放回应用**：`SendInput` 注入一次同样的键（修饰键不用注入，
    /// 用户手上还按着），并给下一次 `OnTestKeyDown` 打个「这是我注入的、别吃」的标记。
    fn replay_to_app(&self, event: &KeyEvent) {
        self.replaying.set(Some(event.virtual_key));
        let m = event.modifiers;
        if m.ctrl || m.alt || m.shift || m.win || m.menu {
            // 按住修饰键的组合：**立刻**注入 —— 延后的话用户多半已经松开修饰键，应用只看到光秃秃的
            // 那个键（`Ctrl+C` 变成 `c`，复制失效）；组合键在 Chromium 里也不受「自动重复」影响。
            crate::com::key::event::send_key(event.virtual_key);
        } else {
            // 不带修饰键的键（`Enter` / `Tab` 这类）：延后到物理键松开再注入，免得被当成自动重复丢掉。
            crate::com::key::event::send_key_deferred(event.virtual_key);
        }
        log(&format!(
            "Server 没接管，重放回应用 vk={}",
            event.virtual_key
        ));
    }

    /// 当前设置是不是「完全不接管」（名单里的程序）。
    fn raw_input(&self) -> bool {
        self.input_settings
            .borrow()
            .as_ref()
            .is_some_and(|input| input.raw_input)
    }

    /// 不吃的键绝不碰组句（否则光标一移，组句会把拼音重插到别处）。
    fn handle_key(&self, pic: Ref<ITfContext>, event: KeyEvent) -> bool {
        if !self.would_eat(&event) {
            return false;
        }
        self.forward_key(pic, event)
    }

    /// 退格保留键命中但核实/会话没走成时，回退为一次普通退格交给应用。
    fn inject_single_backspace(&self) {
        if !crate::com::composition::inject_edit_keys(&self.shared, &[(VK_BACK, false)]) {
            log("空对退格：回退普通退格没送进");
        }
    }

    /// 通知 Server 清掉本地光标前文并更新数字上下文（不等待回包；引擎正被别处借着就算了，下一条消息补上）。
    fn notify_caret_changed(&self, context: u64, virtual_key: u32) {
        if let Ok(mut guard) = self.engine.try_borrow_mut()
            && let Some(client) = guard.as_mut()
            && let Err(error) = client.caret_changed(context, virtual_key)
        {
            log(&format!("报光标前文作废失败: {error}"));
        }
    }

    /// 把按键送给 Server 并按结果更新文档；返回吃不吃。
    fn forward_key(&self, pic: Ref<ITfContext>, event: KeyEvent) -> bool {
        let forward_started = Instant::now();
        let vk = event.virtual_key;
        // 没连上 Server（没起、刚重启、转发失败后的退避期）：只吃「可能是在打拼音」的键，
        // 别让拼音字母漏进应用；标点 / 数字 / 英文与 Caps 下的字母本来就会原样交给应用，
        // 这里放行——一律吃掉会表现为「按了没反应」（连不上时按 `-`、数字都没反应）。
        if !self.ensure_connected() {
            // 名单里的程序本来就不接管，断了也照样放行
            if self.raw_input() {
                return false;
            }
            let eat = eats_without_server(&event);
            if eat {
                log(&format!(
                    "没连上 Server，吃掉 vk={} char={:?}",
                    event.virtual_key, event.character
                ));
            }
            return eat;
        }
        let Some(outcome) = self.query_key(&pic, &event) else {
            return true;
        };
        let ate = self.apply_key_outcome(pic, &event, outcome);
        crate::com::log::timing(format_args!(
            "时序 forward_us={} vk={vk} ate={ate}",
            forward_started.elapsed().as_micros()
        ));
        ate
    }

    /// 把按键送给 Server，拿回要做的事（不落地、不动文档）。
    fn query_key(&self, pic: &Ref<ITfContext>, event: &KeyEvent) -> Option<QueryOutcome> {
        let vk = event.virtual_key;
        if let Ok(context) = pic.ok() {
            self.shared.set_last_context(Some(context.clone()));
        }
        // Server 交互在这段借用里做完，放掉借用再走编辑会话。
        let mut want_caret = false;
        let mut frame_updated = false;
        let mut guard = self.engine.borrow_mut();
        let client = guard.as_mut()?;
        // 脚本可能在这个按键后打开独立窗口；先把前台权让给 Server，
        // 否则它在后台进程里调 SetForegroundWindow 会被系统拦下。
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        // 组句被应用终止过：先让 Server 清掉残留的拼音（文本已在文档里，交出的丢弃）。
        let key_started = Instant::now();
        let response = if self.shared.take_server_stale() {
            client.commit().and_then(|_| client.key(*event))
        } else {
            client.key(*event)
        };
        crate::com::log::timing(format_args!(
            "时序 keyrpc_us={} vk={vk}",
            key_started.elapsed().as_micros()
        ));
        let next = match response {
            Ok(response) => {
                want_caret = response.want_caret;
                let frame_unchanged = self.shared.frame_unchanged(&response.frame);
                // UIElement getter 读这份最新帧；与是否自绘候选窗无关，先缓存再处理。
                self.shared.set_last_frame(response.frame.clone());
                frame_updated = true;
                // 「只在候选窗口」模式应用里不放行行内拼音（那一行由 Server 画在候选窗口顶部）。
                let preedit = if response.frame.preedit_mode.inline() {
                    preedit_string(&response.frame)
                } else {
                    String::new()
                };
                self.shared.set_composing(!response.frame.is_empty());
                let consumed = matches!(response.outcome, KeyOutcome::Consumed);
                // 无效按键（例如以词定字模式里的字母 / 超出候选范围的数字）被 Server 吞掉：
                // 帧完全没变也没有上屏 / 删字 / 挪光标，别白跑一次编辑会话上报光标，否则候选窗会被带着动。
                let skip_update = consumed
                    && frame_unchanged
                    && response.commit.is_none()
                    && response.caret_shift == 0
                    && response.delete_before == 0
                    && response.delete_after == 0;
                let m = event.modifiers;
                log(&format!(
                    "收键 vk={} ctrl={} alt={} shift={} caps={} en={} char={:?} candidates={} preedit={preedit:?} consumed={consumed} skip_update={skip_update}",
                    event.virtual_key,
                    m.ctrl,
                    m.alt,
                    m.shift,
                    m.caps,
                    m.english_mode,
                    event.character,
                    response.frame.candidates.items.len()
                ));
                Next::Document {
                    commit: response.commit,
                    preedit,
                    caret_shift: response.caret_shift,
                    delete_before: response.delete_before,
                    delete_after: response.delete_after,
                    consumed,
                    skip_update,
                }
            }
            Err(error) => {
                log(&format!("转发按键失败，放行并断开，下一键重连: {error}"));
                *guard = None;
                self.last_connect_failure.set(None);
                self.shared.end_composing();
                Next::Abort
            }
        };
        Some(QueryOutcome {
            next,
            want_caret,
            frame_updated,
        })
    }

    /// 把 Server 的回应落到文档；返回吃不吃。
    fn apply_key_outcome(
        &self,
        pic: Ref<ITfContext>,
        event: &KeyEvent,
        outcome: QueryOutcome,
    ) -> bool {
        // UIElement 不在这里提前注册：等这次编辑会话真正建立 / 结束组合后再同步，
        // 顺序见 `edit/update.rs` 的 `UpdateSession`。
        // OnTestKeyDown 已声明吃的可打印字符，Server 放行时由输入法自己插入：退回应用的话，企业微信 /
        // 微信 / notepad++ 这类自绘输入框会把它丢掉。功能键（无字符）仍交给应用。
        let passthrough_char = event.character.filter(|c| !c.is_control());
        // 带 Ctrl / Alt / Win 的组合放行时仍交还应用，别把热键的字母插进文档。
        let insertable = !event.modifiers.has_command_key();
        let caret_context = pic.ok().ok().cloned();
        let ate = match (outcome.next, passthrough_char) {
            // 放行 + 没在组句 + 可打印字符：输入法插入，吃掉；Server 顺带交出的英文直输段字母拼在前面。
            (
                Next::Document {
                    consumed: false,
                    commit,
                    preedit,
                    ..
                },
                Some(c),
            ) if insertable && preedit.is_empty() => {
                let mut text = commit.unwrap_or_default();
                text.push(c);
                self.update_document(
                    pic,
                    Update {
                        commit: Some(text),
                        ..Update::default()
                    },
                );
                true
            }
            // 放行（Server 没接管）：**重放回应用** —— `OnTestKeyDown` 已经答过「吃」，光返回 false
            // 应用是拿不到的（可打印字符那条已经自己插进文档；这里管的是 Ctrl / Alt / Win 组合与功能键）。
            (
                Next::Document {
                    consumed: false, ..
                },
                _,
            ) => {
                self.replay_to_app(event);
                true
            }
            (
                Next::Document {
                    commit,
                    preedit,
                    caret_shift,
                    delete_before,
                    delete_after,
                    skip_update,
                    ..
                },
                _,
            ) => {
                if !skip_update {
                    self.update_document(
                        pic,
                        Update {
                            commit,
                            preedit,
                            caret_shift,
                            delete_before,
                            delete_after,
                            sync_pair: false,
                            caret_by_tsf: false,
                        },
                    );
                }
                true
            }
            (Next::Abort, _) => false,
        };
        // 脚本要光标位置：等这个键的文档更新排上队之后再量（异步只读会话，见 `com/edit/caret.rs`）。
        if outcome.want_caret
            && let Some(context) = caret_context
        {
            crate::com::edit::request_caret_now(
                &context,
                self.client_id.get(),
                self.engine.clone(),
            );
        }
        ate
    }

    /// 来了另一条按键消息：上一个键只测不按、没人取走的结果作废，免得套到这个键上。
    fn drop_unclaimed_preflight(&self, vk: u32, lparam: LPARAM) {
        if self.last_passthrough_key.get() != Some(message_stamp(vk, lparam)) {
            self.pending_preflight.borrow_mut().take();
        }
    }

    /// 没在组句的数字 / 标点：在 `OnTestKeyDown` 里先问 Server。
    ///
    /// - Passthrough（且无待上屏 / 组句）：返回 `Some(false)`——不吃，键原生进应用；
    /// - Consumed（转全角、成对补全、问字前缀等）：缓存结果并返回 `Some(true)`，`OnKeyDown` 再应用；
    /// - 不是这类键：返回 `None`，走普通 `would_eat`。
    fn preflight_direct(
        &self,
        pic: &Ref<ITfContext>,
        event: &KeyEvent,
        lparam: LPARAM,
    ) -> Option<bool> {
        if self.shared.composing()
            || self.raw_input()
            || self.mode_state.disabled()
            || !is_direct_key(event)
        {
            return None;
        }
        // 同一条消息可能来两次 Test：再问一遍会让成对引号翻两次
        let stamp = message_stamp(event.virtual_key, lparam);
        if self.last_passthrough_key.get() == Some(stamp) {
            return Some(self.pending_preflight.borrow().is_some());
        }
        self.pending_preflight.borrow_mut().take();
        if !self.ensure_connected() {
            // 与 eats_without_server 一致：断连时数字 / 标点原样交给应用
            return Some(false);
        }
        let Some(outcome) = self.query_key(pic, event) else {
            return Some(false);
        };
        self.last_passthrough_key.set(Some(stamp));
        if passthrough_native(&outcome.next) {
            if outcome.frame_updated {
                self.sync_ui_element();
            }
            if outcome.want_caret
                && let Ok(context) = pic.ok()
            {
                crate::com::edit::request_caret_now(
                    context,
                    self.client_id.get(),
                    self.engine.clone(),
                );
            }
            log("数字 / 标点直通：OnTestKeyDown 直接还给应用");
            return Some(false);
        }
        *self.pending_preflight.borrow_mut() = Some(outcome);
        Some(true)
    }
}

/// 一条按键消息的指纹：同一条消息的多次 `OnTestKeyDown` 相同，换一条就不同。
fn message_stamp(vk: u32, lparam: LPARAM) -> (u32, isize, i32) {
    (vk, lparam.0, unsafe { GetMessageTime() })
}

/// 会不会直接变成一个字符进应用的数字 / 半角标点（带 Ctrl / Alt / Win 的归快捷键，不算）。
fn is_direct_key(event: &KeyEvent) -> bool {
    !event.modifiers.has_command_key()
        && event
            .character
            .is_some_and(|c| c.is_ascii_digit() || c.is_ascii_punctuation())
}

/// Server 回的结果能否在 Test 阶段直接放行（不吃、不 InsertText）。
fn passthrough_native(next: &Next) -> bool {
    matches!(
        next,
        Next::Document {
            consumed: false,
            commit,
            preedit,
            caret_shift: 0,
            delete_before: 0,
            delete_after: 0,
            ..
        } if preedit.is_empty() && commit.as_ref().is_none_or(|text| text.is_empty())
    ) || matches!(next, Next::Abort)
}

/// 连不上 Server 时这个键吃不吃。
///
/// 只有「中文模式下可能是拼音」的字母要吃掉：漏进应用会变成一串字母，比什么都不出更难看。
/// 标点 / 数字（会话外本来就走 Passthrough 交给应用）与英文模式、Caps 亮着时敲的字母都放行——
/// 一律吃掉会表现为「按了没反应」，而且连日志都不留（这就是「中文模式按 `-` 偶发无反应」的成因：
/// 断连到重连成功之间的键全被吞了）。
fn eats_without_server(event: &KeyEvent) -> bool {
    !event.modifiers.has_command_key()
        && is_letter(event.virtual_key)
        && !(event.modifiers.caps || event.modifiers.english_mode)
}

/// 带 Ctrl（不带 Alt / Win）的组合：输入法自己占的那几个（`Ctrl+数字` / `Ctrl+回车` / `Ctrl+反引号`）
/// 也在内 —— 送上去由 Server 那套「谁先定义谁优先」的规则处理。
fn ctrl_combo(event: &KeyEvent) -> bool {
    event.modifiers.ctrl && !event.modifiers.alt && !event.modifiers.win && !event.modifiers.menu
}

/// 事件修饰键的位图：bit0 ctrl / bit1 alt / bit2 shift / bit3 win / bit4 menu（没有修饰键时是 `0`）。
/// 位数在 `KeyModifiers::mask` 那边（跨进程约定：清单 `combination_modifiers`、
/// `InputSettings` 的两处组合键、键位映射参考那套用低四位；menu 只给内置快速功能用）。
fn modifier_mask(event: &KeyEvent) -> u8 {
    event.modifiers.mask() as u8
}

/// 没被输入法吃掉的这个按键会不会改动文档或光标（编辑 / 导航 / 可打印直通 / 命令组合）：
/// 会的话本地记的「光标前文」作废，通知 Server 清掉，下一段输入不从旧文本末尾续空格。
fn caret_invalidates_local_before(event: &KeyEvent) -> bool {
    // 组句里的 Esc / Insert 会被输入法吃掉，走不到这里；没组句时它们不改文档 / 光标，别清前文。
    if matches!(
        windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(event.virtual_key as u16),
        VK_ESCAPE | VK_INSERT
    ) {
        return false;
    }
    if is_edit(event.virtual_key) || is_nav(event.virtual_key) {
        return true;
    }
    if event.character.is_some_and(|c| !c.is_control()) {
        return true;
    }
    event.modifiers.has_command_key() && !is_modifier_key(event.virtual_key)
}

/// 智能符号要的空格：中文状态、没在组句、不带修饰键。它不在「可打印标点 / 数字」那条规则里，
/// 不在这里主动吃就永远到不了 Server（空格会直接被应用吃掉）。
///
/// `Shift + Space` 是翻转全角 / 半角的内置热键，上面已经先处理，不抢。
fn smart_space_key(event: &KeyEvent, composing: bool, smart_symbols: bool) -> bool {
    smart_symbols
        && !composing
        && !event.modifiers.english_mode
        && !event.modifiers.ctrl
        && !event.modifiers.alt
        && !event.modifiers.win
        && !event.modifiers.shift
        && !event.modifiers.menu
        && event.virtual_key == u32::from(VK_SPACE.0)
}

/// 组句里 Server 把 `preedit` 藏起来时（以词定字模式）目标窗口没有行内组句，空格要按未组句处理：
/// 按下先记 Pending / 吞掉，松开再转给 Server 的 `release_smart_space`，否则智能符号永远不生效。
fn smart_space_key_for(
    event: &KeyEvent,
    composing: bool,
    hides_inline_preedit: bool,
    smart_symbols: bool,
) -> bool {
    smart_space_key(event, composing && !hides_inline_preedit, smart_symbols)
}

/// 这个键是不是脚本声明要的（`InputSettings.script_keys` 位图，见清单的 `keys`）：
/// 是就**没组句也先问一趟 Server**（脚本不吃就重放回应用）。
///
/// **只认不带修饰键的按键**（Ctrl / Alt / Shift / Win 一个都没按）：`keys` 声明的是「这个具体的键」
/// 本身，要组合键得写清单的 `combination_modifiers`。带修饰键的键必须原样归应用 —— 这里答「吃」，
/// 应用就再也拿不到，只能靠重放还回去；而重放回去的键应用未必还认（物理键还按着时注入的同名键会被
/// 系统当成自动重复，Chromium 系直接丢掉、`event.repeat` 也是 `true`），表现成「按了这一键没反应」
/// —— 真机：OpenCode 输入框里 `Shift+Enter` 不换行。
fn wants_declared_key(event: &KeyEvent, keys: [u64; 4]) -> bool {
    if event.modifiers.has_command_key() || event.modifiers.shift {
        return false;
    }
    let vk = event.virtual_key as usize;
    vk < 256 && keys[vk / 64] & (1u64 << (vk % 64)) != 0
}

/// 这个键要不要**先问一趟 Server**：它的修饰键组合被某个脚本声明了（`wanted`，见清单的
/// `combination_modifiers`；第 N 位置位 = 「位图 N」那一套）。组句与否都一样 ——
/// 声明的是哪一套，就只有哪一套送上来，脚本不必自己再筛修饰键。
fn wants_script_key(event: &KeyEvent, wanted: u16) -> bool {
    // 脚本 `combination_modifiers` 只认低四位（ctrl / alt / shift / win），menu 位不参与脚本组合键。
    if event.modifiers.menu {
        return false;
    }
    wanted & (1u16 << modifier_mask(event)) != 0
}

/// 这个键是不是某个 `cloud_input` 脚本声明的上屏快捷键（修饰键 + 键精确匹配）。
fn wants_cloud_commit_key(event: &KeyEvent, hotkeys: &[ScriptHotkey]) -> bool {
    if event.modifiers.menu {
        return false;
    }
    let modifiers = u16::from(modifier_mask(event));
    hotkeys.iter().any(|hotkey| {
        hotkey.key != 0 && hotkey.key == event.virtual_key && hotkey.modifiers == modifiers
    })
}

/// 这个键是不是「输入法刚 `SendInput` 重放回应用的那个」：是就别再吃（顺带清掉标记）。
/// 别的键先到也清掉 —— 那次重放没回来（前台换了窗口之类），别误伤后面同键的按键。
fn is_replay(replaying: &std::cell::Cell<Option<u32>>, vk: u32) -> bool {
    replaying.take() == Some(vk)
}

/// 修饰键**本身**（Ctrl / Alt / Shift / Win 的左右键）：不是「组合键」，一律不吃。
///
/// 这条很关键：`OnTestKeyDown` 一旦吃了 `Ctrl` 的 key-down，**后面那个键在 TSF 与应用眼里就没有
/// 修饰键了**（`modifiers.ctrl` 变 false），表现成 `Ctrl+A` 打出一个 `a`、全选失效 —— 而 Ctrl 组合
/// 该不该吃是「按 A 那一拍」的事，与按 Ctrl 这一拍无关。
///
/// Menu（`VK_APPS` = 0x5D）不在这里：它不是系统修饰键，只在候选窗口显示时由
/// `OnTestKeyDown` / `OnKeyDown` 专门吞掉，避免应用弹出上下文菜单。
fn is_modifier_key(vk: u32) -> bool {
    // VK_SHIFT / VK_CONTROL / VK_MENU / VK_LWIN / VK_RWIN
    matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C)
        // 左右 Shift / Ctrl / Alt
        || matches!(vk, 0xA0..=0xA5)
}

/// 这个键吃不吃（[`TextService_Impl::would_eat`] 的纯逻辑，便于单测）。
///
/// - **修饰键本身一律不吃**（[`is_modifier_key`]）：吃了 `Ctrl` 的 key-down，后面那个键在 TSF
///   与应用眼里就没有修饰键了（`Ctrl+A` 会变成打出一个 `a`）。
/// - **带 Ctrl（不带 Alt / Win）的组合：组句里先问一趟 Server** —— 脚本可以绑任意 Ctrl 组合
///   （`Ctrl+字母` / `Ctrl+标点` / `Ctrl+Shift+…` 都算），「问」只是问：Server 没接管就回
///   `Passthrough`，按键由输入法用 `SendInput` **重放回应用**（`replay_to_app`）。
///   没组句时走 [`wants_script_key`] 那条：只认脚本在清单里声明的修饰键组合。
///   **Alt / Win** 不在上面这一条里（AltGr 就是 Ctrl+Alt，Win 是系统键），脚本要它们得在清单里声明，
///   那时同样由重放机制兜着。
/// - 字母：组句中一定吃（拼音要接着写下去）；没在组句时只有「中文模式、Caps 灭、
///   没按 Shift）」才吃。英文模式是纯直通、
///   Caps 只管大小写，这两种字母都归应用。`⇧C` 接 `pan` 出「C盘」靠的是后面这条；
///   组句一开始，后面的 Shift 字母本来就被 `composing` 兜住；
///   状态条「全角 / 半角」打着（`full_width_chars`）时字母与未组句的空格一律吃：
///   得送来 Server 换成全角形再上屏（空格换成 U+3000），英文模式本来送都不送，不吃就转不了；
///   `Shift + Space` 是翻转全角 / 半角的保留热键，不吃；
/// - 组句中功能键 / 方向键 / 可打印字符都吃；
/// - 没在组句时数字 / 标点也先「测吃」送去转全角（中英各有一份开关），Server 不转的回 Passthrough 再放行。
fn eats_key(
    event: &KeyEvent,
    composing: bool,
    shift_letter_compose: bool,
    full_width_chars: bool,
    key_map_hotkey: (u16, u32),
) -> bool {
    // 修饰键本身一律不吃（见 [`is_modifier_key`]）：吃了 Ctrl，后面的 `Ctrl+A` 就变成打出一个 `a`。
    if is_modifier_key(event.virtual_key) {
        return false;
    }
    let modifiers = event.modifiers;
    // 候选窗口显示时只按 Menu 的组合键由输入法接管（快速定位 / 快速以词定字），应用看不到 Menu 按下，
    // 所以它带的键也不能放回应用。
    if composing && modifiers.is_menu_only() {
        return true;
    }
    // u / i / v 面板的固定热键（Ctrl + Alt + U / I / V，**不带 Shift**）：保留键在个别应用里
    // 到不了 TSF，这里再兜一层，直接吃掉送给 Server（Server 端有对应处理）。
    if modifiers.ctrl
        && modifiers.alt
        && !modifiers.win
        && !modifiers.shift
        && !modifiers.english_mode
        && matches!(
            event.virtual_key,
            vk if vk == u32::from(b'U') || vk == u32::from(b'I') || vk == u32::from(b'V')
        )
    {
        return true;
    }
    // 「键位映射参考」那套组合键（`InputSettings::key_map_modifiers` / `key_map_key`，`(0, 0)` = 没配）：
    // **只在组句里**、且这一拍正是那一套修饰键（精确匹配）+ 那一个功能键时专程送上来问一趟 ——
    // Server 不吃就回 Passthrough、按键重放回应用。`Ctrl+Alt` / `Alt+Shift` 那两套不在下面
    // `ctrl_combo` 里，没有这一条它们到不了 Server；`Ctrl` / `Ctrl+Shift` 本来就会走下面那条。
    if composing
        && key_map_hotkey.0 != 0
        && event.virtual_key == key_map_hotkey.1
        && modifiers.mask() == key_map_hotkey.0
    {
        return true;
    }
    // 带 Ctrl（不带 Alt / Win）的组合：**只在组句里**（候选窗口显示着）才问一趟 Server ——
    // 脚本能在打字过程中接管组合键；不在组句时一律归应用，否则记事本里的 `Ctrl+A` / `Ctrl+C`
    // 这类快捷键会被输入法吃掉（`OnTestKeyDown` 那边一旦答「吃」，应用就再也拿不到这个键）。
    // **不在组句时也送**的那几套见 [`wants_script_key`] 与 `would_eat`（清单的 `combination_modifiers`）。
    if composing && ctrl_combo(event) {
        return true;
    }
    if modifiers.has_command_key() {
        return false;
    }
    let vk = event.virtual_key;
    if is_letter(vk) {
        return composing
            || full_width_chars
            || (!modifiers.caps
                && !modifiers.english_mode
                && (!modifiers.shift || shift_letter_compose));
    }
    if composing {
        return is_edit(vk) || is_nav(vk) || event.character.is_some_and(|c| !c.is_control());
    }
    // 全角字符开着时未组句的空格也要送来 Server 转全角空格；`Shift + Space` 是翻转开关的热键，不抢。
    if full_width_chars && !modifiers.shift && vk == u32::from(VK_SPACE.0) {
        return true;
    }
    event
        .character
        .is_some_and(|c| c.is_ascii_punctuation() || c.is_ascii_digit())
}

/// 组句里 Ctrl 组合能不能被吃进 Server：见 [`eats_key`] 里那条规则（带 Ctrl、不带 Alt / Win 就吃）。
#[cfg(test)]
mod tests {
    use cloudime_platform::protocol::{KeyEvent, KeyModifiers, ScriptHotkey};

    use super::{
        caret_invalidates_local_before, eats_without_server, is_direct_key, is_modifier_key,
        is_replay, passthrough_native, smart_space_key, smart_space_key_for,
        wants_cloud_commit_key, wants_declared_key, wants_script_key,
    };
    use crate::com::key::event::to_key_event;
    use crate::com::service::next::Next;

    /// 中文模式（`caps` / `english_mode` 都灭）。
    const CHINESE: (bool, bool) = (false, false);

    fn key(vk: u32, caps: bool, english_mode: bool) -> cloudime_platform::protocol::KeyEvent {
        let mut event = to_key_event(vk, english_mode);
        // `to_key_event` 的修饰键来自实时键盘状态（`GetKeyState`）：测试里一律抹平，
        // 免得跑测试时手还按着 Shift / Ctrl 就红。
        event.modifiers = KeyModifiers {
            caps,
            english_mode,
            ..KeyModifiers::default()
        };
        event
    }

    fn with_modifiers(vk: u32, character: char, modifiers: KeyModifiers) -> KeyEvent {
        let mut event = KeyEvent::new(vk, Some(character), modifiers);
        event.modifiers = modifiers;
        event
    }

    /// 绝大多数用例不关心「键位映射参考组合键」：`(0, 0)` = 没配，按键路径与以前一致。
    fn eats(
        event: &KeyEvent,
        composing: bool,
        shift_letter_compose: bool,
        full_width: bool,
    ) -> bool {
        super::eats_key(event, composing, shift_letter_compose, full_width, (0, 0))
    }

    /// 「键位映射参考」那套组合键（`InputSettings::key_map_modifiers` / `key_map_key`）：**只在组句里**、
    /// 修饰键**精确匹配**时才送上来。`Ctrl` / `Ctrl+Shift` 本来就走在 `ctrl_combo` 那条里，
    /// 这条规则真正管的是 `Ctrl+Alt` / `Alt+Shift`（它们不在 `ctrl_combo` 里，没有这条到不了 Server）。
    #[test]
    fn the_key_map_hotkey_is_sent_while_composing() {
        let alt_shift = KeyModifiers {
            alt: true,
            shift: true,
            ..KeyModifiers::default()
        };
        // Alt+Shift 的位图 = bit1 | bit2 = 0b0110；`VK_F1` = 0x70
        let hotkey = ((1u16 << 1) | (1u16 << 2), 0x70);
        assert!(
            super::eats_key(
                &with_modifiers(0x70, '\u{1}', alt_shift),
                true,
                false,
                false,
                hotkey
            ),
            "组句里按中配置的组合键 → 送来"
        );
        assert!(
            !super::eats_key(
                &with_modifiers(0x70, '\u{1}', alt_shift),
                false,
                false,
                false,
                hotkey
            ),
            "没组句时不送（应用的 F1 照旧）"
        );
        assert!(
            !super::eats_key(
                &with_modifiers(0x71, '\u{1}', alt_shift),
                true,
                false,
                false,
                hotkey
            ),
            "别的功能键不送"
        );
        let alt = KeyModifiers {
            alt: true,
            ..KeyModifiers::default()
        };
        assert!(
            !super::eats_key(
                &with_modifiers(0x70, '\u{1}', alt),
                true,
                false,
                false,
                hotkey
            ),
            "修饰键对不上（只有 Alt）不送"
        );
        assert!(
            !super::eats_key(
                &with_modifiers(0x70, '\u{1}', alt_shift),
                true,
                false,
                false,
                (0, 0)
            ),
            "没配组合键时这条不生效（Alt+Shift 一律归应用）"
        );
    }

    /// 脚本声明的键（`keys` → `InputSettings.script_keys` 位图）：命中的才在没组句时也送来问一趟。
    #[test]
    fn only_the_declared_keys_are_sent() {
        // 声明了 Enter（0x0D）
        let mut keys = [0u64; 4];
        keys[0] |= 1u64 << 13;
        assert!(wants_declared_key(
            &KeyEvent::new(0x0D, None, KeyModifiers::default()),
            keys
        ));
        assert!(
            !wants_declared_key(
                &KeyEvent::new(0x41, Some('a'), KeyModifiers::default()),
                keys
            ),
            "没声明的键不算"
        );
        assert!(
            !wants_declared_key(
                &KeyEvent::new(0x0D, None, KeyModifiers::default()),
                [0u64; 4]
            ),
            "一个都没声明"
        );
    }

    /// 声明的是「键本身」：带修饰键的组合一律归应用（要组合键得写清单的 `combination_modifiers`）。
    /// 吃掉再重放回去的键，应用未必还认（注入时物理键还按着 → 被当自动重复丢掉），
    /// 所以这一层不能把 `Shift+Enter` 这类组合吞进来。
    #[test]
    fn declared_keys_leave_modifier_combinations_to_the_app() {
        let mut keys = [0u64; 4];
        keys[0] |= 1u64 << 13;
        for (name, modifiers) in [
            (
                "ctrl",
                KeyModifiers {
                    ctrl: true,
                    ..KeyModifiers::default()
                },
            ),
            (
                "shift",
                KeyModifiers {
                    shift: true,
                    ..KeyModifiers::default()
                },
            ),
            (
                "alt",
                KeyModifiers {
                    alt: true,
                    ..KeyModifiers::default()
                },
            ),
            (
                "win",
                KeyModifiers {
                    win: true,
                    ..KeyModifiers::default()
                },
            ),
        ] {
            assert!(
                !wants_declared_key(&KeyEvent::new(0x0D, None, modifiers), keys),
                "带 {name} 的组合归应用"
            );
        }
        // Caps Lock 亮着、英文模式都不是「按着的修饰键」：照样是声明的那个键
        for (name, modifiers) in [
            (
                "caps",
                KeyModifiers {
                    caps: true,
                    ..KeyModifiers::default()
                },
            ),
            (
                "english_mode",
                KeyModifiers {
                    english_mode: true,
                    ..KeyModifiers::default()
                },
            ),
        ] {
            assert!(
                wants_declared_key(&KeyEvent::new(0x0D, None, modifiers), keys),
                "{name} 不影响"
            );
        }
    }

    /// 修饰键**本身**不吃（`Ctrl` / `Alt` / `Shift` / `Win` 左右键）：吃了它，后面那个键在 TSF
    /// 与应用眼里就没有修饰键了 —— `Ctrl+A` 会变成打出一个 `a`、全选失效。
    #[test]
    fn modifier_keys_are_never_eaten() {
        let ctrl = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::default()
        };
        for vk in [
            0x10, 0x11, 0x12, 0x5B, 0x5C, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5,
        ] {
            assert!(is_modifier_key(vk), "vk={vk} 是修饰键");
            assert!(
                !eats(&KeyEvent::new(vk, None, ctrl), true, false, false),
                "组句里也不吃 vk={vk}"
            );
        }
        assert!(!is_modifier_key(0x41), "A 不是修饰键");
    }

    /// 重放回去的键不再吃；别的键先到就把标记作废（别误伤后面同键的按键）。
    #[test]
    fn a_replayed_key_is_not_eaten_again() {
        let replaying = std::cell::Cell::new(None);
        assert!(!is_replay(&replaying, 0x41), "没重放过，照旧");
        replaying.set(Some(0x41));
        assert!(is_replay(&replaying, 0x41), "就是刚重放的那个");
        assert_eq!(replaying.get(), None, "匹配过就清掉");
        // 重放的那个没回来，先来了别的键：标记作废，同键的下一次按键照旧吃
        replaying.set(Some(0x41));
        assert!(!is_replay(&replaying, 0x42), "别的键不算");
        assert!(!is_replay(&replaying, 0x41), "标记已作废");
    }

    /// 脚本声明的那几套修饰键（`combination_modifiers` → `InputSettings.script_key_modifiers`）：
    /// 命中的才送来，别的一律归应用。
    #[test]
    fn only_the_declared_modifier_combos_are_sent() {
        let ctrl = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::default()
        };
        let ctrl_shift = KeyModifiers {
            shift: true,
            ..ctrl
        };
        let alt = KeyModifiers {
            alt: true,
            ..KeyModifiers::default()
        };
        // 只声明 `ctrl`（位图 0b0001 → 第 1 位）
        let only_ctrl = 1u16 << 0b0001;
        assert!(wants_script_key(
            &with_modifiers(0x41, 'a', ctrl),
            only_ctrl
        ));
        assert!(
            !wants_script_key(&with_modifiers(0x41, 'A', ctrl_shift), only_ctrl),
            "ctrl+shift 是另一套，没声明就不送"
        );
        assert!(!wants_script_key(
            &with_modifiers(0x41, 'a', alt),
            only_ctrl
        ));
        assert!(
            !wants_script_key(
                &with_modifiers(0x41, 'a', KeyModifiers::default()),
                only_ctrl
            ),
            "没有修饰键的普通按键不归这条路"
        );
        // 两组都声明时两套都送
        let both = only_ctrl | (1u16 << 0b0101);
        assert!(wants_script_key(
            &with_modifiers(0x41, 'A', ctrl_shift),
            both
        ));
        // 四个修饰键全按（位图 0b1111 → 第 15 位）也装得进 u16
        let all = KeyModifiers {
            ctrl: true,
            alt: true,
            shift: true,
            win: true,
            ..KeyModifiers::default()
        };
        assert!(wants_script_key(
            &with_modifiers(0x41, 'a', all),
            1u16 << 0b1111
        ));
        // Win 参与的几套（win+ctrl / win+alt / win+ctrl+alt / win+ctrl+shift）按位图精确匹配
        let win_ctrl = KeyModifiers { win: true, ..ctrl };
        let declared = (1u16 << 0b1001) | (1u16 << 0b1101);
        assert!(wants_script_key(
            &with_modifiers(0x41, 'a', win_ctrl),
            declared
        ));
        assert!(wants_script_key(
            &with_modifiers(
                0x41,
                'A',
                KeyModifiers {
                    win: true,
                    ..ctrl_shift
                }
            ),
            declared
        ));
        assert!(!wants_script_key(
            &with_modifiers(
                0x41,
                'a',
                KeyModifiers {
                    win: true,
                    ..KeyModifiers::default()
                }
            ),
            declared
        ));
        // 一个组合键脚本都没有：什么也不送
        assert!(!wants_script_key(&with_modifiers(0x41, 'a', ctrl), 0));
    }

    /// 云输入上屏快捷键（`cloud_input` 清单声明的 `combination_modifiers` + `keys`）：
    /// 修饰键位图和虚拟键码都要精确匹配；没配 / 空槽不认。
    #[test]
    fn cloud_commit_hotkey_matches_exact_modifiers_and_key() {
        let alt = KeyModifiers {
            alt: true,
            ..KeyModifiers::default()
        };
        let alt_shift = KeyModifiers { shift: true, ..alt };
        let hotkeys = [
            ScriptHotkey {
                modifiers: 0b0010,
                key: 0x0D,
            },
            ScriptHotkey::default(),
        ];
        assert!(wants_cloud_commit_key(
            &with_modifiers(0x0D, '\r', alt),
            &hotkeys
        ));
        assert!(!wants_cloud_commit_key(
            &with_modifiers(0x0D, '\r', alt_shift),
            &hotkeys
        ));
        assert!(!wants_cloud_commit_key(
            &with_modifiers(0x4B, 'k', alt),
            &hotkeys
        ));
        assert!(!wants_cloud_commit_key(
            &KeyEvent::new(0x0D, None, alt),
            &[ScriptHotkey::default()]
        ));
    }

    /// 任意 Ctrl 组合（不带 Alt / Win）**在组句里**都先问一趟 Server：脚本想绑什么绑什么；
    /// `Ctrl+C` 这类也会走一趟，没有人接管就 Passthrough 交回应用。
    /// （没组句时要不要问见上面那个用例。）
    #[test]
    fn any_ctrl_combo_goes_to_the_server_first() {
        let ctrl = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::default()
        };
        // 组句中：Ctrl+数字 / 小键盘 / 回车 / 反引号 —— 内置那几个照旧先测吃
        for vk in [0x31, 0x61, 0x0D, 0xC0] {
            assert!(eats(&with_modifiers(vk, '\u{1}', ctrl), true, false, false));
        }
        // 以前白名单外的（Ctrl+A / Ctrl+Z / Ctrl+F…）现在也吃：脚本能绑任意 Ctrl 组合
        assert!(eats(&with_modifiers(0x41, 'a', ctrl), true, false, false));
        assert!(eats(
            &with_modifiers(0x5A, '\u{1a}', ctrl),
            true,
            false,
            false
        ));
        // 不带 Ctrl 时的老规矩不变
        assert!(eats(&with_modifiers(0x31, '1', ctrl), true, false, false));
        // 带 Shift 的 Ctrl 组合同样问（脚本里看 event.shift 区分；这里在组句里）
        let ctrl_shift = KeyModifiers {
            shift: true,
            ..ctrl
        };
        assert!(eats(
            &with_modifiers(0x54, '\u{14}', ctrl_shift),
            true,
            false,
            false
        ));
        // **没在组句时不问**（`Ctrl+A` / `Ctrl+C` 这类快捷键必须原样归应用）：
        // 一旦在 `OnTestKeyDown` 答「吃」，应用就再拿不到这个键了。
        assert!(!eats(&with_modifiers(0x41, 'a', ctrl), false, false, false));
        assert!(!eats(
            &with_modifiers(0x0D, '\r', ctrl),
            false,
            false,
            false
        ));

        // 右 Alt 除外（逐字输入模式开关）；其余 Alt / Win / Ctrl+Alt（AltGr）一律不碰：它们在系统 / 外壳那一层，输入法不该拦
        let alt = KeyModifiers { alt: true, ..ctrl };
        assert!(!eats(
            &with_modifiers(0x31, '\u{1}', alt),
            true,
            false,
            false
        ));
        assert!(!eats(
            &with_modifiers(0x54, '\u{14}', alt),
            false,
            false,
            false
        ));
        let win = KeyModifiers { win: true, ..ctrl };
        assert!(!eats(&with_modifiers(0x41, 'a', win), true, false, false));
        // 只有 Win（Win+Space 切输入法那类）：也不碰 —— 这是脚本把自己玩坏时的逃生门
        let win_only = KeyModifiers {
            win: true,
            ..KeyModifiers::default()
        };
        assert!(!eats(
            &with_modifiers(0x20, ' ', win_only),
            true,
            false,
            false
        ));
    }

    #[test]
    fn shifted_letters_without_composition_go_to_the_app() {
        // 中文模式、没在组句：Shift 敲的大写缺省**归应用**（原样打出来）
        let shifted = KeyModifiers {
            shift: true,
            ..KeyModifiers::default()
        };
        assert!(!eats(
            &with_modifiers(0x41, 'A', shifted),
            false,
            false,
            false
        ));
        // Shift+字母固定收进组句：没在组句也吃，送去起一段组句（⇧C 接 pan 出 C盘）
        assert!(eats(
            &with_modifiers(0x41, 'A', shifted),
            false,
            true,
            false
        ));
        // 组句一开始，后面的 Shift 字母就被 `composing` 兜住，一律吃
        assert!(eats(
            &with_modifiers(0x41, 'A', shifted),
            true,
            false,
            false
        ));
        // 不带 Shift 的字母本来就吃
        assert!(eats(
            &with_modifiers(0x41, 'a', KeyModifiers::default()),
            false,
            false,
            false
        ));
        // Caps 亮着的字母由应用自己上屏（我们只管大小写位），归应用
        let caps = KeyModifiers {
            caps: true,
            ..KeyModifiers::default()
        };
        assert!(!eats(&with_modifiers(0x41, 'A', caps), false, false, false));
        // 英文模式纯直通，字母也归应用；只有组句中才吃（先把拼音原样上屏）
        let english = KeyModifiers {
            english_mode: true,
            ..KeyModifiers::default()
        };
        assert!(!eats(
            &with_modifiers(0x41, 'a', english),
            false,
            false,
            false
        ));
        assert!(eats(
            &with_modifiers(0x41, 'a', english),
            true,
            false,
            false
        ));
        // 带 Ctrl 的组合：没在组句时归应用（记事本的 `Ctrl+C` 不该被吃掉）
        let ctrl_c = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::default()
        };
        assert!(!eats(
            &with_modifiers(0x43, 'c', ctrl_c),
            false,
            false,
            false
        ));
    }

    #[test]
    fn composing_eats_ctrl_slash_for_word_locate() {
        let ctrl_slash = KeyEvent::new(
            0xBF,
            Some('/'),
            KeyModifiers {
                ctrl: true,
                ..KeyModifiers::default()
            },
        );
        assert!(
            eats(&ctrl_slash, true, false, false),
            "组句里 Ctrl+/ 要送来 Server 切换以词定字模式"
        );
        assert!(
            !eats(&ctrl_slash, false, false, false),
            "没组句时 Ctrl+/ 归应用"
        );
    }

    #[test]
    fn composing_eats_shift_enter_for_selected_only_commit() {
        let shift_enter = KeyEvent::new(
            0x0D,
            None,
            KeyModifiers {
                shift: true,
                ..KeyModifiers::default()
            },
        );
        assert!(
            eats(&shift_enter, true, false, false),
            "组句里 Shift+Enter 要送来 Server，当作只上屏已选文本的 Insert"
        );
        assert!(
            !eats(&shift_enter, false, false, false),
            "没组句时 Shift+Enter 归应用（换行）"
        );
    }

    #[test]
    fn full_width_chars_eat_letters_in_every_mode() {
        // 状态条「全角 / 半角」打着：字母一律先送来 Server 转全角，英文模式 / Caps / Shift 都不例外
        let english = KeyModifiers {
            english_mode: true,
            ..KeyModifiers::default()
        };
        assert!(eats(
            &with_modifiers(0x41, 'a', english),
            false,
            false,
            true
        ));
        let caps = KeyModifiers {
            caps: true,
            ..KeyModifiers::default()
        };
        assert!(eats(&with_modifiers(0x41, 'A', caps), false, false, true));
        let shifted = KeyModifiers {
            shift: true,
            ..KeyModifiers::default()
        };
        assert!(eats(
            &with_modifiers(0x41, 'A', shifted),
            false,
            false,
            true
        ));
        // 没在组句：带 Ctrl 的也归应用（「问」只在组句里有意义）
        let ctrl_c = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::default()
        };
        assert!(!eats(
            &with_modifiers(0x43, 'c', ctrl_c),
            false,
            false,
            true
        ));
        // 空格也要送来 Server 转全角空格（中英模式都算）
        let space = KeyEvent::new(0x20, Some(' '), KeyModifiers::default());
        assert!(eats(&space, false, false, true), "全角字符：空格送来转全角");
        assert!(
            !eats(&space, false, false, false),
            "没开全角字符：空格归应用"
        );
        let shifted_space = with_modifiers(
            0x20,
            ' ',
            KeyModifiers {
                shift: true,
                ..KeyModifiers::default()
            },
        );
        assert!(
            !eats(&shifted_space, false, false, true),
            "Shift+Space 是翻转全角 / 半角的热键，不吃"
        );
    }

    #[test]
    fn letters_are_eaten_only_in_chinese_mode() {
        let (caps, english) = CHINESE;
        assert!(eats_without_server(&key(0x41, caps, english))); // A
        assert!(!eats_without_server(&key(0x41, true, english))); // Caps 亮着是直通英文
        assert!(!eats_without_server(&key(0x41, caps, true))); // 英文模式
    }

    #[test]
    fn smart_symbols_eat_space_only_in_chinese_without_modifiers() {
        let space = KeyEvent::new(0x20, Some(' '), KeyModifiers::default());
        assert!(smart_space_key(&space, false, true), "中文、没组句：送来问");
        assert!(
            !smart_space_key(&space, false, false),
            "没开智能符号：归应用"
        );
        assert!(!smart_space_key(&space, true, true), "组句里空格照旧选候选");
        assert!(
            !smart_space_key_for(&space, true, false, true),
            "正常组句里空格照旧选候选"
        );
        assert!(
            smart_space_key_for(&space, true, true, true),
            "以词定字模式隐藏了行内拼音串时，空格要走智能符号的按下 / 松开两拍"
        );
        for (name, modifiers) in [
            (
                "shift",
                KeyModifiers {
                    shift: true,
                    ..KeyModifiers::default()
                },
            ),
            (
                "ctrl",
                KeyModifiers {
                    ctrl: true,
                    ..KeyModifiers::default()
                },
            ),
            (
                "alt",
                KeyModifiers {
                    alt: true,
                    ..KeyModifiers::default()
                },
            ),
            (
                "win",
                KeyModifiers {
                    win: true,
                    ..KeyModifiers::default()
                },
            ),
            (
                "english",
                KeyModifiers {
                    english_mode: true,
                    ..KeyModifiers::default()
                },
            ),
        ] {
            assert!(
                !smart_space_key(&with_modifiers(0x20, ' ', modifiers), false, true),
                "{name} 不抢"
            );
        }
    }

    #[test]
    fn punctuation_digits_and_command_keys_go_to_the_app() {
        let (caps, english) = CHINESE;
        // `-`（0xBD）、数字 2、`@`：中文模式会话外都是原样交给应用的键
        assert!(!eats_without_server(&key(0xBD, caps, english)));
        assert!(!eats_without_server(&key(0x32, caps, english)));
        assert!(!eats_without_server(&key(0x32, true, english)));
        // Ctrl+C 这类组合键一律归应用
        let mut combo = key(0x43, caps, english);
        combo.modifiers = KeyModifiers {
            ctrl: true,
            ..combo.modifiers
        };
        assert!(!eats_without_server(&combo));
    }

    #[test]
    fn non_ime_edits_invalidate_local_before() {
        assert!(caret_invalidates_local_before(&key(0x08, false, false))); // Backspace
        assert!(caret_invalidates_local_before(&key(0x2E, false, false))); // Delete
        assert!(caret_invalidates_local_before(&key(0x25, false, false))); // Left
        assert!(caret_invalidates_local_before(&key(0x41, false, true))); // English 'a'
        assert!(
            !caret_invalidates_local_before(&key(0x1B, false, false)),
            "空闲 Esc 不改文本"
        );
        assert!(
            !caret_invalidates_local_before(&key(0x2D, false, false)),
            "Insert 不改文本"
        );
        let ctrl_a = KeyEvent::new(
            0x41,
            Some('\u{1}'),
            KeyModifiers {
                ctrl: true,
                ..KeyModifiers::default()
            },
        );
        assert!(caret_invalidates_local_before(&ctrl_a));
        let shift = KeyEvent::new(0x10, None, KeyModifiers::default());
        assert!(
            !caret_invalidates_local_before(&shift),
            "修饰键本身不算改动"
        );
    }

    #[test]
    fn direct_keys_are_digits_and_punctuation_without_command_modifiers() {
        let digit = KeyEvent::new(0x33, Some('3'), KeyModifiers::default());
        assert!(is_direct_key(&digit));
        let period = KeyEvent::new(0xBE, Some('.'), KeyModifiers::default());
        assert!(is_direct_key(&period));
        let letter = KeyEvent::new(0x41, Some('a'), KeyModifiers::default());
        assert!(!is_direct_key(&letter));
        let ctrl_digit = KeyEvent::new(
            0x33,
            Some('3'),
            KeyModifiers {
                ctrl: true,
                ..KeyModifiers::default()
            },
        );
        assert!(!is_direct_key(&ctrl_digit));
    }

    #[test]
    fn only_empty_passthrough_replies_are_released_in_test() {
        let passthrough = Next::Document {
            commit: None,
            preedit: String::new(),
            caret_shift: 0,
            delete_before: 0,
            delete_after: 0,
            consumed: false,
            skip_update: false,
        };
        assert!(passthrough_native(&passthrough));
        assert!(passthrough_native(&Next::Abort));
        let committed = Next::Document {
            commit: Some("，".to_owned()),
            preedit: String::new(),
            caret_shift: 0,
            delete_before: 0,
            delete_after: 0,
            consumed: false,
            skip_update: false,
        };
        assert!(!passthrough_native(&committed));
        let consumed = Next::Document {
            consumed: true,
            commit: None,
            preedit: String::new(),
            caret_shift: 0,
            delete_before: 0,
            delete_after: 0,
            skip_update: true,
        };
        assert!(!passthrough_native(&consumed));
    }

    /// 候选窗口显示时只按 Menu 的组合键都由输入法吃掉；不在组句时放行（Menu 保持普通上下文菜单键）。
    #[test]
    fn menu_combinations_are_eaten_only_while_composing() {
        let menu = KeyModifiers {
            menu: true,
            ..KeyModifiers::default()
        };
        assert_eq!(menu.mask(), 0b10000);
        assert!(menu.is_menu_only());
        assert!(menu.has_command_key());
        for event in [
            with_modifiers(0x59, 'y', menu),
            with_modifiers(0x32, '2', menu),
            with_modifiers(0x61, '1', menu),
            with_modifiers(0xDB, '[', menu),
            with_modifiers(0xDD, ']', menu),
        ] {
            assert!(eats(&event, true, false, false));
            assert!(!eats(&event, false, false, false));
        }
        // 再带其他修饰键不是「只按 Menu」，仍按原来的组合键规则（不在输入法接管之列）
        let shift_menu = KeyModifiers {
            menu: true,
            shift: true,
            ..KeyModifiers::default()
        };
        assert!(!shift_menu.is_menu_only());
        assert!(!eats(
            &with_modifiers(0x59, 'Y', shift_menu),
            true,
            false,
            false
        ));
        // Menu+空格 也不是智能符号
        assert!(!smart_space_key(
            &with_modifiers(0x20, ' ', menu),
            false,
            true
        ));
    }

    /// 脚本组合键 / 云输入快捷键只认低四位修饰键：Menu 位不匹配，也不能在移位时溢出。
    #[test]
    fn menu_does_not_match_script_or_cloud_hotkeys() {
        let menu = KeyModifiers {
            menu: true,
            ..KeyModifiers::default()
        };
        let event = with_modifiers(0x41, 'a', menu);
        assert!(!wants_script_key(&event, u16::MAX));
        let hotkey = ScriptHotkey {
            modifiers: 0b10000,
            key: 0x41,
        };
        assert!(!wants_cloud_commit_key(&event, &[hotkey]));
    }

    /// TSF 在候选窗口显示时吞掉 Menu 自身（按下与抬起）；候选窗口收起后放行给应用。
    #[test]
    fn tsf_swallows_menu_key_only_while_composing() {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::TextServices::ITfKeyEventSink;
        use windows::core::ComObject;

        use crate::com::service::TextService;

        let service = ComObject::new(TextService::new());
        let sink: ITfKeyEventSink = service.to_interface();
        service.shared.set_composing(true);
        assert!(
            unsafe { sink.OnTestKeyDown(None, WPARAM(0x5D), LPARAM(0)) }
                .unwrap()
                .as_bool()
        );
        assert!(
            unsafe { sink.OnKeyDown(None, WPARAM(0x5D), LPARAM(0)) }
                .unwrap()
                .as_bool()
        );
        assert!(
            unsafe { sink.OnTestKeyUp(None, WPARAM(0x5D), LPARAM(0)) }
                .unwrap()
                .as_bool()
        );
        assert!(
            unsafe { sink.OnKeyUp(None, WPARAM(0x5D), LPARAM(0)) }
                .unwrap()
                .as_bool()
        );
        // 没在组句（候选窗口收起）：Menu 原样交给应用，不吞。
        service.shared.set_composing(false);
        assert!(
            !unsafe { sink.OnTestKeyDown(None, WPARAM(0x5D), LPARAM(0)) }
                .unwrap()
                .as_bool()
        );
    }
}
