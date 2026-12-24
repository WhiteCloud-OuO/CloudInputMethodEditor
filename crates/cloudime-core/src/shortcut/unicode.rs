//! `u#` 十进制 Unicode 码点解析。

/// 最多接受 8 位十进制数字（允许前导零；U+10FFFF 的十进制是 1114111）。
const MAX_DIGITS: usize = 8;

/// 把 `u#` 后面的十进制串解析成一个 Unicode 标量值。
///
/// `20113` → `云`（U+4E91）。拒绝空串、非数字、超过 8 位、`0`、超出 `U+10FFFF`
/// 以及代理区（`char::from_u32` 会返回 `None`）。
pub fn unicode_decimal(body: &str) -> Option<char> {
    if body.is_empty() || body.len() > MAX_DIGITS || !body.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let code: u32 = body.parse().ok()?;
    if code == 0 || code > 0x10FFFF {
        return None;
    }
    char::from_u32(code)
}

#[cfg(test)]
mod tests {
    use super::unicode_decimal;

    #[test]
    fn parses_decimal_code_points() {
        assert_eq!(unicode_decimal("20113"), Some('云'));
        assert_eq!(unicode_decimal("00020113"), Some('云'));
        assert_eq!(unicode_decimal("1114111"), Some('\u{10FFFF}'));
        assert_eq!(unicode_decimal("48"), Some('0'));
    }

    #[test]
    fn rejects_invalid_or_oversized_values() {
        for body in [
            "",
            "0",
            "4e00",
            "abc",
            "1114112",
            "55296",
            "57343",
            "123456789",
        ] {
            assert_eq!(unicode_decimal(body), None, "{body:?}");
        }
    }
}
