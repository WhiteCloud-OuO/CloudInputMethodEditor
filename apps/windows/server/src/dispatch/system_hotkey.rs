//! 脚本清单 `system_hotkey = true` 的系统级热键：把组合键列表同步给 UI 线程（Windows
//! `RegisterHotKey`），命中后的 `key` 事件按普通脚本按键派发。
//!
//! 系统热键没有 TSF 会话：`app` 取当前聚焦会话，没有则取前台窗口进程名；`composing` / `highlight`
//! 按当前状态填（未组句时 `false` / 空串）。脚本没 `commit` 就把组合键重放回前台应用。

use cloudime_platform::protocol::KeyEvent;

use super::Router;
use super::foreground;
use super::keyboard;
use super::script::{ScriptActions, modifiers_from_mask};

/// UI 线程的系统级热键输出端：Worker 线程同步要注册的组合键，或请 UI 线程把没被脚本吃掉的按键重放回应用。
pub trait SystemHotkeySink: Send {
    /// 用这份列表替换当前注册的系统热键（空列表 = 全部注销）。
    fn sync_system_hotkeys(&self, hotkeys: Vec<(u8, u32)>);

    /// 把被系统热键截走的组合键重放回前台应用（UI 线程先临时注销该热键再注入）。
    fn replay_system_hotkey(&self, _modifiers: u8, _virtual_key: u32) {}

    /// 没有 TSF 组句可挂 `pending_commit` 时，把 `commit` 文本直接注入前台窗口。
    fn type_text(&self, text: &str) {
        keyboard::type_unicode(text);
    }
}

/// 没有 UI 线程（测试 / UI 没能启动）时的空实现。
pub struct NoopSystemHotkeySink;

impl SystemHotkeySink for NoopSystemHotkeySink {
    fn sync_system_hotkeys(&self, _hotkeys: Vec<(u8, u32)>) {}

    fn type_text(&self, _text: &str) {}
}

impl Router {
    /// 把当前脚本要的系统级热键列表同步给 UI 线程（变了才发；UI 线程负责注销旧键、注册新键）。
    pub(super) fn sync_system_hotkeys(&mut self) {
        let mut hotkeys = self.scripts.system_hotkeys();
        hotkeys.extend(self.auto_scripts.system_hotkeys());
        hotkeys.sort_unstable();
        hotkeys.dedup();
        if self.sent_system_hotkeys.as_deref() == Some(hotkeys.as_slice()) {
            return;
        }
        self.sent_system_hotkeys = Some(hotkeys.clone());
        self.system_hotkeys.sync_system_hotkeys(hotkeys);
    }

    /// UI 线程收到 `WM_HOTKEY`：按一次合成的 `key` 事件派给脚本。
    ///
    /// 系统级热键已经被系统从应用手里拿走：脚本返回 `commit` 才吃掉，否则把组合键重放回前台应用
    /// （`passthrough` 与「脚本没返回任何动作」同义，与 TSF 按键路径一致）。
    pub fn handle_system_hotkey(&mut self, modifiers: u8, virtual_key: u32) {
        tracing::info!(
            combination = %cloudime_script::combination_name(modifiers, virtual_key),
            "系统热键触发"
        );
        let event = KeyEvent::new(virtual_key, None, modifiers_from_mask(modifiers));
        let app = foreground::foreground_app().or_else(|| self.focused_app().map(str::to_owned));
        let composing = self.composed.is_some();
        let highlight = self.highlighted_text();
        let actions = self.script_actions_for(&event, app, composing, highlight);
        if let Some(keep_input) = actions.cancel {
            let had_session = self.composed.is_some() && self.focused.is_some();
            let commit = self.cancel_composition(keep_input);
            if let Some(text) = commit {
                if had_session {
                    self.pending_commit = Some(text);
                } else {
                    self.system_hotkeys.type_text(&text);
                }
            }
            // 同一拍里脚本常常还要光标位置（先 `cloudime.caret()`，窗口在异步回调里建）：
            // 取消清掉的是 `last_rect`，但 `last_caret` 还在，照常回派 caret。
            self.apply_system_hotkey_actions(&actions);
            return;
        }
        if actions.passthrough {
            self.system_hotkeys
                .replay_system_hotkey(modifiers, virtual_key);
        } else if let Some(command) = actions.commit.as_ref() {
            let selected = match command {
                super::script::CommitCommand::WithSelected(_) => {
                    self.engine.composition().selected_text()
                }
                super::script::CommitCommand::Replace(_) => String::new(),
            };
            let text = command.clone().into_text(&selected);
            self.commit_system_hotkey(&text);
        } else {
            self.system_hotkeys
                .replay_system_hotkey(modifiers, virtual_key);
        }
        self.apply_system_hotkey_actions(&actions);
    }

