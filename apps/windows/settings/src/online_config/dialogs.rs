//! 在线配置相关窗口共用的消息对话框样式（与设置页其它弹窗一致）。

use cloud_ui::MessageDialog;

use crate::ui_theme;

/// 弹出消息对话框并返回被点按钮下标。
pub(crate) fn message(title: &str, text: &str, icon: &str, buttons: &[&str]) -> u8 {
    let mut dialog = MessageDialog::new(title, text, icon, buttons);
    style(&mut dialog.style);
    dialog.style.button_background = Some(ui_theme::BUTTON_BACKGROUND_COLOR);
    dialog.style.button_border = Some(ui_theme::BUTTON_BORDER);
    dialog.style.button_text_color = Some(ui_theme::BUTTON_TEXT_COLOR);
    dialog.style.button_background_hovered = Some(ui_theme::ACCENT);
    dialog.style.button_text_color_hovered = Some(ui_theme::BUTTON_TEXT_COLOR_HOVERED);
    dialog.style.button_border_hovered = Some(ui_theme::BUTTON_BORDER_HOVERED);
    dialog.show()
}

/// 只应用通用对话框主题样式。
pub(crate) fn style(style: &mut cloud_ui::DialogStyle) {
    ui_theme::style_dialog(style);
}
