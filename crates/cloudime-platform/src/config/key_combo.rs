//! 脚本快捷键与云输入上屏快捷键共用的组合键解析：键名 → 虚拟键码、修饰键位图与保留键判定。
//!
//! 修饰键位图：bit0 ctrl / bit1 alt / bit2 shift / bit3 win，与协议 `KeyModifiers::mask`
//! 和 DLL 的 `InputSettings` 同一套位数。

/// `keys` 认的不产生字符的键名 → 虚拟键码。
pub const KEY_NAMES: [(u32, &str); 26] = [
    (0x0D, "enter"),
    (0x09, "tab"),
    (0x20, "space"),
    (0x08, "backspace"),
    (0x2E, "delete"),
    (0x1B, "esc"),
    (0x25, "left"),
    (0x26, "up"),
    (0x27, "right"),
    (0x28, "down"),
    (0x24, "home"),
    (0x23, "end"),
    (0x21, "pageup"),
    (0x22, "pagedown"),
    (0x70, "f1"),
    (0x71, "f2"),
    (0x72, "f3"),
    (0x73, "f4"),
    (0x74, "f5"),
    (0x75, "f6"),
    (0x76, "f7"),
    (0x77, "f8"),
    (0x78, "f9"),
    (0x79, "f10"),
    (0x7A, "f11"),
    (0x7B, "f12"),
];

/// 修饰键组合的合法名称表（位图 → 名称）。
const COMBINATION_MODIFIERS: [(u8, &str); 16] = [
    (0b0000, "none"),
    (0b0001, "ctrl"),
    (0b0010, "alt"),
    (0b0011, "ctrl+alt"),
    (0b0100, "shift"),
    (0b0101, "ctrl+shift"),
    (0b0110, "alt+shift"),
    (0b0111, "ctrl+alt+shift"),
    (0b1000, "win"),
    (0b1001, "win+ctrl"),
    (0b1010, "win+alt"),
    (0b1011, "win+ctrl+alt"),
    (0b1100, "win+shift"),
    (0b1101, "win+ctrl+shift"),
    (0b1110, "win+alt+shift"),
    (0b1111, "win+ctrl+alt+shift"),
];

/// 键名 → 虚拟键码：先查 [`KEY_NAMES`]，再认单个字母 / 数字 / 标点。
pub fn parse_key_name(name: &str) -> Option<u32> {
    let name = name.trim();
    if let Some((vk, _)) = KEY_NAMES
        .iter()
        .find(|(_, known)| known.eq_ignore_ascii_case(name))
    {
        return Some(*vk);
    }
    let mut chars = name.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    match c {
        'a'..='z' => Some(c.to_ascii_uppercase() as u32),
        'A'..='Z' => Some(c as u32),
        '0'..='9' => Some(c as u32),
        '`' => Some(0xC0),
        '-' => Some(0xBD),
        '=' => Some(0xBB),
        '[' => Some(0xDB),
        ']' => Some(0xDD),
        '\\' => Some(0xDC),
        ';' => Some(0xBA),
        '\'' => Some(0xDE),
        ',' => Some(0xBC),
        '.' => Some(0xBE),
        '/' => Some(0xBF),
        _ => None,
    }
}

/// 虚拟键码在报错 / 文档里的写法（字母 / 数字 / 标点 / 功能键）。
pub fn key_display_name(virtual_key: u32) -> String {
    if let Some((_, name)) = KEY_NAMES.iter().find(|(code, _)| *code == virtual_key) {
        return (*name).to_owned();
    }
    match virtual_key {
        0x41..=0x5A => ((virtual_key as u8 as char).to_ascii_lowercase()).to_string(),
        0x30..=0x39 => (virtual_key as u8 as char).to_string(),
        0xBA => ";".to_owned(),
        0xBB => "=".to_owned(),
        0xBC => ",".to_owned(),
        0xBD => "-".to_owned(),
        0xBE => ".".to_owned(),
        0xBF => "/".to_owned(),
        0xC0 => "`".to_owned(),
        0xDB => "[".to_owned(),
        0xDC => "\\".to_owned(),
        0xDD => "]".to_owned(),
        0xDE => "'".to_owned(),
        other => format!("vk={other}"),
    }
}

/// 报错里列出的 `combination_modifiers` 可选值。
pub fn combination_modifiers_help() -> String {
    COMBINATION_MODIFIERS
        .iter()
        .map(|(_, name)| *name)
        .collect::<Vec<_>>()
        .join(" / ")
}

/// 解析修饰键组合（`"ctrl"` / `"ctrl+alt"` / `"win+ctrl+alt"` / `"none"` / …）；
/// `+` 连接的顺序随意、大小写不敏感。
pub fn parse_combination_modifiers(text: &str) -> Option<u8> {
    if text.trim().eq_ignore_ascii_case("none") {
        return Some(0);
    }
    let mut mask = 0u8;
    for part in text.split('+') {
        let bit = match part.trim().to_ascii_lowercase().as_str() {
            "ctrl" => 0b0001,
            "alt" => 0b0010,
            "shift" => 0b0100,
            "win" => 0b1000,
            _ => return None,
        };
        if mask & bit != 0 {
            return None;
        }
        mask |= bit;
    }
    COMBINATION_MODIFIERS
        .iter()
        .any(|(allowed, _)| *allowed == mask)
        .then_some(mask)
}

