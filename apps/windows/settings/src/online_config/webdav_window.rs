//! WebDAV 参数的模态子窗口：从「管理在线配置」里点「WebDAV参数」打开。
//!
//! 保存成功后写 `%APPDATA%\CloudIME\webdav.toml`；校验失败用消息框提示，不关窗。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloud_ui::view::TextShaper;
use cloud_ui::{
    AppEvent, AppLayout, Application, Context, Dispatcher, LayoutEvent, View, WindowIcon, WindowId,
};
use cloud_ui_render::Document;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, SetForegroundWindow};

use super::WebDavClosed;
use super::dialogs;
use super::webdav_config::{self, WebDavForm};

const LAYOUT: &str = include_str!("../pages/online-webdav.json");
const FADE_DURATION: Duration = Duration::from_millis(220);
const FADE_FRAME: Duration = Duration::from_millis(16);
const DEFAULT_SCHEMES: [&str; 5] = ["none", "basic", "bearer", "digest", "ntlm"];
/// 按钮底部到窗口下边缘的留白（点）。
const BOTTOM_GAP: f32 = 12.0;

/// 打开的 WebDAV 参数窗口与保存结果（`Some(true)` = 已保存）。
pub(crate) struct Session {
    pub(crate) window: WindowId,
    pub(crate) result: Arc<Mutex<Option<bool>>>,
}

/// 打开模态子窗口；位置摆在父窗口正中。
pub(crate) fn open(parent: &Context, form: WebDavForm) -> Option<Session> {
    let mut layout = AppLayout::parse(LAYOUT).ok()?;
    crate::icons::register(&mut layout);
    let scheme = form.auth_scheme.trim().to_ascii_lowercase();
    let scheme = if scheme.is_empty() {
        "none".to_owned()
    } else {
        scheme
    };
    let mut schemes = Vec::new();
    schemes.push(scheme.clone());
    for known in DEFAULT_SCHEMES {
        if known != scheme {
            schemes.push(known.to_owned());
        }
    }
    let form = WebDavForm {
        auth_scheme: scheme,
        ..form
    };
    // 用真实字体量一遍内容，窗口高度 = 按钮底部 + 12，避免按固定高度算错。
    let width = layout.window().size.0;
    let data = window_data(&form, &schemes);
    let height = required_height(&mut layout, &data, width, parent.dpi(), parent);
    let mut options = layout.window();
    options.icon = Some(WindowIcon::Resource(1));
    options.size = (width, height);
    options.minimum_width = Some(width);
    options.minimum_height = Some(height);
    options.position = centered_on(parent, width, height);
    options.top_most = true;
    options.opacity = 0.0;
    let result = Arc::new(Mutex::new(None));
    let app = WebDavWindow {
        layout,
        form,
        schemes,
        result: Arc::clone(&result),
        pointer: None,
        notify: parent.dispatcher(),
        opacity: 0.0,
        fade: Some(Fade {
            started: Instant::now(),
            from: 0.0,
            to: 1.0,
        }),
        closing: false,
        focused: false,
        raised: false,
    };
    parent
        .open_window(options, app)
        .map(|window| Session { window, result })
}

fn centered_on(ctx: &Context, width: f32, height: f32) -> Option<(i32, i32)> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(ctx.hwnd(), &mut rect) }.ok()?;
    let scale = ctx.dpi().max(96) as f32 / 96.0;
    let width = (width * scale).round().max(1.0) as i32;
    let height = (height * scale).round().max(1.0) as i32;
    Some((
        rect.left + ((rect.right - rect.left) - width) / 2,
        rect.top + ((rect.bottom - rect.top) - height) / 2,
    ))
}

fn window_data(form: &WebDavForm, schemes: &[String]) -> serde_json::Value {
    serde_json::json!({
        "base_url": form.base_url,
        "remote_dir": form.remote_dir,
        "port": form.port,
        "timeout_ms": form.timeout_ms,
        "auth_schemes": schemes,
        "auth_username": form.auth_username,
        "auth_secret": form.auth_secret,
    })
}

/// 按实际字体测量结果算窗口高度：最后一行按钮底部 + [`BOTTOM_GAP`]。
fn required_height<S: TextShaper>(
    layout: &mut AppLayout,
    data: &serde_json::Value,
    width: f32,
    dpi: u32,
    shaper: S,
) -> f32 {
    let mut view = View::new(width, 800.0);
    view.set_dpi(dpi);
    layout.build(&mut view, &crate::ui_theme::theme(), data, false);
    let document = view.build_with_shaper(shaper);
    let bottom = document
        .regions
        .iter()
        .filter(|region| {
            region.name == "online-webdav-cancel" || region.name == "online-webdav-save"
        })
        .filter_map(|region| match region.shape {
            cloud_ui_render::HitShape::Rect(rect) => Some(rect.y + rect.height),
            cloud_ui_render::HitShape::RoundRect { y, height, .. } => Some(y + height),
            _ => None,
        })
        .fold(0.0_f32, f32::max);
    if bottom > 0.0 {
        bottom + BOTTOM_GAP
    } else {
        layout.window().size.1
    }
}

struct Fade {
    started: Instant,
    from: f32,
    to: f32,
}

