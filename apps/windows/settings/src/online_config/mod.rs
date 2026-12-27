//! 「管理在线配置」辅助窗口：列出 WebDAV 上的配置备份 zip，支持 WebDAV 参数、推送、拉取与同步。
//!
//! 窗口是设置窗口的模态辅助窗口（打开期间设置窗口禁用并加遮罩）；WebDAV 参数窗口与推送文件名
//! 输入窗口是它上面的模态子窗口（禁用并盖住本窗口）。所有操作结果都用消息框提示，不留状态文字。

mod dialogs;
mod operations;
mod prompt_window;
mod state;
mod webdav_config;
mod webdav_window;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cloud_ui::{
    AppEvent, AppLayout, Application, Context, Dispatcher, LayoutEvent, View, WindowIcon, WindowId,
    WindowMask,
};
// Dispatcher 在 OnlineConfig 里保存父窗口投递器（子窗口关闭事件也投到它）。
use cloud_ui_render::Document;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, SW_SHOW, SetForegroundWindow, ShowWindowAsync,
};

use self::operations::{PullSummary, PushSummary, RemoteFile, SyncDecision};
use self::webdav_config::WebDavForm;

const LAYOUT: &str = include_str!("../pages/online-config.json");
const SIZE: (f32, f32) = (840.0, 560.0);

/// 关闭时给设置窗口发的事件（标题栏关闭 / Esc / 任何关窗方式都会发）。
#[derive(Debug)]
pub(crate) struct Closed;

/// WebDAV 参数子窗口关闭时发回本窗口的用户事件。
#[derive(Debug)]
pub(crate) struct WebDavClosed;

/// 推送文件名子窗口关闭时发回本窗口的用户事件。
#[derive(Debug)]
pub(crate) struct PromptClosed;

/// 打开中的在线配置窗口；`changed` 在拉取并应用配置后置真，设置窗口关闭本窗口后刷新各页。
pub(crate) struct Session {
    pub(crate) window: WindowId,
    pub(crate) changed: Arc<AtomicBool>,
}

/// 后台线程投回 UI 线程的事件。
enum Event {
    Listed(Result<Vec<RemoteFile>, String>),
    Pushed(Result<PushSummary, String>),
    Pulled(Result<PullSummary, String>),
    SyncChecked(Result<SyncDecision, String>),
}

/// 打开「管理在线配置」辅助窗口。
pub(crate) fn open(ctx: &Context) -> Option<Session> {
    let mut layout = AppLayout::parse(LAYOUT).ok()?;
    crate::icons::register(&mut layout);
    let mut options = layout.window();
    options.icon = Some(WindowIcon::Resource(1));
    options.position = centered_on(ctx);
    options.top_most = false;
    options.use_window_animation = false;
    options.opacity = 1.0;
    let changed = Arc::new(AtomicBool::new(false));
    let app = OnlineConfig {
        layout,
        entries: Vec::new(),
        selected: None,
        pending_select: None,
        busy: false,
        loaded_once: false,
        webdav_child: None,
        prompt_child: None,
        pointer: None,
        settings_notify: ctx.dispatcher(),
        settings_hwnd: ctx.hwnd(),
        changed: Arc::clone(&changed),
    };
    ctx.open_window(options, app)
        .map(|window| Session { window, changed })
}

fn centered_on(ctx: &Context) -> Option<(i32, i32)> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(ctx.hwnd(), &mut rect) }.ok()?;
    let scale = ctx.dpi().max(96) as f32 / 96.0;
    let width = (SIZE.0 * scale).round().max(1.0) as i32;
    let height = (SIZE.1 * scale).round().max(1.0) as i32;
    Some((
        rect.left + ((rect.right - rect.left) - width) / 2,
        rect.top + ((rect.bottom - rect.top) - height) / 2,
    ))
}

