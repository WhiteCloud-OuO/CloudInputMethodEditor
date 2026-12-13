//! 脚本窗口的 Cloud UI 宿主线程（迁移计划任务 1）。
//!
//! 脚本的 `cloudime.window.*` 请求在工人线程产出，经 [`ScriptHostHandle`] 投到这条
//! 专用线程；线程里跑 `cloud_ui::run_host` 的消息循环，用 `AppHost::open_window`
//! 建窗口。候选窗 / 状态条仍留在 Server 原来的 UI 线程。
//!
//! 这一阶段只接独立窗口的**生命周期**：`Create` / `SetContent` / `Show` / `Hide` /
//! `Close` / `Focus`。文本、列表与控件事件接到 Lua 的映射在后续任务补；还没迁移的
//! 请求先记 debug 日志，不阻塞窗口本身。

mod model;

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;

use cloud_ui::{
    AppEvent, AppHost, AppLayout, Application, Context, HostWake, Theme, View,
    WindowId as HostWindowId, WindowOptions, run_host,
};
use cloud_ui_render::Document;
use cloudime_script::{
    MessageDialogRequest, ScriptWindowEvent, TextInputDialogRequest, WindowAction, WindowId,
    WindowRequest, WindowSpec,
};
use cloudime_ui::script_window::ScriptWindowEvents;
use serde_json::json;
use windows::Win32::Foundation::POINT;

use self::model::{ClosePlan, ScriptWindowTable, ShowPlan};
use crate::dispatch::ScriptWindowSink;
use crate::ui::dpi_near;

/// 交给脚本窗口宿主线程的一条命令。
enum HostCommand {
    Request(Box<WindowRequest>),
    Shutdown,
}

/// 脚本窗口宿主线程的句柄；实现 [`ScriptWindowSink`]，由 Router 持有。
pub struct ScriptHostHandle {
    sender: Sender<HostCommand>,
    wake: HostWake,
    /// 对话框仍是旧 IME UI 栈的资产（任务 5 再迁）。
    dialogs: Box<dyn ScriptWindowSink>,
}

impl ScriptHostHandle {
    /// 起宿主线程；`dialogs` 接手同步对话框。
    pub fn spawn(events: ScriptWindowEvents, dialogs: Box<dyn ScriptWindowSink>) -> Option<Self> {
        let (sender, receiver) = mpsc::channel::<HostCommand>();
        let (ready_tx, ready_rx) = mpsc::channel::<Option<HostWake>>();
        let fallback = ready_tx.clone();
        thread::Builder::new()
            .name("cloudime-script-host".to_owned())
            .spawn(move || {
                let mut table = ScriptWindowTable::new();
                let mut open = HashMap::<WindowId, HostWindowId>::new();
                let result = run_host(
                    |wake| {
                        let _ = ready_tx.send(Some(wake));
                    },
                    |host| host_tick(host, &receiver, &events, &mut table, &mut open),
                );
                if let Err(error) = result {
                    let _ = fallback.send(None);
                    tracing::error!(%error, "脚本窗口宿主线程退出");
                }
            })
            .map_err(|error| {
                tracing::error!(%error, "起脚本窗口宿主线程失败");
                error
            })
            .ok()?;
        let wake = match ready_rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Some(wake)) => wake,
            _ => {
                tracing::error!("脚本窗口宿主线程没有在 5 秒内就绪");
                return None;
            }
        };
        Some(Self {
            sender,
            wake,
            dialogs,
        })
    }

    fn post(&self, command: HostCommand) {
        if self.sender.send(command).is_ok() {
            self.wake.wake();
        }
    }
}

impl Drop for ScriptHostHandle {
    fn drop(&mut self) {
        let _ = self.sender.send(HostCommand::Shutdown);
        self.wake.wake();
    }
}

impl ScriptWindowSink for ScriptHostHandle {
    fn script_window(&self, request: WindowRequest) {
        self.post(HostCommand::Request(Box::new(request)));
    }

    fn message_dialog(&self, request: &MessageDialogRequest) -> u8 {
        self.dialogs.message_dialog(request)
    }

    fn text_input_dialog(&self, request: &TextInputDialogRequest) -> String {
        self.dialogs.text_input_dialog(request)
    }
}

