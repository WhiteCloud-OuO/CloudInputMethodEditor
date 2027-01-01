//! 按消息类型分派：会话开关、按键、轮询、失焦上屏、选区 / 光标矩形 / 中英模式的通知。

use std::time::Instant;

use cloudime_platform::protocol::{
    CandidateAction, ClientMessage, Frame, KeyEvent, KeyOutcome, PROTOCOL_VERSION,
    SESSION_OPENED_SINCE, ServerMessage, SessionId,
};

use super::Router;
use super::key::Effect;
use super::key::input::reserved_combo;
use super::script::ScriptActions;
use super::session::{SessionInfo, UiElementFlags};

impl Router {
    /// 会话断了（正常关闭或宿主进程退出）：清状态，聚焦会话还要把候选窗收掉。
    pub(crate) fn handle_session_closed(&mut self, session: SessionId) {
        self.sessions.remove(&session);
        if self.focused == Some(session) {
            self.reset_composition();
            self.input_box = None;
            self.focused = None;
            self.sync_focused_app();
        }
        // 会话没了：文本快照也作废
        self.document.clear();
        self.flush_learning();
        tracing::debug!(?session, "会话关闭");
    }

    pub(super) fn dispatch(&mut self, message: ClientMessage) -> Option<ServerMessage> {
        match message {
            ClientMessage::OpenSession {
                session,
                app,
                protocol,
            } => {
                tracing::debug!(?session, app, protocol, "会话打开");
                if protocol != PROTOCOL_VERSION {
                    tracing::warn!(
                        ?session,
                        app,
                        dll = protocol,
                        server = PROTOCOL_VERSION,
                        "DLL 与 Server 的协议版本不同（应用还没重启、用着旧 DLL？），照常服务"
                    );
                }
                // 同一会话重开（DLL 断线重连）：从干净状态起。
                if self.focused == Some(session) {
                    self.reset_composition();
                    self.input_box = None;
                    self.focused = None;
                    self.sync_focused_app();
                    // 重连：DLL 的文本快照重新读一份
                    self.document.clear();
                }
                self.sessions.insert(
                    session,
                    SessionInfo {
                        app,
                        private: false,
                        protocol,
                        restart_notice_shown: false,
                        ui_element: UiElementFlags::default(),
                    },
                );
                // 按键行为设置回一次，让 DLL 不必自己读配置文件。**只回给会读这条回包的 DLL**：
                // 更老的 DLL 的 `open` 是只写不读，多回一条会被它当成下一次 `Poll` 的应答而报错，
                // 那条连接就废了（老 DLL 在没重启的应用里还会活很久）。它们从 `ModeSync` 那一拍
                // 也能拿到同一份（新字段它直接忽略），只是慢一拍。
                (protocol >= SESSION_OPENED_SINCE).then(|| ServerMessage::SessionOpened {
                    session,
                    input: self.input_settings(session),
                })
            }
            ClientMessage::Key { session, event } => Some(self.handle_key(session, event)),
            ClientMessage::Poll { session } => Some(self.handle_poll(session)),
            ClientMessage::Commit { session } => {
                let text = self.commit_raw_for(session);
                tracing::debug!(?session, ?text, "焦点离开，结束组句");
                Some(ServerMessage::Committed { session, text })
            }
            ClientMessage::CaretChanged {
                session,
                context,
                virtual_key,
            } => {
                if self.focused == Some(session)
                    && (context == 0 || self.input_box.is_none() || self.input_box == Some(context))
                {
                    self.clear_smart_text();
                    // 光标已动（含刚补完一对后按了退格）：不再把下一键当成紧跟补全的右半边跳过。
                    self.pending_close = None;
                    // 退格只从光标前删掉一个字符，数字计数递减；其余导航 / 删除都让光标离开原来的数字。
                    if virtual_key == 0x08 {
                        self.engine.note_passthrough_backspace();
                    } else {
                        self.engine.note_caret_moved();
                    }
                }
                None
            }
            ClientMessage::Surrounding {
                session,
                text,
                document,
                context,
            } => {
                tracing::trace!(
                    ?session,
                    chars = text.chars().count(),
                    context,
                    "收到光标前文"
                );
                self.set_surrounding(session, text, context);
                // 整篇快照只认聚焦会话那份（DLL 在起组句时读，天然就是当前文档）
                if self.focused == Some(session) {
                    self.document.store(document);
                }
                None
            }
            ClientMessage::Privacy { session, private } => {
                tracing::debug!(?session, private, "输入框私密状态");
                self.set_privacy(session, private);
                None
            }
            ClientMessage::PositionCandidates { session, rect } => {
                self.position_candidates(session, rect);
                None
            }
            ClientMessage::Caret { session, rect } => {
                if self.focused == Some(session) {
                    self.dispatch_caret_to_scripts(rect);
                }
                None
            }
            ClientMessage::HideCandidates { session } => {
                // 组句在 DLL 侧结束（应用终止组句）：只收窗口；缓冲留给下一键的 Commit 清。
                if self.focused == Some(session) {
                    self.hide_candidate_window();
                }
                None
            }
            ClientMessage::ModeChanged { session, mode } => {
                tracing::debug!(?session, ?mode, "输入法状态");
                self.handle_mode_changed(mode);
                None
            }
            ClientMessage::SyncMode {
                session,
                in_text_input,
                caps,
            } => {
                // 前台应用的 DLL 每隔几百毫秒问一次：借这一拍把「前台程序」跟上来（`focus_app` 脚本
                // 据此在切程序之后不用等按键就能收到 `focus`）。
                //
                // **只在应用真的变了时切会话**：同一个应用里可以有多个会话（资源管理器每个窗口 / 每个
                // UI 线程一条连接），它们各自都会发 `SyncMode`；无条件切会把正在进行的组句清掉 ——
                // 真机表现是「在资源管理器里重命名文件夹，每按一键候选窗闪一下就没」。
                //
                // 组句中也不切：后台应用（尤其旧 DLL）的 `SyncMode` 不该把前台正在输入的组句清掉、
                // 把候选窗收起来。前台切换由失焦 `Commit` 或新应用的第一键处理。
                let same_app = match (self.focused_app(), self.session_app(session)) {
                    (Some(current), Some(next)) => current.eq_ignore_ascii_case(next),
                    (None, None) => true,
                    _ => false,
                };
                if !same_app && self.engine.composition().is_empty() {
                    self.ensure_focus(session);
                }
                self.handle_ime_active();
                // 顺路记下焦点状态：状态切换提示据此决定弹不弹、以及「中 / 英」按钮画不画「A」。
                self.in_text_input = in_text_input;
                self.caps = caps;
                self.check_status_tip();
                Some(ServerMessage::ModeSync {
                    session,
                    mode: Some(self.mode),
                    input: self.input_settings(session),
                    indicator: self.indicator_state(),
                    // 只要还有脚本登记，就每段组句请 DLL 带一份整篇：快照得跟着文档走，读一次就冻结会
                    // 拿到旧的（`copy all` 这类会少掉后来敲进去的字）。代价是每段组句起始读一次文档，
                    // 与文档大小成正比、硬上限 20 万 UTF-16 单元；没脚本时永远是 `false`，零读取。
                    want_document: self.has_any_script_handlers(),
                })
            }
            ClientMessage::ImeSwitched { session } => {
                tracing::debug!(?session, "切成了别的输入法");
                self.handle_ime_switched();
                None
            }
            ClientMessage::Indicator { session, command } => {
                tracing::debug!(?session, ?command, "任务栏图标菜单");
                self.handle_indicator(command);
                None
            }
            ClientMessage::UiElementState {
                session,
                host_draws,
                ui_less,
                host_reads,
                reversed,
                in_process,
            } => {
                tracing::debug!(
                    ?session,
                    host_draws,
                    ui_less,
                    host_reads,
                    reversed,
                    in_process,
                    "UIElement 状态"
                );
                if let Some(info) = self.sessions.get_mut(&session) {
                    info.ui_element = UiElementFlags {
                        host_draws,
                        ui_less,
                        host_reads,
                        reversed,
                        in_process,
                    };
                }
                // 状态翻转要立刻生效：宿主接管时收窗，交还时按保留的锚点弹回来。
                if self.focused == Some(session) {
                    let frame = self.self_drawn_frame();
                    self.reconcile_candidates(&frame);
                    // DLL 开始 / 停止在进程内画之后，u 模式符号窗口的辅助窗口也要跟着收 / 放。
                    self.update_u_aux();
                }
                None
            }
            ClientMessage::UiElementAction { session, action } => {
                if self.focused != Some(session) {
                    return None;
                }
                let (frame, commit) = match action {
                    CandidateAction::Select(index) => {
                        self.ui_element_select(index);
                        (self.current_frame(), None)
                    }
                    CandidateAction::Finalize => self.ui_element_finalize(),
                    CandidateAction::Abort => {
                        self.reset_composition();
                        (Frame::default(), None)
                    }
                };
                Some(ServerMessage::Update {
                    session,
                    frame,
                    commit,
                })
            }
            ClientMessage::CloseSession { session } => {
                self.handle_session_closed(session);
                None
            }
            ClientMessage::ResetLearning { session } => {
                tracing::info!(?session, "重置学习数据");
                self.reset_composition();
                self.engine.reset_learning();
                self.flush_learning();
                self.clear_shape_word_files();
                Some(ServerMessage::LearningReset {
                    ok: true,
                    error: None,
                })
            }
            ClientMessage::UserWord {
                session,
                text,
                weight,
            } => {
                tracing::debug!(?session, text, ?weight, "设置页管理用户自造词");
                let (ok, error) = match weight {
                    Some(weight) if weight > 0 => {
                        if self
                            .engine
                            .learner_mut()
                            .set_user_word_weight(&text, weight as f64)
                        {
                            (true, None)
                        } else {
                            (false, Some(format!("用户自造词库里没有「{text}」")))
                        }
                    }
                    Some(_) => (false, Some("权重必须是大于 0 的数字".to_owned())),
                    None => {
                        if self.engine.learner_mut().remove_user_word(&text) {
                            (true, None)
                        } else {
                            (false, Some(format!("用户自造词库里没有「{text}」")))
                        }
                    }
                };
                // 立刻落盘：设置页随后直接读文件刷新列表。
                self.flush_learning();
                Some(ServerMessage::UserWord { ok, error })
            }
        }
    }