    /// 系统热键的 `commit`：正在组句时走 `pending_commit`（DLL 组句期间每 80ms `Poll` 一次，会把文本
    /// 写进文档并收起组句）；否则（桌面 / 游戏 / 未组句的输入框）直接用 `SendInput` 打 Unicode 文本。
    fn commit_system_hotkey(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let composing = self.composed.is_some() && self.focused.is_some();
        self.reset_composition();
        if composing {
            self.pending_commit = Some(text.to_owned());
        } else {
            self.system_hotkeys.type_text(text);
        }
    }

    fn apply_system_hotkey_actions(&mut self, actions: &ScriptActions) {
        if let Some(adjustments) = &actions.adjust {
            self.engine
                .set_word_adjustments(adjustments.iter().cloned());
        }
        if actions.notice.is_some() {
            self.notice = actions.notice.clone();
        }
        if let Some(command) = &actions.theme {
            self.apply_script_theme(Some(command.clone()));
        }
        self.apply_extra_actions(actions);
        self.apply_online_actions(actions);
        if actions.caret {
            // 系统热键没有 DLL 的 `KeyResult` 可以捎 `want_caret`，也没有下一次按键可等；
            // 有缓存的光标矩形（组句时就是候选窗锚点）就直接回派 caret 事件，否则留给下一次按键量。
            if let Some(rect) = self.last_rect.or(self.last_caret) {
                self.post_caret_to_main_scripts(rect);
            } else {
                self.main_caret_wanted = true;
            }
        }
        if actions.redraw {
            self.recompose();
        }
        self.apply_size_request(actions.size);
        self.apply_candidate_layout_actions(actions);
        if actions.notice.is_some()
            || actions.redraw
            || !actions.size.is_empty()
            || actions.highlight_text.is_some()
        {
            let frame = self.self_drawn_frame();
            self.reconcile_candidates(&frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use cloudime_core::Engine;
    use cloudime_dictionary::Dictionary;
    use cloudime_platform::protocol::{
        ClientMessage, KeyEvent, KeyModifiers, PROTOCOL_VERSION, ScreenRect, SessionId,
    };

    use super::*;
    use crate::dispatch::{Router, RouterConfig};

    #[derive(Default)]
    struct RecordedHotkeys {
        syncs: Mutex<Vec<Vec<(u8, u32)>>>,
        replays: Mutex<Vec<(u8, u32)>>,
        typed: Mutex<Vec<String>>,
    }

    struct RecordingSink(Arc<RecordedHotkeys>);

    impl SystemHotkeySink for RecordingSink {
        fn sync_system_hotkeys(&self, hotkeys: Vec<(u8, u32)>) {
            self.0.syncs.lock().unwrap().push(hotkeys);
        }

        fn replay_system_hotkey(&self, modifiers: u8, virtual_key: u32) {
            self.0
                .replays
                .lock()
                .unwrap()
                .push((modifiers, virtual_key));
        }

        fn type_text(&self, text: &str) {
            self.0.typed.lock().unwrap().push(text.to_owned());
        }
    }

    fn test_router() -> Router {
        let mut router = Router::new(
            Engine::new(Dictionary::parse("你\tni\t100\n").unwrap()),
            RouterConfig::default(),
        );
        router.handle(ClientMessage::OpenSession {
            session: SessionId(1),
            app: None,
            protocol: PROTOCOL_VERSION,
        });
        router
    }

    fn write_script(dir: &std::path::Path, system_hotkey: bool) {
        let folder = dir.join("hotkey");
        std::fs::create_dir_all(&folder).unwrap();
        let system = if system_hotkey {
            "system_hotkey = true, "
        } else {
            ""
        };
        let source = format!(
            "cloudime.script{{ api = 2, trigger_condition = 'combination_key', \
             combination_modifiers = 'ctrl+alt', keys = {{ 'j' }}, {system}\
             budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }}\n\
             cloudime.on('key', function(event)\n\
                 if event.composing or event.highlight ~= '' or event.ctrl ~= true or event.alt ~= true then\n\
                     return {{ notice = 'bad-payload' }}\n\
                 end\n\
                 if event.vk == 0x4A then return {{ commit = '热键上屏' }} end\n\
                 return {{}}\n\
             end)\n"
        );
        std::fs::write(folder.join("hotkey.lua"), source).unwrap();
    }

    #[test]
    fn system_hotkeys_sync_on_load_and_reload() {
        let root = std::env::temp_dir().join("cloudime-hotkey-tests-sync");
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("Scripts");
        std::fs::create_dir_all(&dir).unwrap();
        write_script(&dir, true);

        let recorded = Arc::new(RecordedHotkeys::default());
        let mut r = test_router();
        r.set_system_hotkey_sink(Box::new(RecordingSink(recorded.clone())));
        r.set_scripts_for_tests(&dir, &[]);
        assert_eq!(
            recorded.syncs.lock().unwrap().last(),
            Some(&vec![(0b0011, 0x4A)]),
            "加载后应注册 ctrl+alt+J"
        );

        write_script(&dir, false);
        r.reload_scripts_from_disk();
        assert_eq!(
            recorded.syncs.lock().unwrap().last(),
            Some(&Vec::new()),
            "去掉 system_hotkey 后应注销"
        );
    }

    /// 系统热键脚本在 key 里调 `cloudime.caret()`：没组句也拿缓存的光标矩形回派 `caret` 事件，
    /// 不依赖下一次按键（窗口型脚本靠它打开）。
    #[test]
    fn system_hotkey_caret_uses_the_cached_caret_rect() {
        let root = std::env::temp_dir().join("cloudime-hotkey-tests-caret");
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("Scripts").join("hotkey");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("hotkey.lua"),
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl+alt', \
             keys = { 'j' }, system_hotkey = true, budget = 1000000, timeout = 10000, sync = true, \
             handover = 'return', on_error = false }\n\
             cloudime.on('key', function(event)\n\
                 if event.vk == 0x4A then cloudime.caret() end\n\
                 return {}\n\
             end)\n\
             cloudime.on('caret', function(pos) return { notice = 'caret-ok' } end)\n",
        )
        .unwrap();
        let mut r = test_router();
        r.set_system_hotkey_sink(Box::new(RecordingSink(
            Arc::new(RecordedHotkeys::default()),
        )));
        r.set_scripts_for_tests(&root.join("Scripts"), &[]);
        // 先让会话成为焦点（`PositionCandidates` 只认焦点会话），并让 Server 记住上次光标矩形。
        r.handle(ClientMessage::Key {
            session: SessionId(1),
            event: KeyEvent::new(0x1B, None, KeyModifiers::default()),
        });
        r.handle(ClientMessage::PositionCandidates {
            session: SessionId(1),
            rect: ScreenRect {
                left: 100,
                top: 120,
                right: 101,
                bottom: 140,
            },
        });
        r.handle_system_hotkey(0b0011, 0x4A);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while r.notice.as_deref() != Some("caret-ok") && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
            r.tick();
        }
        assert_eq!(r.notice.as_deref(), Some("caret-ok"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn system_hotkey_dispatches_key_and_replays_when_not_committed() {
        let root = std::env::temp_dir().join("cloudime-hotkey-tests-replay");
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("Scripts");
        std::fs::create_dir_all(&dir).unwrap();
        write_script(&dir, true);

        let recorded = Arc::new(RecordedHotkeys::default());
        let mut r = test_router();
        r.set_system_hotkey_sink(Box::new(RecordingSink(recorded.clone())));
        r.set_scripts_for_tests(&dir, &[]);

        // 用 X 触发同一个修饰键组合、但脚本没声明它：脚本不收，组合键重放回应用。
        r.handle_system_hotkey(0b0011, 0x58);
        assert_eq!(r.notice, None);
        assert_eq!(
            recorded.replays.lock().unwrap().as_slice(),
            [(0b0011, 0x58)],
            "脚本没吃掉就重放回应用"
        );

        // 声明的 ctrl+alt+J：commit 吃掉，不重放；没在组句时直接注入文本。
        r.handle(ClientMessage::Key {
            session: SessionId(1),
            event: KeyEvent::new(0x1B, None, KeyModifiers::default()),
        });
        r.handle_system_hotkey(0b0011, 0x4A);
        assert_eq!(
            recorded.typed.lock().unwrap().as_slice(),
            ["热键上屏"],
            "未组句的 commit 直接注入文本"
        );
        assert_eq!(
            recorded.replays.lock().unwrap().len(),
            1,
            "commit 时不应重放"
        );
    }

    /// 系统热键脚本调 `cloudime.candidate.cancel()`：取消当前组句并关闭候选窗，且不吃掉 / 重放热键。
    #[test]
    fn system_hotkey_script_can_cancel_the_candidate_window() {
        let root = std::env::temp_dir().join("cloudime-hotkey-tests-cancel");
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("Scripts").join("hotkey");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("hotkey.lua"),
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl+alt', \
             keys = { 'j' }, system_hotkey = true, budget = 1000000, timeout = 10000, sync = true, \
             handover = 'return', on_error = false }\n\
             cloudime.on('key', function(event)\n\
                 if event.vk == 0x4A then\n\
                     cloudime.candidate.cancel()\n\
                     cloudime.caret()\n\
                 end\n\
                 return {}\n\
             end)\n\
             cloudime.on('caret', function() return { notice = 'caret-after-cancel' } end)\n",
        )
        .unwrap();
        let recorded = Arc::new(RecordedHotkeys::default());
        let mut r = test_router();
        r.set_system_hotkey_sink(Box::new(RecordingSink(recorded.clone())));
        r.set_scripts_for_tests(&root.join("Scripts"), &[]);
        for c in "ni".chars() {
            r.handle(ClientMessage::Key {
                session: SessionId(1),
                event: KeyEvent::new(
                    c.to_ascii_uppercase() as u32,
                    Some(c),
                    KeyModifiers::default(),
                ),
            });
        }
        r.handle(ClientMessage::PositionCandidates {
            session: SessionId(1),
            rect: ScreenRect {
                left: 100,
                top: 120,
                right: 101,
                bottom: 140,
            },
        });
        assert!(r.composed.is_some(), "先起一段组句");
        r.handle_system_hotkey(0b0011, 0x4A);
        assert!(r.composed.is_none(), "系统热键脚本取消后组句清空");
        assert!(
            recorded.replays.lock().unwrap().is_empty(),
            "cancel 吃掉了热键，不应重放回应用"
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while r.notice.as_deref() != Some("caret-after-cancel")
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
            r.tick();
        }
        assert_eq!(
            r.notice.as_deref(),
            Some("caret-after-cancel"),
            "同一拍里的 caret 请求也要用缓存光标回派"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
