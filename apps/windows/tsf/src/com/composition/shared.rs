use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use cloudime_platform::protocol::{CandidateAction, CandidateStyle, Frame, ScreenRect};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::TextServices::{ITfComposition, ITfContext};

use crate::com::candidate_window::{CandidateWindow, host};
use crate::com::service::SharedClient;
use crate::com::uielement::UiElementState;

/// Server 下发的进程内候选窗开关与样式（每拍 `SyncMode` 都带，改配置不用重开会话）。
#[derive(Debug, Clone, Default, PartialEq)]
struct CandidateWindowOptions {
    /// 系统界面宿主里由 DLL 自绘（`[candidate] in_process_candidates`）。
    immersive: bool,
    /// 本程序在 `[candidate] in_process_programs` 名单里。
    for_app: bool,
    /// 本程序在名单里被开关关掉了（`[candidate] in_process_disabled`）。
    excluded: bool,
    /// 画法样式。
    style: CandidateStyle,
}

/// 方向键挪光标（`SendInput`）落到应用并回传 TSF 选区前的防竞态窗口。
/// 快速连敲 `（` 紧接退格时用它直接双删，避免读到左移前的旧位置只删左半边。
const RECENT_INJECTED_LEFT_TTL: Duration = Duration::from_millis(250);

#[derive(Default)]
struct RecentLefts {
    deadlines: VecDeque<Instant>,
}

impl RecentLefts {
    fn record(&mut self, count: u32, now: Instant) {
        self.prune(now);
        let deadline = now + RECENT_INJECTED_LEFT_TTL;
        for _ in 0..count {
            self.deadlines.push_back(deadline);
        }
    }

    fn take(&mut self, now: Instant) -> bool {
        self.prune(now);
        self.deadlines.pop_front().is_some()
    }

    fn clear(&mut self) {
        self.deadlines.clear();
    }

    fn prune(&mut self, now: Instant) {
        while self
            .deadlines
            .front()
            .is_some_and(|deadline| now > *deadline)
        {
            self.deadlines.pop_front();
        }
    }
}

/// `TextService`、编辑会话、组句 sink、轮询定时器之间共享的组句状态（STA 单线程，`Rc` 传递）。
pub(crate) struct Shared {
    /// 当前活动的组句，跨按键存活。
    composition: RefCell<Option<ITfComposition>>,

    /// Server 上次回的帧非空；决定 `OnTestKeyDown` 要不要吃功能键。
    composing: Cell<bool>,

    /// 这一段的输入框状态（私密与否、光标前文）已经报给 Server 了。
    /// 行内模式下靠「组句刚起」判断，`preedit = window` 模式应用里没有组句，得另记一个标记。
    context_reported: Cell<bool>,

    /// 最近一次收键的文档上下文；失焦 / 停用回调不带上下文，落定拼音要用它。
    last_context: RefCell<Option<ITfContext>>,

    /// 组句被应用强行终止过：拼音已成普通文本，但 Server 的缓冲还在，下次说话前先让它清空。
    server_stale: Cell<bool>,

    /// 本线程当前有键盘焦点（`OnSetFocus`）；轮询定时器只在前台时问状态条的切模式请求。
    foreground: Cell<bool>,

    /// 与 `TextService` 共用的引擎客户端；DLL 侧结束组句时要通知 Server 收候选窗口（它无从知晓）。
    client: SharedClient,

    /// 刚用 `SendInput` 补发的退格 / 删除键：TSF 这层要放行，别再送回 Server（否则递归）。
    injected_key: Cell<Option<(u16, Instant)>>,

    /// 因 Shift / Ctrl / Alt 还按着而延后的光标移动（负左、正右）；0 = 没有。
    /// 成对补全在 `Shift + 9` 这类键上会碰到：立刻注入方向键会被宿主看成 Shift+方向键。
    pending_caret_shift: Cell<i16>,

