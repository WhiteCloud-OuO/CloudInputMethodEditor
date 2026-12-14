//! 脚本窗口的 Cloud UI 宿主线程。
//!
//! 脚本的 `cloudime.window.*` 请求在工人线程产出，经 [`ScriptHostHandle`] 投到这条
//! 专用线程；线程里跑 `cloud_ui::run_host` 的消息循环，用 `AppHost::open_window`
//! 建窗口。候选窗 / 状态条仍留在 Server 原来的 UI 线程。
//!
//! **当前支持边界**：独立 / 辅助窗口生命周期、AppLayout 布局与数据绑定、文本与列表状态、
//! 控件事件回写、同步消息 / 文本输入对话框。旧 v1 输入（元素表 `set_content`）只保证基本显示；
//! 尚未迁到 CloudUI 宿主的旧请求（`create_dialog`、`set_modal`、`update_content`、区域编辑、
//! 旧 `text_list` 刷新、按钮 / 选区底色等）在下方按项显式记警告并忽略，不再静默丢弃。

mod model;

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;

use cloud_ui::{
    AppEvent, AppHost, AppLayout, Application, Context, DialogStyle as CloudDialogStyle, HostWake,
    LayoutEvent, MessageDialog, TextInputDialog, Theme, View, WindowId as HostWindowId,
    WindowOptions, format_date_iso, run_host,
};
use cloud_ui_render::{Document, Shadow};
use cloudime_script::{
    LayoutSpec, MessageDialogRequest, ScriptWindowEvent, ScriptWindowEvents,
    TextInputDialogRequest, WindowAction, WindowId, WindowRequest, WindowSpec,
};
use serde_json::json;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_LWIN, VK_MENU, VK_RWIN};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

use self::model::{ClosePlan, CreatePlan, ScriptWindowTable, ShowPlan};
use crate::dispatch::ScriptWindowSink;
use crate::ui::{dpi_near, work_area_near};

/// 交给脚本窗口宿主线程的一条命令。
enum HostCommand {
    Request(Box<WindowRequest>),
    MessageDialog {
        owner: WindowId,
        request: MessageDialogRequest,
        reply: Sender<u8>,
    },
    TextInputDialog {
        owner: WindowId,
        request: TextInputDialogRequest,
        reply: Sender<String>,
    },
    Shutdown,
}

/// 窗口建出来之后，脚本再换布局 / 数据 / 内容时投给这块窗口的更新。
enum WindowUpdate {
    Layout(LayoutSpec),
    Data(serde_json::Value),
    Document(Document),
    Scroll {
        name: String,
        offset: f32,
    },
    Text {
        name: String,
        text: String,
    },
    ListItems {
        name: String,
        items: Vec<String>,
    },
    ListSelected {
        name: String,
        index: Option<usize>,
    },
    FocusText(String),
    SelectAll {
        name: String,
        select: bool,
    },
    Replace {
        name: String,
        find: String,
        text: String,
    },
    MessageDialog {
        request: MessageDialogRequest,
        reply: Sender<u8>,
    },
    TextInputDialog {
        request: TextInputDialogRequest,
        reply: Sender<String>,
    },
}

/// 宿主线程记的一块已打开窗口：CloudUI 句柄 + 往窗口应用投更新的发送端。
struct OpenWindow {
    window: HostWindowId,
    updates: Sender<WindowUpdate>,
}

impl OpenWindow {
    fn send(&self, update: WindowUpdate) {
        if self.updates.send(update).is_ok() {
            self.window.request_redraw();
        }
    }
}

/// 脚本窗口宿主线程的句柄；实现 [`ScriptWindowSink`]，由 Router 持有。
pub struct ScriptHostHandle {
    sender: Sender<HostCommand>,
    wake: HostWake,
}

