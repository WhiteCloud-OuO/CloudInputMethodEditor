//! 后台 / 手动脚本实例的持久 worker：每个实例独占一条线程和一个 Lua `Runtime`，
//! 生命周期内持续接收窗口事件，并自己轮询周期回调与异步请求结果。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cloudime_core::Candidate;
use cloudime_platform::Config;
use cloudime_platform::protocol::{InputMode, KeyEvent, ScreenRect};
use cloudime_script::mlua;
use cloudime_script::{
    Runtime, ScriptFailure, ScriptInfo, ScriptInstanceId, ScriptWindowEvent, WindowAction,
    WindowId, WindowRequest,
};

use crate::ui::MeasureService;

use super::document::Document;
use super::script::{
    ScriptActions, ScriptWindowSink, ThemeCommand, candidates_payload, caret_payload, config_table,
    key_payload, theme_table,
};

/// 主运行时最近一屏候选的快照：后台 worker 的异步回调第二参数也拿到当前候选。
#[derive(Clone, Default)]
pub(super) struct ScriptCandidatesSnapshot {
    pub pinyin: String,
    pub candidates: Vec<Candidate>,
    pub weights: HashMap<String, f64>,
    /// 当前高亮候选的显示文本（`!layout.is_empty()`；没有候选时 `None`）：
    /// `cloudime.candidate.highlight.get_text()` 读它。
    pub highlight: Option<String>,
}

/// 后台 worker 与工人线程共用的只读能力快照。
#[derive(Clone)]
pub(super) struct ScriptRuntimeShared {
    pub config: Arc<Mutex<Config>>,
    pub render_settings: Arc<Mutex<super::RenderSettings>>,
    pub measure: MeasureService,
    pub theme_name: Arc<Mutex<String>>,
    pub focused_app: Arc<Mutex<Option<String>>>,
    pub surrounding: Arc<Mutex<String>>,
    pub viewport: Arc<Mutex<Option<(f32, f32)>>>,
    /// 候选窗当前是否实际可见：`cloudime.candidate.is_showing()` 读它。
    pub candidate_showing: Arc<AtomicBool>,
    pub candidates: Arc<Mutex<ScriptCandidatesSnapshot>>,
    pub document: Document,
    pub script_windows: Arc<Mutex<Box<dyn ScriptWindowSink>>>,
    pub mcp: Option<crate::mcp::McpService>,
}

impl ScriptRuntimeShared {
    pub(super) fn surrounding(&self) -> String {
        lock(&self.surrounding).clone()
    }

    pub(super) fn viewport(&self) -> Option<(f32, f32)> {
        *lock(&self.viewport)
    }

    pub(super) fn focused_app(&self) -> Option<String> {
        lock(&self.focused_app).clone()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

/// 一条脚本线程加载完以后 Router 会反复用到的静态元数据（主脚本线程 / 自动触发后台实例共用）。
#[derive(Default, Clone)]
pub(super) struct RuntimeMetadata {
    pub infos: Vec<ScriptInfo>,
    pub v_mode: Vec<cloudime_core::shortcut::ScriptVMode>,
    pub wanted_keys: Vec<u32>,
    pub combination_hotkeys: Vec<(u8, u32)>,
    pub combination_masks: u16,
    pub system_hotkeys: Vec<(u8, u32)>,
    pub wants_surrounding_text: bool,
    pub has_any_handlers: bool,
    pub handler_events: HashSet<String>,
}

impl RuntimeMetadata {
    pub(super) fn from_runtime(runtime: &Runtime) -> Self {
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
            system_hotkeys: runtime.system_hotkeys(),
            wants_surrounding_text: runtime.wants_surrounding_text(),
            has_any_handlers: runtime.has_any_handlers(),
            handler_events,
        }
    }

    pub(super) fn has_handlers(&self, event: &str) -> bool {
        self.handler_events.contains(event)
    }

    pub(super) fn merge_from(&mut self, other: &Self) {
        self.infos.extend(other.infos.iter().cloned());
        self.v_mode.extend(other.v_mode.iter().cloned());
        self.wanted_keys.extend(other.wanted_keys.iter().copied());
        self.combination_hotkeys
            .extend(other.combination_hotkeys.iter().copied());
        self.combination_masks |= other.combination_masks;
        self.system_hotkeys
            .extend(other.system_hotkeys.iter().copied());
        self.wants_surrounding_text |= other.wants_surrounding_text;
        self.has_any_handlers |= other.has_any_handlers;
        self.handler_events
            .extend(other.handler_events.iter().cloned());
    }

    pub(super) fn wanted_keys(&self) -> Vec<u32> {
        let mut keys = self.wanted_keys.clone();
        keys.sort_unstable();
        keys.dedup();
        keys
    }

    pub(super) fn combination_hotkeys(&self) -> Vec<(u8, u32)> {
        let mut hotkeys = self.combination_hotkeys.clone();
        hotkeys.retain(|(modifiers, _)| *modifiers != 0);
        hotkeys.sort_unstable();
        hotkeys.dedup();
        hotkeys
    }

    pub(super) fn system_hotkeys(&self) -> Vec<(u8, u32)> {
        let mut hotkeys = self.system_hotkeys.clone();
        hotkeys.retain(|(modifiers, _)| *modifiers != 0);
        hotkeys.sort_unstable();
        hotkeys.dedup();
        hotkeys
    }
}

/// 同步派发的回信（后台副本窗口拿到焦点时的按键，或自动触发脚本的 candidates）。
pub(super) struct WorkerReply {
    pub actions: ScriptActions,
    pub windows: Vec<WindowRequest>,
    pub failures: Vec<ScriptFailure>,
}

/// 常驻自动触发脚本加载完（含 startup）后的握手：元数据与 startup 产生的动作 / 窗口。
pub(super) struct WorkerReady {
    pub instance: ScriptInstanceId,
    pub metadata: RuntimeMetadata,
    pub startup_actions: ScriptActions,
    pub startup_windows: Vec<WindowRequest>,
}

/// 工人线程发给后台 worker 的命令。
pub(super) enum ScriptWorkerCommand {
    /// UI 线程发来的脚本窗口事件（按窗口归属回派）。
    WindowEvent(Box<ScriptWindowEvent>),

