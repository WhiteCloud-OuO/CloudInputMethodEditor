//! 对话框实例的可见属性。
//!
//! 所有内置对话框都是类：`new` 建实例，属性在 `show` 之前改，`show(self)` 吃掉实例。
//! 颜色和字号只在这里定义一份，消息对话框与文本输入对话框共用。

use cloud_ui_render::{Color, FontSlot};

use crate::view::Theme;

/// 对话框实例的可见属性。
///
/// 缺省值都跟随主题；只有显式设过的项才覆盖。`show` 之前改才有效：Rust 的
/// [`show`](crate::MessageDialog::show) 吃掉实例，脚本侧 `:show()` 之后再改属性会报 Lua 错误。
#[derive(Debug, Clone)]
pub struct DialogStyle {
    /// 正文 / 标题 / 按钮用的字体槽。
    pub font: FontSlot,

    /// 正文与按钮字号；`None` = 跟主题缺省（14 点）。
    pub text_size: Option<f32>,

    /// 标题字号；`None` = 标题栏缺省（与 demo 主窗口一致）。
    pub title_size: Option<f32>,

    /// 面板底色；`None` = 主题背景色。
    pub background: Option<Color>,

    /// 标题文字颜色；`None` = 主题次要文字色。
    pub title_color: Option<Color>,

    /// 正文文字颜色；`None` = 主题正文色。
    pub text_color: Option<Color>,

    /// 按钮底色；`None` = 主题强调色。
    pub button_background: Option<Color>,

    /// 按钮文字颜色；`None` = 主题强调文字色。
    pub button_text_color: Option<Color>,

    /// 按钮边框颜色；`None` = 主题按钮边框（默认透明，不画）。
    pub button_border: Option<Color>,

    /// 按钮悬停填充色；`None` = 主题值。
    pub button_background_hovered: Option<Color>,

    /// 按钮悬停文字色；`None` = 主题值。
    pub button_text_color_hovered: Option<Color>,

    /// 按钮悬停边框色；`None` = 主题值。
    pub button_border_hovered: Option<Color>,

    /// 对话框按钮高度；`None` = 主题值。
    pub button_height: Option<f32>,

    /// 对话框里单行编辑框的固定高度；`None` = 主题值。
    pub input_height: Option<f32>,

    /// 是否启用对话框高度动画：出现时高度 1 → 目标高度，关闭前缩回 1 再销毁。
    pub use_window_animation: bool,

    /// 对话框高度动画时长（毫秒）；缺省 220，出现与收起共用。
    pub window_animation_time: u32,
}

impl Default for DialogStyle {
    fn default() -> Self {
        Self {
            font: FontSlot::default(),
            text_size: None,
            title_size: None,
            background: None,
            title_color: None,
            text_color: None,
            button_background: None,
            button_text_color: None,
            button_border: None,
            button_background_hovered: None,
            button_text_color_hovered: None,
            button_border_hovered: None,
            button_height: None,
            input_height: None,
            use_window_animation: false,
            window_animation_time: 220,
        }
    }
}

impl DialogStyle {
    /// 窗口高度动画时长（毫秒）；`None` = 不启用。
    pub(super) fn window_animation(&self) -> Option<u32> {
        self.use_window_animation
            .then_some(self.window_animation_time.max(1))
    }

    /// 正文 / 按钮实际字号。
    pub(super) fn text_size(&self) -> f32 {
        self.text_size.unwrap_or(super::layout::BODY_SIZE)
    }

    /// 把颜色覆盖写进主题副本；字号与字体槽由各对话框单独取。
    pub(super) fn theme(&self, theme: &Theme) -> Theme {
        let mut theme = *theme;
        if let Some(color) = self.background {
            theme.background = color;
        }
        if let Some(color) = self.text_color {
            theme.text = color;
        }
        if let Some(color) = self.title_color {
            theme.muted = color;
        }
        if let Some(color) = self.button_background {
            theme.button_background_color = color;
        }
        if let Some(color) = self.button_text_color {
            theme.button_text_color = color;
        }
        if let Some(color) = self.button_border {
            theme.button_border = color;
        }
        if let Some(color) = self.button_background_hovered {
            theme.button_background_color_hovered = color;
        }
        if let Some(color) = self.button_text_color_hovered {
            theme.button_text_color_hovered = color;
        }
        if let Some(color) = self.button_border_hovered {
            theme.button_border_hovered = color;
        }
        if let Some(height) = self.button_height {
            theme.button_height = height;
        }
        if let Some(height) = self.input_height {
            theme.input_height = Some(height);
        }
        theme
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_properties_keep_the_theme() {
        let base = Theme::default();
        let theme = DialogStyle::default().theme(&base);
        assert_eq!(theme.background, base.background);
        assert_eq!(theme.text, base.text);
        assert_eq!(theme.muted, base.muted);
        assert_eq!(theme.accent, base.accent);
        assert_eq!(theme.accent_text, base.accent_text);
        assert_eq!(theme.button_background_color, base.button_background_color);
        assert_eq!(theme.button_text_color, base.button_text_color);
        assert_eq!(theme.button_border, base.button_border);
        assert_eq!(
            theme.button_background_color_hovered,
            base.button_background_color_hovered
        );
        assert_eq!(
            theme.button_text_color_hovered,
            base.button_text_color_hovered
        );
        assert_eq!(theme.button_border_hovered, base.button_border_hovered);
    }

    #[test]
    fn set_properties_override_the_theme() {
        let base = Theme::default();
        let style = DialogStyle {
            background: Some(Color::rgb(1, 2, 3)),
            text_color: Some(Color::rgb(4, 5, 6)),
            title_color: Some(Color::rgb(7, 8, 9)),
            button_background: Some(Color::rgb(10, 11, 12)),
            button_text_color: Some(Color::rgb(13, 14, 15)),
            button_border: Some(Color::rgb(16, 17, 18)),
            button_background_hovered: Some(Color::rgb(19, 20, 21)),
            button_text_color_hovered: Some(Color::rgb(22, 23, 24)),
            button_border_hovered: Some(Color::rgb(25, 26, 27)),
            button_height: Some(30.0),
            input_height: Some(30.0),
            ..Default::default()
        };
        let theme = style.theme(&base);
        assert_eq!(theme.background, Color::rgb(1, 2, 3));
        assert_eq!(theme.text, Color::rgb(4, 5, 6));
        assert_eq!(theme.muted, Color::rgb(7, 8, 9));
        assert_eq!(theme.accent, base.accent);
        assert_eq!(theme.accent_text, base.accent_text);
        assert_eq!(theme.button_background_color, Color::rgb(10, 11, 12));
        assert_eq!(theme.button_text_color, Color::rgb(13, 14, 15));
        assert_eq!(theme.button_border, Color::rgb(16, 17, 18));
        assert_eq!(
            theme.button_background_color_hovered,
            Color::rgb(19, 20, 21)
        );
        assert_eq!(theme.button_text_color_hovered, Color::rgb(22, 23, 24));
        assert_eq!(theme.button_border_hovered, Color::rgb(25, 26, 27));
        assert_eq!(theme.button_height, 30.0);
        assert_eq!(theme.input_height, Some(30.0));
    }
}
