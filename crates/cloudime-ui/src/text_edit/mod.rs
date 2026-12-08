//! 文本编辑宿主：一块弹出的自绘分层窗口（脚本窗口 / 独立窗口的 `text_edit` / `text_box`）。
//!
//! 文本由 [`cloud_ui_text::Editor`] 管理，排版 / 绘制走 [`crate::view::text_edit`]；宿主自己处理
//! 键鼠 / 剪贴板 / IME / 光标闪烁，并通过 `WM_TEXT_*` 消息把文本变化 / 焦点 / 滚动 / 按键回给所有者。
//! 控件背景 / 边框 / 内部滚动条仍由所有者的文档元素画（宿主只画文字层）。

pub(crate) mod numeric;
mod self_drawn;

pub(crate) use self_drawn::{SelfDrawnTextHost, SelfDrawnTextOptions};

use cloud_ui_text::{Cursor, Editor};

use windows::Win32::UI::WindowsAndMessaging::WM_APP;

/// 宿主窗 → 所有者：编辑框文本变了，请重读并派发 `text_changed`。
pub(crate) const WM_TEXT_CHANGED: u32 = WM_APP + 0x4A;

/// 宿主窗 → 所有者：编辑框按键按下（`lparam` 低 16 位 key、高 8 位 modifier）。
pub(crate) const WM_TEXT_KEY: u32 = WM_APP + 0x4B;

/// 宿主窗 → 所有者：编辑框获得 / 失去焦点（`lparam` 1 = focused）。
pub(crate) const WM_TEXT_FOCUS: u32 = WM_APP + 0x4C;

/// 宿主 → 所有者：多行编辑框的滚动位置 / 可见范围变了，请刷新内部滚动条。
pub(crate) const WM_TEXT_SCROLL: u32 = WM_APP + 0x4D;

/// 宿主 → 所有者：多行编辑框收到滚轮（`lparam` 为带符号的 delta）。
pub(crate) const WM_TEXT_WHEEL: u32 = WM_APP + 0x4E;

/// 宿主 → 所有者：编辑框三击完成（选区已改好）。
pub(crate) const WM_TEXT_TRIPLE_CLICK: u32 = WM_APP + 0x4F;

/// 多行编辑框的滚动范围（像素；`max` 是内容总高度 / 宽度，`page` 是视口）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ScrollInfo {
    pub min: i32,
    pub max: i32,
    pub pos: i32,
    pub page: i32,
}

/// 粘贴 / 外部赋值 / IME 提交共用的换行归一：`\r\n` / `\r` → `\n`；
/// 单行编辑框把换行换成空格（旧实现单行不会出现第二行）。
pub(crate) fn normalize_newlines(text: &str, multiline: bool) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "");
    if multiline {
        text
    } else {
        text.replace('\n', " ")
    }
}

/// 把 TSF 文本存储的整段文本应用回编辑框：只替换实际变化的区间，保留撤销历史。
///
/// 返回 `false` 表示编辑框的类型校验拒绝了这次写入；调用方应把输入法镜像强制拉回
/// 编辑框当前内容，避免 `pending` 永久卡住。
pub(crate) fn apply_store_text(
    editor: &mut Editor,
    text: &str,
    anchor: usize,
    caret: usize,
    multiline: bool,
) -> bool {
    let text = normalize_newlines(text, multiline);
    let current = editor.text().to_owned();
    if current != text {
        let mut start = 0;
        let limit = current.len().min(text.len());
        while start < limit && current.as_bytes()[start] == text.as_bytes()[start] {
            start += 1;
        }
        while start > 0 && !current.is_char_boundary(start) {
            start -= 1;
        }
        let mut old_end = current.len();
        let mut new_end = text.len();
        while old_end > start
            && new_end > start
            && current.as_bytes()[old_end - 1] == text.as_bytes()[new_end - 1]
        {
            old_end -= 1;
            new_end -= 1;
        }
        while old_end < current.len() && !current.is_char_boundary(old_end) {
            old_end += 1;
        }
        while new_end < text.len() && !text.is_char_boundary(new_end) {
            new_end += 1;
        }
        let insert = &text[start..new_end];
        let removed = old_end > start;
        editor.set_cursor(Cursor::span(start, old_end));
        let accepted = if insert.is_empty() {
            editor.delete()
        } else {
            editor.insert(insert)
        };
        if !accepted && (removed || !insert.is_empty()) {
            return false;
        }
    }
    let length = editor.text().len();
    editor.set_cursor(Cursor::span(anchor.min(length), caret.min(length)));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newline_normalization_respects_single_line() {
        assert_eq!(normalize_newlines("a\r\nb", true), "a\nb");
        assert_eq!(normalize_newlines("a\rb", true), "ab");
        assert_eq!(normalize_newlines("a\r\nb", false), "a b");
        assert_eq!(normalize_newlines("a\nb", false), "a b");
    }

    #[test]
    fn store_edit_replaces_only_the_changed_range_and_keeps_undo() {
        let mut editor = Editor::new("abc");
        editor.set_cursor(Cursor::at(3));
        assert!(apply_store_text(&mut editor, "ab云c", 6, 6, true));
        assert_eq!(editor.text(), "ab云c");
        // 外部赋值会清空撤销栈；区间替换不会。
        assert!(editor.undo());
        assert_eq!(editor.text(), "abc");
    }

    #[test]
    fn rejected_store_edit_reports_false_and_keeps_text() {
        let mut editor = Editor::new("12");
        editor.set_text_type(cloud_ui_text::TextType::NumericText);
        assert!(!apply_store_text(&mut editor, "1x2", 3, 3, false));
        assert_eq!(editor.text(), "12");
    }
}