/// 宿主线程每次被唤醒：先回收已经被用户关掉的窗口，再按顺序执行命令。
fn host_tick(
    host: &AppHost,
    receiver: &Receiver<HostCommand>,
    events: &ScriptWindowEvents,
    table: &mut ScriptWindowTable,
    open: &mut HashMap<WindowId, HostWindowId>,
) {
    let closed = open
        .iter()
        .filter(|(_, window)| !window.is_open())
        .map(|(id, _)| *id)
        .collect::<Vec<_>>();
    for id in closed {
        open.remove(&id);
        table.closed(id);
    }

    loop {
        match receiver.try_recv() {
            Ok(HostCommand::Request(request)) => {
                apply_request(host, events, table, open, *request);
            }
            Ok(HostCommand::Shutdown) => {
                host.quit();
                return;
            }
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                host.quit();
                return;
            }
        }
    }
}

fn apply_request(
    host: &AppHost,
    events: &ScriptWindowEvents,
    table: &mut ScriptWindowTable,
    open: &mut HashMap<WindowId, HostWindowId>,
    request: WindowRequest,
) {
    match request {
        WindowRequest::Create(id, spec) => {
            if !table.create(id, spec.clone()) {
                tracing::warn!(id, name = %spec.name, "脚本窗口：编号重复，忽略这次创建");
            }
        }
        WindowRequest::SetContent(id, document) => {
            if !table.set_content(id, document) {
                tracing::warn!(id, "脚本窗口：换内容时找不到这块窗口");
            }
        }
        WindowRequest::Show(id, position) => match table.show(id) {
            ShowPlan::Create { spec, document } => {
                let Some((options, app)) =
                    build_window(id, &spec, document, position, events.clone())
                else {
                    return;
                };
                let Some(host_id) = host.open_window(options, app) else {
                    tracing::warn!(id, name = %spec.name, "脚本窗口：CloudUI 建窗口失败");
                    table.closed(id);
                    return;
                };
                table.mark_open(id);
                open.insert(id, host_id);
                tracing::info!(id, name = %spec.name, "脚本独立窗口已由 CloudUI 宿主建出");
            }
            ShowPlan::Show => {
                if let Some(host_id) = open.get(&id) {
                    host_id.show(position.map(physical_position));
                }
            }
            ShowPlan::Missing => tracing::warn!(id, "脚本窗口：显示时找不到这块窗口"),
        },
        WindowRequest::Hide(id) => {
            if table.hide(id)
                && let Some(host_id) = open.get(&id)
            {
                host_id.hide();
            }
        }
        WindowRequest::Close(id) => match table.take_close(id) {
            Some(closing) => match closing.plan {
                ClosePlan::Close => {
                    if let Some(host_id) = open.remove(&id) {
                        host_id.close();
                    } else {
                        emit(events, closed_event(id, &closing.name));
                    }
                }
                ClosePlan::Drop => emit(events, closed_event(id, &closing.name)),
            },
            None => tracing::warn!(id, "脚本窗口：关闭时找不到这块窗口"),
        },
        WindowRequest::Focus(id, focus) => {
            if focus {
                if let Some(host_id) = open.get(&id) {
                    host_id.focus();
                }
            } else {
                tracing::debug!(id, "脚本窗口：独立窗口不支持主动失焦，先保持现状");
            }
        }
        other => {
            tracing::debug!(?other, "脚本窗口请求尚未迁移到 CloudUI 宿主");
        }
    }
}

/// 按脚本给的尺寸 / 内容建窗口选项与窗口应用。
fn build_window(
    id: WindowId,
    spec: &WindowSpec,
    document: Option<Document>,
    position: Option<(f32, f32)>,
    events: ScriptWindowEvents,
) -> Option<(WindowOptions, ScriptWindowApp)> {
    let position = position.map(physical_position);
    let (layout, options) = match &document {
        Some(_) => (None, document_options(spec, position)),
        None => {
            let layout = placeholder_layout(spec)?;
            let mut options = layout.window();
            options.title = spec.name.clone();
            options.size = (spec.width.max(1.0), spec.height.max(1.0));
            options.shadow = spec.shadow;
            options.no_activate = !spec.interactive;
            options.position = position;
            (Some(layout), options)
        }
    };
    let app = ScriptWindowApp {
        id,
        name: spec.name.clone(),
        layout,
        document,
        pointer: None,
        events,
        closed: false,
    };
    Some((options, app))
}

fn document_options(spec: &WindowSpec, position: Option<(i32, i32)>) -> WindowOptions {
    WindowOptions {
        title: spec.name.clone(),
        size: (spec.width.max(1.0), spec.height.max(1.0)),
        minimum_width: Some(spec.width.max(1.0)),
        minimum_height: Some(spec.height.max(1.0)),
        position,
        shadow: spec.shadow,
        no_activate: !spec.interactive,
        allow_resize: true,
        ..WindowOptions::default()
    }
}

