//! 主运行时脚本的独立线程：Lua `Runtime` 只在这条线程上创建、执行与销毁，
//! Router 线程只通过普通 Rust 事件 / 回信与它通信，不再直接持有或调用 Lua。
//!
//! 同步命令只用于影响当前这一拍的 `key` / `candidates` / i 模式 `manual` / `startup`；
//! 其余事件、定时器与 HTTP / MCP 回调都走异步队列，结果由 Router 的 tick 收走。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use cloudime_core::Candidate;
use cloudime_platform::protocol::{InputMode, KeyEvent, ScreenRect};
use cloudime_script::{
    Runtime, ScriptInfo, ScriptInstanceId, ScriptWindowEvent, WindowId, WindowRequest, has_scripts,
    mlua,
};

use super::script::{ScriptActions, ThemeCommand, candidates_payload, caret_payload, key_payload};
use super::script_worker::{
    ScriptRuntimeShared, callback_candidates_payload, install_shared_hooks, wait_time,
};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

/// 主运行时加载完以后 Router 会反复用到的静态元数据；运行时 Lua 状态留在脚本线程。
#[derive(Default)]
pub(super) struct MainScriptMetadata {
    infos: Vec<ScriptInfo>,
    v_mode: Vec<cloudime_core::shortcut::ScriptVMode>,
    wanted_keys: Vec<u32>,
    combination_hotkeys: Vec<(u8, u32)>,
    combination_masks: u16,
    wants_surrounding_text: bool,
    has_any_handlers: bool,
    handler_events: HashSet<String>,
}

impl MainScriptMetadata {
    fn from_runtime(runtime: &Runtime) -> Self {
        let mut handler_events = HashSet::new();
        for event in [
            "startup",
            "key",
            "candidates",
            "focus",
            "caret",
            "time",
            "window",
            "manual",
        ] {
            if runtime.has_handlers(event) {
                handler_events.insert(event.to_owned());
            }
        }
        let v_mode = runtime
            .v_mode_entries()
            .into_iter()
            .map(|entry| cloudime_core::shortcut::ScriptVMode {
                prefix: entry.prefix,
                candidates: entry
                    .candidates
                    .into_iter()
                    .map(|candidate| cloudime_core::shortcut::ScriptVModeCandidate {
                        text: candidate.text,
                        display: candidate.display,
                        priority: candidate.priority,
                    })
                    .collect(),
            })
            .collect();
        Self {
            infos: runtime.script_infos().to_vec(),
            v_mode,
            wanted_keys: runtime.wanted_keys(),
            combination_hotkeys: runtime.combination_hotkeys(),
            combination_masks: runtime.combination_key_masks(),
            wants_surrounding_text: runtime.wants_surrounding_text(),
            has_any_handlers: runtime.has_any_handlers(),
            handler_events,
        }
    }
}

/// 一次主运行时脚本事件；全部是普通数据，可跨线程发送。
#[derive(Clone)]
pub(super) enum MainScriptEvent {
    Startup,
    Key {
        event: KeyEvent,
        app: Option<String>,
        mode: InputMode,
        composing: bool,
        highlight: String,
        script_window: Option<(WindowId, String)>,
        only_file: Option<String>,
        exclude_file: Option<String>,
    },
    Candidates {
        app: Option<String>,
        pinyin: String,
        candidates: Vec<Candidate>,
        weights: HashMap<String, f64>,
    },
    Focus {
        app: Option<String>,
    },
    Caret {
        rect: ScreenRect,
        app: Option<String>,
    },
    Window {
        event: Box<ScriptWindowEvent>,
        app: Option<String>,
        only_instance: Option<ScriptInstanceId>,
    },
    Manual {
        app: Option<String>,
        file: String,
        entry: String,
        only_file: Option<String>,
    },
    Time {
        app: Option<String>,
    },
}

/// 同步事件回给 Router 的结果。
pub(super) struct MainScriptReply {
    pub actions: ScriptActions,
    pub windows: Vec<WindowRequest>,
}

/// 异步事件 / 定时器 / 回调回给 Router 的结果。
pub(super) struct MainScriptOutput {
    pub actions: ScriptActions,
    pub windows: Vec<WindowRequest>,
}