    /// UIElement 状态与最新一帧（P1 UI-less）：候选元素的 getter 读它，状态变化时报 Server。
    ui_element: RefCell<UiElementState>,

    /// 宿主 `Finalize` 回来的上屏文本：等轮询那一拍应用，不在元素回调里直接改文档。
    pending_ui_commit: RefCell<Option<(Frame, String)>>,

    /// 进程内候选窗的开关与样式（Server 每拍下发）。
    candidate_options: RefCell<CandidateWindowOptions>,

    /// 进程内候选窗；只有 z-band 宿主 / 名单内程序才建，其余宿主一直是 `None`。
    candidate_window: RefCell<Option<CandidateWindow>>,

    /// 最近一次进程内候选窗的锚点（滚轮翻页后按它重摆）。
    candidate_anchor: Cell<Option<ScreenRect>>,

    /// 这一段最近量到的候选窗锚点（含组句写前量到的段首种子）；之后量不到时沿用它。
    anchor: Cell<Option<ScreenRect>>,

    /// 上一拍报位置时没量到可信矩形：由轮询定时器隔一拍补量。
    anchor_retry: Cell<bool>,

    /// 本键已补报的次数：避免对始终不给光标的宿主持续重试。
    anchor_retries: Cell<u8>,

    /// 最近一次补全成对符号的时间与左右半边，供空对退格双删判断。
    last_pair_insert: Cell<Option<Instant>>,

    /// 刚补完一对空成对符号、尚未按下其他键：驱动瞬态退格保留键。
    pair_backspace_armed: Cell<bool>,

    /// 刚补完的那一对 `(opener, closer)`；退格保留键命中时取走。
    pair_chars: Cell<Option<(char, char)>>,

    /// 刚经 `SendInput` 发出的左方向键（250ms 内），供紧跟的空对退格双删防竞态。
    recent_injected_lefts: RefCell<RecentLefts>,
}

/// 每一键的候选锚点补报上限：轮询一拍 80ms，六次约半秒，够等到宿主算完排版。
const MAX_ANCHOR_RETRIES: u8 = 6;

impl Shared {
    pub(crate) fn new(client: SharedClient) -> Rc<Self> {
        Rc::new(Self {
            composition: RefCell::new(None),
            composing: Cell::new(false),
            context_reported: Cell::new(false),
            last_context: RefCell::new(None),
            server_stale: Cell::new(false),
            foreground: Cell::new(false),
            client,
            injected_key: Cell::new(None),
            pending_caret_shift: Cell::new(0),
            ui_element: RefCell::new(UiElementState::default()),
            pending_ui_commit: RefCell::new(None),
            candidate_options: RefCell::new(CandidateWindowOptions::default()),
            candidate_window: RefCell::new(None),
            candidate_anchor: Cell::new(None),
            anchor: Cell::new(None),
            anchor_retry: Cell::new(false),
            anchor_retries: Cell::new(0),
            last_pair_insert: Cell::new(None),
            pair_backspace_armed: Cell::new(false),
            pair_chars: Cell::new(None),
            recent_injected_lefts: RefCell::new(RecentLefts::default()),
        })
    }

    /// 记下刚经 `SendInput` 发出的左方向键次数，供随后紧跟的空对退格防竞态。
    pub(crate) fn note_injected_left(&self, count: u32) {
        self.recent_injected_lefts
            .borrow_mut()
            .record(count, Instant::now());
    }

    /// 刚刚（[`RECENT_INJECTED_LEFT_TTL`] 内）发过左方向键：消费一次记录并返回 `true`。
    pub(crate) fn take_recent_injected_left(&self) -> bool {
        self.recent_injected_lefts.borrow_mut().take(Instant::now())
    }

    /// 本段最近量到的候选锚点。
    pub(crate) fn anchor(&self) -> Option<ScreenRect> {
        self.anchor.get()
    }

