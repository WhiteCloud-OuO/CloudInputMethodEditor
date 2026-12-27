//! 推送配置的远端文件名输入子窗口（模态）；取消返回 `None`，确定返回输入文本。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloud_ui::{
    AppEvent, AppLayout, Application, Context, Dispatcher, LayoutEvent, View, WindowIcon, WindowId,
};
use cloud_ui_render::Document;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, SetForegroundWindow};

use super::PromptClosed;

const LAYOUT: &str = include_str!("../pages/online-prompt.json");
const SIZE: (f32, f32) = (560.0, 300.0);
const FADE_DURATION: Duration = Duration::from_millis(220);
const FADE_FRAME: Duration = Duration::from_millis(16);

/// 打开中的文件名输入窗口与结果。
pub(crate) struct Session {
    pub(crate) window: WindowId,
    pub(crate) result: Arc<Mutex<Option<String>>>,
}

/// 打开模态子窗口，默认值填在输入框里并全选。
pub(crate) fn open(parent: &Context, default_name: String) -> Option<Session> {
    let mut layout = AppLayout::parse(LAYOUT).ok()?;
    crate::icons::register(&mut layout);
    let mut options = layout.window();
    options.icon = Some(WindowIcon::Resource(1));
    options.position = centered_on(parent);
    options.top_most = true;
    options.opacity = 0.0;
    let result = Arc::new(Mutex::new(None));
    let app = PromptWindow {
        layout,
        filename: default_name,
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

struct Fade {
    started: Instant,
    from: f32,
    to: f32,
}

struct PromptWindow {
    layout: AppLayout,
    filename: String,
    result: Arc<Mutex<Option<String>>>,
    pointer: Option<(f32, f32)>,
    notify: Dispatcher,
    opacity: f32,
    fade: Option<Fade>,
    closing: bool,
    focused: bool,
    raised: bool,
}

impl PromptWindow {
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

    fn close(&mut self, ctx: &Context, accept: bool) {
        if self.closing {
            return;
        }
        self.closing = true;
        if accept {
            *self.result.lock().expect("文件名输入结果锁被毒化") = Some(self.filename.clone());
        }
        ctx.close();
    }
}

impl Drop for PromptWindow {
    fn drop(&mut self) {
        self.notify.post(PromptClosed);
    }
}

impl Application for PromptWindow {
    fn update(&mut self, ctx: &mut Context) {
        ctx.set_close_fade(true);
        self.advance(ctx);
        if self.fade.is_some() {
            ctx.request_redraw_after(FADE_FRAME);
        }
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
                AppEvent::Key { vk, pressed: true } if *vk == 0x0D => {
                    self.close(ctx, true);
                    return;
                }
                AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                AppEvent::MouseLeft => self.pointer = None,
                _ => {}
            }
        }
        for event in self.layout.update(ctx) {
            match event {
                LayoutEvent::TextChanged { name, text } if name == "online-prompt-input" => {
                    self.filename = text;
                }
                LayoutEvent::ButtonClicked { name } if name == "online-prompt-cancel" => {
                    self.close(ctx, false);
                    return;
                }
                LayoutEvent::ButtonClicked { name } if name == "online-prompt-confirm" => {
                    self.close(ctx, true);
                    return;
                }
                _ => {}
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
            "filename": self.filename,
        });
        self.layout.build(&mut view, &theme, &data, false);
        if !self.focused && self.layout.focus("online-prompt-input") {
            self.layout.select_all_text("online-prompt-input");
            self.focused = true;
            ctx.request_redraw();
        }
        view.build_with_shaper(ctx)
    }
}