    fn handle_key(&mut self, session: SessionId, event: KeyEvent) -> ServerMessage {
        let started = Instant::now();
        let vk = event.virtual_key;
        let response = self.handle_key_inner(session, event);
        if crate::timing::enabled() {
            tracing::info!(
                target: "cloudime_timing",
                elapsed_us = started.elapsed().as_micros() as u64,
                vk,
                "按键处理"
            );
        }
        response
    }

    /// 松开事件：只处理空格松开后的智能符号 / 普通空格，其余原样放行。
    fn handle_key_up(&mut self, session: SessionId, event: KeyEvent) -> ServerMessage {
        self.notice = None;
        self.caret_shift = 0;
        self.delete_before = 0;
        self.delete_after = 0;
        let effect = if event.virtual_key == super::key::codes::SPACE {
            self.release_smart_space()
        } else {
            None
        };
        let Some(effect) = effect else {
            return ServerMessage::KeyResult {
                session,
                outcome: KeyOutcome::Passthrough,
                commit: None,
                caret_shift: 0,
                delete_before: 0,
                delete_after: 0,
                want_caret: false,
                frame: self.current_frame(),
            };
        };
        let commit = match effect {
            Effect::Changed(text) => text,
            Effect::Navigated | Effect::Passthrough => None,
        };
        self.note_key_result(&event, commit.as_deref());
        ServerMessage::KeyResult {
            session,
            outcome: KeyOutcome::Consumed,
            commit,
            caret_shift: self.caret_shift,
            delete_before: self.delete_before,
            delete_after: self.delete_after,
            want_caret: false,
            frame: self.current_frame(),
        }
    }