    /// 这个后台实例调过 `cloudime.caret()`，DLL 量到的光标位置回派给它。
    Caret { rect: ScreenRect },

    /// 后台副本自己的窗口拿到焦点时 / 自动触发脚本按键时，工人线程同步转来的按键事件。
    KeyEvent {
        event: KeyEvent,
        app: Option<String>,
        mode: InputMode,
        composing: bool,
        highlight: String,
        script_window: Option<(WindowId, String)>,
        cloud_commit: bool,
        reply: Sender<WorkerReply>,
    },

    /// 自动触发脚本的 `candidates` 事件：引擎排完候选之后同步等它改排序 / 显示。
    Candidates {
        app: Option<String>,
        pinyin: String,
        candidates: Vec<Candidate>,
        weights: HashMap<String, f64>,
        reply: Sender<WorkerReply>,
    },

    /// 自动触发脚本的 `focus` 事件（异步，结果从 worker 输出通道回工人线程）。
    Focus { app: Option<String> },

    /// Server 关闭 / 测试收尾时通知 worker 退出。
    Shutdown,
}

/// 后台 worker 发回工人线程的一拍结果。
pub(super) enum ScriptWorkerOutput {
    /// 一次事件 / 定时器 / 异步回调产生的动作和窗口请求。
    Actions {
        instance: ScriptInstanceId,
        actions: Box<ScriptActions>,
        windows: Vec<WindowRequest>,
    },

    /// worker 生命周期结束（正常空闲退出或异常退出）。
    Finished { instance: ScriptInstanceId },

    /// 脚本运行期异常：worker 已销毁该脚本，等工人线程弹提示并清理脚本池。
    Failed {
        instance: ScriptInstanceId,
        failures: Vec<ScriptFailure>,
    },
}

/// 后台 / 手动实例的初始事件。
pub(super) enum WorkerTrigger {
    /// i 模式运行组合键脚本：按清单第一组键合成一次 `key` 事件。
    Key(KeyEvent),

    /// i 模式运行手动脚本：`manual` 事件。
    Manual { entry: String },

    /// 自动触发脚本的常驻实例：只跑 `startup`，之后等事件 / 定时器 / 时间段触发，不自动退出。
    Resident,
}

/// 启动一个后台 worker 所需的资料。
pub(super) struct WorkerStart {
    pub instance: ScriptInstanceId,
    pub folder: String,
    pub path: PathBuf,
    pub app: Option<String>,
    pub mode: InputMode,
    pub trigger: WorkerTrigger,
    pub surrounding: String,
    pub viewport: Option<(f32, f32)>,
    /// 常驻实例（自动触发脚本）加载并跑完 startup 后发回握手。
    pub ready: Option<Sender<WorkerReady>>,
}

/// 一个交给池线程执行的后台实例（线程只执行、不拥有——Lua `Runtime` 仍在执行它的线程上创建）。
struct WorkerJob {
    start: WorkerStart,
    commands: Receiver<ScriptWorkerCommand>,
    output: Sender<ScriptWorkerOutput>,
    shared: ScriptRuntimeShared,
}

/// 空闲 worker 多久检查一次缩容；有任务时 `recv_timeout` 会立刻被唤醒。
const WORKER_RETIRE_POLL: Duration = Duration::from_millis(50);

/// 线程池各线程共享的收件端与伸缩状态。
struct PoolShared {
    receiver: Mutex<Receiver<WorkerJob>>,
    desired: AtomicUsize,
    live: AtomicUsize,
    /// 伸缩与退出判定互斥，避免缩容途中又把线程加回来 / 减过头。
    resize_lock: Mutex<()>,
    next_index: AtomicUsize,
}

struct PoolInner {
    sender: Sender<WorkerJob>,
    shared: Arc<PoolShared>,
    threads: Vec<JoinHandle<()>>,
}

/// 后台 / 手动实例的 worker 线程池：懒启动、线程复用、忙时排队；配置热加载可增 / 缩线程数。
pub(super) struct ScriptWorkerPool {
    workers: AtomicUsize,
    /// 自动触发脚本常驻实例数：它们各占一个池线程，不占 `worker_threads` 给后台 / 手动实例留的槽位。
    resident: AtomicUsize,
    inner: Mutex<Option<PoolInner>>,
}

impl ScriptWorkerPool {
    pub(super) fn new(workers: usize) -> Self {
        Self {
            workers: AtomicUsize::new(workers.max(1)),
            resident: AtomicUsize::new(0),
            inner: Mutex::new(None),
        }
    }

    #[cfg(test)]
    fn with_workers(workers: usize) -> Self {
        let pool = Self::new(workers);
        let desired = pool.desired();
        *lock(&pool.inner) = Some(PoolInner::spawn(desired));
        pool
    }

    fn desired(&self) -> usize {
        self.workers.load(Ordering::Relaxed) + self.resident.load(Ordering::Relaxed)
    }

    /// 把一个实例交给线程池；首次提交时懒启动当前配置数量 + 常驻实例数的 worker 线程。
    pub(super) fn submit(
        &self,
        start: WorkerStart,
        commands: Receiver<ScriptWorkerCommand>,
        output: Sender<ScriptWorkerOutput>,
        shared: ScriptRuntimeShared,
    ) -> bool {
        let mut inner = lock(&self.inner);
        if inner.is_none() {
            *inner = Some(PoolInner::spawn(self.desired()));
        }
        let job = WorkerJob {
            start,
            commands,
            output,
            shared,
        };
        inner
            .as_ref()
            .is_some_and(|pool| pool.sender.send(job).is_ok())
    }

