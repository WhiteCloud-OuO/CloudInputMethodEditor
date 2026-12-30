//! 悬浮工具栏第一颗「中 / 英」按钮的右键菜单：切换输入方案（全键拼音 / 双键拼音 / 形码输入）。
//!
//! 复用工具按钮的自绘弹出菜单；当前方案在左侧画打勾，其余项留空占位保证文字左对齐。
//! 菜单选中项写回 `[input] input_schemes` 并走 `StatusEvent::SetInputScheme` 立即应用。

use std::rc::Rc;

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

use cloudime_platform::InputScheme;

use super::menu::{MenuEntry, PopupMenu};
use crate::dispatch::StatusEvent;

pub(super) fn show_menu(
    menu: &PopupMenu,
    current: InputScheme,
    toolbar: Option<RECT>,
    events: &Rc<dyn Fn(StatusEvent)>,
) {
    let entries: Vec<MenuEntry> = InputScheme::ALL
        .into_iter()
        .map(|scheme| {
            let events = Rc::clone(events);
            MenuEntry::checked(
                scheme.label(),
                move || (events)(StatusEvent::SetInputScheme(scheme)),
                scheme == current,
            )
        })
        .collect();
    let mut point = POINT::default();
    let _ = unsafe { GetCursorPos(&mut point) };
    menu.show(entries, point, toolbar);
}