struct OnlineConfig {
    layout: AppLayout,
    entries: Vec<RemoteFile>,
    selected: Option<String>,
    pending_select: Option<String>,
    busy: bool,
    loaded_once: bool,
    webdav_child: Option<webdav_window::Session>,
    prompt_child: Option<prompt_window::Session>,
    pointer: Option<(f32, f32)>,
    /// 设置窗口的投递器：本窗口析构时通知它刷新页面 / 收尾；本窗口自己的后台事件用
    /// `update` 里的 `ctx.dispatcher()`。
    settings_notify: Dispatcher,
    /// 打开前被隐藏的设置窗口句柄：本窗口销毁前一刻把它重新显示出来。
    settings_hwnd: HWND,
    changed: Arc<AtomicBool>,
}

impl OnlineConfig {
    fn child_open(&self) -> bool {
        self.webdav_child.is_some() || self.prompt_child.is_some()
    }

    fn selected_file(&self) -> Option<&RemoteFile> {
        let selected = self.selected.as_deref()?;
        self.entries.iter().find(|file| file.entry.path == selected)
    }

    fn refresh_list(&mut self, ctx: &Context) {
        if self.busy {
            return;
        }
        self.busy = true;
        let dispatcher = ctx.dispatcher();
        std::thread::spawn(move || {
            dispatcher.post(Event::Listed(operations::list_files()));
        });
    }

    fn open_webdav_child(&mut self, ctx: &Context) {
        if self.busy || self.child_open() {
            return;
        }
        let form = match webdav_config::load_form() {
            Ok(form) => form,
            Err(error) => {
                dialogs::message(
                    "WebDAV 参数",
                    &format!("现有 webdav.toml 读不懂：{error}\n请重新填写后保存。"),
                    "warning",
                    &["确定"],
                );
                WebDavForm::default()
            }
        };
        match webdav_window::open(ctx, form) {
            Some(session) => {
                self.webdav_child = Some(session);
                self.lock_parent(ctx);
            }
            None => {
                dialogs::message(
                    "管理在线配置",
                    "打不开 WebDAV 参数窗口。",
                    "failure",
                    &["确定"],
                );
            }
        }
    }

    fn open_prompt_child(&mut self, ctx: &Context) {
        if self.busy || self.child_open() {
            return;
        }
        let default_name = format!(
            "cloudime-config-{}.zip",
            jiff::Zoned::now().strftime("%Y-%m-%d-%H%M%S")
        );
        match prompt_window::open(ctx, default_name) {
            Some(session) => {
                self.prompt_child = Some(session);
                self.lock_parent(ctx);
            }
            None => {
                dialogs::message("推送配置", "打不开文件名输入窗口。", "failure", &["确定"]);
            }
        }
    }

    fn lock_parent(&self, ctx: &Context) {
        ctx.set_mask(Some(WindowMask::dim(0.35)));
        unsafe {
            let _ = EnableWindow(ctx.hwnd(), false);
        }
    }

    fn unlock_parent(&self, ctx: &Context) {
        ctx.set_mask(None);
        unsafe {
            let _ = EnableWindow(ctx.hwnd(), true);
            let _ = SetForegroundWindow(ctx.hwnd());
        }
    }

    fn poll_children(&mut self, ctx: &Context) {
        if let Some(child) = &self.webdav_child {
            if child.window.is_open() {
                return;
            }
        } else if let Some(child) = &self.prompt_child {
            if child.window.is_open() {
                return;
            }
        } else {
            return;
        }
        if let Some(child) = self.webdav_child.take() {
            let saved = child
                .result
                .lock()
                .ok()
                .and_then(|mut result| result.take())
                .unwrap_or(false);
            self.unlock_parent(ctx);
            if saved {
                dialogs::message("WebDAV 参数", "WebDAV 参数已保存。", "success", &["确定"]);
                self.refresh_list(ctx);
            }
            return;
        }
        if let Some(child) = self.prompt_child.take() {
            let filename = child
                .result
                .lock()
                .ok()
                .and_then(|mut result| result.take());
            self.unlock_parent(ctx);
            if let Some(filename) = filename {
                self.push_with_name(ctx, filename);
            }
        }
    }