/// 还没有 AppLayout 的窗口先给一块占位界面：CloudUI 标题栏 + 说明 + 关闭按钮。
fn placeholder_layout(spec: &WindowSpec) -> Option<AppLayout> {
    let value = json!({
        "version": 2,
        "window": {
            "title": spec.name,
            "size": [spec.width.max(1.0), spec.height.max(1.0)],
            "title_bar": true,
            "caption_height": 36,
            "corner_radius": 8,
            "show_close": true,
            "show_maximize": true,
            "show_minimize": true,
            "allow_resize": true
        },
        "page": {
            "layout": { "direction": "column", "gap": 12, "padding": 16 },
            "children": [
                { "type": "label", "text": "{{name}}", "style": "muted" },
                {
                    "type": "text_block",
                    "text": "脚本窗口已经由 Cloud UI 应用宿主接管；AppLayout 内容在后续任务接入。",
                    "auto_wrap": true
                },
                { "type": "spacer", "height": 8 },
                { "type": "text_button", "name": "close", "text": "关闭" }
            ]
        }
    });
    match AppLayout::parse(&value.to_string()) {
        Ok(layout) => Some(layout),
        Err(error) => {
            tracing::warn!(%error, name = %spec.name, "脚本窗口：生成占位 AppLayout 失败");
            None
        }
    }
}

/// 一块脚本窗口的 CloudUI 应用：AppLayout 或迁移期间的旧 `Document`。
struct ScriptWindowApp {
    id: WindowId,
    name: String,
    layout: Option<AppLayout>,
    document: Option<Document>,
    pointer: Option<(f32, f32)>,
    events: ScriptWindowEvents,
    closed: bool,
}

impl Application for ScriptWindowApp {
    fn update(&mut self, ctx: &mut Context) {
        let mut layout_events = Vec::new();
        if let Some(layout) = &mut self.layout {
            layout_events = layout.update(ctx);
        }
        for event in ctx.events() {
            match event {
                AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                AppEvent::MouseLeft => self.pointer = None,
                AppEvent::Focused(focused) => {
                    let action = if *focused {
                        WindowAction::Focus
                    } else {
                        WindowAction::Blur
                    };
                    emit(&self.events, window_event(self.id, &self.name, action));
                }
                _ => {}
            }
        }
        for event in layout_events {
            if let cloud_ui::LayoutEvent::ButtonClicked { name } = &event
                && name == "close"
            {
                ctx.close();
            }
            tracing::debug!(?event, id = self.id, "脚本窗口布局事件（待接入 Lua）");
        }
    }

    fn view(&mut self, ctx: &Context) -> Document {
        let theme = Theme::default();
        let (width, height) = ctx.size();
        if let Some(layout) = &mut self.layout {
            let mut view = View::new(width, height);
            if let Some((x, y)) = self.pointer {
                view.pointer(x, y);
            }
            let data = json!({ "name": self.name });
            layout.build(&mut view, &theme, &data, ctx.is_maximized());
            return view.build_with_shaper(ctx);
        }
        let mut document = self.document.clone().unwrap_or_else(|| Document {
            width,
            height,
            elements: Vec::new(),
            regions: Vec::new(),
            control_names: Vec::new(),
            instances: HashMap::new(),
            scroll_targets: Vec::new(),
            animating: false,
        });
        // 旧 v2 内容的元素位置不变，只把画布铺到当前客户区，避免最大化后露出空白。
        document.width = width;
        document.height = height;
        document
    }
}

impl Drop for ScriptWindowApp {
    fn drop(&mut self) {
        if !self.closed {
            self.closed = true;
            emit(&self.events, closed_event(self.id, &self.name));
        }
    }
}

fn emit(events: &ScriptWindowEvents, event: ScriptWindowEvent) {
    events(event);
}

fn closed_event(id: WindowId, name: &str) -> ScriptWindowEvent {
    window_event(id, name, WindowAction::Closed)
}