    pub(crate) fn set_anchor(&self, anchor: Option<ScreenRect>) {
        self.anchor.set(anchor);
    }

    /// 上一拍是否没量到可信矩形、待轮询补报。
    pub(crate) fn anchor_retry(&self) -> bool {
        self.anchor_retry.get()
    }

    pub(crate) fn set_anchor_retry(&self, value: bool) {
        self.anchor_retry.set(value);
    }

    /// 每键重新计数。
    pub(crate) fn reset_anchor_retry(&self) {
        self.anchor_retry.set(false);
        self.anchor_retries.set(0);
    }

    /// 记一次补报；超过上限返回 `false`。
    pub(crate) fn count_anchor_retry(&self) -> bool {
        let next = self.anchor_retries.get() + 1;
        if next > MAX_ANCHOR_RETRIES {
            return false;
        }
        self.anchor_retries.set(next);
        true
    }

    /// 记下刚补全了一对成对符号的时间，并挂起瞬态退格保留键（所有宿主都走它）。
    pub(crate) fn note_pair_insert(&self, opener: char, closer: char) {
        self.last_pair_insert.set(Some(Instant::now()));
        self.pair_chars.set(Some((opener, closer)));
        if !self.pair_backspace_armed.replace(true) {
            crate::com::service::on_pair_backspace_changed();
        }
    }

    /// 是否需要保持瞬态退格保留键（刚补完空对且尚未按下别的键）。
    pub(crate) fn pair_backspace_armed(&self) -> bool {
        self.pair_backspace_armed.get()
    }

    /// 取走刚补完的一对符号。
    pub(crate) fn take_pair_chars(&self) -> Option<(char, char)> {
        self.pair_chars.replace(None)
    }

    /// 撤掉瞬态退格保留键（保留 `last_pair_insert` 给紧随的异步会话判短窗口）。
    pub(crate) fn disarm_pair_backspace(&self) {
        if self.pair_backspace_armed.replace(false) {
            crate::com::service::on_pair_backspace_changed();
        }
    }

    /// 清除最近一次补全成对符号的记录并撤掉瞬态退格保留键。
    pub(crate) fn clear_pair_insert(&self) {
        self.last_pair_insert.set(None);
        self.pair_chars.set(None);
        self.disarm_pair_backspace();
    }

    /// 消费最近一次补全成对符号的时间记录，返回是否仍在短窗口内。
    pub(crate) fn take_recent_pair_insert_within(&self, window: Duration) -> bool {
        self.last_pair_insert
            .take()
            .is_some_and(|at| at.elapsed() <= window)
    }

    pub(crate) fn foreground(&self) -> bool {
        self.foreground.get()
    }

    pub(crate) fn set_foreground(&self, value: bool) {
        self.foreground.set(value);
    }

    /// 记下即将补发的按键，交给按键回调放行。
    pub(crate) fn mark_injected_key(&self, vk: u16) {
        self.injected_key.set(Some((vk, Instant::now())));
    }

    /// 刚补发的按键要不要放行；超过 1 秒没被回调看到就作废，免得吞掉用户真正的下一个按键。
    pub(crate) fn is_injected_key(&self, vk: u16) -> bool {
        match self.injected_key.get() {
            Some((key, at)) if key == vk && at.elapsed() < Duration::from_secs(1) => true,
            Some(_) => {
                self.injected_key.set(None);
                false
            }
            None => false,
        }
    }

    /// 放行并清掉标记（`OnKeyDown` 只应看到一次）。
    pub(crate) fn take_injected_key(&self, vk: u16) -> bool {
        if self.is_injected_key(vk) {
            self.injected_key.set(None);
            true
        } else {
            false
        }
    }

    /// 补发失败：撤销标记。
    pub(crate) fn clear_injected_key(&self) {
        self.injected_key.set(None);
    }

