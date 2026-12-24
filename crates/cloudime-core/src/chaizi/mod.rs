//! 拆字：按部件读音、按笔顺、或两者混着找字，供 u 模式 `u@` 使用。
//!
//! ```text
//! mumu      林      部件读音
//! hspn      木      整字笔顺（h 横 s 竖 p 撇 n 点捺 z 折）
//! muhspn    林      木(mu) + 木的笔顺
//! hes zh    和      禾(he) + 口(szh)
//! koumu     困      囗 认 kou（部件的俗名，见 parts.tsv）
//! ```
//!
//! 拆字表与笔顺表是生成物，部件别名表手工维护，都编进 Core：
//! - `data/chaizi/chaizi.tsv`：`字\t读音\t拆法部件\t拆法读音\t来源`；
//! - `data/chaizi/stroke.tsv`：`字\t笔顺`，笔顺是 `[hspnz]+`；
//! - `data/chaizi/parts.tsv`：部件别名（俗名读音、CNS 没有的笔画符号）。
//!
//! 查询是「输入串 × 每种拆法」的对齐：每个部件要么吃掉它的一个读音，要么吃掉它笔顺的前几笔，
//! 吃完的部分可以停在任意位置。笔画键只有 `h` 横 / `s` 竖 / `p` 撇 / `n` 点捺 / `z` 折；
//! 整串都是笔画键时再走一遍整字笔顺表（正序、倒序与错一笔的容错）。

mod align;
mod table;

use std::sync::LazyLock;

pub use table::{Hit, Tier};

static TABLE: LazyLock<table::ChaiziTable> = LazyLock::new(|| {
    table::ChaiziTable::parse(
        include_str!("../../../../data/chaizi/chaizi.tsv"),
        include_str!("../../../../data/chaizi/stroke.tsv"),
        include_str!("../../../../data/chaizi/parts.tsv"),
    )
});

/// 按 `body` 找字，最多 `limit` 个，按「吃得最多的、切得最省的、刚好对上的」排在前面。
/// `body` 为空时没有结果。
pub fn lookup(body: &str, limit: usize) -> Vec<Hit> {
    TABLE.lookup(body, limit)
}

/// 这个字的标准笔顺（`hpzhhsn` 这种键位写法）；表里没有为 `None`。
pub fn strokes_of(ch: char) -> Option<&'static str> {
    TABLE.strokes_of(ch)
}

/// 有没有字能被 `body` 按部件读音连写对上（整串或前缀）。
pub fn has_match(keys: &str) -> bool {
    TABLE.has_reading_match(keys)
}

#[cfg(test)]
mod tests {
    use super::{Tier, lookup, strokes_of};

    fn texts(body: &str, limit: usize) -> Vec<String> {
        lookup(body, limit)
            .into_iter()
            .map(|hit| hit.ch.to_string())
            .collect()
    }

    #[test]
    fn part_readings_find_the_character() {
        let hits = lookup("mumu", 50);
        assert_eq!(hits[0].ch, '林');
        assert_eq!(hits[0].reading, "lin");
        assert_eq!(hits[0].tier, Tier::Reading);
        assert!(hits[0].complete);
        assert!(lookup("mumu", 50).iter().any(|hit| hit.ch == '森'));
        let yanshe = texts("yanshe", 50);
        assert_eq!(yanshe[0], "话");
        assert_eq!(yanshe[1], "谢");
        assert_eq!(texts("niuniuniu", 1), ["犇"]);
    }

    #[test]
    fn strokes_and_mixed_inputs_find_the_character() {
        assert_eq!(texts("hspn", 1), ["木"]);
        assert_eq!(texts("hspnhspn", 1), ["林"]);
        assert_eq!(texts("npsh", 1), ["木"]);
        assert_eq!(texts("muhspn", 1), ["林"]);
        assert_eq!(texts("heszh", 1), ["和"]);
        assert_eq!(texts("phspnkou", 1), ["和"]);
        assert_eq!(strokes_of('木'), Some("hspn"));
    }

