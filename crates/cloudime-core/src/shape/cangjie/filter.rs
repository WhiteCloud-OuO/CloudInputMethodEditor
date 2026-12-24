//! 仓颉五代「关闭扩展区字符」时的基本区过滤：只保留 CJK 统一表意文字基本区（U+4E00–U+9FFF）。

/// `text` 的每个字符都在 CJK 统一表意文字基本区内。
pub(crate) fn is_basic_cjk_text(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_basic_cjk)
}

pub(crate) fn is_basic_cjk(ch: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&ch)
}
