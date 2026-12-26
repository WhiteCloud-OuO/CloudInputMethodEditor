//! 文本输入对话框：同步、模态、返回字符串。
//!
//! 布局与消息对话框同一套三段式：标题栏 / 内容区（说明文本 + 编辑框）/ 按钮组（确定 / 取消）。
//! 编辑框是自绘控件：`text_editor::TextEditor` 负责键鼠 / IME / 光标闪烁 / 重绘。
//!
//! 对话框是类：`new` 建实例，字体 / 颜色等属性在 `show` 之前改。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use windows::Win32::UI::HiDpi::GetDpiForWindow;

use cloud_ui_render::{Document, Element};
use cloud_ui_text::Editor;

use super::blocking::{self, BlockingPanel};
use super::layout;
use super::style::DialogStyle;
use super::text_editor::{self, TextEditor};
use crate::auxiliary_window_template::PanelAction;
use crate::current;
use crate::painter::Painter;
use crate::view::text_edit::TextGeometry;
use crate::view::{PainterShaper, TextEditStyle, Theme, hover_progress, lerp_color};

/// 多行编辑框高度（点）。
const MULTILINE_HEIGHT: f32 = 110.0;

/// 文本输入对话框实例。
///
/// 先在实例上改属性，再调 [`show`](Self::show)；`show` 会吃掉实例，之后不能再改。
#[derive(Debug, Clone)]
pub struct TextInputDialog {
    /// 标题栏文字。
    pub title: String,

    /// 内容区说明文本，`\n` 换行。
    pub text: String,

    /// `true` 用多行 `text_box`，否则用单行 `text_edit`。
    pub allow_multiline: bool,

    /// 打开时编辑框里的文本；取消时也返回它。
    pub default_text: String,

    /// 编辑框字族；`None` = 跟随主题。
    pub font_family: Option<String>,

    /// 是否启用连字。
    pub ligature: bool,

    /// 字体 / 颜色等可见属性。
    pub style: DialogStyle,
}