    fn handle_key_inner(&mut self, session: SessionId, event: KeyEvent) -> ServerMessage {
        let focus_started = Instant::now();
        self.ensure_focus(session);
        let focus_us = focus_started.elapsed().as_micros();
        // 不是紧接着的第二个空格：双击空格作废。
        self.note_key_for_smart_symbol(&event);
        // 松开事件只处理「智能符号等松开再出」这一件事，不跑脚本 / 组句。
        if !event.pressed {
            return self.handle_key_up(session, event);
        }
        // 脚本先看一眼这一键：返回的表能改这一拍的结果（见 `script`）。
        // **输入法自己占用的组合键（`Ctrl+数字` / `Ctrl+Enter` / `Ctrl+反引号` / `Shift+反引号`）
        // 不派发给脚本** —— 谁先定义谁优先，脚本抢不走（见 `docs/design/script.md`）。
        let actions = if self.u_mode.is_some()
            || self.word_locate.is_some()
            || self.i_mode
            || event.modifiers.menu
            || reserved_combo(&event)
            || self.is_key_map_hotkey(&event)
        {
            ScriptActions::default()
        } else {
            let started = Instant::now();
            let actions = self.script_actions(&event);
            if crate::timing::enabled() {
                tracing::info!(
                    target: "cloudime_timing",
                    script_us = started.elapsed().as_micros() as u64,
                    vk = event.virtual_key,
                    "按键脚本"
                );
            }
            actions
        };
        // 脚本在这次（或之前某次回调里）要过光标位置：这一拍的 KeyResult 顺路请 DLL 量一次。
        let mut want_caret = self.take_script_caret_request() || actions.caret;
        // 脚本给的加权 / 降权：排序仍在 Core，这里只把参数递过去（没给就不动 Core 那份）
        if let Some(adjustments) = &actions.adjust {
            self.engine
                .set_word_adjustments(adjustments.iter().cloned());
        }
        self.notice = None;
        self.caret_shift = 0;
        self.delete_before = 0;
        self.delete_after = 0;
        // 脚本把这一键接管了：不吃，原样交给应用（游戏里抢键）。
        if actions.passthrough {
            self.note_key_result(&event, None);
            let shown = self.self_drawn_frame();
            self.reconcile_candidates(&shown);
            return ServerMessage::KeyResult {
                session,
                outcome: KeyOutcome::Passthrough,
                commit: None,
                caret_shift: 0,
                delete_before: 0,
                delete_after: 0,
                want_caret,
                frame: self.current_frame(),
            };
        }
        // 脚本把这一键接管了：上屏它的文本，当前组句作废（`commit_with_selected` 把已选文本接在前面）。
        if let Some(command) = actions.commit {
            let selected = match &command {
                super::script::CommitCommand::WithSelected(_) => {
                    self.engine.composition().selected_text()
                }
                super::script::CommitCommand::Replace(_) => String::new(),
            };
            let text = command.into_text(&selected);
            self.reset_composition();
            self.note_key_result(&event, Some(&text));
            return ServerMessage::KeyResult {
                session,
                outcome: KeyOutcome::Consumed,
                commit: Some(text),
                caret_shift: 0,
                delete_before: 0,
                delete_after: 0,
                want_caret,
                frame: self.current_frame(),
            };
        }
        // 脚本 `cloudime.candidate.cancel(keep_input)`：取消 / 打断并关闭候选窗口。
        if let Some(keep_input) = actions.cancel {
            let commit = self.cancel_composition(keep_input);
            self.note_key_result(&event, commit.as_deref());
            return ServerMessage::KeyResult {
                session,
                outcome: KeyOutcome::Consumed,
                commit,
                caret_shift: 0,
                delete_before: 0,
                delete_after: 0,
                want_caret,
                frame: self.current_frame(),
            };
        }
        self.notice = actions.notice.clone();
        let apply_started = Instant::now();
        let (commit, outcome) = match self.apply_key(&event) {
            Effect::Changed(commit) => {
                let started = Instant::now();
                self.recompose();
                if crate::timing::enabled() {
                    tracing::info!(
                        target: "cloudime_timing",
                        recompose_us = started.elapsed().as_micros() as u64,
                        "重算候选"
                    );
                }
                (commit, KeyOutcome::Consumed)
            }
            Effect::Navigated => (None, KeyOutcome::Consumed),
            Effect::Passthrough => (None, KeyOutcome::Passthrough),
        };
        let apply_us = apply_started.elapsed().as_micros();
        // 脚本在 key 里返回的 order / display：这一键重算完之后立刻落到当前候选布局上。
        self.apply_candidate_layout_actions(&actions);
        // 智能符号：把「光标前一个字符」推进到这一键之后（本进程刚上屏的文本比 DLL 前文更新）。
        self.note_key_result(&event, commit.as_deref());
        // 脚本在这一键里（例如 i 模式运行的 manual 脚本）才调 `cloudime.caret()`：也要带上。
        want_caret |= self.take_script_caret_request() || actions.caret;
        // 脚本要的额外内容 / 在线翻译那一行（`extra` / `online`）：放在按键派发**之后**，
        // 脚本看到的是这一拍之后的状态（重算时额外内容先被清掉，`candidates` 里给的已先落地）。
        self.apply_extra_actions(&actions);
        self.apply_online_actions(&actions);
        // 脚本换主题：动作表里的 `theme` 已是这一拍的最终决定（脚本线程已合并 `apply_theme` 请求）
        self.apply_script_theme(actions.theme.clone());
        // 这一拍之后不在组句了（Esc / 上屏完 / 断线）：候选窗都没了，那一行与脚本设的尺寸都收掉 ——
        // 它们只活在一次组句里（脚本自己写的那一份也归这条规则）
        if !self.composing() {
            self.online.clear();
            self.extra.clear();
            self.clear_script_size();
            self.engine.set_calculator(false);
            // 候选窗关掉了：脚本在组句里要换的主题这时才补上（不打断刚才在看候选的人）
            self.flush_pending_theme();
        }
        // 脚本要了「重画」（`cloudime.candidate.redraw()`）：按它最新的状态把这一屏重算一遍，
        // 这样异步回调里改的状态能立刻反映到候选窗上（重算会重新派发 `candidates` 事件）。
        if actions.redraw {
            self.recompose();
        }
        // 脚本设的候选窗尺寸（`cloudime.candidate.set_*`）：本组句内有效
        self.apply_size_request(actions.size);
        // 旧协议 DLL（应用升级后还没重启）第一次出候选时提示重启；每个会话只提示一次。
        if self.notice.is_none()
            && self.composing()
            && let Some(notice) = self.take_restart_notice(session)
        {
            self.notice = Some(notice);
        }
        // 自绘窗吃未降级的帧；发给 DLL 的那份按老协议降级（见 composed 的 current_frame）
        let frame_started = Instant::now();
        let shown = self.self_drawn_frame();
        let frame_us = frame_started.elapsed().as_micros();
        let reconcile_started = Instant::now();
        // 宿主每键都会在编辑会话里补报插入点（`PositionCandidates`）：候选窗等那一拍再画。
        // 先用上一键的矩形画一次，窗口会先错位再跳回来，还多一次整窗重绘（真机每键两次 `候选窗显示`）。
        // 只跳过「有内容、且上一键确实报过光标」这一种：空帧（组句结束）要立刻收窗，
        // 从不报光标的宿主 / 老 DLL 继续走原来的立即重画。
        let wait_for_caret = self.caret_reported && !shown.is_empty();
        self.caret_reported = false;
        if !wait_for_caret {
            self.reconcile_candidates(&shown);
        }
        let reconcile_us = reconcile_started.elapsed().as_micros();
        let wire_started = Instant::now();
        let frame = self.current_frame();
        let wire_us = wire_started.elapsed().as_micros();
        if crate::timing::enabled() {
            tracing::info!(
                target: "cloudime_timing",
                focus_us = focus_us as u64,
                apply_us = apply_us as u64,
                frame_us = frame_us as u64,
                reconcile_us = reconcile_us as u64,
                wire_us = wire_us as u64,
                "按键收尾"
            );
        }
        ServerMessage::KeyResult {
            session,
            outcome,
            commit,
            caret_shift: self.caret_shift,
            delete_before: self.delete_before,
            delete_after: self.delete_after,
            want_caret,
            frame,
        }
    }