impl ScriptHostHandle {
    /// 起宿主线程。
    pub fn spawn(events: ScriptWindowEvents) -> Option<Self> {
        let (sender, receiver) = mpsc::channel::<HostCommand>();
        let (ready_tx, ready_rx) = mpsc::channel::<Option<HostWake>>();
        let fallback = ready_tx.clone();
        thread::Builder::new()
            .name("cloudime-script-host".to_owned())
            .spawn(move || {
                let mut table = ScriptWindowTable::new();
                let mut open = HashMap::<WindowId, OpenWindow>::new();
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
        Some(Self { sender, wake })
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
        let (reply, receiver) = mpsc::channel();
        self.post(HostCommand::MessageDialog {
            owner: request.owner,
            request: request.clone(),
            reply,
        });
        receiver.recv().unwrap_or(0)
    }

    fn text_input_dialog(&self, request: &TextInputDialogRequest) -> String {
        let (reply, receiver) = mpsc::channel();
        self.post(HostCommand::TextInputDialog {
            owner: request.owner,
            request: request.clone(),
            reply,
        });
        receiver
            .recv()
            .unwrap_or_else(|_| request.default_text.clone())
    }
}

/// 宿主线程每次被唤醒：先回收已经被用户关掉的窗口，再按顺序执行命令。
fn host_tick(
    host: &AppHost,
    receiver: &Receiver<HostCommand>,
    events: &ScriptWindowEvents,
    table: &mut ScriptWindowTable,
    open: &mut HashMap<WindowId, OpenWindow>,
) {
    let closed = open
        .iter()
        .filter(|(_, entry)| !entry.window.is_open())
        .map(|(id, _)| *id)
        .collect::<Vec<_>>();
    for id in closed {
        open.remove(&id);
        close_dependents(table, open, events, id);
        table.closed(id);
    }

    loop {
        match receiver.try_recv() {
            Ok(HostCommand::Request(request)) => {
                apply_request(host, events, table, open, *request);
            }
            Ok(HostCommand::MessageDialog {
                owner,
                request,
                reply,
            }) => {
                if let Some(window) = open.get(&owner) {
                    window.send(WindowUpdate::MessageDialog { request, reply });
                } else {
                    let _ = reply.send(0);
                }
            }
            Ok(HostCommand::TextInputDialog {
                owner,
                request,
                reply,
            }) => {
                let fallback = request.default_text.clone();
                if let Some(window) = open.get(&owner) {
                    window.send(WindowUpdate::TextInputDialog { request, reply });
                } else {
                    let _ = reply.send(fallback);
                }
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

/// 宿主关闭时，把它名下的辅助窗口一起关掉。
fn close_dependents(
    table: &mut ScriptWindowTable,
    open: &mut HashMap<WindowId, OpenWindow>,
    events: &ScriptWindowEvents,
    owner: WindowId,
) {
    for id in table.dependents(owner) {
        let Some(closing) = table.take_close(id) else {
            continue;
        };
        match closing.plan {
            ClosePlan::Close => {
                if let Some(window) = open.remove(&id) {
                    window.window.close();
                } else {
                    emit(events, closed_event(id, &closing.name));
                }
            }
            ClosePlan::Drop => emit(events, closed_event(id, &closing.name)),
        }
    }
}

fn apply_request(
    host: &AppHost,
    events: &ScriptWindowEvents,
    table: &mut ScriptWindowTable,
    open: &mut HashMap<WindowId, OpenWindow>,
    request: WindowRequest,
) {
    match request {
        WindowRequest::Create(id, spec) => {
            if !table.create(id, spec.clone()) {
                tracing::warn!(id, name = %spec.name, "脚本窗口：编号重复，忽略这次创建");
            }
        }
        WindowRequest::CreateAuxiliary(id, spec) => {
            let owner = spec.owner;
            if !table.create_auxiliary(id, spec.clone()) {
                tracing::warn!(
                    id,
                    owner,
                    name = %spec.name,
                    "脚本辅助窗口：编号重复或宿主不存在"
                );
            }
        }
        WindowRequest::SetContent(id, document) => {
            if !table.set_content(id, document.clone()) {
                tracing::warn!(id, "脚本窗口：换内容时找不到这块窗口");
            } else if let Some(window) = open.get(&id) {
                window.send(WindowUpdate::Document(document));
            }
        }
        WindowRequest::LoadLayout(id, layout) => {
            if !table.set_layout(id, layout.clone()) {
                tracing::warn!(id, "脚本窗口：换布局时找不到这块窗口");
            } else if let Some(window) = open.get(&id) {
                window.send(WindowUpdate::Layout(layout));
            }
        }
        WindowRequest::SetData(id, data) => {
            if !table.set_data(id, data.clone()) {
                tracing::warn!(id, "脚本窗口：换数据时找不到 AppLayout 窗口");
            } else if let Some(window) = open.get(&id) {
                window.send(WindowUpdate::Data(data));
            }
        }
        WindowRequest::SetScroll { id, name, offset } => {
            if let Some(window) = open.get(&id) {
                window.send(WindowUpdate::Scroll { name, offset });
            } else {
                tracing::debug!(id, control = name, "脚本窗口还没显示，忽略滚动请求");
            }
        }
        WindowRequest::SetListItems { id, name, items } => {
            if !table.set_list_items(id, name.clone(), items.clone()) {
                tracing::warn!(id, control = name, "脚本窗口：换列表时找不到这块窗口");
            } else if let Some(window) = open.get(&id) {
                window.send(WindowUpdate::ListItems { name, items });
            }
        }
        WindowRequest::SetText { id, name, text } => {
            if !table.set_text(id, name.clone(), text.clone()) {
                tracing::warn!(id, control = name, "脚本窗口：设文本时找不到这块窗口");
            } else if let Some(window) = open.get(&id) {
                window.send(WindowUpdate::Text { name, text });
            }
        }
        WindowRequest::ClearText { id, name } => {
            if !table.set_text(id, name.clone(), String::new()) {
                tracing::warn!(id, control = name, "脚本窗口：清文本时找不到这块窗口");
            } else if let Some(window) = open.get(&id) {
                window.send(WindowUpdate::Text {
                    name,
                    text: String::new(),
                });
            }
        }
        WindowRequest::FocusText { id, name } => {
            if let Some(window) = open.get(&id) {
                window.send(WindowUpdate::FocusText(name));
            }
        }
        WindowRequest::SelectAll { id, name, select } => {
            if let Some(window) = open.get(&id) {
                window.send(WindowUpdate::SelectAll { name, select });
            }
        }
        WindowRequest::ReplaceText {
            id,
            name,
            find,
            text,
        } => {
            if let Some(window) = open.get(&id) {
                window.send(WindowUpdate::Replace { name, find, text });
            }
        }
        WindowRequest::ListBoxSelect {
            id,
            name,
            index,
            offset: _,
        } => {
            if let Some(window) = open.get(&id) {
                window.send(WindowUpdate::ListSelected {
                    name,
                    index: (index >= 0).then_some(index as usize),
                });
            }
        }
        WindowRequest::ListBoxScrollTo {
            id, name, index, ..
        } => {
            tracing::warn!(
                id,
                control = name,
                index,
                "脚本窗口：AppLayout list_box 按行滚动尚未支持（list_box:scroll_to 已忽略）"
            );
        }
        WindowRequest::Show(id, position) => match table.show(id) {
            ShowPlan::Create(plan) => {
                let name = plan.spec.name.clone();
                let physical = position.map(physical_position).or_else(|| {
                    plan.owner
                        .and_then(|owner| open.get(&owner))
                        .and_then(|owner| aux_position(owner, plan.gap, &plan.spec))
                });
                let Some((options, app, updates)) =
                    build_window(id, *plan, physical, events.clone())
                else {
                    return;
                };
                let Some(host_id) = host.open_window(options, app) else {
                    tracing::warn!(id, name = %name, "脚本窗口：CloudUI 建窗口失败");
                    table.closed(id);
                    return;
                };
                table.mark_open(id);
                open.insert(
                    id,
                    OpenWindow {
                        window: host_id,
                        updates,
                    },
                );
                tracing::info!(id, name = %name, "脚本独立窗口已由 CloudUI 宿主建出");
            }
            ShowPlan::Show => {
                if let Some(window) = open.get(&id) {
                    window.window.show(position.map(physical_position));
                }
            }
            ShowPlan::Missing => tracing::warn!(id, "脚本窗口：显示时找不到这块窗口"),
        },
        WindowRequest::Hide(id) => {
            if table.hide(id)
                && let Some(window) = open.get(&id)
            {
                window.window.hide();
            }
        }
        WindowRequest::Close(id) => match table.take_close(id) {
            Some(closing) => {
                close_dependents(table, open, events, id);
                match closing.plan {
                    ClosePlan::Close => {
                        if let Some(window) = open.remove(&id) {
                            window.window.close();
                        } else {
                            emit(events, closed_event(id, &closing.name));
                        }
                    }
                    ClosePlan::Drop => emit(events, closed_event(id, &closing.name)),
                }
            }
            None => tracing::warn!(id, "脚本窗口：关闭时找不到这块窗口"),
        },
        WindowRequest::Focus(id, focus) => {
            if focus {
                if let Some(window) = open.get(&id) {
                    window.window.focus();
                }
            } else {
                tracing::warn!(
                    id,
                    "脚本窗口：CloudUI 宿主不支持主动失焦（focus(false) 已忽略）"
                );
            }
        }
        WindowRequest::CreateDialog(id, _) => {
            tracing::warn!(
                id,
                "脚本窗口：create_dialog 资产对话框尚未迁到 CloudUI 宿主（已忽略；请用 message_dialog / text_input_dialog）"
            );
        }
        WindowRequest::SetListWindow { id, name, .. } => {
            tracing::warn!(
                id,
                control = name,
                "脚本窗口：旧 list_box 虚拟行窗口请求已随 v2 页面树退役（已忽略）"
            );
        }
        WindowRequest::SetModal(id, modal) => {
            tracing::warn!(
                id,
                modal,
                "脚本窗口：辅助窗口模态 set_modal 尚未迁到 CloudUI 宿主（已忽略）"
            );
        }
        WindowRequest::EditRegion {
            id, name, combine, ..
        } => {
            tracing::warn!(
                id,
                control = name,
                combine,
                "脚本窗口：旧 v1 区域编辑（combine_region / prune_region）尚未迁到 CloudUI 宿主（已忽略）"
            );
        }
        WindowRequest::UpdateContent { id, name, .. } => {
            tracing::warn!(
                id,
                control = name,
                "脚本窗口：旧 v1 update_content 尚未迁到 CloudUI 宿主（已忽略；请用 AppLayout 数据绑定 + set_data）"
            );
        }
        WindowRequest::SetTextList { id, name, .. } => {
            tracing::warn!(
                id,
                control = name,
                "脚本窗口：旧 v1 text_list 刷新尚未迁到 CloudUI 宿主（已忽略；请用 AppLayout list_box）"
            );
        }
        WindowRequest::SetButtonBackground { id, name, .. } => {
            tracing::warn!(
                id,
                control = name,
                "脚本窗口：旧 v1 set_button_background 尚未迁到 CloudUI 宿主（已忽略）"
            );
        }
        WindowRequest::SetSelectionBackground { id, name, .. } => {
            tracing::warn!(
                id,
                control = name,
                "脚本窗口：旧 v1 set_selection_background 尚未迁到 CloudUI 宿主（已忽略）"
            );
        }
    }
}

/// 按脚本给的布局 / 尺寸 / 内容建窗口选项与窗口应用。
fn build_window(
    id: WindowId,
    plan: CreatePlan,
    position: Option<(i32, i32)>,
    events: ScriptWindowEvents,
) -> Option<(WindowOptions, ScriptWindowApp, Sender<WindowUpdate>)> {
    let CreatePlan {
        spec,
        layout,
        document,
        texts,
        list_items,
        owner,
        gap: _,
    } = plan;
    let spec = &spec;
    let auxiliary = owner.is_some();
    let data;
    let mut app_layout;
    let mut options;
    match layout {
        Some(source) => {
            data = source.data.clone();
            match AppLayout::load(&source.path) {
                Ok(loaded) => {
                    options = app_layout_options(&loaded, spec, position);
                    app_layout = Some(loaded);
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        path = %source.path.display(),
                        name = %spec.name,
                        "脚本窗口：读取 AppLayout 失败，先显示占位页"
                    );
                    let placeholder = if auxiliary {
                        auxiliary_placeholder(spec)?
                    } else {
                        placeholder_layout(spec)?
                    };
                    options = app_layout_options(&placeholder, spec, position);
                    app_layout = Some(placeholder);
                }
            }
        }
        None if document.is_some() => {
            data = serde_json::Value::Null;
            app_layout = None;
            options = document_options(spec, position);
        }
        None => {
            data = serde_json::Value::Null;
            let placeholder = if auxiliary {
                auxiliary_placeholder(spec)?
            } else {
                placeholder_layout(spec)?
            };
            options = app_layout_options(&placeholder, spec, position);
            app_layout = Some(placeholder);
        }
    }
    if auxiliary {
        options.top_most = true;
        options.movable = false;
        options.allow_resize = false;
        options.caption_height = None;
        options.show_close = false;
        options.show_maximize = false;
        options.show_minimize = false;
        options.no_activate = !spec.interactive;
        options.shadow = spec.shadow;
        options.position = position;
    }
    if let Some(layout) = &mut app_layout {
        for (name, text) in texts {
            layout.set_text(&name, &text);
        }
        for (name, items) in list_items {
            layout.set_list_items(&name, items);
        }
    }
    let (updates, receiver) = mpsc::channel();
    let app = ScriptWindowApp {
        id,
        name: spec.name.clone(),
        layout: app_layout,
        document,
        data,
        updates: receiver,
        pointer: None,
        events,
        closed: false,
    };
    Some((options, app, updates))
}

/// AppLayout 的窗口选项；脚本侧的 `shadow` / `interactive` / 显示位置仍生效。
fn app_layout_options(
    layout: &AppLayout,
    spec: &WindowSpec,
    position: Option<(i32, i32)>,
) -> WindowOptions {
    let mut options = layout.window();
    options.size = (spec.width.max(1.0), spec.height.max(1.0));
    if options.title.is_empty() || options.title == "CloudUI" {
        options.title = spec.name.clone();
    }
    options.shadow = spec.shadow;
    options.no_activate = !spec.interactive;
    options.position = position;
    options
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
                { "type": "label", "text": spec.name, "style": "muted" },
                {
                    "type": "text_block",
                    "text": "脚本窗口宿主已就绪；AppLayout 内容还没有加载。",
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

/// 辅助窗口没有内容时给一块无标题栏的空面板。
fn auxiliary_placeholder(spec: &WindowSpec) -> Option<AppLayout> {
    let value = json!({
        "version": 2,
        "window": {
            "title": spec.name,
            "size": [spec.width.max(1.0), spec.height.max(1.0)],
            "title_bar": false,
            "corner_radius": 8,
            "show_close": false,
            "show_maximize": false,
            "show_minimize": false,
            "allow_resize": false
        },
        "page": {
            "layout": { "direction": "column", "padding": 8 },
            "children": []
        }
    });
    match AppLayout::parse(&value.to_string()) {
        Ok(layout) => Some(layout),
        Err(error) => {
            tracing::warn!(%error, name = %spec.name, "脚本辅助窗口：生成占位 AppLayout 失败");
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
    data: serde_json::Value,
    updates: Receiver<WindowUpdate>,
    pointer: Option<(f32, f32)>,
    events: ScriptWindowEvents,
    closed: bool,
}

impl ScriptWindowApp {
    /// 应用窗口建出来之后脚本又换布局 / 数据 / 内容：在宿主线程上落地。
    fn apply_updates(&mut self) {
        while let Ok(update) = self.updates.try_recv() {
            match update {
                WindowUpdate::Layout(spec) => match AppLayout::load(&spec.path) {
                    Ok(layout) => {
                        self.layout = Some(layout);
                        self.document = None;
                        self.data = spec.data;
                    }
                    Err(error) => tracing::warn!(
                        %error,
                        path = %spec.path.display(),
                        id = self.id,
                        "脚本窗口：重载 AppLayout 失败，保留原界面"
                    ),
                },
                WindowUpdate::Data(data) => {
                    if let Some(layout) = &mut self.layout {
                        layout.clear_list_overrides();
                    }
                    self.data = data;
                }
                WindowUpdate::Document(document) => {
                    self.document = Some(document);
                    self.layout = None;
                }
                WindowUpdate::Scroll { name, offset } => {
                    if let Some(layout) = &mut self.layout
                        && !layout.set_scroll_offset(&name, offset)
                    {
                        tracing::debug!(id = self.id, control = name, "脚本窗口：滚动目标不存在");
                    }
                }
                WindowUpdate::Text { name, text } => {
                    if let Some(layout) = &mut self.layout
                        && !layout.set_text(&name, &text)
                    {
                        tracing::debug!(id = self.id, control = name, "脚本窗口：设文本失败");
                    }
                }
                WindowUpdate::ListItems { name, items } => {
                    if let Some(layout) = &mut self.layout
                        && !layout.set_list_items(&name, items)
                    {
                        tracing::debug!(id = self.id, control = name, "脚本窗口：列表不存在");
                    }
                }
                WindowUpdate::ListSelected { name, index } => {
                    if let Some(layout) = &mut self.layout
                        && !layout.set_list_selected(&name, index)
                    {
                        tracing::debug!(id = self.id, control = name, "脚本窗口：列表选中失败");
                    }
                }
                WindowUpdate::FocusText(name) => {
                    if let Some(layout) = &mut self.layout
                        && !layout.focus(&name)
                    {
                        tracing::debug!(id = self.id, control = name, "脚本窗口：聚焦控件失败");
                    }
                }
                WindowUpdate::SelectAll { name, select } => {
                    if let Some(layout) = &mut self.layout {
                        let applied = if select {
                            layout.select_all_text(&name)
                        } else {
                            layout.clear_text_selection(&name)
                        };
                        if !applied {
                            tracing::debug!(
                                id = self.id,
                                control = name,
                                select,
                                "脚本窗口：设置文本选区失败"
                            );
                        }
                    }
                }
                WindowUpdate::Replace { name, find, text } => {
                    if let Some(layout) = &mut self.layout {
                        if let Some(current) = layout.text(&name) {
                            let next = current.replace(&find, &text);
                            if next != current && !layout.set_text(&name, &next) {
                                tracing::debug!(
                                    id = self.id,
                                    control = name,
                                    "脚本窗口：替换文本失败"
                                );
                            }
                        } else {
                            tracing::debug!(
                                id = self.id,
                                control = name,
                                "脚本窗口：替换时找不到控件"
                            );
                        }
                    }
                }
                WindowUpdate::MessageDialog { request, reply } => {
                    let result = show_message_dialog(&request);
                    let _ = reply.send(result);
                }
                WindowUpdate::TextInputDialog { request, reply } => {
                    let result = show_text_input_dialog(&request);
                    let _ = reply.send(result);
                }
            }
        }
    }

    /// 以控件名 + 动作拼一条 Lua `window` 事件；`handler_keys` 是 `events` 表里可能写的键。
    fn control_event(
        &self,
        layout: &AppLayout,
        control: &str,
        action: WindowAction,
        handler_keys: &[&str],
    ) -> ScriptWindowEvent {
        let mut event = window_event(self.id, &self.name, action);
        if let Some((x, y)) = self.pointer {
            event.x = x;
            event.y = y;
        }
        event.region = Some(control.to_owned());
        event.control = Some(control.to_owned());
        event.handler = handler_keys
            .iter()
            .find_map(|key| layout.handler(control, key));
        event
    }
}

impl Application for ScriptWindowApp {
    fn update(&mut self, ctx: &mut Context) {
        self.apply_updates();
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
                AppEvent::Key { vk, pressed: true } => {
                    let Some(layout) = &self.layout else {
                        continue;
                    };
                    let Some(control) = layout.focused_text().map(str::to_owned) else {
                        continue;
                    };
                    let mut event = self.control_event(
                        layout,
                        &control,
                        WindowAction::KeyPressed,
                        &["key_pressed", "on_key_pressed"],
                    );
                    event.key = Some(*vk);
                    event.modifier = Some(modifier_bits(ctx));
                    emit(&self.events, event);
                }
                _ => {}
            }
        }
        for event in layout_events {
            let Some(layout) = &self.layout else {
                break;
            };
            match event {
                LayoutEvent::ButtonClicked { name } => {
                    if name == "close" {
                        ctx.close();
                    }
                    let event = self.control_event(
                        layout,
                        &name,
                        WindowAction::Clicked,
                        &["clicked", "mouse_clicked", "click"],
                    );
                    emit(&self.events, event);
                }
                LayoutEvent::TextChanged { name, text } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::TextChanged,
                        &["text_changed"],
                    );
                    event.text = Some(text);
                    emit(&self.events, event);
                }
                LayoutEvent::TextFocusChanged { name, focused } => {
                    let (action, keys) = if focused {
                        (WindowAction::Focused, &["focused", "focus"][..])
                    } else {
                        (WindowAction::Unfocused, &["unfocused", "blur"][..])
                    };
                    let event = self.control_event(layout, &name, action, keys);
                    emit(&self.events, event);
                }
                LayoutEvent::FocusChanged { name, focused } => {
                    let (action, keys) = if focused {
                        (WindowAction::Focused, &["focused", "focus"][..])
                    } else {
                        (WindowAction::Unfocused, &["unfocused", "blur"][..])
                    };
                    let event = self.control_event(layout, &name, action, keys);
                    emit(&self.events, event);
                }
                LayoutEvent::ListSelected { name, index } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::SelectedIndexChanged,
                        &["selected_index_changed"],
                    );
                    event.index = i32::try_from(index).ok();
                    emit(&self.events, event);
                }
                LayoutEvent::ListSelectionChanged { name, selected } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::SelectedIndexChanged,
                        &["selected_index_changed"],
                    );
                    event.index = selected
                        .first()
                        .and_then(|index| i32::try_from(*index).ok());
                    emit(&self.events, event);
                }
                LayoutEvent::ButtonSlideRailSelectedIndexChanged {
                    name,
                    selected_index,
                } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::ValueChanged,
                        &["value_changed"],
                    );
                    event.value = Some(u64::from(selected_index));
                    emit(&self.events, event);
                }
                LayoutEvent::ComboChanged { name, index } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::ValueChanged,
                        &["value_changed"],
                    );
                    event.index = i32::try_from(index).ok();
                    emit(&self.events, event);
                }
                LayoutEvent::ComboTextChanged { name, text } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::TextChanged,
                        &["text_changed"],
                    );
                    event.text = Some(text);
                    emit(&self.events, event);
                }
                LayoutEvent::CheckBoxChanged { name, value } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::ValueChanged,
                        &["value_changed"],
                    );
                    event.value = Some(u64::from(value));
                    emit(&self.events, event);
                }
                LayoutEvent::SwitchChanged { name, value } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::ValueChanged,
                        &["value_changed"],
                    );
                    event.value = Some(u64::from(value));
                    emit(&self.events, event);
                }
                LayoutEvent::RadioButtonChanged {
                    name,
                    group: _,
                    index,
                    value,
                } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::ValueChanged,
                        &["value_changed"],
                    );
                    event.index = i32::try_from(index).ok();
                    event.value = Some(u64::from(value));
                    emit(&self.events, event);
                }
                LayoutEvent::NumericSlideRailChanged { name, value } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::ValueChanged,
                        &["value_changed"],
                    );
                    event.value = Some(value as u64);
                    emit(&self.events, event);
                }
                LayoutEvent::ControlStep { name, delta } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::ValueChanged,
                        &["value_changed"],
                    );
                    event.value = Some(delta as u64);
                    emit(&self.events, event);
                }
                LayoutEvent::CalendarChanged { name, date } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::ValueChanged,
                        &["value_changed"],
                    );
                    event.date = Some(format_date_iso(&date));
                    emit(&self.events, event);
                }
                LayoutEvent::ColorChanged { name, color } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::ValueChanged,
                        &["value_changed"],
                    );
                    event.color = Some(color.hex(true));
                    emit(&self.events, event);
                }
                LayoutEvent::FontChanged { name, selection } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::ValueChanged,
                        &["value_changed"],
                    );
                    event.font = Some(selection.summary());
                    emit(&self.events, event);
                }
                LayoutEvent::TextPreedit { .. }
                | LayoutEvent::ActivePanelChanged { .. }
                | LayoutEvent::ActivePanelLayerChanged { .. }
                | LayoutEvent::ControlActivated { .. } => {
                    tracing::debug!(
                        ?event,
                        id = self.id,
                        "脚本窗口布局事件不在支持边界内，未转发到 Lua"
                    );
                }
            }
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
            layout.build(&mut view, &theme, &self.data, ctx.is_maximized());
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

