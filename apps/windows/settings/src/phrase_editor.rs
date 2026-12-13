//! 短语编辑辅助窗口：新增 / 编辑一条短语。
//!
//! 独立的自绘窗口（标题「新增/编辑短语」，不显示最小化 / 最大化 / 关闭按钮），
//! 从设置窗口的「添加短语」或某一行的「编辑」打开；设置窗口在打开期间禁用并加一层遮罩。
//! 点左下角的打叉 / 打勾关闭窗口并把结果交回设置页（打勾才写库）。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloud_ui::{
    AppEvent, AppLayout, Application, Context, Dispatcher, LayoutEvent, View, WindowIcon, WindowId,
};
use cloud_ui_render::Document;
use cloudime_core::custom_phrase::{DEFAULT_POSITION, MAX_POSITION, MIN_POSITION};
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

use crate::phrase::PhraseForm;

/// 编辑窗口关闭时给设置窗口发的用户事件（✓ / ✕ / Alt+F4 / 任何关窗方式都会发）。
#[derive(Debug)]
pub(crate) struct PhraseEditorClosed;

/// 编辑窗口的布局（窗口 + 表单 + 底部两个图标按钮）。
const LAYOUT: &str = include_str!("pages/phrase-editor.json");

/// 窗口客户区尺寸（点）；与布局里的 `window.size` 一致，用来居中。
const SIZE: (f32, f32) = (520.0, 420.0);

/// 出现 / 消失的淡入淡出时长（与 `hint_box` 的提示辅助窗口一致）。
const FADE_DURATION: Duration = Duration::from_millis(220);

/// 淡入淡出的帧间隔。
const FADE_FRAME: Duration = Duration::from_millis(16);

/// 打开编辑窗口；返回窗口句柄和「设置页读取结果」的共享槽。
/// 打勾时槽里是填好的表单，取消 / 直接关窗则是 `None`。
pub(crate) fn open(
    ctx: &Context,
    form: PhraseForm,
) -> Option<(WindowId, Arc<Mutex<Option<PhraseForm>>>)> {
    let mut layout = AppLayout::parse(LAYOUT).ok()?;
    crate::icons::register(&mut layout);
    let mut options = layout.window();
    options.icon = Some(WindowIcon::Resource(1));
    options.position = centered_on(ctx);
    // 设置窗口的遮罩是非置顶的，编辑窗口置顶才能一直压在遮罩上面。
    options.top_most = true;
    // 出现时先完全透明，由 Editor 每帧调不透明度淡入（和 hint_box 的提示辅助窗口一样）。
    options.opacity = 0.0;
    let result = Arc::new(Mutex::new(None));
    let app = Editor {
        layout,
        form,
        result: Arc::clone(&result),
        status: String::new(),
        pointer: None,
        notify: ctx.dispatcher(),
        opacity: 0.0,
        fade: Some(Fade {
            started: Instant::now(),
            from: 0.0,
            to: 1.0,
        }),
        closing: false,
        focused: false,
    };
    ctx.open_window(options, app).map(|window| (window, result))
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

struct Editor {
    layout: AppLayout,
    form: PhraseForm,
    result: Arc<Mutex<Option<PhraseForm>>>,
    status: String,
    pointer: Option<(f32, f32)>,
    /// 窗口关闭时叫醒设置窗口（它被禁用时我们也只让它做一次收尾重绘，不持续刷光标）。
    notify: Dispatcher,
    /// 当前窗口不透明度（0–1）。
    opacity: f32,
    /// 正在跑的淡入 / 淡出。
    fade: Option<Fade>,
    /// 已经点了 ✓ / ✕ / Esc，等淡出结束再真正关窗。
    closing: bool,
    /// 第一帧建好编辑框后把焦点放到「短语内容」并全选（如果有内容）。
    focused: bool,
}

/// 一次淡入 / 淡出：在 [`FADE_DURATION`] 内从 `from` 插值到 `to`。
struct Fade {
    started: Instant,
    from: f32,
    to: f32,
}

impl Editor {
    /// 开始淡出，结束时再关窗；淡出期间点什么都不响应。
    fn begin_close(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.fade = Some(Fade {
            started: Instant::now(),
            from: self.opacity,
            to: 0.0,
        });
    }

    /// 推进淡入 / 淡出，并把不透明度写到窗口。
    fn advance(&mut self, ctx: &Context) {
        let Some(fade) = &self.fade else {
            return;
        };
        let elapsed = fade.started.elapsed().as_secs_f32();
        let t = (elapsed / FADE_DURATION.as_secs_f32()).min(1.0);
        let opacity = fade.from + (fade.to - fade.from) * t;
        self.opacity = opacity;
        ctx.set_opacity(opacity);
        if t >= 1.0 {
            self.fade = None;
            if self.closing {
                ctx.close();
            }
        }
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        // 设置窗口收到这条事件后再解遮罩、恢复窗口；✓ / ✕ / Alt+F4 都会走到这里。
        self.notify.post(PhraseEditorClosed);
    }
}

impl Application for Editor {
    fn update(&mut self, ctx: &mut Context) {
        self.advance(ctx);
        if self.fade.is_some() {
            ctx.request_redraw_after(FADE_FRAME);
        }
        let mut close = false;
        if !self.closing {
            for event in ctx.events() {
                match event {
                    // Esc 取消（没有标题栏关闭按钮）。
                    AppEvent::Key { vk, pressed: true } if *vk == 0x1B => {
                        close = true;
                        break;
                    }
                    AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                    AppEvent::MouseLeft => self.pointer = None,
                    _ => {}
                }
            }
        }
        if !close && !self.closing {
            for event in self.layout.update(ctx) {
                match event {
                    LayoutEvent::TextChanged { name, text } => match name.as_str() {
                        "phrase-editor-text" => self.form.text = text,
                        "phrase-editor-title" => self.form.title = text,
                        "phrase-editor-code" => self.form.code = text,
                        "phrase-editor-position" => self.form.position = text,
                        _ => {}
                    },
                    LayoutEvent::ButtonClicked { name } if name == "phrase-editor-cancel" => {
                        close = true;
                        break;
                    }
                    LayoutEvent::ButtonClicked { name } if name == "phrase-editor-confirm" => {
                        match validate(&mut self.form) {
                            Ok(()) => {
                                *self.result.lock().expect("短语编辑结果锁被毒化") =
                                    Some(self.form.clone());
                                close = true;
                                break;
                            }
                            Err(message) => self.status = message,
                        }
                    }
                    _ => {}
                }
            }
        }
        if close {
            self.begin_close();
            // 刚启动的淡出也要有帧来推进（下一帧起 `fade.is_some()` 会继续续帧）。
            ctx.request_redraw_after(FADE_FRAME);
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
            "text": self.form.text,
            "title": self.form.title,
            "code": self.form.code,
            "position": self.form.position,
            "status": self.status,
        });
        self.layout.build(&mut view, &theme, &data, false);
        // 第一帧建好控件后把焦点交给「短语内容」；编辑已有的短语时全选，直接打字就覆盖。
        if !self.focused && self.layout.focus("phrase-editor-text") {
            if !self.form.text.is_empty() {
                self.layout.select_all_text("phrase-editor-text");
            }
            self.focused = true;
            ctx.request_redraw();
        }
        view.build_with_shaper(ctx)
    }
}

