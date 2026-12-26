//! 系统代管的输入框（`TS_SS_TRANSITORY`）适配：Win32 Edit / RichEdit 2.0/3.0 这类不认 TSF 的老控件，
//! 由 Windows 经 IMM32→TSF 兼容层接入；TSF 里往往读不到光标后的文字，成对符号核对改问控件本身。

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::EM_GETSEL;
use windows::Win32::UI::Controls::RichEdit::{CHARRANGE, EM_GETTEXTRANGE, TEXTRANGEW};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::TextServices::{ITfContext, TS_SS_TRANSITORY};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetWindowTextLengthW, GetWindowTextW, SendMessageW,
};
use windows::core::PWSTR;

/// 探测光标后一个字符的结果：区分「确认到文档末尾」与「宿主不提供文本读取」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NextChar {
    Char(char),
    AtEnd,
    Unavailable,
}

/// 这个 TSF 上下文是不是系统代管的老控件（Win32 Edit、RichEdit 2.0/3.0 等）。
pub(crate) fn is_transitory(context: &ITfContext) -> bool {
    unsafe { context.GetStatus() }.is_ok_and(|status| status.dwStaticFlags & TS_SS_TRANSITORY != 0)
}

/// 焦点控件里插入点（选区终点）后的一个字；不是 Edit / RichEdit 时返回 [`NextChar::Unavailable`]。
pub(crate) fn next_char_probe() -> NextChar {
    let window = unsafe { GetFocus() };
    if window.is_invalid() {
        return NextChar::Unavailable;
    }
    let Some(kind) = control_kind(window) else {
        return NextChar::Unavailable;
    };
    let end = caret(window);
    match kind {
        ControlKind::RichEdit => rich_edit_next_char(window, end),
        ControlKind::Edit => edit_next_char(window, end),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlKind {
    Edit,
    RichEdit,
}

fn control_kind(window: HWND) -> Option<ControlKind> {
    let mut name = [0u16; 128];
    let length = unsafe { GetClassNameW(window, &mut name) };
    let length = usize::try_from(length).ok()?;
    let class = String::from_utf16_lossy(&name[..length]);
    kind_for_class(&class)
}

/// 类名按包含判断：WinForms 这类超类化的控件（`WindowsForms10.EDIT…`、`WindowsForms10.RichEdit20W…`）也认。
fn kind_for_class(class: &str) -> Option<ControlKind> {
    let lower = class.to_ascii_lowercase();
    if lower.contains("richedit") {
        Some(ControlKind::RichEdit)
    } else if lower.contains("edit") {
        Some(ControlKind::Edit)
    } else {
        None
    }
}

/// RichEdit 的位置把换段算一个字，与 `GetWindowText` 给的 `\r\n` 对不上，按位置取。
fn rich_edit_next_char(window: HWND, end: u32) -> NextChar {
    let mut buf = [0u16; 2];
    let mut range = TEXTRANGEW {
        chrg: CHARRANGE {
            cpMin: end as i32,
            cpMax: end as i32 + 1,
        },
        lpstrText: PWSTR(buf.as_mut_ptr()),
    };
    let got = unsafe {
        SendMessageW(
            window,
            EM_GETTEXTRANGE,
            None,
            Some(LPARAM(&raw mut range as isize)),
        )
    };
    if got.0 != 1 {
        return NextChar::AtEnd;
    }
    next_char_from_unit(buf[0])
}

fn edit_next_char(window: HWND, end: u32) -> NextChar {
    let Ok(total) = usize::try_from(unsafe { GetWindowTextLengthW(window) }) else {
        return NextChar::Unavailable;
    };
    let mut text = vec![0u16; total + 1];
    let Ok(copied) = usize::try_from(unsafe { GetWindowTextW(window, &mut text) }) else {
        return NextChar::Unavailable;
    };
    next_char_from_units(&text[..copied], end)
}

fn next_char_from_units(text: &[u16], end: u32) -> NextChar {
    let Some(&unit) = text.get(end as usize) else {
        return NextChar::AtEnd;
    };
    next_char_from_unit(unit)
}

fn next_char_from_unit(unit: u16) -> NextChar {
    char::from_u32(u32::from(unit)).map_or(NextChar::Unavailable, NextChar::Char)
}

/// 插入点：选区终点（`EM_GETSEL` 带指针的那种用法，超过 65535 也对）。
fn caret(window: HWND) -> u32 {
    let mut start = 0u32;
    let mut end = 0u32;
    unsafe {
        SendMessageW(
            window,
            EM_GETSEL,
            Some(WPARAM(std::ptr::from_mut(&mut start) as usize)),
            Some(LPARAM(std::ptr::from_mut(&mut end) as isize)),
        );
    }
    end
}

#[cfg(test)]
mod tests {
    use super::{ControlKind, NextChar, kind_for_class, next_char_from_units};

    #[test]
    fn win32_edit_and_richedit_classes_are_recognized() {
        assert_eq!(kind_for_class("Edit"), Some(ControlKind::Edit));
        assert_eq!(
            kind_for_class("WindowsForms10.EDIT.app.0.1"),
            Some(ControlKind::Edit)
        );
        assert_eq!(kind_for_class("RichEdit20W"), Some(ControlKind::RichEdit));
        assert_eq!(kind_for_class("RICHEDIT50W"), Some(ControlKind::RichEdit));
        assert_eq!(
            kind_for_class("WindowsForms10.RichEdit20W.app.0.1"),
            Some(ControlKind::RichEdit)
        );
        assert_eq!(kind_for_class("Chrome_WidgetWin_1"), None);
    }

    #[test]
    fn next_character_distinguishes_end_and_unavailable_units() {
        let text: Vec<u16> = "a（b".encode_utf16().collect();
        assert_eq!(next_char_from_units(&text, 0), NextChar::Char('a'));
        assert_eq!(next_char_from_units(&text, 1), NextChar::Char('（'));
        assert_eq!(next_char_from_units(&text, 3), NextChar::AtEnd);
        assert_eq!(next_char_from_units(&[0xD800], 0), NextChar::Unavailable);
    }
}