    /// 自动触发脚本常驻实例数量变化时调整线程预算（每个常驻实例预留一个池线程）。
    pub(super) fn set_resident_count(&self, resident: usize) {
        self.resident.store(resident, Ordering::Relaxed);
        self.resize();
    }

    /// 配置热加载改了 `[script] worker_threads`：运行期增加线程，或让多余的空闲线程自行退出
    /// （正忙的实例做完当前 job 再退出）。还没懒启动时就只记下数量。
    pub(super) fn reconfigure(&self, workers: usize) {
        self.workers.store(workers.max(1), Ordering::Relaxed);
        self.resize();
    }

    fn resize(&self) {
        let mut inner = lock(&self.inner);
        let Some(pool) = inner.as_mut() else {
            return;
        };
        let _resize = lock(&pool.shared.resize_lock);
        let desired = self.desired();
        pool.shared.desired.store(desired, Ordering::Relaxed);
        pool.threads.retain(|handle| !handle.is_finished());
        loop {
            let live = pool.shared.live.load(Ordering::Relaxed);
            if live >= desired {
                break;
            }
            match spawn_worker(pool.shared.clone()) {
                Some(handle) => pool.threads.push(handle),
                None => break,
            }
        }
    }

    #[cfg(test)]
    pub(super) fn worker_count(&self) -> usize {
        self.workers.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    fn live_workers(&self) -> usize {
        lock(&self.inner)
            .as_ref()
            .map_or(0, |pool| pool.shared.live.load(Ordering::Relaxed))
    }
}

impl PoolInner {
    fn spawn(desired: usize) -> Self {
        let desired = desired.max(1);
        let (sender, receiver) = mpsc::channel::<WorkerJob>();
        let shared = Arc::new(PoolShared {
            receiver: Mutex::new(receiver),
            desired: AtomicUsize::new(desired),
            live: AtomicUsize::new(0),
            resize_lock: Mutex::new(()),
            next_index: AtomicUsize::new(0),
        });
        let mut threads = Vec::with_capacity(desired);
        for _ in 0..desired {
            match spawn_worker(shared.clone()) {
                Some(handle) => threads.push(handle),
                None => break,
            }
        }
        Self {
            sender,
            shared,
            threads,
        }
    }
}

fn spawn_worker(shared: Arc<PoolShared>) -> Option<JoinHandle<()>> {
    let index = shared.next_index.fetch_add(1, Ordering::Relaxed);
    shared.live.fetch_add(1, Ordering::Relaxed);
    let worker_shared = shared.clone();
    match std::thread::Builder::new()
        .name(format!("cloudime-script-pool-{index}"))
        .spawn(move || worker_loop(worker_shared))
    {
        Ok(handle) => Some(handle),
        Err(error) => {
            shared.live.fetch_sub(1, Ordering::Relaxed);
            tracing::error!(%error, index, "启动脚本池线程失败");
            None
        }
    }
}

/// 线程数超过当前目标时，认领一个退出名额（`live` 立即减一）。
fn try_retire(shared: &PoolShared) -> bool {
    if shared.live.load(Ordering::Relaxed) <= shared.desired.load(Ordering::Relaxed) {
        return false;
    }
    let _resize = lock(&shared.resize_lock);
    let live = shared.live.load(Ordering::Relaxed);
    if live > shared.desired.load(Ordering::Relaxed) {
        shared.live.fetch_sub(1, Ordering::Relaxed);
        true
    } else {
        false
    }
}

impl Drop for ScriptWorkerPool {
    fn drop(&mut self) {
        let pool = lock(&self.inner).take();
        let Some(pool) = pool else {
            return;
        };
        drop(pool.sender);
        for handle in pool.threads {
            let _ = handle.join();
        }
    }
}

fn worker_loop(shared: Arc<PoolShared>) {
    loop {
        let job = {
            let receiver = lock(&shared.receiver);
            loop {
                if try_retire(&shared) {
                    return;
                }
                match receiver.recv_timeout(WORKER_RETIRE_POLL) {
                    Ok(job) => break job,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        shared.live.fetch_sub(1, Ordering::Relaxed);
                        return;
                    }
                }
            }
        };
        let WorkerJob {
            start,
            commands,
            output,
            shared,
        } = job;
        let instance = start.instance;
        let folder = start.folder.clone();
        let loop_output = output.clone();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_worker(start, commands, loop_output, shared);
        }));
        if outcome.is_err() {
            tracing::error!(
                instance = instance.raw(),
                folder = %folder,
                "后台脚本 worker 异常退出"
            );
            let _ = output.send(ScriptWorkerOutput::Failed {
                instance,
                failures: vec![ScriptFailure {
                    instance_id: instance,
                    id: folder.clone(),
                    name: folder,
                    event: "panic".to_owned(),
                    message: "脚本运行线程发生内部异常".to_owned(),
                }],
            });
        }
        let _ = output.send(ScriptWorkerOutput::Finished { instance });
    }
}