    /// 轮询：聚焦会话回最新一帧（本地整句重排到达后候选顺序可能变了），否则回空帧。
    /// 顺带把攒着的鼠标点选上屏带回去（候选窗在 Server 手里，没有按键可以捎它）。
    fn handle_poll(&mut self, session: SessionId) -> ServerMessage {
        self.tick();
        let focused = self.focused == Some(session);
        let frame = if focused {
            let shown = self.self_drawn_frame();
            self.reconcile_candidates(&shown);
            self.current_frame()
        } else {
            Frame::default()
        };
        let commit = if focused {
            self.pending_commit.take()
        } else {
            None
        };
        ServerMessage::Update {
            session,
            frame,
            commit,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use cloudime_core::{Candidate, Engine, Learner};
    use cloudime_dictionary::Dictionary;
    use cloudime_platform::protocol::{ClientMessage, ServerMessage, SessionId};

    use crate::dispatch::{Router, RouterConfig};

    struct ResetSpy(Arc<AtomicBool>);

    impl Learner for ResetSpy {
        fn record(&mut self, _candidate: &Candidate) {}

        fn weight(&self, _text: &str) -> u32 {
            0
        }

        fn reset_learning(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn reset_learning_message_clears_the_engine_learner() {
        let reset = Arc::new(AtomicBool::new(false));
        let engine = Engine::new(Dictionary::parse("你\tni\t100\n").unwrap())
            .with_learner(Box::new(ResetSpy(Arc::clone(&reset))));
        let mut router = Router::new(engine, RouterConfig::default());
        let reply = router.handle(ClientMessage::ResetLearning {
            session: SessionId(0),
        });
        assert!(matches!(
            reply,
            Some(ServerMessage::LearningReset { ok: true, .. })
        ));
        assert!(reset.load(Ordering::SeqCst));
    }
}