enum MainScriptCommand {
    Dispatch {
        event: MainScriptEvent,
        reply: Sender<MainScriptReply>,
    },
    Async(MainScriptEvent),
    ForgetWindow(WindowId),
    #[cfg(test)]
    ReadGlobal {
        name: String,
        reply: Sender<i64>,
    },
    Shutdown,
}

/// 主脚本线程活着时的通道与计数；没有可加载脚本时整条线程和 Lua 状态都不建。
struct ActiveMainScript {
    sender: Sender<MainScriptCommand>,
    outputs: Receiver<MainScriptOutput>,
    pending_requests: Arc<AtomicBool>,
    queued: Arc<AtomicUsize>,
    pending_outputs: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
}

impl ActiveMainScript {
    fn post(&self, event: MainScriptEvent) {
        self.queued.fetch_add(1, Ordering::Relaxed);
        if self.sender.send(MainScriptCommand::Async(event)).is_err() {
            self.queued.fetch_sub(1, Ordering::Relaxed);
        }
    }

    fn request(&self, event: MainScriptEvent, timeout: Duration) -> Option<MainScriptReply> {
        let (reply, response) = mpsc::channel();
        self.queued.fetch_add(1, Ordering::Relaxed);
        if self
            .sender
            .send(MainScriptCommand::Dispatch { event, reply })
            .is_err()
        {
            self.queued.fetch_sub(1, Ordering::Relaxed);
            return None;
        }
        match response.recv_timeout(timeout) {
            Ok(reply) => Some(reply),
            Err(error) => {
                tracing::warn!(%error, "主脚本线程处理超时 / 断开，忽略这一拍");
                None
            }
        }
    }

    fn forget_window(&self, window: WindowId) {
        self.queued.fetch_add(1, Ordering::Relaxed);
        if self
            .sender
            .send(MainScriptCommand::ForgetWindow(window))
            .is_err()
        {
            self.queued.fetch_sub(1, Ordering::Relaxed);
        }
    }

    fn try_recv_output(&self) -> Option<MainScriptOutput> {
        match self.outputs.try_recv() {
            Ok(output) => {
                self.pending_outputs.fetch_sub(1, Ordering::Relaxed);
                Some(output)
            }
            Err(_) => None,
        }
    }

    #[cfg(test)]
    fn read_global_i64(&self, name: &str) -> i64 {
        let (reply, response) = mpsc::channel();
        self.queued.fetch_add(1, Ordering::Relaxed);
        if self
            .sender
            .send(MainScriptCommand::ReadGlobal {
                name: name.to_owned(),
                reply,
            })
            .is_err()
        {
            self.queued.fetch_sub(1, Ordering::Relaxed);
            return 0;
        }
        response.recv_timeout(Duration::from_secs(2)).unwrap_or(0)
    }
}

/// Router 侧的主脚本线程句柄。
pub(super) struct MainScriptHost {
    metadata: MainScriptMetadata,
    active: Option<ActiveMainScript>,
}

impl MainScriptHost {
    pub(super) fn spawn(
        scripts_dir: Option<PathBuf>,
        disabled: Vec<String>,
        install_dir: Option<PathBuf>,
        shared: ScriptRuntimeShared,
    ) -> Self {
        let has_scripts = scripts_dir
            .as_deref()
            .is_some_and(|dir| has_scripts(dir, &disabled));
        if !has_scripts {
            tracing::debug!(dir = ?scripts_dir, "没有可加载脚本，不启动主脚本线程");
            return Self {
                metadata: MainScriptMetadata::default(),
                active: None,
            };
        }
        let (command_sender, command_receiver) = mpsc::channel();
        let (output_sender, output_receiver) = mpsc::channel();
        let (ready_sender, ready_receiver) = mpsc::channel();
        let pending_requests = Arc::new(AtomicBool::new(false));
        let queued = Arc::new(AtomicUsize::new(0));
        let pending_outputs = Arc::new(AtomicUsize::new(0));
        let thread_shared = shared.clone();
        let thread_pending = pending_requests.clone();
        let thread_queued = queued.clone();
        let thread_outputs = pending_outputs.clone();
        let thread = match std::thread::Builder::new()
            .name("cloudime-script-main".to_owned())
            .spawn(move || {
                let dir = scripts_dir.expect("主脚本线程只在扫描到脚本文件夹后才启动");
                let runtime = Runtime::load(&dir, &disabled);
                if let Some(root) = install_dir {
                    runtime.set_install_dir(root);
                }
                install_shared_hooks(&runtime, &thread_shared);
                if let Some(mcp) = &thread_shared.mcp {
                    mcp.attach(&runtime);
                }
                let metadata = MainScriptMetadata::from_runtime(&runtime);
                let _ = ready_sender.send(metadata);
                main_script_loop(
                    runtime,
                    command_receiver,
                    output_sender,
                    thread_shared,
                    thread_pending,
                    thread_queued,
                    thread_outputs,
                );
            }) {
            Ok(thread) => thread,
            Err(error) => {
                tracing::error!(%error, "启动主脚本线程失败");
                return Self {
                    metadata: MainScriptMetadata::default(),
                    active: None,
                };
            }
        };
        let metadata = match ready_receiver.recv() {
            Ok(metadata) => metadata,
            Err(_) => {
                let _ = thread.join();
                tracing::error!("主脚本线程加载失败，按无脚本处理");
                return Self {
                    metadata: MainScriptMetadata::default(),
                    active: None,
                };
            }
        };
        Self {
            metadata,
            active: Some(ActiveMainScript {
                sender: command_sender,
                outputs: output_receiver,
                pending_requests,
                queued,
                pending_outputs,
                thread: Some(thread),
            }),
        }
    }