fn show_message_dialog(request: &MessageDialogRequest) -> u8 {
    let buttons = request
        .buttons
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let mut dialog = MessageDialog::new(
        request.title.clone(),
        request.text.clone(),
        request.icon.clone(),
        &buttons,
    );
    dialog.style = cloud_dialog_style(&request.style);
    dialog.show()
}

fn show_text_input_dialog(request: &TextInputDialogRequest) -> String {
    let mut dialog = TextInputDialog::new(
        request.title.clone(),
        request.text.clone(),
        request.allow_multiline,
        request.default_text.clone(),
    );
    dialog.style = cloud_dialog_style(&request.style);
    dialog.show()
}

fn cloud_dialog_style(style: &cloudime_script::DialogStyle) -> CloudDialogStyle {
    CloudDialogStyle {
        font: style.font,
        text_size: style.text_size,
        title_size: style.title_size,
        background: style.background,
        title_color: style.title_color,
        text_color: style.text_color,
        button_background: style.button_background,
        button_text_color: style.button_text_color,
        ..CloudDialogStyle::default()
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
        date: None,
        color: None,
        font: None,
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

/// 辅助窗口贴在宿主右侧；右边放不下就改到左侧，纵向夹在工作区里。
fn aux_position(owner: &OpenWindow, gap: f32, spec: &WindowSpec) -> Option<(i32, i32)> {
    let mut rect = RECT::default();
    unsafe {
        GetWindowRect(HWND(owner.window.raw() as *mut _), &mut rect).ok()?;
    }
    let dpi = dpi_near(POINT {
        x: rect.right,
        y: rect.top,
    })
    .unwrap_or_else(system_dpi);
    let gap = points_to_pixels(gap, 0.0, dpi).0;
    let (width, height) = points_to_pixels(spec.width, spec.height, dpi);
    let shadow = if spec.shadow {
        (Shadow::panel().margin() * dpi as f32 / 96.0).round() as i32
    } else {
        0
    };
    let work = work_area_near(POINT {
        x: rect.right,
        y: rect.top,
    });
    let x = if rect.right + gap + shadow + width <= work.right {
        rect.right + gap + shadow
    } else {
        rect.left - gap - shadow - width
    };
    let y = rect
        .top
        .clamp(work.top, (work.bottom - height).max(work.top));
    Some((x, y))
}

fn points_to_pixels(x: f32, y: f32, dpi: u32) -> (i32, i32) {
    let scale = dpi.max(1) as f32 / 96.0;
    ((x * scale).round() as i32, (y * scale).round() as i32)
}

/// `key` 载荷里的修饰键位：1 Shift / 2 Ctrl / 4 Alt / 8 Win。
fn modifier_bits(ctx: &Context) -> u8 {
    let mut bits = 0;
    if ctx.shift_down() {
        bits |= 1;
    }
    if ctx.ctrl_down() {
        bits |= 2;
    }
    if key_down(VK_MENU.0 as i32) {
        bits |= 4;
    }
    if key_down(VK_LWIN.0 as i32) || key_down(VK_RWIN.0 as i32) {
        bits |= 8;
    }
    bits
}

fn key_down(vk: i32) -> bool {
    unsafe { GetKeyState(vk) as u16 & 0x8000 != 0 }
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

    /// 真机验证：辅助窗口贴在宿主右侧，宿主关闭时一起关。
    #[test]
    #[ignore = "需要交互桌面"]
    fn script_host_places_and_closes_an_auxiliary_window() {
        use windows::Win32::Foundation::{HWND, RECT};
        use windows::Win32::UI::WindowsAndMessaging::{
            FindWindowW, GetWindowRect, PostMessageW, WM_CLOSE,
        };
        use windows::core::{HSTRING, w};

        let dir = std::env::temp_dir().join(format!("cloudime-aux-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("临时目录");
        let aux_layout = dir.join("panel.json");
        std::fs::write(
            &aux_layout,
            r##"{
                "version": 2,
                "window": {
                    "title": "附注窗口",
                    "size": [200, 120],
                    "title_bar": false,
                    "show_close": false,
                    "show_maximize": false,
                    "show_minimize": false,
                    "allow_resize": false
                },
                "page": {
                    "layout": { "direction": "column", "padding": 8 },
                    "children": [ { "type": "label", "text": "附注内容" } ]
                }
            }"##,
        )
        .expect("写布局");
        let parsed = AppLayout::load(&aux_layout).expect("辅助窗口布局");
        assert_eq!(parsed.window().title, "附注窗口");

        let (events, received) = event_sink();
        let host = ScriptHostHandle::spawn(events).expect("宿主线程");
        host.script_window(WindowRequest::Create(1, spec("宿主验证")));
        host.script_window(WindowRequest::Show(1, Some((260.0, 180.0))));
        host.script_window(WindowRequest::CreateAuxiliary(
            2,
            cloudime_script::AuxiliarySpec {
                name: "附注".to_owned(),
                owner: 1,
                width: Some(200.0),
                height: Some(120.0),
                gap: Some(16.0),
                interactive: true,
                shadow: true,
            },
        ));
        host.script_window(WindowRequest::LoadLayout(
            2,
            LayoutSpec {
                path: aux_layout,
                data: serde_json::Value::Null,
            },
        ));
        host.script_window(WindowRequest::Show(2, None));

        let find = |title: &str| {
            let title = HSTRING::from(title);
            for _ in 0..30 {
                let found =
                    unsafe { FindWindowW(w!("CloudUIAppWindow"), &title) }.unwrap_or_default();
                if !found.is_invalid() {
                    return Some(found);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            None
        };
        let owner = find("宿主验证").expect("宿主窗口");
        let aux = find("附注窗口").expect("辅助窗口");
        let mut owner_rect = RECT::default();
        let mut aux_rect = RECT::default();
        unsafe {
            let _ = GetWindowRect(HWND(owner.0), &mut owner_rect);
            let _ = GetWindowRect(HWND(aux.0), &mut aux_rect);
        }
        assert!(
            aux_rect.left >= owner_rect.right,
            "辅助窗口没有贴在宿主右侧：owner={owner_rect:?} aux={aux_rect:?}"
        );

        unsafe {
            let _ = PostMessageW(
                Some(owner),
                WM_CLOSE,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
        let mut aux_closed = false;
        for _ in 0..30 {
            if received
                .lock()
                .expect("事件队列")
                .iter()
                .any(|event| event.window == 2 && matches!(event.action, WindowAction::Closed))
            {
                aux_closed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(aux_closed, "宿主关闭后辅助窗口没有收到 Closed");
    }

    /// 真机观察：随包光标测试窗口的 AppLayout。
    #[test]
    #[ignore = "需要交互桌面"]
    fn script_host_shows_bundled_caret_window() {
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};
        use windows::core::{HSTRING, w};

        let layout_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .join("Scripts/test-caret-window/layouts/test-caret-window.json");
        let (events, received) = event_sink();
        let host = ScriptHostHandle::spawn(events).expect("宿主线程");
        let mut window = spec("光标窗口测试");
        window.width = 760.0;
        window.height = 640.0;
        host.script_window(WindowRequest::Create(10, window));
        host.script_window(WindowRequest::LoadLayout(
            10,
            LayoutSpec {
                path: layout_path,
                data: serde_json::Value::Null,
            },
        ));
        host.script_window(WindowRequest::Show(10, Some((200.0, 120.0))));

        let title = HSTRING::from("光标窗口测试");
        let mut hwnd = None;
        for _ in 0..30 {
            let found = unsafe { FindWindowW(w!("CloudUIAppWindow"), &title) }.unwrap_or_default();
            if !found.is_invalid() {
                hwnd = Some(found);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let hwnd = hwnd.expect("光标测试窗口没出现");
        std::thread::sleep(std::time::Duration::from_millis(2500));
        unsafe {
            let _ = PostMessageW(
                Some(hwnd),
                WM_CLOSE,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
        let _ = received;
    }

    /// 真机观察：随包记事本的 AppLayout 在 CloudUI 宿主里长什么样。
    ///
    /// 需要交互桌面，CI 不跑；手工执行：
    /// `cargo test -p cloudime-windows-server --lib -- --ignored script_host_shows_bundled_notepad`
    #[test]
    #[ignore = "需要交互桌面"]
    fn script_host_shows_bundled_notepad() {
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};
        use windows::core::{HSTRING, w};

        let layout_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .join("Scripts/notepad/layouts/notepad.json");
        let (events, received) = event_sink();
        let host = ScriptHostHandle::spawn(events).expect("宿主线程");
        let mut notepad = spec("云朵记事本");
        notepad.width = 960.0;
        notepad.height = 640.0;
        host.script_window(WindowRequest::Create(9, notepad));
        host.script_window(WindowRequest::LoadLayout(
            9,
            LayoutSpec {
                path: layout_path,
                data: serde_json::json!({
                    "rows": ["欢迎使用云朵记事本", "买牛奶"],
                    "status": "就绪"
                }),
            },
        ));
        host.script_window(WindowRequest::Show(9, Some((520.0, 160.0))));

        let title = HSTRING::from("云朵记事本");
        let mut hwnd = None;
        for _ in 0..30 {
            let found = unsafe { FindWindowW(w!("CloudUIAppWindow"), &title) }.unwrap_or_default();
            if !found.is_invalid() {
                hwnd = Some(found);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let hwnd = hwnd.expect("记事本窗口没出现");
        std::thread::sleep(std::time::Duration::from_millis(2500));
        unsafe {
            let _ = PostMessageW(
                Some(hwnd),
                WM_CLOSE,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
        let _ = received;
    }

    #[test]
    fn the_bundled_caret_window_layouts_parse() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .join("Scripts/test-caret-window/layouts");
        let main = AppLayout::load(dir.join("test-caret-window.json")).expect("光标窗口布局");
        assert_eq!(main.window().size, (760.0, 640.0));
        let list = AppLayout::load(dir.join("test-list-box.json")).expect("列表盒布局");
        assert_eq!(list.window().size, (320.0, 480.0));
    }

    #[test]
    fn the_bundled_notepad_layout_parses() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .join("Scripts/notepad/layouts/notepad.json");
        let layout = AppLayout::load(&path).expect("记事本 AppLayout");
        let options = layout.window();
        assert_eq!(options.title, "云朵记事本");
        assert_eq!(options.size, (960.0, 640.0));
        assert!(options.show_close && options.show_maximize && options.show_minimize);
    }

    #[test]
    fn layout_events_carry_control_and_handler() {
        let layout = AppLayout::parse(
            r##"{
                "version": 2,
                "window": {
                    "title": "T", "size": [320, 200],
                    "show_close": true, "show_maximize": true,
                    "show_minimize": true, "allow_resize": true
                },
                "page": {
                    "layout": { "direction": "column" },
                    "children": [
                        { "type": "text_button", "name": "save", "text": "保存",
                          "events": { "clicked": "on_save" } }
                    ]
                }
            }"##,
        )
        .expect("layout");
        let (events, _received) = event_sink();
        let (_updates, receiver) = mpsc::channel();
        let mut app = ScriptWindowApp {
            id: 3,
            name: "事件".to_owned(),
            layout: Some(layout),
            document: None,
            data: serde_json::Value::Null,
            updates: receiver,
            pointer: Some((12.0, 34.0)),
            events,
            closed: false,
        };
        let event = app.control_event(
            app.layout.as_ref().expect("布局"),
            "save",
            WindowAction::Clicked,
            &["clicked", "mouse_clicked"],
        );
        assert_eq!(event.window, 3);
        assert_eq!(event.action, WindowAction::Clicked);
        assert_eq!(event.control.as_deref(), Some("save"));
        assert_eq!(event.region.as_deref(), Some("save"));
        assert_eq!(event.handler.as_deref(), Some("on_save"));
        assert_eq!((event.x, event.y), (12.0, 34.0));
        app.closed = true;
    }

    #[test]
    fn dialogs_without_an_open_owner_return_defaults() {
        let (events, _received) = event_sink();
        let host = ScriptHostHandle::spawn(events).expect("宿主线程");
        let message = MessageDialogRequest {
            owner: 99,
            title: "T".to_owned(),
            text: "".to_owned(),
            icon: String::new(),
            buttons: vec!["确定".to_owned()],
            style: cloudime_script::DialogStyle::default(),
        };
        assert_eq!(host.message_dialog(&message), 0);
        let input = TextInputDialogRequest {
            owner: 99,
            title: "T".to_owned(),
            text: "".to_owned(),
            allow_multiline: false,
            default_text: "原值".to_owned(),
            style: cloudime_script::DialogStyle::default(),
        };
        assert_eq!(host.text_input_dialog(&input), "原值");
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
        let host = ScriptHostHandle::spawn(events).expect("宿主线程");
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

    /// 真机验证：AppLayout 文件 + `{{...}}` 数据绑定 + `set_data` 重绘。
    ///
    /// 需要交互桌面，CI 不跑；手工执行：
    /// `cargo test -p cloudime-windows-server --lib -- --ignored script_host_loads`
    #[test]
    #[ignore = "需要交互桌面"]
    fn script_host_loads_app_layout_and_updates_data() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_SPACE, VK_TAB};
        use windows::Win32::UI::WindowsAndMessaging::{
            FindWindowW, PostMessageW, WM_CHAR, WM_CLOSE, WM_KEYDOWN, WM_KEYUP,
        };
        use windows::core::{HSTRING, w};

        let dir = std::env::temp_dir().join(format!("cloudime-script-host-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("临时目录");
        let layout_path = dir.join("app.json");
        std::fs::write(
            &layout_path,
            r##"{
                "version": 2,
                "window": {
                    "title": "绑定验证",
                    "size": [520, 360],
                    "title_bar": true,
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": true
                },
                "page": {
                    "layout": { "direction": "column", "gap": 10, "padding": 16 },
                    "children": [
                        { "type": "label", "text": "{{name}}" },
                        { "type": "text_edit", "name": "title", "text": "{{title}}" },
                        {
                            "type": "list_box",
                            "name": "rows",
                            "height": 140,
                            "items": "{{rows}}"
                        },
                        {
                            "type": "text_button",
                            "name": "save",
                            "text": "保存",
                            "events": { "clicked": "on_save" }
                        }
                    ]
                }
            }"##,
        )
        .expect("写布局");

        let (events, received) = event_sink();
        let host = ScriptHostHandle::spawn(events).expect("宿主线程");
        host.script_window(WindowRequest::Create(2, spec("绑定验证")));
        host.script_window(WindowRequest::LoadLayout(
            2,
            LayoutSpec {
                path: layout_path,
                data: serde_json::json!({
                    "name": "第一帧",
                    "title": "标题一",
                    "rows": ["第一行", "第二行", "第三行"]
                }),
            },
        ));
        host.script_window(WindowRequest::Show(2, Some((240.0, 140.0))));

        let title = HSTRING::from("绑定验证");
        let mut hwnd = None;
        for _ in 0..30 {
            let found = unsafe { FindWindowW(w!("CloudUIAppWindow"), &title) }.unwrap_or_default();
            if !found.is_invalid() {
                hwnd = Some(found);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let hwnd = hwnd.expect("AppLayout 窗口没出现");

        // 人工观察用：先看第一帧，再换数据看第二帧。
        std::thread::sleep(std::time::Duration::from_millis(2000));
        host.script_window(WindowRequest::SetData(
            2,
            serde_json::json!({
                "name": "第二帧",
                "title": "标题二",
                "rows": ["新行一", "新行二"]
            }),
        ));
        std::thread::sleep(std::time::Duration::from_millis(2000));

        host.script_window(WindowRequest::SetText {
            id: 2,
            name: "title".to_owned(),
            text: "脚本写入".to_owned(),
        });
        host.script_window(WindowRequest::SetListItems {
            id: 2,
            name: "rows".to_owned(),
            items: vec![
                "脚本一".to_owned(),
                "脚本二".to_owned(),
                "脚本三".to_owned(),
            ],
        });
        host.script_window(WindowRequest::ListBoxSelect {
            id: 2,
            name: "rows".to_owned(),
            index: 1,
            offset: None,
        });
        host.script_window(WindowRequest::FocusText {
            id: 2,
            name: "title".to_owned(),
        });
        std::thread::sleep(std::time::Duration::from_millis(2000));

        unsafe {
            let _ = PostMessageW(
                Some(hwnd),
                WM_CHAR,
                windows::Win32::Foundation::WPARAM('x' as usize),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
        let mut text_event = None;
        for _ in 0..20 {
            if let Some((control, text)) = received
                .lock()
                .expect("事件队列")
                .iter()
                .find(|event| matches!(event.action, WindowAction::TextChanged))
                .map(|event| (event.control.clone(), event.text.clone()))
            {
                text_event = Some((control, text));
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }

        // 从标题编辑框按两次 Tab 到「保存」按钮，再按空格；检查事件回到宿主出口。
        for vk in [VK_TAB, VK_TAB, VK_SPACE] {
            unsafe {
                let _ = PostMessageW(
                    Some(hwnd),
                    WM_KEYDOWN,
                    windows::Win32::Foundation::WPARAM(vk.0 as usize),
                    windows::Win32::Foundation::LPARAM(0),
                );
                let _ = PostMessageW(
                    Some(hwnd),
                    WM_KEYUP,
                    windows::Win32::Foundation::WPARAM(vk.0 as usize),
                    windows::Win32::Foundation::LPARAM(0),
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        let mut clicked_handler = None;
        for _ in 0..20 {
            if let Some(handler) = received
                .lock()
                .expect("事件队列")
                .iter()
                .find(|event| matches!(event.action, WindowAction::Clicked))
                .and_then(|event| event.handler.clone())
            {
                clicked_handler = Some(handler);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }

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
        let _ = std::fs::remove_dir_all(&dir);
        assert!(closed, "关窗后没有收到 Closed 事件");
        let (control, text) = text_event.expect("没有收到 TextChanged 事件");
        assert_eq!(control.as_deref(), Some("title"));
        assert_eq!(text.as_deref(), Some("脚本写入x"));
        assert_eq!(
            clicked_handler.as_deref(),
            Some("on_save"),
            "没有收到按钮事件"
        );
    }
}