impl TextInputDialog {
    /// 建一个文本输入对话框实例；属性改完再 [`show`](Self::show)。
    pub fn new(
        title: impl Into<String>,
        text: impl Into<String>,
        allow_multiline: bool,
        default_text: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            text: text.into(),
            allow_multiline,
            default_text: default_text.into(),
            font_family: None,
            ligature: false,
            style: DialogStyle::default(),
        }
    }

    /// 同步显示文本输入对话框。
    ///
    /// 确定返回编辑框内容；取消返回 `default_text`（为空则空串）。
    /// 单行模式下 `default_text` 里的换行会显示成字面量 `\n`。
    pub fn show(self) -> String {
        let Self {
            title,
            text,
            allow_multiline,
            default_text,
            font_family,
            ligature,
            style,
        } = self;
        let Some(current) = current::get() else {
            blocking::abort_with("TextInputDialog: 没有当前独立窗口（必须在 UI 回调里调用）");
        };
        let theme = style.theme(&blocking::theme());
        let scale = unsafe { GetDpiForWindow(current.hwnd) }.max(96) as f32 / 96.0;
        let shown = shown_text(&default_text, allow_multiline);
        let editor =
            TextEditor::new_editor(shown.as_str(), &base_edit_style(&theme, allow_multiline));
        // 打开时全选，直接覆盖原内容；初始帧也按选中状态画，避免先闪一下未选中。
        editor.borrow_mut().select_all();
        let geometry = Rc::new(TextGeometry::default());
        let hovered = Rc::new(Cell::new(None::<usize>));
        let key_base = format!("dialog.text_input.{:p}", Rc::as_ptr(&hovered));
        let content = {
            let mut painter = current.painter.borrow_mut();
            let Some(painter) = painter.as_mut() else {
                blocking::abort_with("TextInputDialog: 渲染器未就绪");
            };
            build_layout(
                painter,
                &theme,
                &style,
                &title,
                &text,
                allow_multiline,
                &editor,
                &geometry,
                &font_family,
                ligature,
                true,
                scale,
                None,
                &key_base,
            )
        };
        let hover_for_events = Rc::clone(&hovered);
        let panel = match BlockingPanel::open_with(
            &current,
            content.document,
            |region| button_index(region).map(i32::from),
            move |event, host| match event.action {
                PanelAction::Hover => {
                    hover_for_events.set(event.region.as_deref().and_then(button_hover_index));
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
                tracing::warn!(%error, "TextInputDialog: 创建窗口失败");
                return default_text;
            }
        };
        if !panel.is_visible() {
            return default_text;
        }
        let rebuild = {
            let painter = Rc::clone(&current.painter);
            let style = style.clone();
            let title = title.clone();
            let text = text.clone();
            let font_family = font_family.clone();
            let geometry = Rc::clone(&geometry);
            let hovered = Rc::clone(&hovered);
            let key_base = key_base.clone();
            move |editor: &Rc<RefCell<Editor>>, _focused: bool, caret: bool| -> Document {
                let mut painter = painter.borrow_mut();
                let Some(painter) = painter.as_mut() else {
                    return empty_document();
                };
                build_layout(
                    painter,
                    &theme,
                    &style,
                    &title,
                    &text,
                    allow_multiline,
                    editor,
                    &geometry,
                    &font_family,
                    ligature,
                    caret,
                    scale,
                    hovered.get(),
                    &key_base,
                )
                .document
            }
        };
        let input = TextEditor::new(
            Rc::clone(panel.template()),
            current.hwnd,
            content.input,
            content.style.clone(),
            allow_multiline,
            Rc::clone(&editor),
            Rc::clone(&geometry),
            Box::new(rebuild),
        );
        let filter = Rc::clone(&input);
        panel.set_filter(Box::new(move |message| filter.borrow_mut().handle(message)));
        {
            let painter = current.painter.clone();
            let style = style.clone();
            let title = title.clone();
            let text = text.clone();
            let font_family = font_family.clone();
            let editor = Rc::clone(&editor);
            let geometry = Rc::clone(&geometry);
            let hovered = Rc::clone(&hovered);
            let key_base = key_base.clone();
            panel.set_animator(move |host| {
                let content = {
                    let mut borrowed = painter.borrow_mut();
                    let Some(painter) = borrowed.as_mut() else {
                        return false;
                    };
                    build_layout(
                        painter,
                        &theme,
                        &style,
                        &title,
                        &text,
                        allow_multiline,
                        &editor,
                        &geometry,
                        &font_family,
                        ligature,
                        true,
                        scale,
                        hovered.get(),
                        &key_base,
                    )
                };
                host.set_document(content.document);
                content.animating
            });
        }
        let value = panel.pump_value();
        let output = if value == 0 {
            normalize_text(&input.borrow().text())
        } else {
            default_text
        };
        // 先收编辑器（清 TSF 焦点 / 解除阻塞），再让面板恢复所有者焦点；
        // 否则面板刚把焦点还给主窗口，编辑器析构又会把 TSF 文档焦点清掉。
        panel.clear_filter();
        drop(input);
        output
    }
}

struct Content {
    document: Document,
    /// 输入区在对话框文档里的矩形（点）。
    input: (f32, f32, f32, f32),
    style: TextEditStyle,
    /// 按钮悬停过渡是否还在跑。
    animating: bool,
}

/// 对话框编辑框的样式：单行走 `text_edit`，多行走固定高度的 `text_box`。
///
/// 初始排版与 `TextEditor` 的编辑状态都按这一份建，避免两处对文本类型 / 长度限制理解不一致。
fn base_edit_style(theme: &Theme, allow_multiline: bool) -> TextEditStyle {
    if allow_multiline {
        theme.text_box(MULTILINE_HEIGHT)
    } else {
        theme.text_edit()
    }
}

