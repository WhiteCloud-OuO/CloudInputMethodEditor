//! 设置程序自己的界面主题：颜色 / 圆角仍用 CloudUI 默认浅色主题，
//! 只在这里覆盖字号、行高、控件高度与按钮配色，避免为了设置页去改共享的 `cloud_ui::Theme::default()`。
//!
//! 字号影响 `pages/*.json` 里没写 `size` 的 `label` / `text` / `text_block`；
//! 单个控件仍可在页面 JSON 里用 `"size": 14` 覆盖。
//! 列表 / 下拉的行高用这里的 `ROW_HEIGHT`，字号改了它也跟着调。

use cloud_ui::Theme;
use cloud_ui_render::Color;

/// 正文 / 标签字号（点）。
const FONT_SIZE: f32 = 14.0;

/// 次要说明字号（页面里 `"style": "muted"` 的标签）。
const MUTED_SIZE: f32 = 11.0;

/// 标题字号；子页面目前不画标题，留给后续页面 / 对话框。
const TITLE_SIZE: f32 = 14.0;

/// 列表 / 下拉的行高（点）；`text_list` / `list_box` / `combo_box` 共用。
const ROW_HEIGHT: f32 = 30.0;

/// 单行编辑框 / 下拉式按钮 / 文本按钮的统一高度（点）。
const CONTROL_HEIGHT: f32 = 30.0;

/// 强调色：开关 / 单选 / 复选 / 选中行 / 输入框焦点等。
pub(crate) const ACCENT: Color = Color::rgb(51, 153, 255);

/// 文本按钮填充色。
pub(crate) const BUTTON_BACKGROUND_COLOR: Color = Color::rgb(245, 245, 247);

/// 文本按钮正常态边框色（#BFBFBF）。
pub(crate) const BUTTON_BORDER: Color = Color::rgb(191, 191, 191);

/// 文本按钮高亮态边框色（与高亮填充同色）。
pub(crate) const BUTTON_BORDER_HOVERED: Color = ACCENT;

/// 文本按钮文字色。
pub(crate) const BUTTON_TEXT_COLOR: Color = Color::rgb(0, 0, 0);

/// 文本按钮悬停时的文字色（悬停填充用强调色）。
pub(crate) const BUTTON_TEXT_COLOR_HOVERED: Color = Color::rgb(255, 255, 255);

/// 把设置页的控件高度也套到弹出对话框上。
pub(crate) fn style_dialog(style: &mut cloud_ui::DialogStyle) {
    style.button_height = Some(CONTROL_HEIGHT);
    style.input_height = Some(CONTROL_HEIGHT);
}

/// 设置程序的界面主题。
pub(crate) fn theme() -> Theme {
    Theme {
        font_size: FONT_SIZE,
        muted_size: MUTED_SIZE,
        title_size: TITLE_SIZE,
        row_height: ROW_HEIGHT,
        button_height: CONTROL_HEIGHT,
        drop_down_height: CONTROL_HEIGHT,
        input_height: Some(CONTROL_HEIGHT),
        accent: ACCENT,
        button_background_color: BUTTON_BACKGROUND_COLOR,
        button_border: BUTTON_BORDER,
        button_text_color: BUTTON_TEXT_COLOR,
        button_text_color_hovered: BUTTON_TEXT_COLOR_HOVERED,
        button_background_color_hovered: ACCENT,
        button_border_hovered: BUTTON_BORDER_HOVERED,
        ..Theme::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_heights_and_colors_are_overridden() {
        let base = Theme::default();
        let theme = theme();
        assert_eq!(theme.background, base.background);
        assert_eq!(theme.surface, base.surface);
        assert_eq!(theme.button_height, CONTROL_HEIGHT);
        assert_eq!(theme.drop_down_height, CONTROL_HEIGHT);
        assert_eq!(theme.input_height, Some(CONTROL_HEIGHT));
        assert_eq!(theme.drop_down_button().height, CONTROL_HEIGHT);
        assert_eq!(theme.text_edit().single_line_height, Some(CONTROL_HEIGHT));
        assert_eq!(theme.font_size, FONT_SIZE);
        assert_eq!(theme.muted_size, MUTED_SIZE);
        assert_eq!(theme.title_size, TITLE_SIZE);
        assert_eq!(theme.row_height, ROW_HEIGHT);
        assert_eq!(theme.accent, ACCENT);
        assert_eq!(theme.button_background_color, Color::rgb(245, 245, 247));
        assert_eq!(theme.button_border, Color::rgb(191, 191, 191));
        assert_eq!(theme.button_border, BUTTON_BORDER);
        assert_eq!(theme.button_text_color, BUTTON_TEXT_COLOR);
        assert_eq!(theme.button_text_color_hovered, BUTTON_TEXT_COLOR_HOVERED);
        assert_eq!(theme.button_background_color_hovered, ACCENT);
        assert_eq!(theme.button_border_hovered, Color::rgb(51, 153, 255));
        assert_eq!(theme.button_border_hovered, BUTTON_BORDER_HOVERED);
    }
}