    fn push_with_name(&mut self, ctx: &Context, input: String) {
        let filename = match operations::normalize_zip_filename(&input) {
            Ok(filename) => filename,
            Err(error) => {
                dialogs::message("推送配置", &error, "warning", &["确定"]);
                return;
            }
        };
        if let Err(error) = webdav_config::load_form().and_then(webdav_config::validate) {
            dialogs::message(
                "推送配置",
                &format!("WebDAV 配置有误：{error}"),
                "failure",
                &["确定"],
            );
            return;
        }
        let existing = self
            .entries
            .iter()
            .find(|file| file.filename == filename)
            .cloned();
        if let Some(existing) = &existing
            && dialogs::message(
                "推送配置",
                &format!("远端已有同名文件「{}」，是否覆盖？", existing.filename),
                "query",
                &["取消", "覆盖"],
            ) != 1
        {
            return;
        }
        self.busy = true;
        let dispatcher = ctx.dispatcher();
        let existing_entry = existing.map(|file| file.entry);
        std::thread::spawn(move || {
            let result = operations::push_new(&filename, existing_entry.as_ref());
            dispatcher.post(Event::Pushed(result));
        });
    }

    fn start_push_existing(&mut self, ctx: &Context, entry: cloudime_webdav::Entry) {
        self.busy = true;
        let dispatcher = ctx.dispatcher();
        std::thread::spawn(move || {
            let result = operations::push_existing(&entry);
            dispatcher.post(Event::Pushed(result));
        });
    }

    fn start_pull(&mut self, ctx: &Context, entry: cloudime_webdav::Entry) {
        self.busy = true;
        let dispatcher = ctx.dispatcher();
        let changed = Arc::clone(&self.changed);
        std::thread::spawn(move || {
            let result = operations::pull_remote(&entry);
            if result.is_ok() {
                changed.store(true, Ordering::Relaxed);
            }
            dispatcher.post(Event::Pulled(result));
        });
    }

    fn start_sync_check(&mut self, ctx: &Context) {
        if self.busy || self.child_open() {
            return;
        }
        let Some(file) = self.selected_file().cloned() else {
            dialogs::message(
                "同步配置",
                "请先在列表中选择一个远端配置文件。",
                "warning",
                &["确定"],
            );
            return;
        };
        self.busy = true;
        let dispatcher = ctx.dispatcher();
        std::thread::spawn(move || {
            let result = operations::sync_check(&file.entry);
            dispatcher.post(Event::SyncChecked(result));
        });
    }

    fn handle_event(&mut self, ctx: &Context, event: Event) {
        match event {
            Event::Listed(result) => {
                self.busy = false;
                match result {
                    Ok(files) => {
                        self.entries = files;
                        if let Some(pending) = self.pending_select.take()
                            && self.entries.iter().any(|file| file.entry.path == pending)
                        {
                            self.selected = Some(pending);
                        }
                        if self.selected.as_ref().is_some_and(|path| {
                            !self.entries.iter().any(|file| &file.entry.path == path)
                        }) {
                            self.selected = None;
                        }
                    }
                    Err(error) => {
                        dialogs::message("管理在线配置", &error, "failure", &["确定"]);
                    }
                }
            }
            Event::Pushed(result) => {
                self.busy = false;
                match result {
                    Ok(summary) => {
                        let mut text = format!(
                            "已推送配置「{}」：{} 个文件，{}。",
                            summary.file,
                            summary.files,
                            format_size(summary.bytes as u64)
                        );
                        if let Some(error) = &summary.state_error {
                            text.push_str(&format!("\n同步基线写入失败：{error}"));
                        }
                        dialogs::message("推送配置", &text, "success", &["确定"]);
                        self.pending_select = Some(summary.target);
                        self.refresh_list(ctx);
                    }
                    Err(error) => {
                        let conflicted = error.contains("已变化或已存在");
                        dialogs::message("推送配置", &error, "failure", &["确定"]);
                        if conflicted {
                            self.refresh_list(ctx);
                        }
                    }
                }
            }
            Event::Pulled(result) => {
                self.busy = false;
                match result {
                    Ok(summary) => {
                        let mut text = format!(
                            "已拉取配置「{}」，导入 {} 个文件。",
                            summary.file, summary.files
                        );
                        match &summary.restart_error {
                            Some(error) => {
                                text.push_str(&format!("\n但重启输入法服务失败：{error}"));
                            }
                            None => {
                                text.push_str("\n输入法服务正在重启以应用新配置。");
                            }
                        }
                        if let Some(error) = &summary.state_error {
                            text.push_str(&format!("\n同步基线写入失败：{error}"));
                        }
                        dialogs::message("拉取配置", &text, "success", &["确定"]);
                        self.refresh_list(ctx);
                    }
                    Err(error) => {
                        dialogs::message("拉取配置", &error, "failure", &["确定"]);
                    }
                }
            }
            Event::SyncChecked(result) => {
                self.busy = false;
                match result {
                    Ok(SyncDecision::None(message)) => {
                        dialogs::message("同步配置", &message, "success", &["确定"]);
                        self.refresh_list(ctx);
                    }
                    Ok(SyncDecision::Push(entry)) => self.start_push_existing(ctx, entry),
                    Ok(SyncDecision::Pull(entry)) => self.start_pull(ctx, entry),
                    Ok(SyncDecision::Conflict { entry, message }) => {
                        if dialogs::message(
                            "同步配置",
                            &format!(
                                "{message}\n\n是否用远端文件「{}」覆盖本地配置？",
                                entry.name
                            ),
                            "query",
                            &["取消", "覆盖"],
                        ) == 1
                        {
                            self.start_pull(ctx, entry);
                        } else {
                            self.refresh_list(ctx);
                        }
                    }
                    Err(error) => {
                        dialogs::message("同步配置", &error, "failure", &["确定"]);
                    }
                }
            }
        }
    }

