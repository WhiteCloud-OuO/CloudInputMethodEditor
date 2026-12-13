//! 设置页里用到的 SVG 图标按钮：翻页的加号 / 减号、短语编辑窗口的取消 / 确定。
//!
//! 图标来自仓库 `Images/SVG/`，SVG 里用 `fill="currentColor"`，由图标按钮按主题色着色：
//! 常态跟文本按钮的文字同色，悬停时强调色底 + 白图标。

use cloud_ui::{AppLayout, IconButtonStyle};
use cloud_ui_render::Color;

/// `Images/SVG/加号.svg`（下一页 / 增加）。
const PLUS: &str = include_str!("../../../../Images/SVG/加号.svg");

/// `Images/SVG/减号.svg`（上一页 / 减少）。
const MINUS: &str = include_str!("../../../../Images/SVG/减号.svg");

/// `Images/SVG/打叉.svg`（取消）。
const CROSS: &str = include_str!("../../../../Images/SVG/打叉.svg");

/// `Images/SVG/打勾.svg`（确定）。
const CHECK: &str = include_str!("../../../../Images/SVG/打勾.svg");

/// 图标按钮样式：透明底，悬停强调色底 + 白色图标，和文本按钮的配色一致。
pub(crate) fn style(enabled: bool) -> IconButtonStyle {
    IconButtonStyle {
        width: 28.0,
        height: 28.0,
        radius: 4.0,
        icon_size: 14.0,
        icon: crate::ui_theme::BUTTON_TEXT_COLOR,
        background: Color::rgba(0, 0, 0, 0),
        hover_background: crate::ui_theme::ACCENT,
        border: Color::rgba(0, 0, 0, 0),
        hover_border: Color::rgba(0, 0, 0, 0),
        hover_icon: Color::rgb(255, 255, 255),
        anti_alias: true,
        enabled,
    }
}

/// 注册设置页和短语编辑窗口用到的图标按钮（自定义节点自己画 SVG，点击按按钮事件报上来）。
pub(crate) fn register(layout: &mut AppLayout) {
    for (name, svg) in [
        ("user-word-prev-icon", MINUS),
        ("user-word-next-icon", PLUS),
        ("phrase-prev-icon", MINUS),
        ("phrase-next-icon", PLUS),
        ("script-prev-icon", MINUS),
        ("script-next-icon", PLUS),
        ("phrase-editor-cancel", CROSS),
        ("phrase-editor-confirm", CHECK),
    ] {
        layout.register_custom(name, move |view, _theme, _data, actual| {
            view.icon_button(actual, svg, style(true))
        });
    }
}