#[allow(clippy::too_many_arguments)]
fn build_layout(
    painter: &mut Painter,
    theme: &Theme,
    dialog_style: &DialogStyle,
    title: &str,
    text: &str,
    allow_multiline: bool,
    editor: &Rc<RefCell<Editor>>,
    geometry: &Rc<TextGeometry>,
    font_family: &Option<String>,
    ligature: bool,
    caret_visible: bool,
    scale: f32,
    hovered: Option<usize>,
    key_base: &str,
) -> Content {
    let font = dialog_style.font;
    let text_size = dialog_style.text_size();
    let title_bar = theme.title_bar();
    let title_size = dialog_style.title_size.unwrap_or(title_bar.title_size);
    let mut button_style = theme.button();
    button_style.size = text_size;
    let mut style = base_edit_style(theme, allow_multiline);
    style.font = font;
    style.size = text_size;
    style.family = font_family.clone();
    style.ligature = ligature;
    if !allow_multiline {
        // 单行高度跟随所选字体：字体行高 + 上下各一份「边框 + 圆角」间隙。
        let line_height = painter
            .measure_text_family("国", font, text_size, font_family.as_deref(), ligature)
            .1;
        style.height = line_height
            + (crate::view::border_points(style.border_width, scale) + style.radius.max(0.0)) * 2.0;
    }
    let content_top = title_bar.height + layout::PADDING;
    let (body, desc_height) = layout::body(
        painter,
        text,
        layout::PADDING,
        content_top,
        layout::WIDTH - layout::PADDING * 2.0,
        theme.text,
        font,
        text_size,
    );
    let input_top = content_top + desc_height + layout::SECTION_GAP;
    let button_top = input_top + style.height + layout::SECTION_GAP;
    let height = button_top + layout::BUTTON_HEIGHT + layout::PADDING;

    let mut elements = Vec::new();
    elements.push(Element::Rect {
        x: 0.0,
        y: 0.0,
        width: layout::WIDTH,
        height,
        radius: painter.corner_radius(),
        color: theme.background,
    });
    elements.push(layout::title(painter, &title_bar, title, font, title_size));
    elements.push(body);

    let input_rect = cloud_ui_core::Rect::new(
        layout::PADDING,
        input_top,
        layout::WIDTH - layout::PADDING * 2.0,
        style.height,
    );
    {
        let mut shaper = PainterShaper { painter };
        text_editor::push_elements(
            &mut elements,
            input_rect,
            editor,
            geometry,
            &style,
            allow_multiline,
            caret_visible,
            scale,
            &mut shaper,
        );
    }
    let input = (
        input_rect.x,
        input_rect.y,
        input_rect.width,
        input_rect.height,
    );

    let labels = ["确定", "取消"];
    let widths: Vec<f32> = labels
        .iter()
        .map(|label| layout::button_width(painter, &button_style, label, font))
        .collect();
    let total: f32 =
        widths.iter().sum::<f32>() + layout::BUTTON_GAP * (labels.len().saturating_sub(1)) as f32;
    let mut x = layout::WIDTH - layout::PADDING - total;
    let mut regions = Vec::with_capacity(labels.len());
    let mut animating = false;
    for (index, (label, width)) in labels.iter().zip(widths).enumerate() {
        let region = if index == 0 {
            "text_input.ok"
        } else {
            "text_input.cancel"
        };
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
            label,
            region.to_owned(),
            font,
            scale,
        ));
        x += width + layout::BUTTON_GAP;
    }

    Content {
        document: Document {
            width: layout::WIDTH,
            height,
            regions,
            control_names: Vec::new(),
            instances: Default::default(),
            scroll_targets: Vec::new(),
            animating,
            elements,
        },
        input,
        style,
        animating,
    }
}

fn empty_document() -> Document {
    Document {
        width: layout::WIDTH,
        height: layout::BUTTON_HEIGHT,
        regions: Vec::new(),
        control_names: Vec::new(),
        instances: Default::default(),
        scroll_targets: Vec::new(),
        animating: false,
        elements: Vec::new(),
    }
}

fn button_index(region: &str) -> Option<u8> {
    match region {
        "text_input.ok" => Some(0),
        "text_input.cancel" => Some(1),
        _ => None,
    }
}

fn button_hover_index(region: &str) -> Option<usize> {
    button_index(region).map(usize::from)
}

/// 编辑框里显示的初始文本：单行模式把真实换行转成字面量 `\n`。
fn shown_text(default_text: &str, allow_multiline: bool) -> String {
    let text = normalize_text(default_text);
    if allow_multiline {
        text
    } else {
        text.replace('\n', "\\n")
    }
}

fn normalize_text(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_line_escapes_newlines() {
        assert_eq!(shown_text("a\nb", false), "a\\nb");
        assert_eq!(shown_text("a\r\nb", false), "a\\nb");
        assert_eq!(shown_text("a\nb", true), "a\nb");
    }

    #[test]
    fn button_regions_map_to_buttons() {
        assert_eq!(button_index("text_input.ok"), Some(0));
        assert_eq!(button_index("text_input.cancel"), Some(1));
        assert_eq!(button_index("text_input.value"), None);
    }
}
