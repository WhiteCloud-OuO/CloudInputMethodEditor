//! 「在线脚本」辅助窗口：从官方脚本仓库拉列表，逐条安装到 `Scripts\<id>\`。
//!
//! 窗口只负责下载与安装文件，不改 `[script] disabled`；装完回脚本页点「重启输入法服务」生效。
//! 设置窗口在打开期间加遮罩并禁用，关闭后由脚本页刷新列表并淡出遮罩。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cloud_ui::{
    AppEvent, AppLayout, Application, Context, Dispatcher, LayoutEvent, MessageDialog, View,
    WindowIcon, WindowId,
};
use cloud_ui_render::Document;
use cloudime_script_store::{Catalog, InstallReport};
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

const LAYOUT: &str = include_str!("pages/scripts-online.json");

/// 窗口客户区尺寸（点）；与布局里的 `window.size` 一致，用来居中。
const SIZE: (f32, f32) = (760.0, 560.0);

/// 出现时的透明淡入时长（与其他辅助窗口一致）。
const FADE_DURATION: Duration = Duration::from_millis(220);

/// 淡入的帧间隔。
const FADE_FRAME: Duration = Duration::from_millis(16);

/// 关闭时给设置窗口发的事件（标题栏关闭 / Esc 都会走到 `Drop`）。
#[derive(Debug)]
pub(crate) struct Closed;

/// 打开中的在线脚本窗口。
pub(crate) struct Session {
    pub(crate) window: WindowId,
    pub(crate) changed: Arc<AtomicBool>,
}

/// 后台线程投回窗口的事件。
enum Event {
    Catalog(Result<Catalog, String>),
    Installed(Result<(String, InstallReport), String>),
}

/// 打开窗口；设置页拿到窗口句柄与「是否装过脚本」的共享标记。
pub(crate) fn open(ctx: &Context) -> Option<Session> {
    let mut layout = AppLayout::parse(LAYOUT).ok()?;
    crate::icons::register(&mut layout);
    let mut options = layout.window();
    options.icon = Some(WindowIcon::Resource(1));
    options.position = centered_on(ctx);
    // 设置窗口的遮罩是非置顶的，在线脚本窗口置顶才能一直压在遮罩上面。
    options.top_most = true;
    // 出现时先完全透明，由窗口自己每帧调不透明度淡入；关闭时由窗口壳做透明淡出。
    options.opacity = 0.0;
    let changed = Arc::new(AtomicBool::new(false));
    let canceled = Arc::new(AtomicBool::new(false));
    let app = Online {
        layout,
        catalog: None,
        loading: false,
        loaded_once: false,
        error: None,
        status: String::new(),
        busy: None,
        pointer: None,
        notify: ctx.dispatcher(),
        canceled: Arc::clone(&canceled),
        changed: Arc::clone(&changed),
        dir: crate::scripts::scripts_dir(),
        opacity: 0.0,
        fade: Some(Fade {
            started: Instant::now(),
            from: 0.0,
            to: 1.0,
        }),
    };
    ctx.open_window(options, app)
        .map(|window| Session { window, changed })
}

/// 摆到设置窗口正中间（物理像素）；拿不到窗口矩形时不指定位置。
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

struct Online {
    layout: AppLayout,
    catalog: Option<Catalog>,
    loading: bool,
    loaded_once: bool,
    error: Option<String>,
    status: String,
    /// 正在安装的脚本 id；同一时间只装一个。
    busy: Option<String>,
    pointer: Option<(f32, f32)>,
    notify: Dispatcher,
    canceled: Arc<AtomicBool>,
    changed: Arc<AtomicBool>,
    dir: PathBuf,
    /// 当前窗口不透明度（0–1）。
    opacity: f32,
    /// 正在跑的淡入。
    fade: Option<Fade>,
}

/// 一次淡入：在 [`FADE_DURATION`] 内从 `from` 插值到 `to`。
struct Fade {
    started: Instant,
    from: f32,
    to: f32,
}