fn run_worker(
    job: WorkerStart,
    commands: Receiver<ScriptWorkerCommand>,
    output: Sender<ScriptWorkerOutput>,
    shared: ScriptRuntimeShared,
) {
    let WorkerStart {
        instance,
        folder,
        path,
        app,
        mode,
        trigger,
        surrounding,
        viewport,
        ready,
    } = job;
    // 排队期间 Server 已经退出：不要再跑初始事件。
    if matches!(commands.try_recv(), Ok(ScriptWorkerCommand::Shutdown)) {
        return;
    }
    let persistent = matches!(trigger, WorkerTrigger::Resident);
    let runtime = Runtime::load_file_instance(&path, instance);
    install_shared_hooks(&runtime, &shared);
    if let Some(mcp) = &shared.mcp {
        mcp.attach(&runtime);
    }
    runtime.set_context(&surrounding);
    runtime.set_viewport(viewport);
    runtime.set_window_id_allocator(next_background_window_id);
    let metadata = RuntimeMetadata::from_runtime(&runtime);

    let mut open_windows = HashSet::new();
    let mut had_windows = false;
    // 每个后台实例也是独立 Lua 状态：加载完先像主运行时一样派一次 `startup`，再跑触发它的事件。
    let startup_responses = match runtime.lua().create_table() {
        Ok(payload) => runtime.dispatch_to_instance(instance, "startup", payload, None),
        Err(error) => {
            tracing::warn!(%error, instance = instance.raw(), "后台脚本 startup 载荷创建失败");
            Vec::new()
        }
    };
    let startup_failures = runtime.take_failures();
    if !startup_failures.is_empty() {
        if persistent && let Some(ready_sender) = ready.as_ref() {
            // 先交空元数据让 AutoScriptManager 立刻放弃这个实例，异常提示走 output 通道。
            let _ = ready_sender.send(WorkerReady {
                instance,
                metadata: RuntimeMetadata::default(),
                startup_actions: ScriptActions::default(),
                startup_windows: Vec::new(),
            });
        }
        let _ = output.send(ScriptWorkerOutput::Failed {
            instance,
            failures: startup_failures,
        });
        return;
    }
    let (startup_actions, startup_windows) = collect_responses(
        &runtime,
        startup_responses,
        &mut open_windows,
        &mut had_windows,
    );
    if persistent {
        if let Some(ready_sender) = ready {
            let _ = ready_sender.send(WorkerReady {
                instance,
                metadata: metadata.clone(),
                startup_actions,
                startup_windows,
            });
        }
        // 清单都没加载成功（脚本无效）：常驻实例没有可派发的东西，直接退出。
        if metadata.infos.is_empty() {
            return;
        }
    } else {
        if startup_actions.caret || !startup_windows.is_empty() {
            let actions = ScriptActions {
                caret: startup_actions.caret,
                ..ScriptActions::default()
            };
            let _ = output.send(ScriptWorkerOutput::Actions {
                instance,
                actions: Box::new(actions),
                windows: startup_windows,
            });
        }
        let responses = match &trigger {
            WorkerTrigger::Key(event) => {
                match key_payload(
                    runtime.lua(),
                    app.as_deref(),
                    mode,
                    false,
                    "",
                    event,
                    None,
                    false,
                ) {
                    Ok(payload) => {
                        runtime.dispatch_to_script(&folder, "key", payload, app.as_deref())
                    }
                    Err(error) => {
                        tracing::warn!(%error, instance = instance.raw(), "后台脚本组合键载荷创建失败");
                        Vec::new()
                    }
                }
            }
            WorkerTrigger::Manual { entry } => match runtime.lua().create_table() {
                Ok(payload) => {
                    let _ = payload.set("app", app.as_deref());
                    let _ = payload.set("file", folder.as_str());
                    let _ = payload.set("entry", entry.as_str());
                    let _ = payload.set("source", "i_mode");
                    runtime.dispatch_to_script(&folder, "manual", payload, app.as_deref())
                }
                Err(error) => {
                    tracing::warn!(%error, instance = instance.raw(), "后台脚本载荷创建失败");
                    Vec::new()
                }
            },
            WorkerTrigger::Resident => Vec::new(),
        };
        let failures = runtime.take_failures();
        if !failures.is_empty() {
            let _ = output.send(ScriptWorkerOutput::Failed { instance, failures });
            return;
        }
        emit_responses(
            &runtime,
            instance,
            responses,
            &mut open_windows,
            &mut had_windows,
            &output,
        );
    }
    loop {
        runtime.set_context(&shared.surrounding());
        runtime.set_viewport(shared.viewport());

        if runtime.time_due() {
            let app = shared.focused_app();
            let responses = match runtime.time_payload(app.as_deref()) {
                Ok(payload) => {
                    runtime.dispatch_to_instance(instance, "time", payload, app.as_deref())
                }
                Err(error) => {
                    tracing::warn!(%error, instance = instance.raw(), "后台脚本 time 载荷创建失败");
                    Vec::new()
                }
            };
            if emit_or_fail(
                &runtime,
                instance,
                responses,
                &mut open_windows,
                &mut had_windows,
                &output,
            ) {
                return;
            }
        }
        if runtime.timers_due() {
            let responses = runtime.run_due_timers();
            if emit_or_fail(
                &runtime,
                instance,
                responses,
                &mut open_windows,
                &mut had_windows,
                &output,
            ) {
                return;
            }
        }
        if runtime.has_pending_requests() {
            let candidates = match callback_candidates_payload(&runtime, &shared) {
                Ok(table) => table,
                Err(error) => {
                    tracing::warn!(%error, instance = instance.raw(), "后台脚本回调载荷创建失败");
                    continue;
                }
            };
            let responses = runtime.poll_requests(candidates);
            if emit_or_fail(
                &runtime,
                instance,
                responses,
                &mut open_windows,
                &mut had_windows,
                &output,
            ) {
                return;
            }
        }
        // 建过窗口的实例（记事本这类）以最后一个窗口关闭为结束点，即使它还登记了周期回调 —
        // 否则关窗后后台副本会一直占着 worker。从不建窗口的纯后台实例由定时器 / 挂起请求维持。
        // 常驻的自动触发实例不按窗口 / 定时器退出，只在 Shutdown / 断开时结束。
        if !persistent {
            let finished_windows = had_windows && open_windows.is_empty();
            let finished_work =
                !had_windows && !runtime.has_timers() && !runtime.has_pending_requests();
            if finished_windows || finished_work {
                break;
            }
        }

        let wait = wait_time(&runtime);
        match commands.recv_timeout(wait) {
            Ok(ScriptWorkerCommand::WindowEvent(event)) => {
                runtime.set_context(&shared.surrounding());
                runtime.set_viewport(shared.viewport());
                if matches!(event.action, WindowAction::Closed) {
                    open_windows.remove(&event.window);
                    runtime.forget_window(event.window);
                }
                let payload = match cloudime_script::window_event_payload(runtime.lua(), &event) {
                    Ok(payload) => payload,
                    Err(error) => {
                        tracing::warn!(%error, instance = instance.raw(), "建 `window` 事件载荷失败");
                        continue;
                    }
                };
                let app = shared.focused_app();
                let responses =
                    runtime.dispatch_to_instance(instance, "window", payload, app.as_deref());
                if emit_or_fail(
                    &runtime,
                    instance,
                    responses,
                    &mut open_windows,
                    &mut had_windows,
                    &output,
                ) {
                    return;
                }
            }
            Ok(ScriptWorkerCommand::Caret { rect }) => {
                runtime.set_context(&shared.surrounding());
                runtime.set_viewport(shared.viewport());
                let responses = match caret_payload(runtime.lua(), rect) {
                    Ok(payload) => {
                        let app = shared.focused_app();
                        runtime.dispatch_to_instance(instance, "caret", payload, app.as_deref())
                    }
                    Err(error) => {
                        tracing::warn!(%error, instance = instance.raw(), "后台脚本光标载荷创建失败");
                        Vec::new()
                    }
                };
                if emit_or_fail(
                    &runtime,
                    instance,
                    responses,
                    &mut open_windows,
                    &mut had_windows,
                    &output,
                ) {
                    return;
                }
            }
            Ok(ScriptWorkerCommand::KeyEvent {
                event,
                app,
                mode,
                composing,
                highlight,
                script_window,
                cloud_commit,
                reply,
            }) => {
                runtime.set_context(&shared.surrounding());
                runtime.set_viewport(shared.viewport());
                let responses = match key_payload(
                    runtime.lua(),
                    app.as_deref(),
                    mode,
                    composing,
                    &highlight,
                    &event,
                    script_window.as_ref(),
                    cloud_commit,
                ) {
                    Ok(payload) => {
                        runtime.dispatch_to_instance(instance, "key", payload, app.as_deref())
                    }
                    Err(error) => {
                        tracing::warn!(%error, instance = instance.raw(), "后台脚本按键载荷创建失败");
                        Vec::new()
                    }
                };
                if reply_or_fail(
                    &runtime,
                    instance,
                    responses,
                    &mut open_windows,
                    &mut had_windows,
                    reply,
                    "按键",
                    &output,
                ) {
                    return;
                }
            }
            Ok(ScriptWorkerCommand::Candidates {
                app,
                pinyin,
                candidates,
                weights,
                reply,
            }) => {
                runtime.set_context(&shared.surrounding());
                runtime.set_viewport(shared.viewport());
                let responses = match candidates_payload(
                    runtime.lua(),
                    app.as_deref(),
                    &pinyin,
                    &candidates,
                    &weights,
                ) {
                    Ok(payload) => runtime.dispatch_to_instance(
                        instance,
                        "candidates",
                        payload,
                        app.as_deref(),
                    ),
                    Err(error) => {
                        tracing::warn!(%error, instance = instance.raw(), "后台脚本候选载荷创建失败");
                        Vec::new()
                    }
                };
                if reply_or_fail(
                    &runtime,
                    instance,
                    responses,
                    &mut open_windows,
                    &mut had_windows,
                    reply,
                    "候选",
                    &output,
                ) {
                    return;
                }
            }
            Ok(ScriptWorkerCommand::Focus { app }) => {
                runtime.set_context(&shared.surrounding());
                runtime.set_viewport(shared.viewport());
                let responses = match runtime.lua().create_table() {
                    Ok(payload) => {
                        let _ = payload.set("app", app.as_deref());
                        runtime.dispatch_to_instance(instance, "focus", payload, app.as_deref())
                    }
                    Err(error) => {
                        tracing::warn!(%error, instance = instance.raw(), "后台脚本 focus 载荷创建失败");
                        Vec::new()
                    }
                };
                if emit_or_fail(
                    &runtime,
                    instance,
                    responses,
                    &mut open_windows,
                    &mut had_windows,
                    &output,
                ) {
                    return;
                }
            }
            Ok(ScriptWorkerCommand::Shutdown) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    tracing::debug!(instance = instance.raw(), folder = %folder, "后台脚本 worker 退出");
}

/// 异步事件 / 定时器 / 回调的结果：有运行期异常时把异常发回工人线程并结束 worker，
/// 否则正常发出动作与窗口请求。返回 `true` 表示 worker 应立即退出。
fn emit_or_fail(
    runtime: &Runtime,
    instance: ScriptInstanceId,
    responses: Vec<mlua::Table>,
    open_windows: &mut HashSet<WindowId>,
    had_windows: &mut bool,
    output: &Sender<ScriptWorkerOutput>,
) -> bool {
    let failures = runtime.take_failures();
    if !failures.is_empty() {
        let _ = output.send(ScriptWorkerOutput::Failed { instance, failures });
        return true;
    }
    emit_responses(
        runtime,
        instance,
        responses,
        open_windows,
        had_windows,
        output,
    );
    false
}

/// 同步命令的回信：有运行期异常时把异常随回信带回工人线程；回信已超时则改走异步异常通道。
#[allow(clippy::too_many_arguments)]
fn reply_or_fail(
    runtime: &Runtime,
    instance: ScriptInstanceId,
    responses: Vec<mlua::Table>,
    open_windows: &mut HashSet<WindowId>,
    had_windows: &mut bool,
    reply: Sender<WorkerReply>,
    event: &str,
    output: &Sender<ScriptWorkerOutput>,
) -> bool {
    let failures = runtime.take_failures();
    if !failures.is_empty() {
        if reply
            .send(WorkerReply {
                actions: ScriptActions::default(),
                windows: Vec::new(),
                failures: failures.clone(),
            })
            .is_err()
        {
            let _ = output.send(ScriptWorkerOutput::Failed { instance, failures });
        }
        return true;
    }
    reply_with_responses(
        runtime,
        instance,
        responses,
        open_windows,
        had_windows,
        reply,
        event,
    );
    false
}

fn reply_with_responses(
    runtime: &Runtime,
    instance: ScriptInstanceId,
    responses: Vec<mlua::Table>,
    open_windows: &mut HashSet<WindowId>,
    had_windows: &mut bool,
    reply: Sender<WorkerReply>,
    event: &str,
) {
    let open_before = open_windows.clone();
    let had_before = *had_windows;
    let (actions, windows) = collect_responses(runtime, responses, open_windows, had_windows);
    if reply
        .send(WorkerReply {
            actions,
            windows,
            failures: Vec::new(),
        })
        .is_err()
    {
        // 等回信的工人线程已经超时：丢弃这一拍结果并回滚新建窗口记录，
        // 避免和主运行时 / 其他实例重复落地或建窗，也避免 worker 永远等不到丢失窗口的 Closed。
        *open_windows = open_before;
        *had_windows = had_before;
        tracing::trace!(
            instance = instance.raw(),
            event,
            "后台同步事件回信超时，丢弃这一拍结果"
        );
    }
}

/// 后台脚本窗口编号起点：和主运行时从 1 起的窗口编号分开。
const BACKGROUND_WINDOW_BASE: u32 = 0x4000_0000;

/// 下一个后台脚本窗口编号：进程级递增，主运行时和所有后台实例共用一个号段。
fn next_background_window_id() -> WindowId {
    static NEXT: AtomicU32 = AtomicU32::new(BACKGROUND_WINDOW_BASE);
    match NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
        current
            .checked_add(1)
            .filter(|next| *next >= BACKGROUND_WINDOW_BASE)
    }) {
        Ok(id) => id,
        Err(_) => {
            // 高号段整个 u32 都用尽（正常不可能）：重置回起点，至少不落进主运行时的低号段。
            NEXT.store(BACKGROUND_WINDOW_BASE, Ordering::Relaxed);
            tracing::error!("后台脚本窗口编号已用尽，重新从高号段起点分配");
            BACKGROUND_WINDOW_BASE
        }
    }
}

