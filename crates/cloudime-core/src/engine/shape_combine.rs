//! 形码组合变换：把当前编码按声母切成几段，每段取首选，拼成一个词上屏。
//!
//! 对应声笔的 `;` / `'` / Tab / Shift+空格 / Shift+Tab。切点只落在声母上，
//! 每段都要求有**精确码**的候选；切点顺序决定优先哪种组合：
//! 分号 / 单引号从前往后（一简字优先），Tab 从后往前（二简词 + 一简字优先），
//! Shift+空格 / Shift+Tab 枚举两个切点。

use crate::candidate::{Candidate, CandidateKind};
use crate::shape::{ShapeCombine, Table};

impl super::Engine {
    /// 组合变换：成功返回整段上屏文本，失败返回 `None`（这一键照常当编码 / 翻页键）。
    ///
    /// 组合上屏会走正常的上屏路径，所以形码方案里它会像用户选了多字词一样被记成用户词。
    pub fn shape_combine(&mut self, separator: ShapeCombine) -> Option<String> {
        let table = self.shape.as_ref()?;
        if table.cangjie() {
            // 仓颉（含速成）的 `;` / `'` 是分隔符，不做声笔式组合变换。
            return None;
        }
        let keys = self.composition.scope().to_owned();
        let parts = combine_parts(&keys, table, separator)?;
        let mut text = String::new();
        for part in &parts {
            let entry = table.exact(part).first()?;
            text.push_str(&entry.text);
        }
        if text.is_empty() {
            return None;
        }
        let candidate = Candidate {
            text,
            display: None,
            kind: CandidateKind::Chinese,
            syllables: vec![keys],
            reading: None,
            auxiliary: None,
            auxiliary_typed: None,
            syllable_correction: None,
        };
        self.commit(&candidate)
    }
}

/// 组合变换的切分：`keys` 全小写字母，切点落在声母上，每段都要有精确码候选。
fn combine_parts<'a>(
    keys: &'a str,
    table: &Table,
    separator: ShapeCombine,
) -> Option<Vec<&'a str>> {
    if keys.len() < 2 || !keys.chars().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    let starts: Vec<usize> = keys
        .char_indices()
        .filter(|(_, c)| is_shengmu(*c))
        .map(|(index, _)| index)
        .collect();
    let cuts: Vec<usize> = starts
        .iter()
        .copied()
        .filter(|index| *index > 0 && *index < keys.len())
        .collect();
    match separator {
        ShapeCombine::Semicolon | ShapeCombine::Apostrophe => {
            let ordered = if separator == ShapeCombine::Semicolon {
                cuts
            } else {
                // 单引号常见「一简字 + 二简词」，先试前面的切点。
                cuts
            };
            for cut in ordered {
                if both_segments_exist(table, keys, cut) {
                    return Some(vec![&keys[..cut], &keys[cut..]]);
                }
            }
            None
        }
        ShapeCombine::Tab => {
            // Tab 常见「二简词 + 一简字」，从后往前试。
            for cut in cuts.into_iter().rev() {
                if both_segments_exist(table, keys, cut) {
                    return Some(vec![&keys[..cut], &keys[cut..]]);
                }
            }
            None
        }
        ShapeCombine::ShiftSpace | ShapeCombine::ShiftTab => {
            let mut pairs: Vec<(usize, usize)> = Vec::new();
            for (index, left) in cuts.iter().copied().enumerate() {
                for right in cuts.iter().copied().skip(index + 1) {
                    pairs.push((left, right));
                }
            }
            if separator == ShapeCombine::ShiftTab {
                // 优先「两个一简字 + 一个二简字」：最后一段二码。
                pairs.sort_by_key(|(_, right)| (keys.len() - right != 2, *right));
            }
            for (left, right) in pairs {
                if entry_exists(table, &keys[..left])
                    && entry_exists(table, &keys[left..right])
                    && entry_exists(table, &keys[right..])
                {
                    return Some(vec![&keys[..left], &keys[left..right], &keys[right..]]);
                }
            }
            None
        }
    }
}

fn both_segments_exist(table: &Table, keys: &str, cut: usize) -> bool {
    entry_exists(table, &keys[..cut]) && entry_exists(table, &keys[cut..])
}

fn entry_exists(table: &Table, code: &str) -> bool {
    !code.is_empty() && !table.exact(code).is_empty()
}

fn is_shengmu(c: char) -> bool {
    "bpmfdtnlgkhjqxzcsrywv".contains(c)
}

#[cfg(test)]
mod tests {
    use crate::shape::{CodeAlphabet, TableOptions};
    use cloudime_dictionary::Dictionary;

    use super::*;

    fn engine(table: &str) -> super::super::Engine {
        let options = TableOptions {
            alphabet: CodeAlphabet::new("abcdefghijklmnopqrstuvwxyz").unwrap(),
            z_modes: false,
            wildcard: false,
            ..TableOptions::default()
        };
        let (table, problems) = Table::parse_with_options(table, 4, options);
        assert!(problems.is_empty(), "{problems:?}");
        let mut engine = super::super::Engine::new(Dictionary::default());
        engine.set_shape(Some(table));
        engine
    }

    #[test]
    fn semicolon_combines_one_char_plus_one_char() {
        let mut engine = engine("g\t个\t10\nr\t人\t10\n");
        engine.set_input("gr");
        assert_eq!(
            engine.shape_combine(ShapeCombine::Semicolon).as_deref(),
            Some("个人")
        );
    }

    #[test]
    fn semicolon_falls_through_to_a_two_code_first_segment() {
        let mut engine = engine("h\t和\t10\nhi\t回\t10\ngj\t改\t10\n");
        engine.set_input("higj");
        assert_eq!(
            engine.shape_combine(ShapeCombine::Semicolon).as_deref(),
            Some("回改")
        );
    }

    #[test]
    fn tab_combines_a_word_and_one_char() {
        let mut engine = engine("wm\t我们\t10\nd\t的\t10\nw\t我\t10\nmd\t没的\t10\n");
        engine.set_input("wmd");
        assert_eq!(
            engine.shape_combine(ShapeCombine::Tab).as_deref(),
            Some("我们的")
        );
    }

    #[test]
    fn shift_space_combines_three_one_char_codes() {
        let mut engine = engine("y\t一\t10\ng\t个\t10\nr\t人\t10\n");
        engine.set_input("ygr");
        assert_eq!(
            engine.shape_combine(ShapeCombine::ShiftSpace).as_deref(),
            Some("一个人")
        );
    }

    #[test]
    fn a_missing_segment_keeps_the_key_as_code() {
        let mut engine = engine("g\t个\t10\n");
        engine.set_input("gz");
        assert_eq!(engine.shape_combine(ShapeCombine::Semicolon), None);
    }
}