impl Online {
    /// 推进出现时的透明淡入。
    fn advance(&mut self, ctx: &Context) {
        let Some(fade) = &self.fade else {
            return;
        };
        let t = (fade.started.elapsed().as_secs_f32() / FADE_DURATION.as_secs_f32()).min(1.0);
        self.opacity = fade.from + (fade.to - fade.from) * t;
        ctx.set_opacity(self.opacity);
        if t >= 1.0 {
            self.fade = None;
        }
    }

    fn refresh(&mut self, ctx: &Context) {
        self.loading = true;
        self.error = None;
        self.status = "正在获取在线脚本列表…".to_owned();
        let dispatcher = ctx.dispatcher();
        std::thread::spawn(move || {
            let result = cloudime_script_store::fetch_catalog().map_err(|error| error.to_string());
            dispatcher.post(Event::Catalog(result));
        });
    }

    fn install(&mut self, index: usize, ctx: &Context) {
        if self.busy.is_some() {
            return;
        }
        let Some(catalog) = self.catalog.clone() else {
            self.status = "先点「刷新」获取在线列表。".to_owned();
            return;
        };
        let Some(script) = catalog.scripts.get(index).cloned() else {
            self.status = "在线列表已经变了，刷新后再试。".to_owned();
            return;
        };
        let name = script.name.clone();
        let overwrite = self.dir.join(&script.id).exists();
        if overwrite {
            let mut dialog = MessageDialog::new(
                "覆盖脚本",
                format!(
                    "本机已经存在脚本「{name}」（Scripts\\{}）。继续获取会覆盖同名脚本文件，是否覆盖？",
                    script.id
                ),
                "query",
                &["取消", "覆盖"],
            );
            crate::ui_theme::style_dialog(&mut dialog.style);
            dialog.style.button_background = Some(crate::ui_theme::BUTTON_BACKGROUND_COLOR);
            dialog.style.button_border = Some(crate::ui_theme::BUTTON_BORDER);
            dialog.style.button_text_color = Some(crate::ui_theme::BUTTON_TEXT_COLOR);
            dialog.style.button_background_hovered = Some(crate::ui_theme::ACCENT);
            dialog.style.button_text_color_hovered =
                Some(crate::ui_theme::BUTTON_TEXT_COLOR_HOVERED);
            dialog.style.button_border_hovered = Some(crate::ui_theme::BUTTON_BORDER_HOVERED);
            if dialog.show() != 1 {
                self.status = format!("已取消获取{name}。");
                return;
            }
        }
        self.busy = Some(script.id.clone());
        self.status = format!("正在获取{name}…");
        let dir = self.dir.clone();
        let canceled = Arc::clone(&self.canceled);
        let changed = Arc::clone(&self.changed);
        let dispatcher = ctx.dispatcher();
        std::thread::spawn(move || {
            let installed = if overwrite {
                catalog.install_overwriting(&script, &dir)
            } else {
                catalog.install(&script, &dir)
            };
            let result = installed
                .map(|report| (script.name.clone(), report))
                .map_err(|error| format!("{} 获取失败：{error}", script.name));
            let result = match &result {
                Ok(_) => {
                    if !canceled.load(Ordering::Relaxed) {
                        changed.store(true, Ordering::Relaxed);
                    }
                    result
                }
                Err(_) => result,
            };
            dispatcher.post(Event::Installed(result));
        });
    }

    fn handle_event(&mut self, event: Event) {
        match event {
            Event::Catalog(Ok(catalog)) => {
                self.loading = false;
                self.error = None;
                self.status = format!("在线脚本列表已更新（{} 个）。", catalog.scripts.len());
                self.catalog = Some(catalog);
            }
            Event::Catalog(Err(error)) => {
                self.loading = false;
                self.status = if self.catalog.is_some() {
                    "获取列表失败，显示的是已有列表。".to_owned()
                } else {
                    "获取列表失败。".to_owned()
                };
                self.error = Some(error);
            }
            Event::Installed(Ok((name, report))) => {
                self.busy = None;
                self.status = format!(
                    "已获取 {name}：新写入 {} 个文件，跳过 {} 个相同文件。回脚本页点「重启输入法服务」生效。",
                    report.written.len(),
                    report.skipped.len()
                );
            }
            Event::Installed(Err(error)) => {
                self.busy = None;
                self.status = if error.contains("取消") {
                    "已取消下载。".to_owned()
                } else {
                    error
                };
            }
        }
    }

