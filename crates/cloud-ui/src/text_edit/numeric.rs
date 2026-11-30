//! `numeric_mode` 的纯文本校验：只允许数字、最左侧负号与最多一个小数点。
//!
//! 输入中间态允许空串、`-`、`12.`；删除可以把文本暂时变成 `.2` / `-.2`，
//! 最终由 `NumberBox` 在提交时修正。粘贴 / 赋值会先 trim，再按整段校验。

/// 整段文本是否符合数字输入规则。
///
/// 允许：空串、`-`、`123`、`-123`、`123.`、`-123.45`。
/// 拒绝：`.`、`-.`、`.5`、`-.5`、`1.2.3`、`--1`、`1-2`、字母、空格等。
pub(crate) fn valid(text: &[u16]) -> bool {
    let mut index = 0;
    if text.first() == Some(&(b'-' as u16)) {
        index = 1;
    }
    let mut digits = 0;
    let mut dot = false;
    while index < text.len() {
        let unit = text[index];
        if (b'0' as u16..=b'9' as u16).contains(&unit) {
            digits += 1;
        } else if unit == b'.' as u16 {
            if dot || digits == 0 {
                return false;
            }
            dot = true;
        } else {
            return false;
        }
        index += 1;
    }
    true
}

/// 在 `start..end` 插入 `insert` 后整段是否仍然合法。
pub(crate) fn replace_allowed(text: &[u16], start: usize, end: usize, insert: &[u16]) -> bool {
    let start = start.min(text.len());
    let end = end.min(text.len()).max(start);
    let mut result = Vec::with_capacity(text.len() - (end - start) + insert.len());
    result.extend_from_slice(&text[..start]);
    result.extend_from_slice(insert);
    result.extend_from_slice(&text[end..]);
    valid(&result)
}

/// 在 `start..end` 插入一个字符后整段是否仍然合法。
pub(crate) fn insert_allowed(text: &[u16], start: usize, end: usize, ch: char) -> bool {
    let mut buffer = [0u16; 2];
    replace_allowed(text, start, end, ch.encode_utf16(&mut buffer))
}

/// 程序赋值 / 粘贴用：去掉首尾空白，整段合法时返回 trim 后的文本。
pub(crate) fn normalize(text: &str) -> Option<String> {
    let text = text.trim();
    let units: Vec<u16> = text.encode_utf16().collect();
    valid(&units).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(text: &str, expected: bool) {
        let units: Vec<u16> = text.encode_utf16().collect();
        assert_eq!(valid(&units), expected, "{text:?}");
    }

    #[test]
    fn accepts_intermediate_and_complete_numbers() {
        for text in ["", "-", "1", "-1", "1.", "-1.", "1.2", "-1.2", "0.5"] {
            check(text, true);
        }
    }

    #[test]
    fn rejects_misplaced_sign_dot_and_foreign_characters() {
        for text in [
            ".", "-.", ".5", "-.5", "1..2", "1.2.3", "--1", "1-2", "1a", "+1", " ", "1 ",
        ] {
            check(text, false);
        }
    }

    #[test]
    fn insertion_is_checked_against_the_whole_result() {
        let units = |text: &str| -> Vec<u16> { text.encode_utf16().collect() };

        assert!(insert_allowed(&units(""), 0, 0, '-'));
        assert!(!insert_allowed(&units(""), 0, 0, '.'));
        assert!(insert_allowed(&units("1"), 1, 1, '.'));
        assert!(!insert_allowed(&units("1."), 2, 2, '.'));
        assert!(!insert_allowed(&units("1.2"), 3, 3, '.'));

        // 选区替换后可能变成合法或非法，按完整结果判断。
        assert!(!insert_allowed(&units("1.2"), 0, 1, '-'));
        assert!(insert_allowed(&units("1.2"), 0, 1, '0'));
        assert!(replace_allowed(&units("1.2"), 0, 3, &units("-2.5")));
        assert!(!replace_allowed(&units(""), 0, 0, &units("-2.5云朵")));
    }

    #[test]
    fn normalization_trims_but_does_not_extract_a_prefix() {
        assert_eq!(normalize("  -2.5 "), Some("-2.5".to_owned()));
        assert_eq!(normalize(""), Some(String::new()));
        assert_eq!(normalize("-2.5云朵"), None);
        assert_eq!(normalize("-2.5 云朵"), None);
        assert_eq!(normalize(" "), Some(String::new()));
    }
}
