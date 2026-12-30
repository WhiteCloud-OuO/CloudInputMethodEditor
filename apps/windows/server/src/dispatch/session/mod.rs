//! 会话：DLL 每个应用线程一条，Server 记宿主应用；焦点在哪个会话，组句就属于谁。

mod info;

use cloudime_platform::protocol::{PROTOCOL_VERSION, SessionId};

pub(super) use self::info::{SessionInfo, UiElementFlags};
use super::Router;

impl Router {
    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    /// 旧协议 DLL 第一次出候选时给一条「请重启这个应用」的提示；每个会话只给一次。
    pub(super) fn take_restart_notice(&mut self, session: SessionId) -> Option<String> {
        if self.focused != Some(session) {
            return None;
        }
        let info = self.sessions.get_mut(&session)?;
        if info.protocol >= PROTOCOL_VERSION || info.restart_notice_shown {
            return None;
        }
        info.restart_notice_shown = true;
        let app = info.app.as_deref().unwrap_or("当前应用").to_owned();
        Some(format!("输入法已升级，请重启 {app}"))
    }

    /// 聚焦会话所在应用的 exe 名；DLL 没报时为 `None`。
    pub(super) fn focused_app(&self) -> Option<&str> {
        self.focused
            .and_then(|session| self.sessions.get(&session))
            .and_then(|info| info.app.as_deref())
    }

    /// 某个会话报上来的宿主应用名（`None` = DLL 没报 / 会话不在）。
    pub(super) fn session_app(&self, session: SessionId) -> Option<&str> {
        self.sessions
            .get(&session)
            .and_then(|info| info.app.as_deref())
    }

    /// 焦点所在会话的宿主是否接管了候选绘制（UI-less / 自绘 / 名单内读取者）。
    ///
    /// `ui_less`（宿主声明）和 `host_draws`（`pbShow=FALSE`）是事实，直接信任；
    /// `host_reads` 是推断，只有 `[candidate] host_drawn_candidates` 名单里的 exe 才据此收窗。
    pub(super) fn ui_suppressed_by_host(&self) -> bool {
        let Some(session) = self.focused else {
            return false;
        };
        let Some(info) = self.sessions.get(&session) else {
            return false;
        };
        let opt_in = info
            .app
            .as_deref()
            .is_some_and(|app| self.config.host_draws_candidates_for(app));
        suppresses_host_ui(info.ui_element, opt_in)
    }

    /// 当前是否竖排反向排列：Server 自绘窗看自己摆的位置，特殊候选窗口由 DLL 报 `reversed`。
    pub(super) fn reversed_vertical(&self) -> bool {
        self.focused
            .and_then(|session| self.sessions.get(&session))
            .is_some_and(|info| info.ui_element.reversed)
            || self.candidates.reversed_vertical()
    }

    pub(super) fn ensure_focus(&mut self, session: SessionId) {
        if self.focused != Some(session) {
            self.reset_composition();
            self.input_box = None;
            self.focused = Some(session);
            let app = self.focused_app().map(str::to_owned);
            *self
                .focused_app_snapshot
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = app.clone();
            self.engine.set_application(app);
            let private = self.focused_private();
            self.engine.set_private(private);
            // 换了个会话（焦点 / 输入框变了）：上一份文本快照作废，等 DLL 重读
            self.document.clear();
            // `focus_app` 脚本：应用真的变了才派 `focus`
            self.dispatch_focus_scripts();
        }
    }

    /// 当前聚焦的会话在私密输入框里（Engine 不学不记）。
    pub fn is_private(&self) -> bool {
        self.engine.is_private()
    }

    fn focused_private(&self) -> bool {
        self.focused
            .and_then(|session| self.sessions.get(&session))
            .is_some_and(|info| info.private)
    }

    /// DLL 报来该会话的输入框私密与否变了：记下；是当前会话就立刻让 Engine 进 / 出私密。
    pub(super) fn set_privacy(&mut self, session: SessionId, private: bool) {
        if let Some(info) = self.sessions.get_mut(&session) {
            info.private = private;
        }
        if self.focused == Some(session) {
            self.engine.set_private(private);
            if private {
                // 私密输入框：文本快照立刻作废（DLL 那边本来也不读）
                self.document.clear();
            }
        }
    }

    /// 焦点离开：把缓冲区原样交出并清组句。组句不属于 `session` 时只清不交，别把 A 应用的拼音落进 B。
    pub(super) fn commit_raw_for(&mut self, session: SessionId) -> Option<String> {
        let text = (self.focused == Some(session) && !self.engine.composition().is_empty())
            .then(|| self.engine.take_raw())
            .map(|text| self.apply_chinese_western_space_to_text(text));
        self.reset_composition();
        text
    }

    /// 清掉组句、展示状态与在飞的重排，收起候选窗口。
    pub(super) fn reset_composition(&mut self) {
        self.engine.break_chain();
        self.engine.clear();
        self.engine.set_character_input(false);
        self.word_locate = None;
        self.stop_rescoring();
        if self.u_mode.take().is_some() {
            self.candidates.set_symbol_aux(None);
        }
        self.set_i_mode(false);
        self.composed = None;
        self.mark_script_candidates_dirty();
        self.notice = None;
        self.highlight = 0;
        self.navigated = false;
        // 展开只活在一次组句里；攒着还没被 DLL 取走的鼠标上屏也一并作废
        self.show_more = false;
        self.hover_cell = None;
        self.pending_commit = None;
        // 光标位置 / 焦点变了：智能符号的本地前文与双击空格状态都不能再用
        self.clear_smart_text();
        self.translate.end_choices();
        // 在线翻译那一行与脚本额外内容只活在一次组句里（收起时连在跑的请求一起丢）
        self.online.clear();
        self.extra.clear();
        // 脚本设的候选窗尺寸也一样（回配置值并重新下发设置）
        self.clear_script_size();
        // 表达式计算面板只活在一次组句里
        self.engine.set_calculator(false);
        self.hide_candidate_window();
        // 候选窗关掉了：脚本在组句里要换的主题这时才补上
        self.flush_pending_theme();
    }
}

/// 三个压制条件：`ui_less` / `host_draws` 是事实；`host_reads` 只在名单 opt-in 时算。
fn suppresses_host_ui(flags: UiElementFlags, host_reads_opt_in: bool) -> bool {
    flags.ui_less || flags.host_draws || (flags.host_reads && host_reads_opt_in)
}

impl super::Router {
    /// 焦点会话是否正由 DLL 在宿主进程内画候选窗（特殊候选窗口）。
    pub(super) fn focused_in_process(&self) -> bool {
        self.focused
            .and_then(|session| self.sessions.get(&session))
            .is_some_and(|info| info.ui_element.in_process)
    }
}

#[cfg(test)]
mod tests {
    use super::{UiElementFlags, suppresses_host_ui};

    fn flags(ui_less: bool, host_draws: bool, host_reads: bool) -> UiElementFlags {
        UiElementFlags {
            ui_less,
            host_draws,
            host_reads,
            reversed: false,
            in_process: false,
        }
    }

    #[test]
    fn suppression_follows_declaration_and_opt_in() {
        assert!(!suppresses_host_ui(flags(false, false, false), false));
        assert!(suppresses_host_ui(flags(true, false, false), false));
        assert!(suppresses_host_ui(flags(false, true, false), false));
        assert!(!suppresses_host_ui(flags(false, false, true), false));
        assert!(suppresses_host_ui(flags(false, false, true), true));
    }
}