    /// 主脚本线程是否活着（扫描到可加载脚本才会启动；没脚本时整条线程 + Lua 状态都不建）。
    pub(super) fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn script_infos(&self) -> &[ScriptInfo] {
        &self.metadata.infos
    }

    pub(super) fn v_mode(&self) -> &[cloudime_core::shortcut::ScriptVMode] {
        &self.metadata.v_mode
    }

    pub(super) fn wanted_keys(&self) -> Vec<u32> {
        self.metadata.wanted_keys.clone()
    }

    pub(super) fn combination_hotkeys(&self) -> Vec<(u8, u32)> {
        self.metadata.combination_hotkeys.clone()
    }

    pub(super) fn combination_key_masks(&self) -> u16 {
        self.metadata.combination_masks
    }

    pub(super) fn wants_surrounding_text(&self) -> bool {
        self.metadata.wants_surrounding_text
    }

    pub(super) fn has_any_handlers(&self) -> bool {
        self.metadata.has_any_handlers
    }

    pub(super) fn has_handlers(&self, event: &str) -> bool {
        self.metadata.handler_events.contains(event)
    }

    /// 主运行时是否还有挂着的 HTTP / MCP 请求（`next_tick` 保持 20ms）。
    pub(super) fn has_pending_requests(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.pending_requests.load(Ordering::Relaxed))
    }

    /// 主脚本线程是否还有未收的活（排队中的事件 / 挂起请求 / 未取走的结果）。
    pub(super) fn has_work(&self) -> bool {
        self.active.as_ref().is_some_and(|active| {
            active.pending_requests.load(Ordering::Relaxed)
                || active.queued.load(Ordering::Relaxed) > 0
                || active.pending_outputs.load(Ordering::Relaxed) > 0
        })
    }

    /// 把一个不要求立刻回结果的事件投给主脚本线程。
    pub(super) fn post(&self, event: MainScriptEvent) {
        if let Some(active) = &self.active {
            active.post(event);
        }
    }

    /// 同步派一个事件并在限定时间内等回信；超时 / 线程退出返回 `None`。
    pub(super) fn request(
        &self,
        event: MainScriptEvent,
        timeout: Duration,
    ) -> Option<MainScriptReply> {
        self.active.as_ref()?.request(event, timeout)
    }

    pub(super) fn forget_window(&self, window: WindowId) {
        if let Some(active) = &self.active {
            active.forget_window(window);
        }
    }

    pub(super) fn try_recv_output(&self) -> Option<MainScriptOutput> {
        self.active.as_ref()?.try_recv_output()
    }

    #[cfg(test)]
    pub(super) fn read_global_i64(&self, name: &str) -> i64 {
        self.active
            .as_ref()
            .map_or(0, |active| active.read_global_i64(name))
    }
}