struct WebDavWindow {
    layout: AppLayout,
    form: WebDavForm,
    schemes: Vec<String>,
    result: Arc<Mutex<Option<bool>>>,
    pointer: Option<(f32, f32)>,
    notify: Dispatcher,
    opacity: f32,
    fade: Option<Fade>,
    closing: bool,
    focused: bool,
    raised: bool,
}

impl WebDavWindow {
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

    fn close(&mut self, ctx: &Context, saved: bool) {
        if self.closing {
            return;
        }
        self.closing = true;
        if saved {
            *self.result.lock().expect("WebDAV 参数结果锁被毒化") = Some(true);
        }
        ctx.close();
    }
}

impl Drop for WebDavWindow {
    fn drop(&mut self) {
        self.notify.post(WebDavClosed);
    }
}

impl Application for WebDavWindow {
    fn update(&mut self, ctx: &mut Context) {
        ctx.set_close_fade(true);
        self.advance(ctx);
        if self.fade.is_some() {
            ctx.request_redraw_after(FADE_FRAME);
        }
        // 子窗口是置顶模态窗，创建后要显式再提到 topmost 最前并请求前台焦点。
        if !self.raised || self.fade.is_some() {
            cloud_ui::window::set_top_most(ctx.hwnd(), true);
            unsafe {
                let _ = SetForegroundWindow(ctx.hwnd());
            }
            self.raised = true;
        }
        if self.closing {
            return;
        }
        for event in ctx.events() {
            match event {
                AppEvent::Key { vk, pressed: true } if *vk == 0x1B => {
                    self.close(ctx, false);
                    return;
                }
                AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                AppEvent::MouseLeft => self.pointer = None,
                _ => {}
            }
        }
        let mut save = false;
        let mut cancel = false;
        for event in self.layout.update(ctx) {
            match event {
                LayoutEvent::TextChanged { name, text } => match name.as_str() {
                    "online-webdav-base-url" => self.form.base_url = text,
                    "online-webdav-remote-dir" => self.form.remote_dir = text,
                    "online-webdav-port" => self.form.port = text,
                    "online-webdav-timeout" => self.form.timeout_ms = text,
                    "online-webdav-auth-username" => self.form.auth_username = text,
                    "online-webdav-auth-secret" => self.form.auth_secret = text,
                    _ => {}
                },
                LayoutEvent::ComboChanged { name, index }
                    if name == "online-webdav-auth-scheme" =>
                {
                    if let Some(scheme) = self.schemes.get(index) {
                        self.form.auth_scheme = scheme.clone();
                    }
                }
                LayoutEvent::ButtonClicked { name } if name == "online-webdav-cancel" => {
                    cancel = true;
                }
                LayoutEvent::ButtonClicked { name } if name == "online-webdav-save" => {
                    save = true;
                }
                _ => {}
            }
        }
        if cancel {
            self.close(ctx, false);
            return;
        }
        if save {
            match webdav_config::save(&self.form) {
                Ok(saved) => {
                    self.form = saved;
                    self.close(ctx, true);
                }
                Err(error) => {
                    dialogs::message("WebDAV 参数", &error, "warning", &["确定"]);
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
        let data = window_data(&self.form, &self.schemes);
        self.layout.build(&mut view, &theme, &data, false);
        if !self.focused && self.layout.focus("online-webdav-base-url") {
            self.focused = true;
            ctx.request_redraw();
        }
        view.build_with_shaper(ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloud_ui::view::MeasureShaper;

    fn measure(text: &str, _slot: cloud_ui_render::FontSlot, size: f32) -> (f32, f32) {
        (text.chars().count() as f32 * size * 0.9, size * 1.4)
    }

    #[test]
    fn height_leaves_twelve_points_below_the_buttons() {
        let mut layout = AppLayout::parse(LAYOUT).expect("WebDAV 参数布局应能加载");
        crate::icons::register(&mut layout);
        let form = WebDavForm::default();
        let schemes = DEFAULT_SCHEMES
            .iter()
            .map(|scheme| (*scheme).to_owned())
            .collect::<Vec<_>>();
        let data = window_data(&form, &schemes);
        let width = layout.window().size.0;
        let height = required_height(&mut layout, &data, width, 96, MeasureShaper::new(measure));
        // 布局是自然高度堆叠，窗口高度应贴着内容而不是被 800 点的试探高度撑开。
        assert!(
            (300.0..600.0).contains(&height),
            "量出来的高度 {height} 不合理"
        );
        let mut view = View::new(width, height);
        view.set_dpi(96);
        layout.build(&mut view, &crate::ui_theme::theme(), &data, false);
        let document = view.build_with_shaper(MeasureShaper::new(measure));
        for name in ["online-webdav-cancel", "online-webdav-save"] {
            let region = document
                .regions
                .iter()
                .find(|region| region.name == name)
                .unwrap_or_else(|| panic!("{name} 没有画出来"));
            let bottom = match region.shape {
                cloud_ui_render::HitShape::Rect(rect) => rect.y + rect.height,
                cloud_ui_render::HitShape::RoundRect { y, height, .. } => y + height,
                _ => panic!("{name} 形状不是矩形"),
            };
            let gap = height - bottom;
            assert!(
                (gap - BOTTOM_GAP).abs() < 0.01,
                "{name} 底部间距 {gap}，应为 {BOTTOM_GAP}"
            );
        }
    }
}
