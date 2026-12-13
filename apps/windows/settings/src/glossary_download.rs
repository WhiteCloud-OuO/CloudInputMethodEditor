//! 「下载其他词典」辅助窗口：列出可下载的释义表，下载后由设置页刷新下拉。
//!
//! 窗口只负责安装文件与用户清单，不改 `[translate] dictionary`；用户要回「翻译 → 本地词典」
//! 手动切换。设置窗口在打开期间加遮罩并禁用，关闭后由设置页淡出遮罩。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cloud_ui::{
    AppEvent, AppLayout, Application, Context, Dispatcher, LayoutEvent, MessageDialog, View,
    WindowIcon, WindowId,
};
use cloud_ui_render::Document;
use cloudime_glossary_store::{Entry, Index};
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

const LAYOUT: &str = include_str!("pages/glossary-download.json");

/// 窗口客户区尺寸（点）；与布局里的 `window.size` 一致，用来居中。
const SIZE: (f32, f32) = (760.0, 560.0);

/// 出现时的透明淡入时长（与短语编辑窗口一致）。
const FADE_DURATION: Duration = Duration::from_millis(220);

/// 淡入的帧间隔。
const FADE_FRAME: Duration = Duration::from_millis(16);

/// 关闭时给设置窗口发的事件（标题栏关闭 / Esc 都会走到 `Drop`）。
#[derive(Debug)]
pub(crate) struct Closed;

/// 打开中的下载窗口。
pub(crate) struct Session {
    pub(crate) window: WindowId,
    pub(crate) changed: Arc<AtomicBool>,
}

/// 后台线程投回窗口的事件。
enum Event {
    Index(Result<Index, String>),
    Installed(Result<Entry, String>),
}

/// 打开窗口；设置页拿到窗口句柄与「是否改过文件」的共享标记。
pub(crate) fn open(ctx: &Context) -> Option<Session> {
    let mut layout = AppLayout::parse(LAYOUT).ok()?;
    crate::icons::register(&mut layout);
    let mut options = layout.window();
    options.icon = Some(WindowIcon::Resource(1));
    options.position = centered_on(ctx);
    // 设置窗口的遮罩是非置顶的，下载窗口置顶才能一直压在遮罩上面。
    options.top_most = true;
    // 出现时先完全透明，由窗口自己每帧调不透明度淡入；关闭时由窗口壳做透明淡出。
    options.opacity = 0.0;
    let changed = Arc::new(AtomicBool::new(false));
    let canceled = Arc::new(AtomicBool::new(false));
    let cache = cloudime_platform::dirs::glossary_index_cache_path();
    let remote = cache
        .as_deref()
        .and_then(cloudime_glossary_store::load_cached_index)
        .or_else(|| Some(cloudime_glossary_store::builtin_index()));
    let dir = cloudime_platform::dirs::local_dictionary_dir().unwrap_or_default();
    let current = crate::config::load().translate.dictionary;
    let app = Downloader {
        layout,
        remote,
        loading: false,
        loaded_once: false,
        error: None,
        status: String::new(),
        busy: None,
        pointer: None,
        notify: ctx.dispatcher(),
        canceled: Arc::clone(&canceled),
        changed: Arc::clone(&changed),
        dir,
        current,
        cache,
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

struct Downloader {
    layout: AppLayout,
    remote: Option<Index>,
    loading: bool,
    loaded_once: bool,
    error: Option<String>,
    status: String,
    busy: Option<String>,
    pointer: Option<(f32, f32)>,
    notify: Dispatcher,
    canceled: Arc<AtomicBool>,
    changed: Arc<AtomicBool>,
    dir: PathBuf,
    current: String,
    cache: Option<PathBuf>,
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

impl Downloader {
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
        self.status = "正在获取释义表列表…".to_owned();
        let dispatcher = ctx.dispatcher();
        std::thread::spawn(move || {
            let result = cloudime_glossary_store::fetch_index().map_err(|error| error.to_string());
            dispatcher.post(Event::Index(result));
        });
    }

    fn install(&mut self, index: usize, ctx: &Context) {
        if self.busy.is_some() {
            return;
        }
        let Some(entry) = self
            .remote
            .as_ref()
            .and_then(|remote| remote.glossaries.get(index))
            .cloned()
        else {
            self.status = "列表已经变了，请刷新后再试。".to_owned();
            return;
        };
        let name = entry.name.clone();
        self.busy = Some(entry.id.clone());
        self.status = format!("正在下载{name}…");
        let dir = self.dir.clone();
        let canceled = Arc::clone(&self.canceled);
        let changed = Arc::clone(&self.changed);
        let dispatcher = ctx.dispatcher();
        std::thread::spawn(move || {
            let result = match cloudime_glossary_store::install(&entry, &dir, &canceled) {
                Ok(_) => match cloudime_translate::upsert(&dir, &entry.name, &entry.file()) {
                    Ok(()) => {
                        changed.store(true, Ordering::Relaxed);
                        Ok(entry)
                    }
                    Err(error) => Err(format!(
                        "{} 已下载，但写入词典清单失败：{error}",
                        entry.name
                    )),
                },
                Err(error) => Err(error.to_string()),
            };
            dispatcher.post(Event::Installed(result));
        });
    }

    fn remove(&mut self, index: usize) {
        if self.busy.is_some() {
            return;
        }
        let Some(entry) = self
            .remote
            .as_ref()
            .and_then(|remote| remote.glossaries.get(index))
            .cloned()
        else {
            return;
        };
        let mut dialog = MessageDialog::new(
            "删除词典",
            format!(
                "确定删除{}吗？文件会从本机删掉，之后还能重新下载。",
                entry.name
            ),
            "query",
            &["取消", "删除"],
        );
        dialog.style.button_background = Some(crate::ui_theme::BUTTON_BACKGROUND_COLOR);
        dialog.style.button_border = Some(crate::ui_theme::BUTTON_BORDER);
        dialog.style.button_text_color = Some(crate::ui_theme::BUTTON_TEXT_COLOR);
        dialog.style.button_background_hovered = Some(crate::ui_theme::ACCENT);
        dialog.style.button_text_color_hovered = Some(crate::ui_theme::BUTTON_TEXT_COLOR_HOVERED);
        dialog.style.button_border_hovered = Some(crate::ui_theme::BUTTON_BORDER);
        if dialog.show() != 1 {
            return;
        }
        self.status = format!("正在删除{}…", entry.name);
        match cloudime_glossary_store::remove(&self.dir, &entry).and_then(|()| {
            cloudime_translate::remove_file(&self.dir, &entry.file())
                .map_err(cloudime_glossary_store::Error::from)
        }) {
            Ok(()) => {
                self.changed.store(true, Ordering::Relaxed);
                self.status = format!("已删除{}。", entry.name);
            }
            Err(error) => self.status = format!("删除失败：{error}"),
        }
    }

    fn handle_event(&mut self, event: Event) {
        match event {
            Event::Index(Ok(index)) => {
                self.loading = false;
                self.error = None;
                if let Some(path) = &self.cache
                    && let Err(error) = cloudime_glossary_store::save_cached_index(path, &index)
                {
                    crate::log::warn(format!("释义表索引缓存写入失败：{error}"));
                }
                self.status = format!("列表已更新（{} 本）。", index.glossaries.len());
                self.remote = Some(index);
            }
            Event::Index(Err(error)) => {
                self.loading = false;
                self.status = if self.remote.is_some() {
                    "获取列表失败，显示的是已有列表。".to_owned()
                } else {
                    "获取列表失败。".to_owned()
                };
                self.error = Some(error);
            }
            Event::Installed(Ok(entry)) => {
                self.busy = None;
                self.status = format!(
                    "已下载{}。请到「翻译 → 本地词典」中手动切换后生效。",
                    entry.name
                );
            }
            Event::Installed(Err(error)) => {
                self.busy = None;
                self.status = if error.contains("取消") {
                    "已取消下载。".to_owned()
                } else {
                    format!("下载失败：{error}")
                };
            }
        }
    }

    fn rows(&self) -> Vec<serde_json::Value> {
        let Some(index) = &self.remote else {
            return Vec::new();
        };
        index
            .glossaries
            .iter()
            .map(|entry| {
                let installed = cloudime_glossary_store::is_installed(&self.dir, entry);
                let version = cloudime_glossary_store::installed_version(&self.dir, entry);
                let can_update = installed
                    && version
                        .as_deref()
                        .is_some_and(|version| version != entry.version);
                let name = if entry.file() == self.current {
                    format!("{}（当前）", entry.name)
                } else {
                    entry.name.clone()
                };
                serde_json::json!({
                    "name": name,
                    "description": entry.description,
                    "size": size_text(entry.bytes),
                    "license": entry.license,
                    "install_text": if installed { "更新" } else { "下载" },
                    "can_install": !installed || can_update,
                    "installed": installed,
                })
            })
            .collect()
    }
}

impl Drop for Downloader {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Relaxed);
        // 设置窗口被禁用期间不持续重绘，靠这条事件把它叫醒收尾。
        self.notify.post(Closed);
    }
}

