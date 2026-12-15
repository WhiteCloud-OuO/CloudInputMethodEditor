//! 后台 / 手动脚本实例的持久 worker：每个实例独占一条线程和一个 Lua `Runtime`，
//! 生命周期内持续接收窗口事件，并自己轮询周期回调与异步请求结果。

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use cloudime_platform::Config;
use cloudime_platform::protocol::{InputMode, KeyEvent};
use cloudime_script::mlua;
use cloudime_script::{
    Runtime, ScriptInstanceId, ScriptWindowEvent, WindowAction, WindowId, WindowRequest,
};

use crate::ui::SharedMeasurer;

use super::document::Document;
use super::script::{ScriptActions, ScriptWindowSink, config_table, key_payload, theme_table};

/// 后台 worker 与工人线程共用的只读能力快照。
#[derive(Clone)]
pub(super) struct ScriptRuntimeShared {
    pub config: Arc<Mutex<Config>>,
    pub render_settings: Arc<Mutex<super::RenderSettings>>,
    pub theme_name: Arc<Mutex<String>>,
    pub focused_app: Arc<Mutex<Option<String>>>,
    pub surrounding: Arc<Mutex<String>>,
    pub viewport: Arc<Mutex<Option<(f32, f32)>>>,
    pub document: Document,
    pub script_windows: Arc<Mutex<Box<dyn ScriptWindowSink>>>,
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

/// 工人线程发给后台 worker 的命令。
pub(super) enum ScriptWorkerCommand {
    /// UI 线程发来的脚本窗口事件（按窗口归属回派）。
    WindowEvent(Box<ScriptWindowEvent>),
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
}

/// 后台 / 手动实例的初始事件。
pub(super) enum WorkerTrigger {
    /// i 模式运行组合键脚本：按清单第一组键合成一次 `key` 事件。
    Key(KeyEvent),

    /// i 模式运行手动脚本：`manual` 事件。
    Manual { entry: String },
}

/// 启动一个后台 worker 所需的资料。
pub(super) struct WorkerStart {
    pub instance: ScriptInstanceId,
    pub folder: String,
    pub path: PathBuf,
    pub window_base: u32,
    pub app: Option<String>,
    pub mode: InputMode,
    pub trigger: WorkerTrigger,
    pub surrounding: String,
    pub viewport: Option<(f32, f32)>,
}

/// 启动后台脚本线程；线程创建失败也会发 `Finished` 让登记表回收。
pub(super) fn spawn(
    job: WorkerStart,
    commands: Receiver<ScriptWorkerCommand>,
    output: Sender<ScriptWorkerOutput>,
    shared: ScriptRuntimeShared,
) {
    let instance = job.instance;
    let folder = job.folder.clone();
    let worker_folder = folder.clone();
    let worker_output = output.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("cloudime-script-{}", instance.raw()))
        .spawn(move || {
            let loop_output = worker_output.clone();
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_worker(job, commands, loop_output, shared);
            }));
            if outcome.is_err() {
                tracing::error!(
                    instance = instance.raw(),
                    folder = %worker_folder,
                    "后台脚本 worker 异常退出"
                );
            }
            let _ = worker_output.send(ScriptWorkerOutput::Finished { instance });
        });
    if let Err(error) = spawned {
        tracing::error!(
            %error,
            instance = instance.raw(),
            folder = %folder,
            "启动后台脚本 worker 失败"
        );
        let _ = output.send(ScriptWorkerOutput::Finished { instance });
    }
}