    /// 延后一次光标移动（修饰键还按着时用）；后来的覆盖前面的，和只认最后一次配对定位一致。
    pub(crate) fn defer_caret_shift(&self, shift: i16) {
        self.pending_caret_shift.set(shift);
    }

    /// 还有没有延后的光标移动。
    pub(crate) fn has_pending_caret_shift(&self) -> bool {
        self.pending_caret_shift.get() != 0
    }

    /// 取走延后的光标移动；没有则返回 0。
    pub(crate) fn take_pending_caret_shift(&self) -> i16 {
        self.pending_caret_shift.replace(0)
    }

    /// 记下 Server 刚下发的一帧（UIElement getter 读它）。
    pub(crate) fn set_last_frame(&self, frame: Frame) {
        self.ui_element.borrow_mut().set_frame(frame);
    }

    /// 只读最新帧（UIElement getter 用；不 clone 整帧）。
    pub(crate) fn with_ui_frame<R>(&self, f: impl FnOnce(&Frame) -> R) -> R {
        f(&self.ui_element.borrow().frame)
    }

    /// 新回包和上一帧是不是完全相同（无效按键被吞掉时 Server 回的是同一帧）。
    pub(crate) fn frame_unchanged(&self, frame: &Frame) -> bool {
        self.with_ui_frame(|previous| previous == frame)
    }

    /// 宿主这次激活是不是 UI-less 线程。
    pub(crate) fn ui_less(&self) -> bool {
        self.ui_element.borrow().ui_less
    }

    /// 应用 Server 下发的进程内候选窗开关与样式；关掉时立刻收起已经建好的窗。
    pub(crate) fn apply_candidate_settings(
        &self,
        immersive: bool,
        for_app: bool,
        excluded: bool,
        style: CandidateStyle,
    ) {
        let options = CandidateWindowOptions {
            immersive,
            for_app,
            excluded,
            style: style.clone(),
        };
        if *self.candidate_options.borrow() == options {
            return;
        }
        crate::com::log::log(&format!(
            "进程内候选窗设置：系统界面={immersive} 名单={for_app} 已禁用={excluded} 候选字号={:.1}pt 序号字号={:.1}pt 圆角={:.1}pt 内边距={:.1}pt 候选字体={} 序号字体={} 反向={} 紧凑={} 最小宽={:.0}",
            style.candidate_size,
            style.index_size,
            style.radius,
            style.padding,
            style.candidate_family,
            style.index_family,
            style.reverse_above,
            style.compact,
            style.min_width
        ));
        *self.candidate_options.borrow_mut() = options;
        if let Some(window) = self.candidate_window.borrow().as_ref() {
            window.set_style(style);
        }
        if !immersive && !for_app {
            self.hide_in_process_candidates();
        }
    }

    /// 这个宿主 / 本程序要不要由 DLL 自绘候选窗。
    fn draws_in_process(&self, host: HWND) -> bool {
        let options = self.candidate_options.borrow();
        // 设置页把某个程序关掉了：连系统界面宿主的自动判断也不走，交回 Server 画。
        if options.excluded {
            return false;
        }
        options.for_app
            || (options.immersive && (host::immersive_self() || host::immersive_host(host)))
    }