impl Drop for MainScriptHost {
    fn drop(&mut self) {
        if let Some(mut active) = self.active.take() {
            let _ = active.sender.send(MainScriptCommand::Shutdown);
            if let Some(thread) = active.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

fn refresh_snapshots(runtime: &Runtime, shared: &ScriptRuntimeShared) {
    runtime.set_context(&lock(&shared.surrounding).clone());
    runtime.set_viewport(shared.viewport());
}

fn main_script_loop(
    runtime: Runtime,
    commands: Receiver<MainScriptCommand>,
    output: Sender<MainScriptOutput>,
    shared: ScriptRuntimeShared,
    pending_requests: Arc<AtomicBool>,
    queued: Arc<AtomicUsize>,
    pending_outputs: Arc<AtomicUsize>,
) {
    loop {
        refresh_snapshots(&runtime, &shared);
        if runtime.time_due() {
            let event = MainScriptEvent::Time {
                app: shared.focused_app(),
            };
            let (actions, windows) = run_event(&runtime, event);
            emit_output(&output, &pending_outputs, actions, windows);
        }
        if runtime.timers_due() {
            let responses = runtime.run_due_timers();
            let (actions, windows) = collect_actions(&runtime, responses);
            runtime.finish_mcp_scopes();
            emit_output(&output, &pending_outputs, actions, windows);
        }
        if runtime.has_pending_requests() {
            let candidates = match callback_candidates_payload(&runtime, &shared) {
                Ok(table) => table,
                Err(error) => {
                    tracing::warn!(%error, "主脚本回调载荷创建失败");
                    pending_requests.store(true, Ordering::Relaxed);
                    continue;
                }
            };
            let responses = runtime.poll_requests(candidates);
            let (actions, windows) = collect_actions(&runtime, responses);
            emit_output(&output, &pending_outputs, actions, windows);
        }
        runtime.finish_mcp_scopes();
        pending_requests.store(runtime.has_pending_requests(), Ordering::Relaxed);

        let wait = wait_time(&runtime);
        let command = match commands.recv_timeout(wait) {
            Ok(command) => command,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        match command {
            MainScriptCommand::Dispatch { event, reply } => {
                refresh_snapshots(&runtime, &shared);
                let (actions, windows) = run_event(&runtime, event);
                runtime.finish_mcp_scopes();
                if reply.send(MainScriptReply { actions, windows }).is_err() {
                    tracing::trace!("主脚本回信超时，丢弃这一拍结果");
                }
                queued.fetch_sub(1, Ordering::Relaxed);
            }
            MainScriptCommand::Async(event) => {
                refresh_snapshots(&runtime, &shared);
                let (actions, windows) = run_event(&runtime, event);
                runtime.finish_mcp_scopes();
                emit_output(&output, &pending_outputs, actions, windows);
                queued.fetch_sub(1, Ordering::Relaxed);
            }
            MainScriptCommand::ForgetWindow(window) => {
                runtime.forget_window(window);
                queued.fetch_sub(1, Ordering::Relaxed);
            }
            #[cfg(test)]
            MainScriptCommand::ReadGlobal { name, reply } => {
                let value = runtime
                    .lua()
                    .globals()
                    .get::<Option<i64>>(name.as_str())
                    .ok()
                    .flatten()
                    .unwrap_or(0);
                let _ = reply.send(value);
                queued.fetch_sub(1, Ordering::Relaxed);
            }
            MainScriptCommand::Shutdown => break,
        }
        runtime.finish_mcp_scopes();
        pending_requests.store(runtime.has_pending_requests(), Ordering::Relaxed);
    }
    tracing::debug!("主脚本线程退出");
}

fn run_event(runtime: &Runtime, event: MainScriptEvent) -> (ScriptActions, Vec<WindowRequest>) {
    let responses = match event {
        MainScriptEvent::Startup => match runtime.lua().create_table() {
            Ok(payload) => runtime.dispatch("startup", payload, None),
            Err(error) => {
                tracing::warn!(%error, "主脚本 startup 载荷创建失败");
                Vec::new()
            }
        },
        MainScriptEvent::Key {
            event,
            app,
            mode,
            composing,
            highlight,
            script_window,
            only_file,
            exclude_file,
        } => match key_payload(
            runtime.lua(),
            app.as_deref(),
            mode,
            composing,
            &highlight,
            &event,
            script_window.as_ref(),
        ) {
            Ok(payload) => {
                if let Some(exclude) = exclude_file.as_deref() {
                    runtime.dispatch_except_script(exclude, "key", payload, app.as_deref())
                } else if let Some(file) = only_file.as_deref() {
                    runtime.dispatch_to_script(file, "key", payload, app.as_deref())
                } else {
                    runtime.dispatch("key", payload, app.as_deref())
                }
            }
            Err(error) => {
                tracing::warn!(%error, "主脚本按键载荷创建失败");
                Vec::new()
            }
        },
        MainScriptEvent::Candidates {
            app,
            pinyin,
            candidates,
            weights,
        } => match candidates_payload(
            runtime.lua(),
            app.as_deref(),
            &pinyin,
            &candidates,
            &weights,
        ) {
            Ok(payload) => runtime.dispatch("candidates", payload, app.as_deref()),
            Err(error) => {
                tracing::warn!(%error, "主脚本候选载荷创建失败");
                Vec::new()
            }
        },
        MainScriptEvent::Focus { app } => match runtime.lua().create_table() {
            Ok(payload) => {
                let _ = payload.set("app", app.as_deref());
                runtime.dispatch("focus", payload, app.as_deref())
            }
            Err(error) => {
                tracing::warn!(%error, "主脚本 focus 载荷创建失败");
                Vec::new()
            }
        },
        MainScriptEvent::Caret { rect, app } => match caret_payload(runtime.lua(), rect) {
            Ok(payload) => runtime.dispatch("caret", payload, app.as_deref()),
            Err(error) => {
                tracing::warn!(%error, "主脚本光标载荷创建失败");
                Vec::new()
            }
        },
        MainScriptEvent::Window {
            event,
            app,
            only_instance,
        } => {
            if matches!(event.action, cloudime_script::WindowAction::Closed) {
                runtime.forget_window(event.window);
            }
            match cloudime_script::window_event_payload(runtime.lua(), &event) {
                Ok(payload) => match only_instance {
                    Some(instance) => {
                        runtime.dispatch_to_instance(instance, "window", payload, app.as_deref())
                    }
                    None => runtime.dispatch("window", payload, app.as_deref()),
                },
                Err(error) => {
                    tracing::warn!(%error, "主脚本窗口事件载荷创建失败");
                    Vec::new()
                }
            }
        }
        MainScriptEvent::Manual {
            app,
            file,
            entry,
            only_file,
        } => match runtime.lua().create_table() {
            Ok(payload) => {
                let _ = payload.set("app", app.as_deref());
                let _ = payload.set("file", file.as_str());
                let _ = payload.set("entry", entry.as_str());
                let _ = payload.set("source", "i_mode");
                match only_file.as_deref() {
                    Some(id) => runtime.dispatch_to_script(id, "manual", payload, app.as_deref()),
                    None => runtime.dispatch("manual", payload, app.as_deref()),
                }
            }
            Err(error) => {
                tracing::warn!(%error, "主脚本 manual 载荷创建失败");
                Vec::new()
            }
        },
        MainScriptEvent::Time { app } => match runtime.time_payload(app.as_deref()) {
            Ok(payload) => runtime.dispatch("time", payload, app.as_deref()),
            Err(error) => {
                tracing::warn!(%error, "主脚本 time 载荷创建失败");
                Vec::new()
            }
        },
    };
    collect_actions(runtime, responses)
}

fn collect_actions(
    runtime: &Runtime,
    responses: Vec<mlua::Table>,
) -> (ScriptActions, Vec<WindowRequest>) {
    let mut actions = ScriptActions::default();
    for response in &responses {
        actions.merge(response);
    }
    if actions.theme.is_none() {
        actions.theme = ThemeCommand::from_request(runtime.take_theme_request());
    }
    actions.redraw = runtime.take_redraw_request();
    actions.size = runtime.take_size_request();
    actions.caret = runtime.take_caret_request();
    let windows = runtime.take_window_requests();
    (actions, windows)
}

fn emit_output(
    output: &Sender<MainScriptOutput>,
    pending_outputs: &Arc<AtomicUsize>,
    actions: ScriptActions,
    windows: Vec<WindowRequest>,
) {
    if !actions.is_empty() || !windows.is_empty() {
        pending_outputs.fetch_add(1, Ordering::Relaxed);
        if output.send(MainScriptOutput { actions, windows }).is_err() {
            pending_outputs.fetch_sub(1, Ordering::Relaxed);
        }
    }
}