fn run_worker(
    job: WorkerStart,
    commands: Receiver<ScriptWorkerCommand>,
    output: Sender<ScriptWorkerOutput>,
    shared: ScriptRuntimeShared,
) {
    let runtime = Runtime::load_file_instance(&job.path, job.instance);
    install_hooks(&runtime, &shared);
    crate::mcp::attach(&runtime);
    runtime.set_context(&job.surrounding);
    runtime.set_viewport(job.viewport);
    runtime.set_window_id_base(job.window_base);

    let mut open_windows = HashSet::new();
    let responses = match &job.trigger {
        WorkerTrigger::Key(event) => {
            match key_payload(
                runtime.lua(),
                job.app.as_deref(),
                job.mode,
                false,
                "",
                event,
                None,
            ) {
                Ok(payload) => {
                    runtime.dispatch_to_script(&job.folder, "key", payload, job.app.as_deref())
                }
                Err(error) => {
                    tracing::warn!(%error, instance = job.instance.raw(), "后台脚本组合键载荷创建失败");
                    Vec::new()
                }
            }
        }
        WorkerTrigger::Manual { entry } => match runtime.lua().create_table() {
            Ok(payload) => {
                let _ = payload.set("app", job.app.as_deref());
                let _ = payload.set("file", job.folder.as_str());
                let _ = payload.set("entry", entry.as_str());
                let _ = payload.set("source", "i_mode");
                runtime.dispatch_to_script(&job.folder, "manual", payload, job.app.as_deref())
            }
            Err(error) => {
                tracing::warn!(%error, instance = job.instance.raw(), "后台脚本载荷创建失败");
                Vec::new()
            }
        },
    };
    emit_responses(
        &runtime,
        job.instance,
        responses,
        &mut open_windows,
        &output,
        true,
    );
    loop {
        runtime.set_context(&shared.surrounding());
        runtime.set_viewport(shared.viewport());

        if runtime.timers_due() {
            let responses = runtime.run_due_timers();
            emit_responses(
                &runtime,
                job.instance,
                responses,
                &mut open_windows,
                &output,
                false,
            );
        }
        if runtime.has_pending_requests() {
            let candidates = match runtime.lua().create_table() {
                Ok(table) => {
                    let _ = table.set("app", shared.focused_app());
                    table
                }
                Err(error) => {
                    tracing::warn!(%error, instance = job.instance.raw(), "后台脚本回调载荷创建失败");
                    continue;
                }
            };
            let responses = runtime.poll_requests(candidates);
            emit_responses(
                &runtime,
                job.instance,
                responses,
                &mut open_windows,
                &output,
                false,
            );
        }
        if open_windows.is_empty() && !runtime.has_timers() && !runtime.has_pending_requests() {
            break;
        }

        let wait = wait_time(&runtime);
        match commands.recv_timeout(wait) {
            Ok(ScriptWorkerCommand::WindowEvent(event)) => {
                if matches!(event.action, WindowAction::Closed) {
                    open_windows.remove(&event.window);
                    runtime.forget_window(event.window);
                }
                let payload = match cloudime_script::window_event_payload(runtime.lua(), &event) {
                    Ok(payload) => payload,
                    Err(error) => {
                        tracing::warn!(%error, instance = job.instance.raw(), "建 `window` 事件载荷失败");
                        continue;
                    }
                };
                let app = shared.focused_app();
                let responses =
                    runtime.dispatch_to_instance(job.instance, "window", payload, app.as_deref());
                emit_responses(
                    &runtime,
                    job.instance,
                    responses,
                    &mut open_windows,
                    &output,
                    false,
                );
            }
            Ok(ScriptWorkerCommand::Shutdown) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    tracing::debug!(
        instance = job.instance.raw(),
        folder = %job.folder,
        "后台脚本 worker 退出"
    );
}

fn wait_time(runtime: &Runtime) -> Duration {
    let mut wait = Duration::from_secs(1);
    if runtime.has_pending_requests() {
        wait = wait.min(Duration::from_millis(20));
    }
    if let Some(deadline) = runtime.next_timer_deadline() {
        wait = wait.min(deadline.saturating_duration_since(Instant::now()));
    }
    wait
}

fn emit_responses(
    runtime: &Runtime,
    instance: ScriptInstanceId,
    responses: Vec<mlua::Table>,
    open_windows: &mut HashSet<WindowId>,
    output: &Sender<ScriptWorkerOutput>,
    always: bool,
) {
    let mut actions = ScriptActions::default();
    for response in &responses {
        actions.merge(response);
    }
    let windows = runtime.take_window_requests();
    for request in &windows {
        match request {
            WindowRequest::Create(id, _) | WindowRequest::CreateAuxiliary(id, _) => {
                open_windows.insert(*id);
            }
            _ => {}
        }
    }
    if always || !actions.is_empty() || !windows.is_empty() {
        let _ = output.send(ScriptWorkerOutput::Actions {
            instance,
            actions: Box::new(actions),
            windows,
        });
    }
}

/// 把 Server 的运行时能力桥接给 worker 线程里的 Lua。所有闭包都只捕获线程安全的
/// 快照 / 通道，Lua `Runtime` 本身始终留在 worker 线程上创建和使用。
fn install_hooks(runtime: &Runtime, shared: &ScriptRuntimeShared) {
    let render_settings = shared.render_settings.clone();
    let measurer = RefCell::new(SharedMeasurer::default());
    runtime.set_measure(Rc::new(move |text, font| {
        let settings = lock(&render_settings).clone();
        measurer.borrow_mut().measure(&settings, text, font)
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

    let document = shared.document.clone();
    runtime.set_text_hook(Rc::new(move |range, limit| document.slice(range, limit)));

    runtime.set_clipboard(
        Rc::new(super::clipboard::set_text),
        Rc::new(super::clipboard::get_text),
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
}
