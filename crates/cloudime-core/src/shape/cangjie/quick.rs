//! 仓颉速成（首尾码）的码表派生与输入分隔符归一。

/// 仓颉全码 → 速成码：1–2 码保持原样；`z` 开头的符号码不归约；其余取首尾两码。
pub fn quick_code(code: &str) -> String {
    let chars: Vec<char> = code.chars().collect();
    if chars.first() == Some(&'z') || chars.len() < 3 {
        return code.to_owned();
    }
    let mut out = String::with_capacity(2);
    out.push(chars[0]);
    out.push(chars[chars.len() - 1]);
    out
}

/// 速成输入归一：`;` 与 `'` 都当分隔符，统一成 `'`，去掉开头 / 连续的重复分隔符与末尾分隔符。
///
/// 末尾分隔符是用户敲完单码字后的停顿，查询时先忽略它（仍能选单字候选）；后面的字敲进来后
/// 分隔符才参与区分音节。例：`l;` → `l`，`l;wi` → `l'wi`，`a''b` → `a'b`。
pub(crate) fn normalize_quick_input(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if ch == ';' || ch == '\'' {
            if !out.is_empty() && !out.ends_with('\'') {
                out.push('\'');
            }
        } else {
            out.push(ch);
        }
    }
    while out.ends_with('\'') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduces_codes_by_first_and_last() {
        assert_eq!(quick_code("shike"), "se");
        assert_eq!(quick_code("abc"), "ac");
        assert_eq!(quick_code("ab"), "ab");
        assert_eq!(quick_code("a"), "a");
        assert_eq!(quick_code("zxab"), "zxab", "z 开头的符号码不归约");
    }

    #[test]
    fn normalizes_semicolon_and_apostrophe_boundaries() {
        assert_eq!(normalize_quick_input("l;"), "l");
        assert_eq!(normalize_quick_input("l'wi"), "l'wi");
        assert_eq!(normalize_quick_input("l;wi"), "l'wi");
        assert_eq!(normalize_quick_input("a''b"), "a'b");
        assert_eq!(normalize_quick_input(";l;w;"), "l'w");
    }
}
