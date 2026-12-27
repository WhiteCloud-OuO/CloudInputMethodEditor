//! 脚本窗口的 Cloud UI 宿主线程。
//!
//! 脚本的 `cloudime.window.*` 请求在工人线程产出，经 [`ScriptHostHandle`] 投到这条
//! 专用线程；线程里跑 `cloud_ui::run_host` 的消息循环，用 `AppHost::open_window`
//! 建窗口。候选窗 / 状态条仍留在 Server 原来的 UI 线程。
//!
//! 独立 / 辅助窗口生命周期、AppLayout 布局与数据绑定、文本与列表状态、控件事件回写、
//! 同步消息 / 文本输入对话框都在这里处理；旧 v1 元素表与未迁接口已从请求枚举里删除。

mod file_dialog;
mod model;

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;

use cloud_ui::{
    AppEvent, AppHost, AppLayout, Application, BasketFileData, BasketIoMode as UiBasketIoMode,
    BasketStream, Context, DialogStyle as CloudDialogStyle, HostWake, LayoutEvent, MessageDialog,
    TextInputDialog, Theme, View, WindowIcon, WindowId as HostWindowId, WindowOptions,
    format_date_iso, run_host,
};
use cloud_ui_render::{Document, Shadow};
use cloudime_script::{
    BasketData, BasketFileInfo as ScriptBasketFileInfo, BasketIoMode as LuaBasketIoMode,
    BasketMethod, BasketRequest, BasketResult, LayoutSpec, MessageDialogRequest,
    SaveFileDialogRequest, ScriptFailure, ScriptInstanceId, ScriptWindowEvent, ScriptWindowEvents,
    TextInputDialogRequest, WindowAction, WindowId, WindowRequest, WindowSpec,
};
use serde_json::json;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, VK_LWIN, VK_MENU, VK_RWIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, MB_ICONERROR, MB_OK, MB_TOPMOST, MessageBoxW,
};
use windows::core::HSTRING;

use self::model::{ClosePlan, CreatePlan, ScriptWindowTable, ShowInfo, ShowPlan};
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
    SaveFileDialog {
        request: SaveFileDialogRequest,
        reply: Sender<Result<Option<String>, String>>,
    },
    Basket {
        request: BasketRequest,
        reply: Sender<Result<BasketResult, String>>,
    },
    ScriptFailed {
        failure: ScriptFailure,
    },
    Shutdown,
}

