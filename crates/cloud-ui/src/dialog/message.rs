//! 消息对话框：类似 Win32 `MessageBoxW` 的同步模态面板。
//!
//! 布局从上到下三段：标题栏 / 内容区（左 SVG + 右文本块）/ 按钮组。没有标题栏关闭按钮，
//! 必须点按钮组里的一个按钮；按钮最多 4 个，`show` 返回被点按钮的下标（0–3）。
//!
//! 对话框是类：`new` 建实例，字体 / 颜色等属性在 `show` 之前改。
//! `show(self)` 是**同步**的：在当前独立窗口的 UI 上下文里创建一块 owned window，跑一个嵌套消息循环，
//! 用户点按钮后返回；期间所有者窗口被 `EnableWindow(FALSE)` 挡住。所有者来自
//! [`crate::current`] 的线程本地当前窗口。

use std::cell::Cell;
use std::rc::Rc;

use cloud_ui_render::{Document, Element};
use windows::Win32::UI::HiDpi::GetDpiForWindow;

use super::blocking::{self, BlockingPanel};
use super::layout;
use super::style::DialogStyle;
use crate::auxiliary_window_template::PanelAction;
use crate::current;
use crate::painter::Painter;
use crate::view::{Theme, hover_progress, lerp_color};

/// 按钮最多几个。
const MAX_BUTTONS: usize = 4;

/// 图标边长与和正文的间距。
const ICON_SIZE: f32 = 48.0;
const ICON_GAP: f32 = 14.0;

const FAILURE_SVG: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Generator: Adobe Illustrator 24.1.1, SVG Export Plug-In . SVG Version: 6.00 Build 0)  -->
<svg version="1.1" id="图层_1" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" x="0px" y="0px"
	 viewBox="0 0 48 48" style="enable-background:new 0 0 48 48;" xml:space="preserve">