/// 后台异步回调的第二参数：有当前候选时拼和主运行时一样的候选表，否则只带 `app`。
pub(super) fn callback_candidates_payload(
    runtime: &Runtime,
    shared: &ScriptRuntimeShared,
) -> mlua::Result<mlua::Table> {
    let snapshot = lock(&shared.candidates).clone();
    let app = shared.focused_app();
    if snapshot.candidates.is_empty() {
        let table = runtime.lua().create_table()?;
        table.set("app", app)?;
        return Ok(table);
    }
    candidates_payload(
        runtime.lua(),
        app.as_deref(),
        &snapshot.pinyin,
        &snapshot.candidates,
        &snapshot.weights,
    )
}

pub(super) fn wait_time(runtime: &Runtime) -> Duration {
    let mut wait = Duration::from_secs(1);
    if runtime.has_pending_requests() {
        wait = wait.min(Duration::from_millis(20));
    }
    if let Some(deadline) = runtime.next_timer_deadline() {
        wait = wait.min(deadline.saturating_duration_since(Instant::now()));
    }
    wait
}

fn collect_responses(
    runtime: &Runtime,
    responses: Vec<mlua::Table>,
    open_windows: &mut HashSet<WindowId>,
    had_windows: &mut bool,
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
    actions.highlight_text = runtime.take_highlight_text_request();
    actions.cancel = runtime.take_cancel_request();
    let windows = runtime.take_window_requests();
    for request in &windows {
        match request {
            WindowRequest::Create(id, _) | WindowRequest::CreateAuxiliary(id, _) => {
                open_windows.insert(*id);
                *had_windows = true;
            }
            _ => {}
        }
    }
    (actions, windows)
}

