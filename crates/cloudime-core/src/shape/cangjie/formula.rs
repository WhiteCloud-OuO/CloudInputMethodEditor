//! Rime 形码造词公式的坐标计算（`AaAzBaBbBz` 这一类）。
//!
//! 大写字母表示第几个字（`A` 起为正序，`U`–`Z` 表示倒数第 6 到第 1 个字），
//! 小写字母表示该字编码的第几码（`u`–`z` 同样倒数）；`tail_anchor`（仓颉用 `'`）
//! 让负数码定位到包围结构的外层尾码。

#[derive(Debug, Clone, Copy)]
pub(super) struct CodeCoord {
    pub(super) char_index: i32,
    pub(super) code_index: i32,
}

#[derive(Debug, Clone)]
pub(super) struct Formula {
    pub(super) min_length: usize,
    pub(super) max_length: usize,
    pub(super) coords: Vec<CodeCoord>,
}

pub(super) fn parse(min_length: usize, max_length: usize, text: &str) -> Option<Formula> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut coords = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let upper = pair[0] as char;
        let lower = pair[1] as char;
        if !upper.is_ascii_uppercase() || !lower.is_ascii_lowercase() {
            return None;
        }
        let char_index = if upper >= 'U' {
            upper as i32 - 'Z' as i32 - 1
        } else {
            upper as i32 - 'A' as i32
        };
        let code_index = if lower >= 'u' {
            lower as i32 - 'z' as i32 - 1
        } else {
            lower as i32 - 'a' as i32
        };
        coords.push(CodeCoord {
            char_index,
            code_index,
        });
    }
    Some(Formula {
        min_length,
        max_length,
        coords,
    })
}

/// 把一段字码按一条公式拼成短语码；拼不出返回 `None`。
pub(super) fn encode(codes: &[String], formula: &Formula, tail_anchor: char) -> Option<String> {
    let count = codes.len();
    if count < formula.min_length || count > formula.max_length {
        return None;
    }
    let mut result = String::new();
    let mut previous = CodeCoord {
        char_index: 0,
        code_index: 0,
    };
    let mut encoded = CodeCoord {
        char_index: 0,
        code_index: 0,
    };
    for &current in &formula.coords {
        let mut c = current;
        if c.char_index < 0 {
            c.char_index += count as i32;
        }
        if c.char_index >= count as i32 || c.char_index < 0 {
            continue;
        }
        if current.char_index < 0 && c.char_index < encoded.char_index {
            continue;
        }
        let start_index = if c.char_index == encoded.char_index {
            encoded.code_index + 1
        } else {
            0
        };
        let code: Vec<char> = codes[c.char_index as usize].chars().collect();
        c.code_index = calculate_code_index(&code, c.code_index, start_index, tail_anchor);
        if c.code_index < 0 || c.code_index >= code.len() as i32 {
            continue;
        }
        if (current.char_index < 0 || current.code_index < 0)
            && c.char_index == encoded.char_index
            && c.code_index <= encoded.code_index
            && (current.char_index != previous.char_index
                || current.code_index != previous.code_index)
        {
            continue;
        }
        if let Some(ch) = code.get(c.code_index as usize) {
            result.push(*ch);
        }
        previous = current;
        encoded = c;
    }
    (!result.is_empty()).then_some(result)
}

fn calculate_code_index(code: &[char], index: i32, start: i32, tail_anchor: char) -> i32 {
    let n = code.len() as i32;
    let mut k: i32;
    if index < 0 {
        k = n - 1;
        let from = usize::try_from(start + 1).unwrap_or(0);
        if let Some(tail) = code
            .iter()
            .enumerate()
            .skip(from)
            .find(|(_, ch)| **ch == tail_anchor)
            .map(|(index, _)| index as i32)
        {
            k = tail - 1;
        }
        let mut index = index;
        while index < -1 {
            index += 1;
            loop {
                k -= 1;
                if k >= 0 && code.get(k as usize) == Some(&tail_anchor) {
                    continue;
                }
                break;
            }
        }
    } else {
        k = 0;
        let mut index = index;
        while index > 0 {
            index -= 1;
            loop {
                k += 1;
                if k < n && code.get(k as usize) == Some(&tail_anchor) {
                    continue;
                }
                break;
            }
        }
    }
    k
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn two_char_formula_takes_first_and_last() {
        let formula = parse(2, 2, "AaAzBaBbBz").unwrap();
        assert_eq!(
            encode(&codes(&["abc", "defg"]), &formula, '\'').as_deref(),
            Some("acdeg")
        );
    }

    #[test]
    fn four_char_formula_takes_positions() {
        let formula = parse(4, 10, "AaBzCaYzZz").unwrap();
        assert_eq!(
            encode(&codes(&["abc", "def", "ghi", "jkl"]), &formula, '\'').as_deref(),
            Some("afgil")
        );
    }
}