    /// 刷新进程内候选窗。返回 `true` = 这一帧已经由本进程画好，Server 不必再摆自己的窗。
    ///
    /// 空帧、或这个宿主 / 程序不走进程内自绘时，收起窗口并返回 `false`。
    ///
    /// **`host_draws` 不参与判断**：系统界面宿主（搜索 / 开始菜单）与名单内的 UI-less 游戏会回
    /// `pbShow=FALSE`（表示不显示系统 UI 元素），但它们自己并不画候选；如果这里让位，Server 又因为
    /// `host_draws` 收起，结果就是完全没有候选窗（Windows 搜索真机踩过）。只有显式配置了进程内自绘
    /// 的宿主才走这条，普通宿主仍然由 `host_draws` 决定是否让出。
    pub(crate) fn sync_in_process_candidates(
        &self,
        anchor: ScreenRect,
        host: HWND,
        frame: &Frame,
    ) -> bool {
        if frame.is_empty() || host.is_invalid() || !self.draws_in_process(host) {
            self.hide_in_process_candidates();
            return false;
        }
        let style = self.candidate_options.borrow().style.clone();
        let mut slot = self.candidate_window.borrow_mut();
        if slot.as_ref().is_none_or(|window| window.host() != host) {
            // 换宿主（开始屏幕 → 任务栏搜索等）：旧窗 owner 是旧宿主，z-band 跟着旧的走，重建。
            *slot = None;
            match CandidateWindow::new(host, style.clone()) {
                Ok(window) => {
                    crate::com::log::log(&format!(
                        "进程内候选窗已创建 host={:#x}",
                        host.0 as isize
                    ));
                    *slot = Some(window);
                }
                Err(error) => {
                    crate::com::log::log(&format!(
                        "进程内候选窗创建失败，退回 Server 候选窗: {error}"
                    ));
                    return false;
                }
            }
        }
        match slot.as_ref() {
            Some(window) => {
                window.set_style(style);
                window.show(frame, anchor);
                self.candidate_anchor.set(Some(anchor));
                self.set_in_process_reversed(window.reversed());
                self.set_in_process_active(true);
                true
            }
            None => false,
        }
    }

    /// 轮询时把 Server 新来的帧补画到进程内候选窗上。
    ///
    /// 脚本异步回来的在线翻译 / 提示不会跟着按键一起到，`Poll` 拿到的这一帧没有别的路交给窗口；
    /// 本进程没在自绘、或帧没变都不做事。返回是否真的重画了。
    pub(crate) fn refresh_in_process_candidates(&self, frame: &Frame) -> bool {
        let style = self.candidate_options.borrow().style.clone();
        let slot = self.candidate_window.borrow();
        let Some(window) = slot.as_ref() else {
            return false;
        };
        window.set_style(style);
        if !window.refresh(frame) {
            return false;
        }
        self.set_in_process_reversed(window.reversed());
        self.set_in_process_active(true);
        true
    }

    /// 收起进程内候选窗（窗口留着复用；换宿主 / 停用时由 `reset` 释放）。
    pub(crate) fn hide_in_process_candidates(&self) {
        if let Some(window) = self.candidate_window.borrow().as_ref() {
            window.hide();
        }
        self.candidate_anchor.set(None);
        self.set_in_process_reversed(false);
        self.set_in_process_active(false);
    }

    /// 特殊候选窗口当前是不是竖排反向：Server 据此翻转上下键。
    fn set_in_process_reversed(&self, reversed: bool) {
        let changed = {
            let mut state = self.ui_element.borrow_mut();
            let previous = state.reversed;
            state.reversed = reversed;
            previous != reversed
        };
        if changed {
            self.report_ui_element();
        }
    }

    /// 特殊候选窗口正由 DLL 绘制：Server 据此收掉自己的辅助窗口（键位映射已并进特殊窗口）。
    fn set_in_process_active(&self, in_process: bool) {
        let changed = {
            let mut state = self.ui_element.borrow_mut();
            let previous = state.in_process;
            state.in_process = in_process;
            previous != in_process
        };
        if changed {
            self.report_ui_element();
        }
    }

    /// 进程内候选窗高亮滑动动画走一拍（窗口自己的 16ms 定时器调）。
    pub(crate) fn animate_in_process_candidates(&self) {
        if let Some(window) = self.candidate_window.borrow().as_ref() {
            window.animate_step();
        }
    }

