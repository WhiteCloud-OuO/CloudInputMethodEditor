//! 自绘编辑框的右键菜单（Windows 原生弹出菜单）。
//!
//! 菜单只负责显示和返回用户选中的动作；剪切 / 复制 / 粘贴 / 撤销 / 重做由各个
//! 编辑链路自己作用到 [`cloud_ui_text::Editor`]，因为主窗口、对话框和独立窗口
//! 的剪贴板、重绘方式各不相同。

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
};
use windows::core::{HSTRING, PCWSTR};

const ID_UNDO: usize = 1;
const ID_REDO: usize = 2;
const ID_CUT: usize = 3;
const ID_COPY: usize = 4;
const ID_PASTE: usize = 5;
const ID_SELECT_ALL: usize = 6;

/// 右键菜单里用户选中的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextMenuAction {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// 菜单项的可用状态。
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct TextMenuState {
    pub can_undo: bool,
    pub can_redo: bool,
    pub can_cut: bool,
    pub can_paste: bool,
}

/// 在鼠标位置弹出编辑菜单；返回 `None` 表示用户取消。
pub(crate) fn show(owner: HWND, state: TextMenuState) -> Option<TextMenuAction> {
    let menu = unsafe { CreatePopupMenu().ok()? };
    let result = (|| {
        append(menu, ID_UNDO, "撤销", state.can_undo)?;
        append(menu, ID_REDO, "重做", state.can_redo)?;
        separator(menu)?;
        append(menu, ID_CUT, "剪切", state.can_cut)?;
        append(menu, ID_COPY, "复制", state.can_cut)?;
        append(menu, ID_PASTE, "粘贴", state.can_paste)?;
        separator(menu)?;
        append(menu, ID_SELECT_ALL, "全选", true)?;

        let mut point = POINT::default();
        let _ = unsafe { GetCursorPos(&mut point) };
        // 窗口已经在处理自己的鼠标消息，owner 就是前台窗口，直接弹菜单即可；
        // 不要抢 / 还前台，否则独立窗口在菜单收起后会被顶到别的窗口后面。
        let command = unsafe {
            TrackPopupMenuEx(
                menu,
                TPM_RIGHTBUTTON.0 | TPM_RETURNCMD.0 | TPM_NONOTIFY.0,
                point.x,
                point.y,
                owner,
                None,
            )
        }
        .0;
        match command as usize {
            ID_UNDO => Some(TextMenuAction::Undo),
            ID_REDO => Some(TextMenuAction::Redo),
            ID_CUT => Some(TextMenuAction::Cut),
            ID_COPY => Some(TextMenuAction::Copy),
            ID_PASTE => Some(TextMenuAction::Paste),
            ID_SELECT_ALL => Some(TextMenuAction::SelectAll),
            _ => None,
        }
    })();
    unsafe {
        let _ = DestroyMenu(menu);
    }
    result
}

fn append(
    menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    id: usize,
    text: &str,
    enabled: bool,
) -> Option<()> {
    let flags = if enabled {
        MF_STRING
    } else {
        MF_STRING | MF_GRAYED
    };
    let label = HSTRING::from(text);
    unsafe { AppendMenuW(menu, flags, id, &label) }.ok()?;
    Some(())
}

fn separator(menu: windows::Win32::UI::WindowsAndMessaging::HMENU) -> Option<()> {
    unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) }.ok()?;
    Some(())
}
