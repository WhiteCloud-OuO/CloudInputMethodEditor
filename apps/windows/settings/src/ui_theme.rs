//! 设置程序自己的界面主题：颜色 / 圆角仍用 CloudUI 默认浅色主题，
//! 只在这里覆盖字号与列表行高，避免为了设置页去改共享的 `cloud_ui::Theme::default()`。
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

/// 文本按钮填充色。
const BUTTON_BACKGROUND: Color = Color::rgb(10, 102, 216);

/// 文本按钮边框色；`a == 0` 时不画边框。
const BUTTON_BORDER: Color = Color::rgba(0, 0, 0, 0);

/// 设置程序的界面主题。
pub(crate) fn theme() -> Theme {
    Theme {
        font_size: FONT_SIZE,
        muted_size: MUTED_SIZE,
        title_size: TITLE_SIZE,
        row_height: ROW_HEIGHT,
        button_background: BUTTON_BACKGROUND,
        button_border: BUTTON_BORDER,
        ..Theme::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fonts_and_row_height_are_overridden() {
        let base = Theme::default();
        let theme = theme();
        assert_eq!(theme.background, base.background);
        assert_eq!(theme.surface, base.surface);
        assert_eq!(theme.accent, base.accent);
        assert_eq!(theme.button_height, base.button_height);
        assert_eq!(theme.font_size, FONT_SIZE);
        assert_eq!(theme.muted_size, MUTED_SIZE);
        assert_eq!(theme.title_size, TITLE_SIZE);
        assert_eq!(theme.row_height, ROW_HEIGHT);
        assert_eq!(theme.button_background, BUTTON_BACKGROUND);
        assert_eq!(theme.button_border, BUTTON_BORDER);
    }
}