/// 提交前的基本校验（重复的「码 + 内容」由短语库写入时报）。
fn validate(form: &mut PhraseForm) -> Result<(), String> {
    if form.text.trim().is_empty() {
        return Err("短语内容不能为空。".to_owned());
    }
    form.code = form.code.trim().to_ascii_lowercase();
    if form.code.is_empty()
        || form.code.len() > 32
        || !form.code.bytes().all(|byte| byte.is_ascii_lowercase())
    {
        return Err("触发字母串要 1–32 个小写英文字母。".to_owned());
    }
    let position = form
        .position
        .trim()
        .parse::<u32>()
        .unwrap_or(DEFAULT_POSITION)
        .clamp(MIN_POSITION, MAX_POSITION);
    form.position = position.to_string();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 底部两个图标按钮要真的画出来（自定义节点 + 图标按钮注册对不上时会退化成空白）。
    #[test]
    fn editor_layout_renders_the_bottom_icons() {
        let mut layout = AppLayout::parse(LAYOUT).expect("编辑窗口布局应能加载");
        crate::icons::register(&mut layout);
        let data = serde_json::json!({
            "text": "",
            "title": "",
            "code": "",
            "position": "",
            "status": "",
        });
        let mut view = View::new(SIZE.0, SIZE.1);
        view.set_dpi(96);
        layout.build(&mut view, &crate::ui_theme::theme(), &data, false);
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        for name in ["phrase-editor-cancel", "phrase-editor-confirm"] {
            let region = document
                .regions
                .iter()
                .find(|region| region.name == name)
                .unwrap_or_else(|| panic!("{name} 没有画出来"));
            if let cloud_ui_render::HitShape::RoundRect { y, height, .. } = region.shape {
                assert!(
                    y + height <= SIZE.1,
                    "{name} 超出窗口底部：y={y} h={height}"
                );
            }
        }
    }
}