<style type="text/css">
	.st0{fill:#ED4343;}
	.st1{fill:#FFFFFF;}
</style>
<circle class="st0" cx="24" cy="24" r="22"/>
<g>
	<path class="st1" d="M13.75,34.25L13.75,34.25c-0.78-0.78-0.78-2.05,0-2.83l17.68-17.68c0.78-0.78,2.05-0.78,2.83,0v0
		c0.78,0.78,0.78,2.05,0,2.83L16.58,34.25C15.79,35.03,14.53,35.03,13.75,34.25z"/>
	<path class="st1" d="M13.75,13.75L13.75,13.75c0.78-0.78,2.05-0.78,2.83,0l17.68,17.68c0.78,0.78,0.78,2.05,0,2.83l0,0
		c-0.78,0.78-2.05,0.78-2.83,0L13.75,16.58C12.97,15.79,12.97,14.53,13.75,13.75z"/>
</g>
</svg>"#;

const SUCCESS_SVG: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Generator: Adobe Illustrator 24.1.1, SVG Export Plug-In . SVG Version: 6.00 Build 0)  -->
<svg version="1.1" id="图层_1" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" x="0px" y="0px"
	 viewBox="0 0 48 48" style="enable-background:new 0 0 48 48;" xml:space="preserve">
<style type="text/css">
	.st0{fill:#1ED12A;}
	.st1{fill:#FFFFFF;}
</style>
<g>
	<circle class="st0" cx="24" cy="24" r="22"/>
	<g>
		<path class="st1" d="M21.88,33.19L21.88,33.19c-0.78,0.78-2.05,0.78-2.83,0l-8.49-8.49c-0.78-0.78-0.78-2.05,0-2.83l0,0
			c0.78-0.78,2.05-0.78,2.83,0l8.49,8.49C22.66,31.15,22.66,32.41,21.88,33.19z"/>
		<path class="st1" d="M19.05,33.19L19.05,33.19c-0.78-0.78-0.78-2.05,0-2.83l15.56-15.56c0.78-0.78,2.05-0.78,2.83,0l0,0
			c0.78,0.78,0.78,2.05,0,2.83L21.88,33.19C21.1,33.97,19.83,33.97,19.05,33.19z"/>
	</g>
</g>
</svg>"#;

const QUERY_SVG: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Generator: Adobe Illustrator 24.1.1, SVG Export Plug-In . SVG Version: 6.00 Build 0)  -->
<svg version="1.1" id="图层_1" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" x="0px" y="0px"
	 viewBox="0 0 48 48" style="enable-background:new 0 0 48 48;" xml:space="preserve">
<style type="text/css">
	.st0{fill:#33CCFF;}
	.st1{fill:#FFFFFF;}
</style>
<circle class="st0" cx="24" cy="24" r="22"/>
<g>
	<g>
		<path class="st1" d="M24,41.6L24,41.6c-1.31,0-2.38-1.06-2.38-2.37v0c0-1.31,1.06-2.37,2.37-2.37h0c1.31,0,2.37,1.06,2.37,2.37v0
			C26.38,40.54,25.31,41.6,24,41.6z"/>
	</g>
	<path class="st1" d="M34.99,17.4c0,5.4-3.88,9.88-9,10.82v2.63c0,1.11-0.89,2-2,2c-1.1,0-2-0.89-2-2c0,0,0-0.58,0-1.46V26.4
		c0-1.1,0.9-2,2-2c3.87,0,7-3.13,7-7c0-3.86-3.13-7-7-7c-3.83,0-6.95,3.09-6.98,6.91v0.18c-0.06,1.07-0.94,1.91-2,1.91
		c-1.12,0-2-0.89-2-2l-0.01-0.45C13.23,11.09,18.08,6.4,23.99,6.4C30.08,6.4,34.99,11.33,34.99,17.4z"/>
</g>
</svg>"#;

const WARNING_SVG: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Generator: Adobe Illustrator 24.1.1, SVG Export Plug-In . SVG Version: 6.00 Build 0)  -->
<svg version="1.1" id="图层_1" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" x="0px" y="0px"
	 viewBox="0 0 48 48" style="enable-background:new 0 0 48 48;" xml:space="preserve">
<style type="text/css">
	.st0{fill:#FF9831;}
	.st1{fill:#FFFFFF;}
</style>
<circle class="st0" cx="24" cy="24" r="22"/>
<g>
	<path class="st1" d="M24,31.31L24,31.31c-1.1,0-2-0.9-2-2v-19c0-1.1,0.9-2,2-2h0c1.1,0,2,0.9,2,2v19C26,30.42,25.1,31.31,24,31.31z
		"/>
	<path class="st1" d="M24,39.69L24,39.69c-1.31,0-2.38-1.06-2.38-2.37v0c0-1.31,1.06-2.37,2.37-2.37h0c1.31,0,2.37,1.06,2.37,2.37v0
		C26.38,38.62,25.31,39.69,24,39.69z"/>
</g>
</svg>"#;

/// 消息对话框实例。
///
/// 先在实例上改属性，再调 [`show`](Self::show)；`show` 会吃掉实例，之后不能再改。
#[derive(Debug, Clone)]
pub struct MessageDialog {
    /// 标题栏文字。
    pub title: String,

    /// 内容区文本，`\n` 换行，`\\` 表示反斜杠。
    pub text: String,

    /// 内置消息图案键；未知键不画图。
    pub icon: String,

    /// 1–4 个按钮文字。
    pub buttons: Vec<String>,

    /// 字体 / 颜色等可见属性。
    pub style: DialogStyle,
}

impl MessageDialog {
    /// 建一个消息对话框实例；属性改完再 [`show`](Self::show)。
    pub fn new(
        title: impl Into<String>,
        text: impl Into<String>,
        icon: impl Into<String>,
        buttons: &[&str],
    ) -> Self {
        Self {
            title: title.into(),
            text: text.into(),
            icon: icon.into(),
            buttons: buttons.iter().map(|button| (*button).to_owned()).collect(),
            style: DialogStyle::default(),
        }
    }

    /// 同步显示消息对话框，返回被点按钮的下标（0–3）。
    ///
    /// `buttons` 为空或超过 4 个会异常终止程序。没有当前窗口 / 渲染器未就绪同样走
    /// `std::process::abort()`（和 dialog 的硬规则一致）。
    pub fn show(self) -> u8 {
        let Self {
            title,
            text,
            icon,
            buttons,
            style,
        } = self;
        if !is_valid_button_count(buttons.len()) {
            blocking::abort_with("MessageDialog: buttons 必须是 1..=4 个");
        }
        let Some(current) = current::get() else {
            blocking::abort_with("MessageDialog: 没有当前独立窗口（必须在 UI 回调里调用）");
        };
        let theme = style.theme(&blocking::theme());
        let scale = unsafe { GetDpiForWindow(current.hwnd) }.max(96) as f32 / 96.0;
        let hovered = Rc::new(Cell::new(None::<usize>));
        let key_base = format!("dialog.message.{:p}", Rc::as_ptr(&hovered));
        let document = {
            let mut painter = current.painter.borrow_mut();
            let Some(painter) = painter.as_mut() else {
                blocking::abort_with("MessageDialog: 渲染器未就绪");
            };
            build_document(
                painter, &theme, &style, &title, &text, &icon, &buttons, None, &key_base, scale,
            )
            .0
        };
        let hover_for_events = Rc::clone(&hovered);
        let panel = match BlockingPanel::open_with(
            &current,
            document,
            |region| button_index(region).map(i32::from),
            move |event, host| match event.action {
                PanelAction::Hover => {
                    hover_for_events.set(
                        event
                            .region
                            .as_deref()
                            .and_then(button_index)
                            .map(usize::from),
                    );
                    host.start_animation();
                }
                PanelAction::Leave => {
                    hover_for_events.set(None);
                    host.start_animation();
                }
                _ => {}
            },
            style.window_animation(),
        ) {
            Ok(panel) => panel,
            Err(error) => {
                tracing::warn!(%error, "MessageDialog: 创建窗口失败");
                return 0;
            }
        };
        let animator_painter = current.painter.clone();
        let hover_for_frames = Rc::clone(&hovered);
        panel.set_animator(move |host| {
            let (document, animating) = {
                let mut borrowed = animator_painter.borrow_mut();
                let Some(painter) = borrowed.as_mut() else {
                    return false;
                };
                build_document(
                    painter,
                    &theme,
                    &style,
                    &title,
                    &text,
                    &icon,
                    &buttons,
                    hover_for_frames.get(),
                    &key_base,
                    scale,
                )
            };
            host.set_document(document);
            animating
        });
        panel.pump()
    }
}

/// 生成对话框的声明式内容；返回文档和「是否还有悬停过渡在跑」。
#[allow(clippy::too_many_arguments)]
fn build_document(
    painter: &mut Painter,
    theme: &Theme,
    style: &DialogStyle,
    title: &str,
    text: &str,
    icon: &str,
    buttons: &[String],
    hovered: Option<usize>,
    key_base: &str,
    scale: f32,
) -> (Document, bool) {
    let radius = painter.corner_radius();
    let font = style.font;
    let text_size = style.text_size();
    let mut button_style = theme.button();
    button_style.size = text_size;
    let title_bar = theme.title_bar();
    let title_size = style.title_size.unwrap_or(title_bar.title_size);
    let icon_svg = message_icon(icon);
    let text_x = layout::PADDING + icon_svg.map_or(0.0, |_| ICON_SIZE + ICON_GAP);
    let text_width = (layout::WIDTH - text_x - layout::PADDING).max(1.0);
    // 标题栏和 cloud-ui-demo 主窗口一致：高 36、左留白 16、13pt、次要文字色；下面不画分隔线。
    let content_top = title_bar.height + layout::PADDING;
    let (body, body_height) = layout::body(
        painter,
        text,
        text_x,
        content_top,
        text_width,
        theme.text,
        font,
        text_size,
    );
    let content_height = body_height.max(icon_svg.map_or(0.0, |_| ICON_SIZE));
    let button_top = content_top + content_height + layout::SECTION_GAP;
    let height = button_top + layout::BUTTON_HEIGHT + layout::PADDING;

    let mut elements = Vec::new();
    elements.push(Element::Rect {
        x: 0.0,
        y: 0.0,
        width: layout::WIDTH,
        height,
        radius,
        color: theme.background,
    });
    elements.push(layout::title(painter, &title_bar, title, font, title_size));

    if let Some(source) = icon_svg {
        elements.push(Element::Svg {
            x: layout::PADDING,
            y: content_top + (content_height - ICON_SIZE) / 2.0,
            size: ICON_SIZE,
            source: source.to_owned(),
            tint: None,
        });
    }
    elements.push(body);

    let widths: Vec<f32> = buttons
        .iter()
        .map(|button| layout::button_width(painter, &button_style, button, font))
        .collect();
    let total: f32 =
        widths.iter().sum::<f32>() + layout::BUTTON_GAP * (buttons.len().saturating_sub(1)) as f32;
    let mut x = layout::WIDTH - layout::PADDING - total;
    let mut regions = Vec::with_capacity(buttons.len());
    let mut animating = false;
    for (index, (button, width)) in buttons.iter().zip(widths).enumerate() {
        let progress = hover_progress(&format!("{key_base}.{index}"), hovered == Some(index));
        if (hovered == Some(index) && progress < 1.0) || (hovered != Some(index) && progress > 0.0)
        {
            animating = true;
        }
        let mut button_style = button_style.clone();
        button_style.background = lerp_color(
            button_style.background,
            button_style.hover_background,
            progress,
        );
        button_style.color = lerp_color(button_style.color, button_style.hover_color, progress);
        button_style.border_color = lerp_color(
            button_style.border_color,
            button_style.hover_border_color,
            progress,
        );
        regions.push(layout::push_button(
            painter,
            &mut elements,
            &button_style,
            x,
            button_top,
            width,
            button,
            format!("message.button.{index}"),
            font,
            scale,
        ));
        x += width + layout::BUTTON_GAP;
    }

    (
        Document {
            width: layout::WIDTH,
            height,
            regions,
            control_names: Vec::new(),
            instances: Default::default(),
            scroll_targets: Vec::new(),
            animating,
            elements,
        },
        animating,
    )
}

/// 按钮数量必须在 1..=4。
fn is_valid_button_count(count: usize) -> bool {
    (1..=MAX_BUTTONS).contains(&count)
}

/// 按钮区域名 → 返回下标；不是按钮区域时 `None`。
fn button_index(region: &str) -> Option<u8> {
    region
        .strip_prefix("message.button.")?
        .parse::<u8>()
        .ok()
        .filter(|index| usize::from(*index) < MAX_BUTTONS)
}

/// Cloud UI 内置消息图案；空串 = 不显示图案。
fn message_icon(name: &str) -> Option<&'static str> {
    match name {
        "" => None,
        "failure" => Some(FAILURE_SVG),
        "success" => Some(SUCCESS_SVG),
        "query" => Some(QUERY_SVG),
        "warning" => Some(WARNING_SVG),
        other => {
            tracing::debug!(icon = other, "MessageDialog: 未知图标键，不显示图案");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_regions_map_to_indexes() {
        assert_eq!(button_index("message.button.0"), Some(0));
        assert_eq!(button_index("message.button.3"), Some(3));
        assert_eq!(button_index("message.button.4"), None);
        assert_eq!(button_index("other"), None);
        assert_eq!(button_index(""), None);
    }

    #[test]
    fn buttons_must_be_between_one_and_four() {
        assert!(!is_valid_button_count(0));
        assert!(is_valid_button_count(1));
        assert!(is_valid_button_count(4));
        assert!(!is_valid_button_count(5));
    }

    #[test]
    fn icon_keys_map_to_embedded_svgs() {
        assert!(message_icon("").is_none());
        for key in ["failure", "success", "query", "warning"] {
            assert!(
                message_icon(key).is_some_and(|svg| svg.contains("<svg")),
                "{key}"
            );
        }
        assert!(message_icon("info").is_none());
    }
}