    fn rows(&self) -> Vec<serde_json::Value> {
        let Some(catalog) = &self.catalog else {
            return Vec::new();
        };
        catalog
            .scripts
            .iter()
            .enumerate()
            .map(|(index, script)| {
                let installed = self.dir.join(&script.id).is_dir();
                serde_json::json!({
                    "name": script.name,
                    "description": script.description,
                    "install_text": if installed { "重新获取" } else { "获取" },
                    "busy": self.busy.as_deref() == Some(script.id.as_str()),
                    "index": index,
                })
            })
            .collect()
    }
}

impl Drop for Online {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Relaxed);
        // 设置窗口被禁用期间不持续重绘，靠这条事件把它叫醒收尾。
        self.notify.post(Closed);
    }
}

impl Application for Online {
    fn update(&mut self, ctx: &mut Context) {
        // 出现时由应用自己淡入；关闭时由窗口壳淡出（标题栏关闭、Esc、Alt+F4 都走同一条路）。
        ctx.set_close_fade(true);
        self.advance(ctx);
        if self.fade.is_some() {
            ctx.request_redraw_after(FADE_FRAME);
        }
        if !self.loaded_once {
            self.loaded_once = true;
            self.refresh(ctx);
        }
        for event in ctx.take_user_events() {
            if let Ok(event) = event.into_inner::<Event>() {
                self.handle_event(event);
            }
        }
        let mut close = false;
        for event in ctx.events() {
            match event {
                AppEvent::Key { vk, pressed: true } if *vk == 0x1B => {
                    close = true;
                    break;
                }
                AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                AppEvent::MouseLeft => self.pointer = None,
                _ => {}
            }
        }
        if !close {
            for event in self.layout.update(ctx) {
                match event {
                    LayoutEvent::ButtonClicked { name } if name == "script-online-refresh" => {
                        self.refresh(ctx)
                    }
                    LayoutEvent::ButtonClicked { name } => {
                        if let Some(index) = crate::app::row_action(&name, "script-install") {
                            self.install(index, ctx);
                        }
                    }
                    _ => {}
                }
            }
        }
        if close {
            // 关闭后由窗口壳淡出；别再让淡入改不透明度。
            self.fade = None;
            ctx.close();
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
        let rows = self.rows();
        let loaded = !rows.is_empty();
        let data = serde_json::json!({
            "rows": rows,
            "loaded": loaded,
            "loading": self.loading,
            "empty": self.catalog.as_ref().is_some_and(|catalog| catalog.scripts.is_empty()),
            "error": self.error.clone().unwrap_or_default(),
            "failed": self.error.is_some(),
            "busy": self.busy.is_some(),
            "status": self.status,
        });
        self.layout.build(&mut view, &theme, &data, false);
        view.build_with_shaper(ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_fades_instead_of_resizing() {
        let layout = AppLayout::parse(LAYOUT).unwrap();
        let options = layout.window();
        assert!(options.show_close);
        assert!(!options.show_maximize);
        assert!(!options.show_minimize);
        assert!(!options.allow_resize);
        assert!(!options.use_window_animation);
    }

    #[test]
    fn the_layout_accepts_the_online_rows() {
        let mut layout = AppLayout::parse(LAYOUT).expect("在线脚本窗口布局应能加载");
        crate::icons::register(&mut layout);
        let data = serde_json::json!({
            "rows": [
                {
                    "name": "小牛候选翻译",
                    "description": "在线翻译",
                    "install_text": "获取",
                    "busy": false,
                    "index": 0,
                }
            ],
            "loaded": true,
            "loading": false,
            "empty": false,
            "error": "",
            "failed": false,
            "busy": false,
            "status": "",
        });
        layout
            .validate_data(&data)
            .unwrap_or_else(|errors| panic!("{errors:#?}"));
    }
}
