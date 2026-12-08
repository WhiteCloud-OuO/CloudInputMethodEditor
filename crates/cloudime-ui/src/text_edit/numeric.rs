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
    fn normalization_trims_but_does_not_extract_a_prefix() {
        assert_eq!(normalize("  -2.5 "), Some("-2.5".to_owned()));
        assert_eq!(normalize(""), Some(String::new()));
        assert_eq!(normalize("-2.5云朵"), None);
        assert_eq!(normalize("-2.5 云朵"), None);
        assert_eq!(normalize(" "), Some(String::new()));
    }
}