    fn rows(&self) -> Vec<serde_json::Value> {
        rows_for(&self.entries, self.selected.as_deref())
    }
}

fn rows_for(entries: &[RemoteFile], selected: Option<&str>) -> Vec<serde_json::Value> {
    entries
        .iter()
        .map(|file| {
            let is_selected = selected == Some(file.entry.path.as_str());
            serde_json::json!({
                "select_text": if is_selected { "已选" } else { "选择" },
                "select_name": if is_selected {
                    format!("● {}", file.filename)
                } else {
                    file.filename.clone()
                },
                "modified": file.entry.last_modified.clone().unwrap_or_else(|| "—".to_owned()),
                "size": file.size.map(format_size).unwrap_or_else(|| "—".to_owned()),
            })
        })
        .collect()
}

impl Drop for OnlineConfig {
    fn drop(&mut self) {
        // 析构发生在在线配置窗口销毁过程中（WINDOWS 表仍被借用），用异步 ShowWindowAsync
        // 发显示请求，等销毁收尾后再处理设置窗口的显示。
        unsafe {
            let _ = ShowWindowAsync(self.settings_hwnd, SW_SHOW);
        }
        self.settings_notify.post(Closed);
    }
}

impl Application for OnlineConfig {
    fn update(&mut self, ctx: &mut Context) {
        self.poll_children(ctx);
        if !self.loaded_once {
            self.loaded_once = true;
            // 未配置或不合法的 WebDAV 参数不弹错误框，留给用户点「WebDAV参数」填好后再自动刷新列表。
            if webdav_config::load_form()
                .and_then(webdav_config::validate)
                .is_ok()
            {
                self.refresh_list(ctx);
            }
        }
        for event in ctx.take_user_events() {
            let event = match event.into_inner::<WebDavClosed>() {
                Ok(_) => {
                    self.poll_children(ctx);
                    continue;
                }
                Err(event) => event,
            };
            let event = match event.into_inner::<PromptClosed>() {
                Ok(_) => {
                    self.poll_children(ctx);
                    continue;
                }
                Err(event) => event,
            };
            if let Ok(event) = event.into_inner::<Event>() {
                self.handle_event(ctx, event);
            }
        }
        for event in ctx.events() {
            match event {
                AppEvent::Key { vk, pressed: true } if *vk == 0x1B => {
                    if !self.child_open() {
                        ctx.close();
                        return;
                    }
                }
                AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                AppEvent::MouseLeft => self.pointer = None,
                _ => {}
            }
        }
        if self.child_open() {
            return;
        }
        for event in self.layout.update(ctx) {
            if let LayoutEvent::ButtonClicked { name } = event {
                if let Some(index) = crate::app::row_action(&name, "online-select") {
                    if let Some(file) = self.entries.get(index) {
                        self.selected = Some(file.entry.path.clone());
                    }
                } else {
                    match name.as_str() {
                        "online-webdav" => self.open_webdav_child(ctx),
                        "online-push" => self.open_prompt_child(ctx),
                        "online-pull" => self.pull_clicked(ctx),
                        "online-sync" => self.start_sync_check(ctx),
                        _ => {}
                    }
                }
            }
        }
    }