fn emit_responses(
    runtime: &Runtime,
    instance: ScriptInstanceId,
    responses: Vec<mlua::Table>,
    open_windows: &mut HashSet<WindowId>,
    had_windows: &mut bool,
    output: &Sender<ScriptWorkerOutput>,
) {
    let (actions, windows) = collect_responses(runtime, responses, open_windows, had_windows);
    if !actions.is_empty() || !windows.is_empty() {
        let _ = output.send(ScriptWorkerOutput::Actions {
            instance,
            actions: Box::new(actions),
            windows,
        });
    }
}

/// 把 Server 的运行时能力桥接给 worker 线程里的 Lua。所有闭包都只捕获线程安全的
/// 快照 / 通道，Lua `Runtime` 本身始终留在 worker 线程上创建和使用。
pub(super) fn install_shared_hooks(runtime: &Runtime, shared: &ScriptRuntimeShared) {
    let render_settings = shared.render_settings.clone();
    let measure = shared.measure.clone();
    runtime.set_measure(Rc::new(move |text, font| {
        let settings = lock(&render_settings).clone();
        measure.measure(&settings, text, font)
    }));

    let config = shared.config.clone();
    runtime.set_config_hook(Rc::new(move |lua| {
        let snapshot = lock(&config).clone();
        config_table(lua, &snapshot)
    }));

    let theme_name = shared.theme_name.clone();
    runtime.set_theme_hook(Rc::new(move |lua| {
        let name = lock(&theme_name).clone();
        let theme = super::config::load_theme(&name);
        theme_table(lua, &theme)
    }));

    let focused_app = shared.focused_app.clone();
    runtime.set_app_hook(Rc::new(move || lock(&focused_app).clone()));

    let candidate_showing = shared.candidate_showing.clone();
    runtime.set_candidate_showing_hook(Rc::new(move || candidate_showing.load(Ordering::Relaxed)));
    let candidates = shared.candidates.clone();
    runtime.set_candidate_highlight_hook(Rc::new(move || lock(&candidates).highlight.clone()));

    let document = shared.document.clone();
    runtime.set_text_hook(Rc::new(move |range, limit| document.slice(range, limit)));

    runtime.set_clipboard(
        Rc::new(super::clipboard::set_text),
        Rc::new(super::clipboard::get_text),
        Rc::new(super::clipboard::clear),
    );
    runtime.set_keyboard(Rc::new(super::keyboard::press));

    let dialog_sink = shared.script_windows.clone();
    runtime.set_message_dialog_hook(Rc::new(move |request| {
        lock(&dialog_sink).message_dialog(request)
    }));
    let input_sink = shared.script_windows.clone();
    runtime.set_text_input_dialog_hook(Rc::new(move |request| {
        lock(&input_sink).text_input_dialog(request)
    }));
    let save_dialog_sink = shared.script_windows.clone();
    runtime.set_save_file_dialog_hook(Rc::new(move |request| {
        lock(&save_dialog_sink).save_file_dialog(request)
    }));
    let basket_sink = shared.script_windows.clone();
    runtime.set_basket_hook(Rc::new(move |request| lock(&basket_sink).basket(request)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn shared() -> ScriptRuntimeShared {
        ScriptRuntimeShared {
            config: Arc::new(Mutex::new(Config::default())),
            render_settings: Arc::new(Mutex::new(
                super::super::RouterConfig::default().render_settings(),
            )),
            measure: MeasureService::default(),
            theme_name: Arc::new(Mutex::new("Default".to_owned())),
            focused_app: Arc::new(Mutex::new(None)),
            surrounding: Arc::new(Mutex::new(String::new())),
            viewport: Arc::new(Mutex::new(None)),
            candidate_showing: Arc::new(AtomicBool::new(false)),
            candidates: Arc::new(Mutex::new(ScriptCandidatesSnapshot::default())),
            document: Document::default(),
            script_windows: Arc::new(Mutex::new(Box::new(super::super::NoopScriptWindowSink))),
            mcp: None,
        }
    }

    fn write_pool_script(root: &Path) {
        let folder = root.join("Scripts/pool");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("pool.lua"),
            "cloudime.script{ api = 2, trigger_condition = 'manual', name = '池测试', budget = 1000000, \
             timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('manual', function(event)\n\
                 local win = cloudime.window.create{ name = '池窗口', width = 120, height = 60, interactive = true }\n\
                 win:show()\n\
                 return {}\n\
             end)\n",
        )
        .unwrap();
    }

    fn start(entry: &Path, instance: u64) -> WorkerStart {
        WorkerStart {
            instance: ScriptInstanceId::from_raw(instance),
            folder: "pool".to_owned(),
            path: entry.to_path_buf(),
            app: None,
            mode: InputMode::default(),
            trigger: WorkerTrigger::Manual {
                entry: "pool.lua".to_owned(),
            },
            surrounding: String::new(),
            viewport: None,
            ready: None,
        }
    }

    fn wait_for_created(
        output: &Receiver<ScriptWorkerOutput>,
        instance: ScriptInstanceId,
        timeout: Duration,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(message) = output.recv_timeout(left) else {
                break;
            };
            if let ScriptWorkerOutput::Actions {
                instance: got,
                windows,
                ..
            } = message
                && got == instance
                && windows
                    .iter()
                    .any(|request| matches!(request, WindowRequest::Create(_, _)))
            {
                return true;
            }
        }
        false
    }

    fn one_shot_server(body: &'static str) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        format!("http://{address}/")
    }

    #[test]
    fn background_worker_polls_http_results_in_its_own_loop() {
        let url = one_shot_server("ok");
        let root = std::env::temp_dir().join(format!(
            "cloudime-script-worker-http-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("Scripts/http");
        std::fs::create_dir_all(&folder).unwrap();
        let source = [
            "cloudime.script{ api = 2, trigger_condition = 'manual', name = 'HTTP 池', budget = 1000000, ",
            "timeout = 10000, sync = true, handover = 'return', on_error = false }\n",
            "cloudime.on('manual', function(event)\n",
            "    local win = cloudime.window.create{ name = 'HTTP 池', width = 120, height = 60, interactive = true }\n",
            "    win:show()\n",
            "    cloudime.http_get('",
            &url,
            "', 2000, function(result, candidates)\n",
            "        if result.status == 200 then\n",
            "            local first = candidates[1]\n",
            "            local text = first and first.text or 'none'\n",
            "            local pinyin = candidates.pinyin or ''\n",
            "            local weight = first and first.weight or 0\n",
            "            return { notice = result.body .. ':' .. text .. ':' .. pinyin .. ':' .. tostring(weight) }\n",
            "        end\n",
            "        return { notice = tostring(result.error or result.status) }\n",
            "    end)\n",
            "    return {}\n",
            "end)\n",
        ]
        .concat();
        std::fs::write(folder.join("http.lua"), source).unwrap();

        let pool = ScriptWorkerPool::with_workers(1);
        let (output, receiver) = mpsc::channel();
        let (command, commands) = mpsc::channel();
        let mut entry = start(&folder.join("http.lua"), 201);
        entry.folder = "http".to_owned();
        entry.trigger = WorkerTrigger::Manual {
            entry: "http.lua".to_owned(),
        };
        let shared = shared();
        {
            let mut snapshot = shared.candidates.lock().unwrap();
            snapshot.pinyin = "yun duo".to_owned();
            snapshot.candidates.push(Candidate {
                text: "云朵".to_owned(),
                display: None,
                kind: cloudime_core::CandidateKind::Chinese,
                syllables: vec!["yun".to_owned(), "duo".to_owned()],
                reading: None,
                syllable_correction: None,
                auxiliary: None,
                auxiliary_typed: None,
            });
            snapshot.weights.insert("云朵".to_owned(), 12.5);
        }
        assert!(pool.submit(entry, commands, output, shared));
        let instance = ScriptInstanceId::from_raw(201);
        assert!(wait_for_created(
            &receiver,
            instance,
            Duration::from_secs(2)
        ));

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut noticed = false;
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(message) = receiver.recv_timeout(left) else {
                break;
            };
            if let ScriptWorkerOutput::Actions {
                instance: got,
                actions,
                ..
            } = message
                && got == instance
            {
                if let Some(notice) = &actions.notice {
                    seen.push(notice.clone());
                }
                if actions.notice.as_deref() == Some("ok:云朵:yun duo:12.5") {
                    noticed = true;
                    break;
                }
            }
        }
        assert!(
            noticed,
            "worker 循环应轮询 HTTP 结果并派发回调；收到通知 {seen:?}"
        );

        command.send(ScriptWorkerCommand::Shutdown).unwrap();
        drop(pool);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn timed_out_key_reply_is_dropped_without_window_leak() {
        use cloudime_platform::protocol::KeyModifiers;

        let root = std::env::temp_dir().join(format!(
            "cloudime-script-worker-key-rollback-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("Scripts/keyroll");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("keyroll.lua"),
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', \
             keys = { 'a' }, show_in_i_mode = true, name = '回滚', budget = 1000000, timeout = 10000, \
             sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('manual', function()\n\
                 local win = cloudime.window.create{ name = '主窗', width = 120, height = 60, interactive = true }\n\
                 win:show()\n\
                 return {}\n\
             end)\n\
             cloudime.on('key', function()\n\
                 local win = cloudime.window.create{ name = '超时窗', width = 120, height = 60, interactive = true }\n\
                 win:show()\n\
                 return { notice = '迟到' }\n\
             end)\n",
        )
        .unwrap();

        let pool = ScriptWorkerPool::with_workers(1);
        let (output, receiver) = mpsc::channel();
        let (command, commands) = mpsc::channel();
        let mut entry = start(&folder.join("keyroll.lua"), 301);
        entry.folder = "keyroll".to_owned();
        entry.trigger = WorkerTrigger::Manual {
            entry: "keyroll.lua".to_owned(),
        };
        assert!(pool.submit(entry, commands, output, shared()));
        assert!(wait_for_created(
            &receiver,
            ScriptInstanceId::from_raw(301),
            Duration::from_secs(2)
        ));

        let (reply, response) = mpsc::channel();
        drop(response);
        command
            .send(ScriptWorkerCommand::KeyEvent {
                event: KeyEvent::new(0x41, Some('a'), KeyModifiers::default()),
                app: None,
                mode: InputMode::default(),
                composing: false,
                highlight: String::new(),
                script_window: None,
                cloud_commit: false,
                reply,
            })
            .unwrap();
        assert!(
            receiver.recv_timeout(Duration::from_millis(200)).is_err(),
            "按键回信已超时：这一拍的动作 / 新窗口不应再落地"
        );

        command.send(ScriptWorkerCommand::Shutdown).unwrap();
        drop(pool);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pool_reconfigures_worker_count_at_runtime() {
        let root = std::env::temp_dir().join(format!(
            "cloudime-script-worker-reconfigure-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        write_pool_script(&root);
        let entry = root.join("Scripts/pool/pool.lua");

        let pool = ScriptWorkerPool::with_workers(1);
        let (output, receiver) = mpsc::channel();
        let shared = shared();

        let (command1, commands1) = mpsc::channel();
        assert!(pool.submit(
            start(&entry, 201),
            commands1,
            output.clone(),
            shared.clone()
        ));
        assert!(wait_for_created(
            &receiver,
            ScriptInstanceId::from_raw(201),
            Duration::from_secs(2)
        ));

        let (command2, commands2) = mpsc::channel();
        assert!(pool.submit(start(&entry, 202), commands2, output.clone(), shared));
        assert!(
            receiver.recv_timeout(Duration::from_millis(80)).is_err(),
            "线程数为 1 时第二个实例应先排队"
        );

        pool.reconfigure(2);
        assert_eq!(pool.worker_count(), 2);
        assert!(
            wait_for_created(
                &receiver,
                ScriptInstanceId::from_raw(202),
                Duration::from_secs(2)
            ),
            "扩容后第二个实例应立刻由新线程接手"
        );
        assert_eq!(pool.live_workers(), 2);

        // 缩容：正忙的线程不被打断，等实例结束后多余线程自己退出。
        pool.reconfigure(1);
        assert_eq!(pool.worker_count(), 1);
        assert_eq!(pool.live_workers(), 2, "忙着的实例不应被强杀");
        command2.send(ScriptWorkerCommand::Shutdown).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while pool.live_workers() > 1 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(pool.live_workers(), 1, "实例结束后多余线程应自行退出");

        command1.send(ScriptWorkerCommand::Shutdown).unwrap();
        drop(output);
        drop(pool);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pool_queues_busy_instances_and_reuses_worker_after_shutdown() {
        let root = std::env::temp_dir().join(format!(
            "cloudime-script-worker-pool-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        write_pool_script(&root);
        let entry = root.join("Scripts/pool/pool.lua");

        let pool = ScriptWorkerPool::with_workers(1);
        let (output, receiver) = mpsc::channel();
        let shared = shared();

        let (command1, commands1) = mpsc::channel();
        assert!(pool.submit(
            start(&entry, 101),
            commands1,
            output.clone(),
            shared.clone()
        ));
        assert!(wait_for_created(
            &receiver,
            ScriptInstanceId::from_raw(101),
            Duration::from_secs(2)
        ));

        let (command2, commands2) = mpsc::channel();
        assert!(pool.submit(start(&entry, 102), commands2, output.clone(), shared));
        // 唯一的 worker 还在跑第一个实例，第二个只能排队。
        assert!(
            receiver.recv_timeout(Duration::from_millis(80)).is_err(),
            "第一个实例未退出前第二个不应启动"
        );

        command1.send(ScriptWorkerCommand::Shutdown).unwrap();
        assert!(
            wait_for_created(
                &receiver,
                ScriptInstanceId::from_raw(102),
                Duration::from_secs(2)
            ),
            "第一个实例退出后同一个 worker 应接着跑排队的实例"
        );

        // 让第二个实例退出后再析构线程池，验证干净收线程。
        command2.send(ScriptWorkerCommand::Shutdown).unwrap();
        drop(output);
        drop(pool);
        let _ = std::fs::remove_dir_all(&root);
    }
}