/// 窗口建出来之后，脚本再换布局 / 数据 / 文本 / 列表时投给这块窗口的更新。
enum WindowUpdate {
    Layout(LayoutSpec),
    Data(serde_json::Value),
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
    Basket {
        request: BasketRequest,
        reply: Sender<Result<BasketResult, String>>,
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

    fn save_file_dialog(&self, request: &SaveFileDialogRequest) -> Result<Option<String>, String> {
        let (reply, receiver) = mpsc::channel();
        self.post(HostCommand::SaveFileDialog {
            request: request.clone(),
            reply,
        });
        receiver
            .recv()
            .unwrap_or_else(|_| Err("脚本窗口宿主已退出".to_owned()))
    }

    fn basket(&self, request: &BasketRequest) -> Result<BasketResult, String> {
        let (reply, receiver) = mpsc::channel();
        self.post(HostCommand::Basket {
            request: request.clone(),
            reply,
        });
        receiver
            .recv()
            .unwrap_or_else(|_| Err("脚本窗口宿主已退出".to_owned()))
    }

    fn script_failed(&self, failure: &ScriptFailure) {
        self.post(HostCommand::ScriptFailed {
            failure: failure.clone(),
        });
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
        let modal_owner = table.modal_owner(id);
        open.remove(&id);
        close_dependents(table, open, events, id);
        table.closed(id);
        if let Some(owner) = modal_owner {
            sync_owner_enabled(open, table, owner);
        }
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
            Ok(HostCommand::SaveFileDialog { request, reply }) => {
                let owner = request.owner.and_then(|owner| {
                    open.get(&owner)
                        .map(|window| HWND(window.window.raw() as *mut _))
                });
                let result = file_dialog::show_save_file(&request, owner);
                let _ = reply.send(result);
            }
            Ok(HostCommand::Basket { request, reply }) => {
                if let Some(window) = open.get(&request.window) {
                    window.send(WindowUpdate::Basket { request, reply });
                } else {
                    let _ = reply.send(Err("脚本窗口还没有打开或已经关闭".to_owned()));
                }
            }
            Ok(HostCommand::ScriptFailed { failure }) => {
                let request = script_failure_request(&failure);
                if let Some(window) = open.values().next() {
                    let (reply, _receiver) = mpsc::channel();
                    window.send(WindowUpdate::MessageDialog { request, reply });
                } else {
                    let title = HSTRING::from(request.title);
                    let text = HSTRING::from(request.text);
                    unsafe {
                        MessageBoxW(None, &text, &title, MB_OK | MB_ICONERROR | MB_TOPMOST);
                    }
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
                    emit(
                        events,
                        closed_event(id, &closing.name, closing.script_instance),
                    );
                }
            }
            ClosePlan::Drop => emit(
                events,
                closed_event(id, &closing.name, closing.script_instance),
            ),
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
        WindowRequest::ListBoxSelect { id, name, index } => {
            if let Some(window) = open.get(&id) {
                window.send(WindowUpdate::ListSelected {
                    name,
                    index: (index >= 0).then_some(index as usize),
                });
            }
        }
        WindowRequest::Show(id, position) => match table.show(id) {
            ShowPlan::Create(plan) => {
                let name = plan.spec.name.clone();
                let owner_id = plan.owner;
                let modal = plan.modal;
                let physical = if plan.center {
                    plan.owner
                        .and_then(|owner| open.get(&owner))
                        .and_then(|owner| centered_position(owner, &plan.spec))
                } else {
                    position.map(physical_position).or_else(|| {
                        plan.owner
                            .and_then(|owner| open.get(&owner))
                            .and_then(|owner| aux_position(owner, plan.gap, &plan.spec))
                    })
                };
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
                if modal && let Some(owner) = owner_id {
                    sync_owner_enabled(open, table, owner);
                }
                tracing::info!(id, name = %name, "脚本独立窗口已由 CloudUI 宿主建出");
            }
            ShowPlan::Show(info) => {
                let ShowInfo {
                    owner,
                    center,
                    modal,
                    spec,
                } = *info;
                let physical = if center {
                    owner
                        .and_then(|owner| open.get(&owner))
                        .and_then(|owner| centered_position(owner, &spec))
                } else {
                    position.map(physical_position)
                };
                if let Some(window) = open.get(&id) {
                    window.window.show(physical);
                }
                if modal && let Some(owner) = owner {
                    sync_owner_enabled(open, table, owner);
                }
            }
            ShowPlan::Missing => tracing::warn!(id, "脚本窗口：显示时找不到这块窗口"),
        },
        WindowRequest::Hide(id) => {
            if table.hide(id) {
                if let Some(window) = open.get(&id) {
                    window.window.hide();
                }
                if let Some(owner) = table.modal_owner(id) {
                    sync_owner_enabled(open, table, owner);
                }
            }
        }
        WindowRequest::Close(id) => {
            let modal_owner = table.modal_owner(id);
            match table.take_close(id) {
                Some(closing) => {
                    close_dependents(table, open, events, id);
                    match closing.plan {
                        ClosePlan::Close => {
                            if let Some(window) = open.remove(&id) {
                                window.window.close();
                            } else {
                                emit(
                                    events,
                                    closed_event(id, &closing.name, closing.script_instance),
                                );
                            }
                        }
                        ClosePlan::Drop => emit(
                            events,
                            closed_event(id, &closing.name, closing.script_instance),
                        ),
                    }
                    if let Some(owner) = modal_owner {
                        sync_owner_enabled(open, table, owner);
                    }
                }
                None => tracing::warn!(id, "脚本窗口：关闭时找不到这块窗口"),
            }
        }
        WindowRequest::Focus(id) => {
            if let Some(window) = open.get(&id) {
                window.window.focus();
            }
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
        texts,
        list_items,
        owner,
        gap: _,
        modal: _,
        center: _,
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
        // `texts` 先不写：AppLayout 的自绘编辑框要等第一次 `build` 才登记进 state，
        // 建窗前 `set_text` 一定失败；交给 ScriptWindowApp 在控件建出来后补。
        for (name, items) in list_items {
            layout.set_list_items(&name, items);
        }
    }
    let (updates, receiver) = mpsc::channel();
    let app = ScriptWindowApp {
        id,
        instance: spec.script_instance,
        name: spec.name.clone(),
        layout: app_layout,
        data,
        updates: receiver,
        pointer: None,
        events,
        closed: false,
        pending_texts: texts,
        pending_focus: None,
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
    // 脚本窗口和设置窗口共用 Server exe 内嵌图标（资源 ID 1），任务栏缩略图左上角才会显示 16px 小图标。
    options.icon = Some(WindowIcon::Resource(1));
    // 独立脚本窗口保持普通顶层窗口，不置顶：候选窗在 topmost 层，编辑文字时才不会被
    // 脚本窗口（或旧栈那种单独抬升的文本宿主）压住。只有辅助窗口在下面显式置顶。
    options.top_most = false;
    options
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

/// 一块脚本窗口的 CloudUI 应用（AppLayout）。
struct ScriptWindowApp {
    id: WindowId,
    instance: ScriptInstanceId,
    name: String,
    layout: Option<AppLayout>,
    data: serde_json::Value,
    updates: Receiver<WindowUpdate>,
    pointer: Option<(f32, f32)>,
    events: ScriptWindowEvents,
    closed: bool,
    /// 建窗前脚本已经 `set_text` 过的内容：控件还没登记，先攒到首次 `view` 建出控件后补写。
    pending_texts: HashMap<String, String>,
    /// 控件还没建出来时收到的 `FocusText`，同样等首次 `view` 建出控件后再聚焦。
    pending_focus: Option<String>,
}

impl ScriptWindowApp {
    /// 应用窗口建出来之后脚本又换布局 / 数据 / 内容：在宿主线程上落地。
    fn apply_updates(&mut self) {
        while let Ok(update) = self.updates.try_recv() {
            match update {
                WindowUpdate::Layout(spec) => match AppLayout::load(&spec.path) {
                    Ok(layout) => {
                        self.layout = Some(layout);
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
                WindowUpdate::Scroll { name, offset } => {
                    if let Some(layout) = &mut self.layout
                        && !layout.set_scroll_offset(&name, offset)
                    {
                        tracing::debug!(id = self.id, control = name, "脚本窗口：滚动目标不存在");
                    }
                }
                WindowUpdate::Text { name, text } => {
                    let applied = self
                        .layout
                        .as_mut()
                        .is_some_and(|layout| layout.set_text(&name, &text));
                    if applied {
                        self.pending_texts.remove(&name);
                    } else {
                        self.pending_texts.insert(name.clone(), text);
                        tracing::debug!(
                            id = self.id,
                            control = name,
                            "脚本窗口：控件还没建好，文本先攒着"
                        );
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
                    let applied = self
                        .layout
                        .as_mut()
                        .is_some_and(|layout| layout.focus(&name));
                    if applied {
                        self.pending_focus = None;
                    } else {
                        self.pending_focus = Some(name);
                        tracing::debug!(
                            id = self.id,
                            control = self.pending_focus.as_deref().unwrap_or(""),
                            "脚本窗口：控件还没建好，聚焦先攒着"
                        );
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
                WindowUpdate::Basket { request, reply } => {
                    let result = match &mut self.layout {
                        Some(layout) => apply_basket_request(layout, &request),
                        None => Err("脚本窗口还没有加载布局".to_owned()),
                    };
                    let _ = reply.send(result);
                }
            }
        }
    }

    /// AppLayout 的自绘编辑框在第一次 `build` 才登记进 state；把建窗前攒下的文本 / 聚焦补上。
    /// 返回是否有内容落地（需要再请求一帧重绘让焦点 / 光标同步出来）。
    fn apply_pending(&mut self) -> bool {
        let Some(layout) = &mut self.layout else {
            return false;
        };
        let mut changed = false;
        let names: Vec<String> = self.pending_texts.keys().cloned().collect();
        for name in names {
            let Some(text) = self.pending_texts.get(&name) else {
                continue;
            };
            if layout.set_text(&name, text) {
                self.pending_texts.remove(&name);
                changed = true;
            }
        }
        if let Some(name) = self.pending_focus.clone()
            && layout.focus(&name)
        {
            self.pending_focus = None;
            changed = true;
        }
        changed
    }

    /// 以控件名 + 动作拼一条 Lua `window` 事件；`handler_keys` 是 `events` 表里可能写的键。
    fn control_event(
        &self,
        layout: &AppLayout,
        control: &str,
        action: WindowAction,
        handler_keys: &[&str],
    ) -> ScriptWindowEvent {
        let mut event = window_event(self.id, &self.name, action, self.instance);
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
                AppEvent::Moved => {
                    if !ctx.is_maximized() {
                        let mut event =
                            window_event(self.id, &self.name, WindowAction::Moved, self.instance);
                        fill_window_geometry(&mut event, ctx);
                        emit(&self.events, event);
                    }
                }
                AppEvent::Resized { .. } => {
                    if !ctx.is_maximized() {
                        let (width, height) = ctx.size();
                        if width > 0.0 && height > 0.0 {
                            let mut event = window_event(
                                self.id,
                                &self.name,
                                WindowAction::Resized,
                                self.instance,
                            );
                            fill_window_geometry(&mut event, ctx);
                            emit(&self.events, event);
                        }
                    }
                }
                AppEvent::Focused(focused) => {
                    let action = if *focused {
                        WindowAction::Focus
                    } else {
                        WindowAction::Blur
                    };
                    emit(
                        &self.events,
                        window_event(self.id, &self.name, action, self.instance),
                    );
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
                LayoutEvent::BasketFilesDropped { name, files } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::FilesDropped,
                        &["files_dropped", "on_files_dropped"],
                    );
                    event.files = files
                        .into_iter()
                        .map(|file| ScriptBasketFileInfo {
                            id: file.id,
                            path: file.path,
                            name: file.name,
                        })
                        .collect();
                    emit(&self.events, event);
                }
                LayoutEvent::BasketWarning {
                    name,
                    path,
                    message,
                } => {
                    let mut event = self.control_event(
                        layout,
                        &name,
                        WindowAction::BasketWarning,
                        &["basket_warning", "warning", "on_basket_warning"],
                    );
                    event.path = Some(path.to_string_lossy().into_owned());
                    event.message = Some(message);
                    emit(&self.events, event);
                }
                LayoutEvent::TextPreedit { .. }
                | LayoutEvent::TileGridClicked { .. }
                | LayoutEvent::TileGridSecondaryClicked { .. }
                | LayoutEvent::TileGridHovered { .. }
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
        if self.layout.is_some() {
            let mut view = View::new(width, height);
            if let Some((x, y)) = self.pointer {
                view.pointer(x, y);
            }
            if let Some(layout) = &mut self.layout {
                layout.build(&mut view, &theme, &self.data, ctx.is_maximized());
            }
            // 控件刚在 `build` 里登记出来：补上建窗前攒的文本 / 聚焦。文本在同一帧就会显示，
            // 聚焦状态再请求一帧重绘即可同步光标与边框。
            if self.apply_pending() {
                ctx.request_redraw();
            }
            return view.build_with_shaper(ctx);
        }
        Document::empty(width, height)
    }
}

impl Drop for ScriptWindowApp {
    fn drop(&mut self) {
        if !self.closed {
            self.closed = true;
            emit(
                &self.events,
                closed_event(self.id, &self.name, self.instance),
            );
        }
    }
}

fn script_failure_request(failure: &ScriptFailure) -> MessageDialogRequest {
    MessageDialogRequest {
        owner: 0,
        title: "脚本运行异常".to_owned(),
        text: format!(
            "脚本「{}」运行异常，已从脚本池销毁。\n文件夹：{}\n事件：{}\n\n{}",
            failure.name, failure.id, failure.event, failure.message
        ),
        icon: "failure".to_owned(),
        buttons: vec!["确定".to_owned()],
        style: cloudime_script::DialogStyle::default(),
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

fn apply_basket_request(
    layout: &mut AppLayout,
    request: &BasketRequest,
) -> Result<BasketResult, String> {
    let name = request.name.as_str();
    let basket_missing = || format!("找不到名为「{name}」的篮子");
    match &request.method {
        BasketMethod::Files => layout
            .basket_files(name)
            .map(|files| {
                BasketResult::Files(
                    files
                        .into_iter()
                        .map(|file| ScriptBasketFileInfo {
                            id: file.id,
                            path: file.path,
                            name: file.name,
                        })
                        .collect(),
                )
            })
            .ok_or_else(basket_missing),
        BasketMethod::Picked => {
            if layout.basket(name).is_none() {
                return Err(basket_missing());
            }
            Ok(BasketResult::Picked(layout.basket_picked(name)))
        }
        BasketMethod::Discard { id, save } => layout
            .basket_discard(name, id, *save)
            .map(|_| BasketResult::Unit)
            .map_err(|error| error.to_string()),
        BasketMethod::Reload { id } => layout
            .basket_reload(name, id)
            .map(|_| BasketResult::Unit)
            .map_err(|error| error.to_string()),
        BasketMethod::Clear { save } => layout
            .basket_clear(name, *save)
            .map(|_| BasketResult::Unit)
            .map_err(|error| error.to_string()),
        BasketMethod::CloneToFile { id, path } => layout
            .basket_clone_to_file(name, id, Path::new(path))
            .map(|_| BasketResult::Unit)
            .map_err(|error| error.to_string()),
        BasketMethod::PickUp { id } => layout
            .basket_pick_up(name, id)
            .map(|_| BasketResult::Unit)
            .map_err(|error| error.to_string()),
        BasketMethod::ReadFile { mode } => {
            let data = layout
                .basket_read_file(name, ui_basket_mode(*mode))
                .map_err(|error| error.to_string())?;
            let data = match data {
                BasketFileData::Stream(stream) => BasketData::Stream(stream.into_bytes()),
                BasketFileData::Text(text) => BasketData::Text(text),
                BasketFileData::Binary(bytes) => BasketData::Binary(bytes),
            };
            Ok(BasketResult::Data(data))
        }
        BasketMethod::SaveFile { mode, data } => {
            let data = match data {
                BasketData::Stream(bytes) => {
                    BasketFileData::Stream(BasketStream::new(bytes.clone()))
                }
                BasketData::Text(text) => BasketFileData::Text(text.clone()),
                BasketData::Binary(bytes) => BasketFileData::Binary(bytes.clone()),
            };
            layout
                .basket_save_file(name, ui_basket_mode(*mode), data)
                .map(|_| BasketResult::Unit)
                .map_err(|error| error.to_string())
        }
        BasketMethod::Synchronize { id } => layout
            .basket_synchronize(name, id)
            .map(|_| BasketResult::Unit)
            .map_err(|error| error.to_string()),
    }
}

fn ui_basket_mode(mode: LuaBasketIoMode) -> UiBasketIoMode {
    match mode {
        LuaBasketIoMode::Stream => UiBasketIoMode::Stream,
        LuaBasketIoMode::Text => UiBasketIoMode::Text,
        LuaBasketIoMode::Binary => UiBasketIoMode::Binary,
    }
}

fn emit(events: &ScriptWindowEvents, event: ScriptWindowEvent) {
    events(event);
}

fn closed_event(id: WindowId, name: &str, script_instance: ScriptInstanceId) -> ScriptWindowEvent {
    window_event(id, name, WindowAction::Closed, script_instance)
}

fn window_event(
    id: WindowId,
    name: &str,
    action: WindowAction,
    script_instance: ScriptInstanceId,
) -> ScriptWindowEvent {
    ScriptWindowEvent {
        script_instance,
        window: id,
        name: name.to_owned(),
        action,
        x: 0.0,
        y: 0.0,
        window_x: None,
        window_y: None,
        width: None,
        height: None,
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
        files: Vec::new(),
        path: None,
        message: None,
        delta: None,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

/// 把当前窗口的内容区左上角（逻辑点）与尺寸写进移动 / 缩放事件。
fn fill_window_geometry(event: &mut ScriptWindowEvent, ctx: &Context) {
    let (width, height) = ctx.size();
    event.width = Some(width);
    event.height = Some(height);
    if let Some((x, y)) = ctx.position() {
        let scale = ctx.dpi().max(1) as f32 / 96.0;
        event.window_x = Some(x as f32 / scale);
        event.window_y = Some(y as f32 / scale);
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

/// 辅助窗口居中盖在宿主**内容区**正中间（每边保留同样的间隙；阴影在内容区外对称）。
fn centered_position(owner: &OpenWindow, spec: &WindowSpec) -> Option<(i32, i32)> {
    let mut rect = RECT::default();
    unsafe {
        GetWindowRect(HWND(owner.window.raw() as *mut _), &mut rect).ok()?;
    }
    let dpi = dpi_near(POINT {
        x: rect.right,
        y: rect.top,
    })
    .unwrap_or_else(system_dpi);
    let owner_margin = owner.window.shadow_margin().unwrap_or(0);
    let owner_left = rect.left + owner_margin;
    let owner_top = rect.top + owner_margin;
    let owner_width = (rect.right - rect.left - owner_margin * 2).max(1);
    let owner_height = (rect.bottom - rect.top - owner_margin * 2).max(1);
    let (width, height) = points_to_pixels(spec.width, spec.height, dpi);
    let x = owner_left + (owner_width - width) / 2;
    let y = owner_top + (owner_height - height) / 2;
    Some((x, y))
}

/// 模态辅助窗口显示 / 收起 / 关闭后，同步宿主窗口的可用状态。
fn sync_owner_enabled(
    open: &HashMap<WindowId, OpenWindow>,
    table: &ScriptWindowTable,
    owner: WindowId,
) {
    let Some(window) = open.get(&owner) else {
        return;
    };
    let enabled = !table.owner_has_visible_modal(owner);
    let hwnd = HWND(window.window.raw() as *mut _);
    unsafe {
        let _ = EnableWindow(hwnd, enabled);
    }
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
            script_instance: ScriptInstanceId::from_raw(1),
            name: name.to_owned(),
            width: 480.0,
            height: 320.0,
            interactive: true,
            shadow: true,
        }
    }

    #[test]
    fn placeholder_layout_uses_the_script_window_size_and_title() {
        let layout = placeholder_layout(&spec("示例窗口")).expect("占位布局");
        let options = layout.window();
        assert_eq!(options.title, "示例窗口");
        assert_eq!(options.size, (480.0, 320.0));
        assert_eq!(options.caption_height, Some(36.0));
        assert!(options.allow_resize);
    }

    #[test]
    fn script_windows_use_the_application_icon() {
        let layout = placeholder_layout(&spec("示例窗口")).expect("占位布局");
        let options = app_layout_options(&layout, &spec("示例窗口"), None);
        assert!(matches!(options.icon, Some(WindowIcon::Resource(1))));
    }

    #[test]
    fn independent_script_window_stays_below_the_candidate_window() {
        let layout = placeholder_layout(&spec("示例窗口")).expect("占位布局");
        let options = app_layout_options(&layout, &spec("示例窗口"), None);
        assert!(!options.top_most);
        assert!(!options.no_activate);
        let mut passive = spec("展示");
        passive.interactive = false;
        let options = app_layout_options(&layout, &passive, None);
        assert!(!options.top_most);
        assert!(options.no_activate);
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
                script_instance: ScriptInstanceId::from_raw(1),
                name: "附注".to_owned(),
                owner: 1,
                width: Some(200.0),
                height: Some(120.0),
                gap: Some(16.0),
                modal: false,
                center: false,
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
            instance: ScriptInstanceId::from_raw(1),
            name: "事件".to_owned(),
            layout: Some(layout),
            data: serde_json::Value::Null,
            updates: receiver,
            pointer: Some((12.0, 34.0)),
            events,
            closed: false,
            pending_texts: HashMap::new(),
            pending_focus: None,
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

    /// 建窗前 `win:set_text` / `win:focus_text` 的请求不能丢：AppLayout 的自绘编辑框第一次
    /// `build` 才登记进 state，控件建出来后要补写文本与聚焦。
    #[test]
    fn pending_window_text_and_focus_are_applied_after_the_first_build() {
        let mut layout = AppLayout::parse(
            r##"{
                "version": 2,
                "window": {
                    "title": "查询", "size": [320, 160],
                    "show_close": true, "show_maximize": true,
                    "show_minimize": true, "allow_resize": true
                },
                "page": {
                    "layout": { "direction": "column" },
                    "children": [
                        { "type": "text_edit", "name": "query", "text": "", "placeholder": "输入" }
                    ]
                }
            }"##,
        )
        .expect("layout");
        let mut view = View::new(320.0, 160.0);
        layout.build(
            &mut view,
            &Theme::default(),
            &serde_json::Value::Null,
            false,
        );
        assert_eq!(layout.text("query").as_deref(), Some(""));
        let (events, _received) = event_sink();
        let (_updates, receiver) = mpsc::channel();
        let mut app = ScriptWindowApp {
            id: 4,
            instance: ScriptInstanceId::from_raw(1),
            name: "查询".to_owned(),
            layout: Some(layout),
            data: serde_json::Value::Null,
            updates: receiver,
            pointer: None,
            events,
            closed: false,
            pending_texts: HashMap::from([("query".to_owned(), "云朵".to_owned())]),
            pending_focus: Some("query".to_owned()),
        };
        assert!(app.apply_pending(), "文本和聚焦都该落地");
        let layout = app.layout.as_ref().expect("布局");
        assert_eq!(layout.text("query").as_deref(), Some("云朵"));
        assert_eq!(layout.focused_text(), Some("query"));
        assert!(!app.apply_pending(), "落地后不再重复");
        app.closed = true;
    }

    #[test]
    fn basket_requests_read_write_and_synchronize() {
        let dir = std::env::temp_dir().join(format!(
            "cloudime-script-host-basket-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.txt");
        std::fs::write(&file, "hello").unwrap();
        let target = dir.join("copy.txt");
        let mut layout = AppLayout::parse(
            r##"{
                "version": 2,
                "window": {
                    "title": "篮子", "size": [260, 160],
                    "show_close": true, "show_maximize": true,
                    "show_minimize": true, "allow_resize": true
                },
                "page": {
                    "layout": { "direction": "column" },
                    "children": [
                        { "type": "basket", "name": "drop", "max_capacity": 2,
                          "events": { "files_dropped": "on_files_dropped" } }
                    ]
                }
            }"##,
        )
        .expect("layout");
        let accepted = layout
            .basket_mut("drop")
            .expect("basket")
            .drop_files(std::slice::from_ref(&file))
            .accepted;
        assert_eq!(accepted.len(), 1);
        let id = accepted[0].id.clone();

        let request = |method| BasketRequest {
            window: 1,
            name: "drop".to_owned(),
            method,
        };
        let files = apply_basket_request(&mut layout, &request(BasketMethod::Files)).unwrap();
        let BasketResult::Files(files) = files else {
            panic!("files 应返回文件列表");
        };
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].id, id);
        assert_eq!(files[0].name, "note.txt");
        assert!(matches!(
            apply_basket_request(&mut layout, &request(BasketMethod::Picked)).unwrap(),
            BasketResult::Picked(None)
        ));
        apply_basket_request(
            &mut layout,
            &request(BasketMethod::PickUp { id: id.clone() }),
        )
        .unwrap();
        assert!(matches!(
            apply_basket_request(&mut layout, &request(BasketMethod::Picked)).unwrap(),
            BasketResult::Picked(Some(ref picked)) if picked == &id
        ));
        let data = apply_basket_request(
            &mut layout,
            &request(BasketMethod::ReadFile {
                mode: LuaBasketIoMode::Text,
            }),
        )
        .unwrap();
        assert!(matches!(data, BasketResult::Data(BasketData::Text(ref text)) if text == "hello"));

        apply_basket_request(
            &mut layout,
            &request(BasketMethod::SaveFile {
                mode: LuaBasketIoMode::Text,
                data: BasketData::Text("changed".to_owned()),
            }),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "hello",
            "save_file 只改内存"
        );
        apply_basket_request(
            &mut layout,
            &request(BasketMethod::CloneToFile {
                id: id.clone(),
                path: target.to_string_lossy().into_owned(),
            }),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "changed");
        apply_basket_request(
            &mut layout,
            &request(BasketMethod::Synchronize { id: id.clone() }),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "changed");

        let missing = apply_basket_request(
            &mut layout,
            &BasketRequest {
                window: 1,
                name: "missing".to_owned(),
                method: BasketMethod::Files,
            },
        )
        .unwrap_err();
        assert!(missing.contains("missing"));

        apply_basket_request(&mut layout, &request(BasketMethod::Clear { save: true })).unwrap();
        std::fs::write(&file, "released").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn script_failure_dialog_carries_the_exception_content() {
        let failure = ScriptFailure {
            instance_id: ScriptInstanceId::from_raw(7),
            id: "demo".to_owned(),
            name: "演示脚本".to_owned(),
            event: "key".to_owned(),
            message: "boom: 细节".to_owned(),
        };
        let request = script_failure_request(&failure);
        assert_eq!(request.icon, "failure");
        assert_eq!(request.buttons, ["确定"]);
        assert!(request.text.contains("演示脚本"));
        assert!(request.text.contains("demo"));
        assert!(request.text.contains("key"));
        assert!(request.text.contains("boom: 细节"));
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
        let basket = BasketRequest {
            window: 99,
            name: "drop".to_owned(),
            method: BasketMethod::Files,
        };
        assert!(host.basket(&basket).is_err());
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

        // 关掉最后一块窗口后宿主线程不能退出：再开一块仍应能建出来。
        host.script_window(WindowRequest::Create(2, spec("重开验证")));
        host.script_window(WindowRequest::Show(2, Some((260.0, 180.0))));
        let reopen_title = HSTRING::from("重开验证");
        let mut reopened = None;
        for _ in 0..30 {
            let found =
                unsafe { FindWindowW(w!("CloudUIAppWindow"), &reopen_title) }.unwrap_or_default();
            if !found.is_invalid() {
                reopened = Some(found);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let reopened = reopened.expect("关掉窗口后宿主线程应还能重开窗口");
        unsafe {
            let _ = PostMessageW(
                Some(reopened),
                WM_CLOSE,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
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
