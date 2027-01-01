//! `u#` Unicode 码点解析：十进制或 `0x` / `0X` 十六进制。

/// 最多接受 8 位十进制数字（允许前导零；U+10FFFF 的十进制是 1114111）。
const MAX_DECIMAL_DIGITS: usize = 8;

/// 十六进制同样最多接受 8 位数字（允许前导零）。
const MAX_HEX_DIGITS: usize = 8;

/// 把 `u#` 后面的码点串解析成一个 Unicode 标量值。
///
/// 十进制：`20113` → `云`（U+4E91），允许前导零、最多 8 位；
/// 十六进制：`0x4e91` / `0X4E91` → `云`，前缀后最多 8 位十六进制数字。
/// 拒绝空串、非法字符、`0`、超出 `U+10FFFF` 以及代理区（`char::from_u32` 会返回 `None`）。
pub fn unicode_code_point(body: &str) -> Option<char> {
    let code = if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        if hex.is_empty()
            || hex.len() > MAX_HEX_DIGITS
            || !hex.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return None;
        }
        u32::from_str_radix(hex, 16).ok()?
    } else {
        if body.is_empty()
            || body.len() > MAX_DECIMAL_DIGITS
            || !body.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        body.parse().ok()?
    };
    if code == 0 || code > 0x10FFFF {
        return None;
    }
    char::from_u32(code)
}

/// 旧入口名；现在与 [`unicode_code_point`] 等价，同时接受 `0x` / `0X` 十六进制。
pub fn unicode_decimal(body: &str) -> Option<char> {
    unicode_code_point(body)
}

#[cfg(test)]
mod tests {
    use super::{unicode_code_point, unicode_decimal};

    #[test]
    fn parses_decimal_code_points() {
        assert_eq!(unicode_decimal("20113"), Some('云'));
        assert_eq!(unicode_decimal("00020113"), Some('云'));
        assert_eq!(unicode_decimal("1114111"), Some('\u{10FFFF}'));
        assert_eq!(unicode_decimal("48"), Some('0'));
    }

    #[test]
    fn parses_hex_code_points_with_prefix() {
        assert_eq!(unicode_code_point("0x4e91"), Some('云'));
        assert_eq!(unicode_code_point("0X4E91"), Some('云'));
        assert_eq!(unicode_code_point("0x00004e91"), Some('云'));
        assert_eq!(unicode_code_point("0x10FFFF"), Some('\u{10FFFF}'));
        assert_eq!(unicode_code_point("0x30"), Some('0'));
    }

    #[test]
    fn rejects_invalid_or_oversized_values() {
        for body in [
            "",
            "0",
            "0x0",
            "0x",
            "4e00",
            "abc",
            "0x4e9g",
            "0x123456789",
            "1114112",
            "0x110000",
            "55296",
            "0xD800",
            "57343",
            "0xDFFF",
            "123456789",
        ] {
            assert_eq!(unicode_code_point(body), None, "{body:?}");
        }
    }
}