    /// 宿主接管 / 交还候选绘制权；变化时上报。**不在这里收进程内候选窗**：
    /// 搜索 / 开始菜单这类宿主会回 `pbShow=FALSE` 但自己并不画，收了就什么都没有。
    pub(crate) fn set_host_draws(&self, host_draws: bool) {
        let changed = {
            let mut state = self.ui_element.borrow_mut();
            let previous = state.host_draws;
            state.host_draws = host_draws;
            previous != host_draws
        };
        if changed {
            crate::com::log::log(&format!("UIElement host_draws={host_draws}"));
        }
        self.report_ui_element();
    }

    /// 宿主读走了候选串；变化时上报。
    pub(crate) fn note_host_reads(&self) {
        let changed = {
            let mut state = self.ui_element.borrow_mut();
            let previous = state.host_reads;
            state.host_reads = true;
            !previous
        };
        if changed {
            crate::com::log::log("UIElement host_reads=true");
        }
        self.report_ui_element();
    }

    /// 宿主的选词 / 定稿 / 放弃：同步等 Server 回一帧；连不上就断开，下一键重连。
    pub(crate) fn ui_element_action(
        &self,
        action: CandidateAction,
    ) -> Option<(Frame, Option<String>)> {
        let mut guard = self.client.try_borrow_mut().ok()?;
        let client = guard.as_mut()?;
        match client.ui_element_action(action) {
            Ok(reply) => {
                self.set_last_frame(reply.frame.clone());
                self.set_composing(!reply.frame.is_empty());
                Some((reply.frame, reply.commit))
            }
            Err(error) => {
                crate::com::log::log(&format!("UIElement 动作失败，断开，下一键重连: {error}"));
                *guard = None;
                drop(guard);
                self.end_composing();
                None
            }
        }
    }

    /// 宿主 `Finalize` 的上屏文本：等轮询那一拍再写文档（不在元素回调里直接开编辑会话）。
    pub(crate) fn defer_ui_commit(&self, frame: Frame, commit: String) {
        *self.pending_ui_commit.borrow_mut() = Some((frame, commit));
    }

    /// 取走待应用的上屏文本。
    pub(crate) fn take_ui_commit(&self) -> Option<(Frame, String)> {
        self.pending_ui_commit.borrow_mut().take()
    }

    /// 宿主这次激活是不是 UI-less 线程；变化时立即上报。
    pub(crate) fn set_ui_less(&self, ui_less: bool) {
        let changed = {
            let mut state = self.ui_element.borrow_mut();
            let previous = state.ui_less;
            state.ui_less = ui_less;
            previous != ui_less
        };
        if changed {
            crate::com::log::log(&format!("UIElement ui_less={ui_less}"));
        }
        self.report_ui_element();
    }

    /// 把 UIElement 状态的变化报给 Server；连不上就等下一次变化 / 重连再报。
    pub(crate) fn report_ui_element(&self) {
        let Some(flags) = self.ui_element.borrow().changed() else {
            return;
        };
        if let Ok(mut guard) = self.client.try_borrow_mut()
            && let Some(client) = guard.as_mut()
            && client
                .ui_element_state(
                    flags.host_draws,
                    flags.ui_less,
                    flags.host_reads,
                    flags.reversed,
                    flags.in_process,
                )
                .is_ok()
        {
            crate::com::log::log(&format!(
                "UIElement 状态: ui_less={} host_draws={} host_reads={} reversed={} in_process={}",
                flags.ui_less, flags.host_draws, flags.host_reads, flags.reversed, flags.in_process
            ));
            self.ui_element.borrow_mut().mark_sent();
        }
    }

    /// 新连接（Server 可能重启过）：忘记上次上报，下一次 `report_ui_element` 重报。
    pub(crate) fn reset_ui_element_report(&self) {
        self.ui_element.borrow_mut().forget_sent();
    }

    pub(crate) fn last_context(&self) -> Option<ITfContext> {
        self.last_context.borrow().clone()
    }

    pub(crate) fn set_last_context(&self, context: Option<ITfContext>) {
        *self.last_context.borrow_mut() = context;
    }