fn window_event(id: WindowId, name: &str, action: WindowAction) -> ScriptWindowEvent {
    ScriptWindowEvent {
        window: id,
        name: name.to_owned(),
        action,
        x: 0.0,
        y: 0.0,
        element: None,
        region: None,
        control: None,
        instance: None,
        index: None,
        item_key: None,
        child_action: None,
        handler: None,
        text: None,
        key: None,
        modifier: None,
        value: None,
        delta: None,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

/// 脚本给的坐标是逻辑点；CloudUI 的窗口位置用物理像素。
fn physical_position((x, y): (f32, f32)) -> (i32, i32) {
    let mut dpi = system_dpi();
    let mut position = points_to_pixels(x, y, dpi);
    for _ in 0..2 {
        let Some(next) = dpi_near(POINT {
            x: position.0,
            y: position.1,
        }) else {
            break;
        };
        if next == dpi {
            break;
        }
        dpi = next;
        position = points_to_pixels(x, y, dpi);
    }
    position
}

fn points_to_pixels(x: f32, y: f32, dpi: u32) -> (i32, i32) {
    let scale = dpi.max(1) as f32 / 96.0;
    ((x * scale).round() as i32, (y * scale).round() as i32)
}

fn system_dpi() -> u32 {
    unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() }.max(96)
}

/// 宿主线程里共享的一份窗口登记（测试 / 调试用）。
#[cfg(test)]
fn event_sink() -> (
    ScriptWindowEvents,
    std::sync::Arc<std::sync::Mutex<Vec<ScriptWindowEvent>>>,
) {
    let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = received.clone();
    (
        std::sync::Arc::new(move |event| {
            if let Ok(mut received) = sink.lock() {
                received.push(event);
            }
        }),
        received,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str) -> WindowSpec {
        WindowSpec {
            name: name.to_owned(),
            width: 480.0,
            height: 320.0,
            interactive: true,
            shadow: true,
            background: true,
        }
    }

    #[test]
    fn placeholder_layout_uses_the_script_window_size_and_title() {
        let layout = placeholder_layout(&spec("记事本")).expect("占位布局");
        let options = layout.window();
        assert_eq!(options.title, "记事本");
        assert_eq!(options.size, (480.0, 320.0));
        assert_eq!(options.caption_height, Some(36.0));
        assert!(options.allow_resize);
    }

    #[test]
    fn document_window_keeps_shadow_and_size() {
        let mut spec = spec("旧内容");
        spec.shadow = false;
        let options = document_options(&spec, Some((120, 80)));
        assert_eq!(options.size, (480.0, 320.0));
        assert_eq!(options.minimum_width, Some(480.0));
        assert_eq!(options.position, Some((120, 80)));
        assert!(!options.shadow);
    }

    #[test]
    fn physical_position_scales_points_by_dpi() {
        // 96 DPI 下点与像素 1:1；高 DPI 环境由 dpi_near 修正。
        let (x, y) = points_to_pixels(120.0, 80.0, 96);
        assert_eq!((x, y), (120, 80));
        let (x, y) = points_to_pixels(120.0, 80.0, 192);
        assert_eq!((x, y), (240, 160));
    }

    #[test]
    fn closing_a_pending_window_emits_once() {
        let (events, received) = event_sink();
        let host = AppHost;
        let mut table = ScriptWindowTable::new();
        let mut open = HashMap::new();
        apply_request(
            &host,
            &events,
            &mut table,
            &mut open,
            WindowRequest::Create(5, spec("未显示")),
        );
        apply_request(
            &host,
            &events,
            &mut table,
            &mut open,
            WindowRequest::Close(5),
        );
        let received = received.lock().expect("事件队列");
        assert_eq!(received.len(), 1);
        assert!(matches!(received[0].action, WindowAction::Closed));
        assert_eq!(received[0].window, 5);
    }

    /// 真机验证：宿主线程能建出 CloudUI 窗口，标题栏关闭能回到 `Closed`。
    ///
    /// 需要交互桌面，CI 不跑；手工执行：
    /// `cargo test -p cloudime-windows-server --lib -- --ignored script_host_opens`
    #[test]
    #[ignore = "需要交互桌面"]
    fn script_host_opens_and_closes_a_real_window() {
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};
        use windows::core::{HSTRING, w};

        let (events, received) = event_sink();
        let host = ScriptHostHandle::spawn(events, Box::new(crate::dispatch::NoopScriptWindowSink))
            .expect("宿主线程");
        host.script_window(WindowRequest::Create(1, spec("宿主验证")));
        host.script_window(WindowRequest::Show(1, Some((240.0, 160.0))));

        let title = HSTRING::from("宿主验证");
        let mut hwnd = None;
        for _ in 0..30 {
            let found = unsafe { FindWindowW(w!("CloudUIAppWindow"), &title) }.unwrap_or_default();
            if !found.is_invalid() {
                hwnd = Some(found);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let hwnd = hwnd.expect("CloudUI 窗口没出现");
        unsafe {
            let _ = PostMessageW(
                Some(hwnd),
                WM_CLOSE,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
        let mut closed = false;
        for _ in 0..30 {
            if received
                .lock()
                .expect("事件队列")
                .iter()
                .any(|event| matches!(event.action, WindowAction::Closed))
            {
                closed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(closed, "关窗后没有收到 Closed 事件");
    }
}