impl Application for Downloader {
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
                    LayoutEvent::ButtonClicked { name } if name == "glossary-refresh" => {
                        self.refresh(ctx)
                    }
                    LayoutEvent::ButtonClicked { name } => {
                        if let Some(index) = crate::app::row_action(&name, "glossary-install") {
                            self.install(index, ctx);
                        } else if let Some(index) = crate::app::row_action(&name, "glossary-remove")
                        {
                            self.remove(index);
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
        let empty = self
            .remote
            .as_ref()
            .is_some_and(|index| index.glossaries.is_empty());
        let data = serde_json::json!({
            "rows": self.rows(),
            "loading": self.loading,
            "empty": empty,
            "error": self.error.clone().unwrap_or_default(),
            "failed": self.error.is_some(),
            "status": self.status,
        });
        self.layout.build(&mut view, &theme, &data, false);
        view.build_with_shaper(ctx)
    }
}

fn size_text(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1024.0 / 1024.0)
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
    fn megabytes_are_short() {
        assert_eq!(size_text(2357006), "2.2 MB");
    }

    #[test]
    fn the_table_draws_install_and_remove_buttons() {
        let mut layout = AppLayout::parse(LAYOUT).expect("下载窗口布局应能加载");
        crate::icons::register(&mut layout);
        let data = serde_json::json!({
            "rows": [
                {
                    "name": "德语词典",
                    "description": "中文词的德语释义",
                    "size": "2.2 MB",
                    "license": "GPL-3.0-or-later",
                    "install_text": "下载",
                    "can_install": true,
                    "installed": false
                },
                {
                    "name": "西语词典",
                    "description": "中文词的西语释义",
                    "size": "4.3 MB",
                    "license": "GPL-3.0-or-later",
                    "install_text": "更新",
                    "can_install": true,
                    "installed": true
                }
            ],
            "loading": false,
            "empty": false,
            "error": "",
            "failed": false,
            "status": "",
        });
        let mut view = View::new(SIZE.0, SIZE.1);
        view.set_dpi(96);
        layout.build(&mut view, &crate::ui_theme::theme(), &data, false);
        view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
    }
}