    pub(crate) fn take_server_stale(&self) -> bool {
        self.server_stale.replace(false)
    }

    pub(crate) fn composing(&self) -> bool {
        self.composing.get()
    }

    /// 组句中但 Server 把拼音行藏起来了（以词定字模式）：目标窗口没有行内 preedit，
    /// 但帧里仍有候选。此时空格要按「未组句」走智能符号的按下 / 松开两拍。
    pub(crate) fn hides_inline_preedit(&self) -> bool {
        self.with_ui_frame(|frame| frame.preedit.is_empty() && !frame.candidates.items.is_empty())
    }

    pub(crate) fn set_composing(&self, value: bool) {
        self.composing.set(value);
        // 组句结束：下一段重新报输入框状态，上一段的候选锚点与补报也作废。
        if !value {
            self.context_reported.set(false);
            self.anchor.set(None);
            self.reset_anchor_retry();
        }
    }

    pub(crate) fn context_reported(&self) -> bool {
        self.context_reported.get()
    }

    pub(crate) fn set_context_reported(&self, value: bool) {
        self.context_reported.set(value);
    }

    /// 通知 Server 收起候选窗口。引擎正被别处借着或没连上时静默跳过。
    pub(crate) fn hide_candidates(&self) {
        if let Ok(mut guard) = self.client.try_borrow_mut()
            && let Some(client) = guard.as_mut()
        {
            let _ = client.hide_candidates();
        }
    }

    pub(crate) fn has_composition(&self) -> bool {
        self.composition.borrow().is_some()
    }

    /// clone 出来再用，别把 `borrow()` 挂在 match 上（分支里再 `borrow_mut` 会 panic）。
    pub(crate) fn composition(&self) -> Option<ITfComposition> {
        self.composition.borrow().clone()
    }

    pub(super) fn set_composition(&self, composition: Option<ITfComposition>) {
        *self.composition.borrow_mut() = composition;
    }

    pub(super) fn take_composition(&self) -> Option<ITfComposition> {
        self.composition.borrow_mut().take()
    }

    /// 组句结束（应用终止组句 / 断线 / 失焦上屏）：不再当作在组句，并让 Server 收候选窗口。
    pub(crate) fn end_composing(&self) {
        self.composing.set(false);
        self.anchor.set(None);
        self.reset_anchor_retry();
        self.clear_pair_insert();
        self.hide_in_process_candidates();
        self.hide_candidates();
    }

    /// 清掉一切本地组句状态，不碰文档。
    pub(crate) fn reset(&self) {
        self.set_composition(None);
        self.set_last_context(None);
        self.recent_injected_lefts.borrow_mut().clear();
        self.ui_element.borrow_mut().reset();
        *self.pending_ui_commit.borrow_mut() = None;
        *self.candidate_window.borrow_mut() = None;
        self.end_composing();
        self.clear_pair_insert();
    }

    /// 组句被应用终止时问一次 Server 缓冲还在不在：
    /// - `Some(Some(text))`：Server 还留着缓冲（已取走并清空，应用里落下的原样拼音要保留）；
    /// - `Some(None)`：Server 已经清掉（例如脚本 `cancel`），应用里刚落下的拼音应该删掉；
    /// - `None`：连不上 / 引擎正被借用，退回旧做法（记 stale，下次说话前再清）。
    pub(super) fn commit_after_termination(&self) -> Option<Option<String>> {
        let mut guard = self.client.try_borrow_mut().ok()?;
        let client = guard.as_mut()?;
        let text = client.commit().ok()?;
        Some(text)
    }

    /// 组句被应用强行终止：本地清掉；`server_cleared` 为 true 表示 Server 缓冲已经取走，
    /// 否则记下 stale 让下一次说话前清空。
    pub(super) fn terminated(&self, server_cleared: bool) {
        self.reset();
        if !server_cleared {
            self.server_stale.set(true);
        }
    }
}