    #[test]
    fn aliases_and_traditional_splits_work() {
        assert_eq!(texts("koumu", 1), ["困"]);
        assert_eq!(texts("kouhspn", 1), ["困"]);
        assert_eq!(texts("weimu", 1), ["困"]);
        assert_eq!(texts("zouyan", 1), ["这"]);
        assert_eq!(texts("zouwen", 1), ["这"]);
    }

    #[test]
    fn partial_readings_and_apostrophe_boundaries_work() {
        let hits = lookup("mumu", 50);
        assert!(hits.len() >= 2);
        assert_eq!(texts("mu'mu", 1), ["林"]);
        assert_eq!(texts("mu'mu'mu", 1), ["森"]);
        assert_eq!(texts("mu'hspn", 1), ["林"]);
        assert_eq!(texts("h's'p'n", 1), ["木"]);
        assert_eq!(texts("mu'mu'", 1), ["林"]);
        let half = texts("shangxiyou", 50);
        assert_eq!(half[0], "叔");
        assert!(texts("shangxia", 50).contains(&"叔".to_owned()));
        assert!(!texts("m'u'm'u", 50).contains(&"林".to_owned()));
    }

    #[test]
    fn umlaut_accepts_both_spellings() {
        for input in ["riyue", "riyve"] {
            assert_eq!(texts(input, 1), ["明"], "{input}");
        }
        for input in ["juan", "jvan"] {
            assert_eq!(texts(input, 1), ["卷"], "{input}");
        }
        for input in ["xue", "xve"] {
            assert_eq!(texts(input, 1), ["穿"], "{input}");
        }
        assert!(!texts("lue", 50).is_empty());
    }

    #[test]
    fn weak_or_unrelated_inputs_stay_empty() {
        for input in ["face", "sangemu", "abcd", "deadbeef", "mumuxing"] {
            assert!(
                lookup(input, 50).is_empty(),
                "{input} 不该出候选：{:?}",
                texts(input, 50)
            );
        }
    }

    #[test]
    fn shorter_part_readings_do_not_match_longer_queries() {
        // `梦`（木木夕 xi）、`愳`（目目心 xin）不能拿短读音去对 `xing`，多出来的 `ng` / `g` 不能吞掉。
        assert!(!texts("mumuxing", 50).contains(&"梦".to_owned()));
        assert!(!texts("mumuxing", 50).contains(&"愳".to_owned()));
        // 还没敲完时仍按前缀出候选。
        assert!(texts("mumux", 50).contains(&"梦".to_owned()));
        assert!(texts("mumuxi", 50).contains(&"梦".to_owned()));
        assert!(texts("mumuxin", 50).contains(&"愳".to_owned()));
        assert_eq!(texts("hspn", 1), ["木"]);
        assert_eq!(texts("hspnhspn", 1), ["林"]);
    }

    #[test]
    fn a_couple_of_wrong_strokes_still_find_the_character() {
        let hits = lookup("hszhhsn", 50);
        let fu = hits.iter().find(|hit| hit.ch == '甫').expect("甫");
        assert_eq!(fu.tier, Tier::Fuzzy);
        assert_eq!(texts("hpzhhsn", 1), ["甫"]);
    }

    #[test]
    fn ranking_prefers_readings_and_simplified_splits() {
        let shui = lookup("shui", 50);
        assert_eq!(shui[0].ch, '没');
        let mu = texts("mu", 50);
        let at = |target: &str| mu.iter().position(|text| text == target);
        assert!(at("本").is_some_and(|index| index < 4), "{mu:?}");
        assert!(at("林").is_some_and(|index| index < 8), "{mu:?}");
    }

    #[test]
    fn reading_match_answers_prefixes() {
        assert!(super::has_match("mumu"));
        assert!(super::has_match("mum"));
        assert!(super::has_match("mu'mu"));
        assert!(!super::has_match("face"));
        assert!(!super::has_match(""));
    }
}