    fn view(&mut self, ctx: &Context) -> Document {
        let theme = crate::ui_theme::theme();
        let (width, height) = ctx.size();
        let mut view = View::new(width, height);
        view.set_dpi(ctx.dpi());
        if let Some((x, y)) = self.pointer {
            view.pointer(x, y);
        }
        let data = serde_json::json!({
            "rows": self.rows(),
            "empty": self.entries.is_empty() && !self.busy,
        });
        self.layout.build(&mut view, &theme, &data, false);
        view.build_with_shaper(ctx)
    }
}

impl OnlineConfig {
    fn pull_clicked(&mut self, ctx: &Context) {
        if self.busy || self.child_open() {
            return;
        }
        let Some(file) = self.selected_file().cloned() else {
            dialogs::message(
                "拉取配置",
                "请先在列表中选择一个远端配置文件。",
                "warning",
                &["确定"],
            );
            return;
        };
        if dialogs::message(
            "拉取配置",
            "拉取配置会覆盖现有的用户自造词、用户短语、用户脚本及数据、用户词库、软件设置、用户主题和用户词典，确定继续吗？",
            "query",
            &["取消", "拉取"],
        ) != 1
        {
            return;
        }
        self.start_pull(ctx, file.entry);
    }
}

fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    let value = bytes as f64;
    if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.1} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_parse_and_validate() {
        let mut layout = AppLayout::parse(LAYOUT).expect("在线配置布局应能加载");
        crate::icons::register(&mut layout);
        layout
            .validate_data(&serde_json::json!({ "rows": [], "empty": true }))
            .unwrap_or_else(|errors| panic!("{errors:#?}"));

        let webdav = include_str!("../pages/online-webdav.json");
        let mut layout = AppLayout::parse(webdav).expect("WebDAV 参数布局应能加载");
        crate::icons::register(&mut layout);
        layout
            .validate_data(&serde_json::json!({
                "base_url": "",
                "remote_dir": "",
                "port": "",
                "timeout_ms": "15000",
                "auth_schemes": ["none", "basic", "bearer", "digest", "ntlm"],
                "auth_username": "",
                "auth_secret": "",
            }))
            .unwrap_or_else(|errors| panic!("{errors:#?}"));

        let prompt = include_str!("../pages/online-prompt.json");
        let mut layout = AppLayout::parse(prompt).expect("推送文件名布局应能加载");
        crate::icons::register(&mut layout);
        layout
            .validate_data(&serde_json::json!({ "filename": "a.zip" }))
            .unwrap_or_else(|errors| panic!("{errors:#?}"));
    }

    #[test]
    fn formats_sizes_shortly() {
        assert_eq!(format_size(500), "500 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(format_size(2 * 1024 * 1024), "2.0 MB");
    }

    #[test]
    fn selected_rows_mark_the_selection() {
        let entries = vec![RemoteFile {
            entry: cloudime_webdav::Entry {
                path: "configs/a.zip".to_owned(),
                name: "a.zip".to_owned(),
                is_collection: false,
                etag: None,
                last_modified: None,
                content_length: Some(10),
            },
            filename: "a.zip".to_owned(),
            size: Some(10),
        }];
        let rows = super::rows_for(&entries, Some("configs/a.zip"));
        assert_eq!(rows[0]["select_text"], "已选");
        assert_eq!(rows[0]["select_name"], "● a.zip");
        let rows = super::rows_for(&entries, None);
        assert_eq!(rows[0]["select_text"], "选择");
    }
}