/// 解析一个完整的组合键字符串（`"alt+enter"` / `"ctrl+shift+j"`）为 `(修饰键位图, 虚拟键码)`。
/// 只写一个键名时修饰键位图为 `0`；拼接了 `"none"` 这种修饰键写法不认。
pub fn parse_key_combination(text: &str) -> Option<(u8, u32)> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    match text.rsplit_once('+') {
        Some((modifiers, key)) => {
            if modifiers.trim().is_empty() || key.trim().is_empty() {
                return None;
            }
            let modifiers = parse_combination_modifiers(modifiers)?;
            if modifiers == 0 {
                return None;
            }
            Some((modifiers, parse_key_name(key)?))
        }
        None => Some((0, parse_key_name(text)?)),
    }
}

/// 输入法自己占用的组合键（2026-10-17）：**清单里声明这些组合的脚本判无效，Server 也不派发给脚本**。
///
/// 分三类：
/// - 现有的输入法操作：`Ctrl+Enter`（原样上屏）、`Ctrl+反引号`（翻译 Tip）/ `Shift+反引号`（发音）、
///   `Ctrl+数字`（主键盘 / 小键盘，杀词 / 选词）、`Ctrl+主键盘 /`（以词定字模式）、
///   `Ctrl+Alt+Space`（中英切换的可选组合）、`Ctrl+Alt+,` / `Ctrl+Alt+.`（简繁与标点，TSF 保留键）；
/// - **预留给非全拼模式**：`Ctrl+Alt+V` / `Ctrl+Alt+U` / `Ctrl+Alt+I`（v/u/i 模式，2026-10-17 起）；
/// - 按「精确匹配」：`Ctrl+Alt+V/U/I` 只要 Ctrl+Alt 按着（带不带 Shift 都算），别的组合键按清单那一套。
pub fn is_reserved_combination(modifiers: u8, virtual_key: u32) -> bool {
    const CTRL: u8 = 0b0001;
    const ALT: u8 = 0b0010;
    const SHIFT: u8 = 0b0100;
    const WIN: u8 = 0b1000;

    // 现有的输入法操作 ------------------------------------------------------
    if modifiers & CTRL != 0 && modifiers & (ALT | WIN) == 0 {
        // Ctrl + Enter / 反引号 / 主键盘 `/`；Ctrl + 主键盘 / 小键盘数字
        if matches!(virtual_key, 0x0D | 0xC0 | 0xBF) {
            return true;
        }
        if (0x30..=0x39).contains(&virtual_key) || (0x60..=0x69).contains(&virtual_key) {
            return true;
        }
    }
    // Shift + 反引号：发音（不带 Ctrl / Alt / Win）
    if modifiers == SHIFT && virtual_key == 0xC0 {
        return true;
    }
    // 输入法自己的开关 / TSF 保留键
    // 中英切换（可选组合）、简繁（Ctrl+Alt+,）、中英标点（Ctrl+Alt+.）
    if modifiers == CTRL | ALT && matches!(virtual_key, 0x20 | 0xBC | 0xBE) {
        return true;
    }
    // 预留给非全拼模式：v / u / i 模式 --------------------------------
    // Ctrl+Alt 按着就保留（再带 Shift 也不给脚本）—— 免得以后模式改了才发现撞键。
    if modifiers & (CTRL | ALT) == CTRL | ALT
        && modifiers & WIN == 0
        && matches!(virtual_key, 0x56 | 0x55 | 0x49)
    {
        return true;
    }
    false
}

/// 组合键在报错 / 文档里的写法（`ctrl+alt+v`）。
pub fn combination_name(modifiers: u8, virtual_key: u32) -> String {
    let mask_name = COMBINATION_MODIFIERS
        .iter()
        .find(|(mask, _)| *mask == modifiers)
        .map(|(_, name)| (*name).to_owned())
        .unwrap_or_else(|| format!("mask={modifiers:#06b}"));
    let key = key_display_name(virtual_key);
    if modifiers == 0 {
        key
    } else {
        format!("{mask_name}+{key}")
    }
}

#[cfg(test)]
mod tests {
    use super::{
        combination_name, is_reserved_combination, parse_combination_modifiers,
        parse_key_combination, parse_key_name,
    };

    #[test]
    fn parse_complete_combinations() {
        assert_eq!(parse_key_combination("alt+enter"), Some((0b0010, 0x0D)));
        assert_eq!(
            parse_key_combination(" Ctrl + Alt + J "),
            Some((0b0011, 0x4A))
        );
        assert_eq!(parse_key_combination("ctrl+shift+/"), Some((0b0101, 0xBF)));
        assert_eq!(parse_key_combination("f12"), Some((0, 0x7B)));
        assert_eq!(parse_key_combination("none+enter"), None);
        assert_eq!(parse_key_combination("alt+nope"), None);
        assert_eq!(parse_key_combination(""), None);
        assert_eq!(parse_key_name("Enter"), Some(0x0D));
        assert_eq!(
            parse_combination_modifiers("win+ctrl+alt+shift"),
            Some(0b1111)
        );
        assert_eq!(combination_name(0b0010, 0x0D), "alt+enter");
    }

    #[test]
    fn reserved_combinations_match_the_script_rule() {
        assert!(is_reserved_combination(0b0011, 0x56), "Ctrl+Alt+V");
        assert!(is_reserved_combination(0b0111, 0x56), "Ctrl+Alt+Shift+V");
        assert!(is_reserved_combination(0b0001, 0x0D), "Ctrl+Enter");
        assert!(!is_reserved_combination(0b0010, 0x0D), "Alt+Enter 可给脚本");
    }
}
