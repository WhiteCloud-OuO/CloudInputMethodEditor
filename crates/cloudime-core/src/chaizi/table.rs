//! 拆字表 + 笔顺表 + 部件别名，与它们的索引。
//!
//! 三张表都是 `&'static str`（`include_str!`），解析时只切出切片，用到时才在后面按 `'` / `,` 切。

use std::collections::{BTreeMap, HashMap};

use super::align;

/// 一个候选的档位：全读音最自然，混输次之，全笔画再次，倒着的笔画最后。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    /// 每个部件都按读音打。
    Reading,
    /// 读音与笔画混着打。
    Mixed,
    /// 全是笔画。
    Stroke,
    /// 反过来打的笔画（倒笔画）。
    Reversed,
    /// 笔画打错了位（差一两笔）：仍给出来，排在打得对的之后。
    Fuzzy,
}

/// 两段短串的编辑距离（插入 / 删除 / 替换各算一步）。
fn edit_distance(left: &str, right: &str) -> usize {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0; right.len() + 1];
    for (i, a) in left.iter().enumerate() {
        current[0] = i + 1;
        for (j, b) in right.iter().enumerate() {
            let cost = usize::from(a != b);
            current[j + 1] = (previous[j] + cost)
                .min(previous[j + 1] + 1)
                .min(current[j] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

/// 问字模式的一个命中。
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    /// 命中的字。
    pub ch: char,

    /// 这个字最常见的读音（不带声调）。
    pub reading: &'static str,

    /// 档位。
    pub tier: Tier,

    /// 输入被吃掉了几个字节：越接近整段越像用户要的字。
    pub consumed: usize,

    /// 整字笔顺还差几笔（拆法对齐恒为 0）：打得刚好完整的那几个字排前面。
    pub remaining: usize,

    /// 输入刚好把这条拆法（或整字笔顺）走完：打完了的字排在「还差一点」的前面。
    pub complete: bool,

    /// 来自整字笔顺表（而不是部件拆法）：整字笔顺对上的最像用户要的字，倒着打也一样。
    pub whole: bool,

    /// 这条拆法来自繁体字典：没走完的排在简体拆法后面。
    pub traditional: bool,

    /// 笔画打错了几位（只有 [`Tier::Fuzzy`] 会非零）：错得少的排在前面。
    pub distance: usize,
}

/// 一种拆法：部件连写（`木木`）与每个部件的读音（`mu'mu`，部件内多读音用 `,`）。
pub(super) struct Split {
    pub entry: u32,
    pub parts: &'static str,
    pub readings: &'static str,

    /// 来自繁体字典：简体设置下这些拆法出的字排在后面。
    pub traditional: bool,
}

/// 部件别名：额外的读音（囗 认 kou）与笔顺（CNS 里没有的笔画符号）。
struct Alias {
    readings: Box<[&'static str]>,
    strokes: Option<Box<str>>,
}

pub struct ChaiziTable {
    /// 字与它最常见的读音，按字频从高到低；下标即字频序。
    entries: Vec<(char, &'static str)>,

    /// 全部拆法。
    splits: Vec<Split>,

    /// 首字符 → 拆法下标：读音的首字母或首笔，用来把候选缩到一个桶。
    by_first: HashMap<char, Vec<u32>>,

    /// 部件读音连写（不带分隔符）→ 字的下标，升序。老的「整串读音」口径。
    joined: BTreeMap<String, Vec<u32>>,

    /// 字 → 笔顺（`h` / `s` / `p` / `n` / `z`）。
    strokes: HashMap<char, &'static str>,

    /// 字符 → 别名。
    parts: HashMap<char, Alias>,

    /// 笔顺表按字频序：`(字, 读音, 笔顺, 字频序)`，纯笔画的候选从这儿出。
    stroke_order: Vec<(char, &'static str, &'static str, u32)>,

    /// 笔顺开头一到三笔 → `stroke_order` 的下标：`hspn` 这类输入不必扫全表。
    ///
    /// 每个字登记「前一笔」「前两笔」「前三笔」三个键，查询时按输入长度取对应的那张；
    /// 桶里已经只可能是以这几笔开头的字。值保持字频序，命中顺序与全表扫一遍一致。
    stroke_prefix: HashMap<&'static str, Vec<u32>>,

    /// 笔顺长度 → `stroke_order` 的下标：容错那一步只看长度差一笔以内的字。
    stroke_by_len: HashMap<usize, Vec<u32>>,
}

impl ChaiziTable {
    /// 解析三张表。行首 `#` 是注释，空行跳过。
    pub fn parse(chaizi: &'static str, stroke: &'static str, parts: &'static str) -> Self {
        let mut entries: Vec<(char, &'static str)> = Vec::new();
        let mut index_of: HashMap<char, u32> = HashMap::new();
        let mut splits: Vec<Split> = Vec::new();
        let mut joined: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        for line in chaizi.lines().filter(|line| !line.starts_with('#')) {
            let mut fields = line.split('\t');
            let (Some(ch), Some(reading), Some(parts), Some(readings)) = (
                fields.next().and_then(single_char),
                fields.next(),
                fields.next(),
                fields.next(),
            ) else {
                continue;
            };
            let entry = match index_of.get(&ch) {
                Some(&known) => known,
                None => {
                    index_of.insert(ch, entries.len() as u32);
                    entries.push((ch, reading.split(' ').next().unwrap_or_default()));
                    entries.len() as u32 - 1
                }
            };
            // 第五列是每条拆法的来源（jt / ft）：老表没有这一列，按简体算。
            let origin = fields.next().unwrap_or_default();
            for (at, (one, list)) in parts.split(' ').zip(readings.split(' ')).enumerate() {
                if one.is_empty() || one.chars().count() != list.split('\'').count() {
                    continue;
                }
                splits.push(Split {
                    entry,
                    parts: one,
                    readings: list,
                    traditional: origin.split(' ').nth(at) == Some("ft"),
                });
                joined.entry(joined_key(list)).or_default().push(entry);
            }
        }
        for rows in joined.values_mut() {
            rows.sort_unstable();
            rows.dedup();
        }

        let mut strokes: HashMap<char, &'static str> = HashMap::new();
        let mut stroke_order: Vec<(char, &'static str, &'static str, u32)> = Vec::new();
        let mut unknown = 0u32;
        for line in stroke.lines().filter(|line| !line.starts_with('#')) {
            let mut fields = line.split('\t');
            let (Some(ch), Some(sequence)) = (fields.next().and_then(single_char), fields.next())
            else {
                continue;
            };
            strokes.insert(ch, sequence);
            let rank = match index_of.get(&ch) {
                Some(&known) => (known, entries[known as usize].1),
                None => {
                    unknown += 1;
                    (entries.len() as u32 + unknown, "")
                }
            };
            stroke_order.push((ch, rank.1, sequence, rank.0));
        }
        stroke_order.sort_unstable_by_key(|(_, _, _, rank)| *rank);

        let mut alias: HashMap<char, Alias> = HashMap::new();
        for line in parts.lines().filter(|line| !line.starts_with('#')) {
            let mut fields = line.split('\t');
            let Some(ch) = fields.next().and_then(single_char) else {
                continue;
            };
            let readings: Box<[&'static str]> = fields
                .next()
                .unwrap_or_default()
                .split(' ')
                .filter(|one| !one.is_empty())
                .collect::<Vec<_>>()
                .into_boxed_slice();
            let sequence: String = fields
                .next()
                .unwrap_or_default()
                .split(' ')
                .filter(|one| !one.is_empty())
                .collect();
            let strokes = (!sequence.is_empty()).then(|| sequence.into_boxed_str());
            alias.insert(ch, Alias { readings, strokes });
        }

        let mut by_first: HashMap<char, Vec<u32>> = HashMap::new();
        for (index, split) in splits.iter().enumerate() {
            let Some(part) = split.parts.chars().next() else {
                continue;
            };
            let mut seen: Vec<char> = Vec::new();
            let push =
                |lead: char, seen: &mut Vec<char>, by_first: &mut HashMap<char, Vec<u32>>| {
                    if !seen.contains(&lead) {
                        seen.push(lead);
                        by_first.entry(lead).or_default().push(index as u32);
                    }
                };
            for reading in split
                .readings
                .split('\'')
                .next()
                .unwrap_or_default()
                .split(',')
            {
                if let Some(lead) = reading.chars().next() {
                    push(lead, &mut seen, &mut by_first);
                }
            }
            if let Some(one) = alias.get(&part) {
                for reading in &*one.readings {
                    if let Some(lead) = reading.chars().next() {
                        push(lead, &mut seen, &mut by_first);
                    }
                }
            }
            // 第一个部件也可能按笔顺打（`phspnkou` = 禾的笔顺 + 口的读音）。
            let sequence = strokes
                .get(&part)
                .copied()
                .or_else(|| alias.get(&part).and_then(|one| one.strokes.as_deref()));
            if let Some(lead) = sequence.and_then(|sequence| sequence.chars().next()) {
                push(lead, &mut seen, &mut by_first);
            }
        }

        // 笔顺索引：前缀桶给精确匹配用、长度桶给容错用。
        let mut stroke_prefix: HashMap<&'static str, Vec<u32>> = HashMap::new();
        let mut stroke_by_len: HashMap<usize, Vec<u32>> = HashMap::new();
        for (index, (_, _, sequence, _)) in stroke_order.iter().enumerate() {
            // 笔顺键都是 ASCII（h / s / p / n / z），按字节切前 1~3 个是安全的。
            let bytes = sequence.len();
            for take in 1..=3.min(bytes) {
                stroke_prefix
                    .entry(&sequence[..take])
                    .or_default()
                    .push(index as u32);
            }
            stroke_by_len
                .entry(sequence.chars().count())
                .or_default()
                .push(index as u32);
        }

        Self {
            entries,
            splits,
            by_first,
            joined,
            strokes,
            parts: alias,
            stroke_order,
            stroke_prefix,
            stroke_by_len,
        }
    }

    /// 按 `body` 找字，见 [`super::lookup`]。
    pub fn lookup(&self, body: &str, limit: usize) -> Vec<Hit> {
        if body.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut scored: Vec<(Hit, u32)> = Vec::new();
        if let Some(bucket) = body
            .chars()
            .find(|&ch| ch != '\'')
            .and_then(|lead| self.by_first.get(&lead))
        {
            for index in bucket {
                let split = &self.splits[*index as usize];
                if let Some(hit) = align::align(self, split, body) {
                    scored.push((hit, split.entry));
                }
            }
        }
        // 整串全是笔画键（允许夹带手动切分符 `'`）：再按整字笔顺找一遍，正序在前、倒序在后。
        let stripped_strokes: String = body.chars().filter(|&ch| ch != '\'').collect();
        if !stripped_strokes.is_empty() && stripped_strokes.chars().all(is_stroke) {
            // 只看「整字笔顺」这一轮有没有对上：scored 里可能已经有部件读音的命中。
            let exact = scored.len();
            self.collect_strokes(&stripped_strokes, Tier::Stroke, &mut scored);
            let reversed: String = stripped_strokes.chars().rev().collect();
            if reversed != stripped_strokes {
                self.collect_strokes(&reversed, Tier::Reversed, &mut scored);
            }
            // 一笔没错的都没有时，才去找「错了一两笔」的字：有对的就不拿错的挤在前面。
            if scored.len() == exact {
                self.collect_fuzzy_strokes(&stripped_strokes, &mut scored);
            }
            if stripped_strokes.len() != body.len() {
                for (hit, _) in &mut scored[exact..] {
                    hit.consumed = body.len();
                }
            }
        }
        scored.sort_by_key(sort_key);
        let mut seen: Vec<u32> = Vec::new();
        let mut hits = Vec::new();
        for (hit, entry) in scored {
            if seen.contains(&entry) {
                continue;
            }
            // 只吃掉小半段的匹配是「另一条路的巧合」；吃得太少的丢掉，免得长英文串冒出不相干的字。
            let (needed, total) = match hit.tier {
                Tier::Reading => (3, 5),
                Tier::Mixed | Tier::Stroke | Tier::Reversed => (3, 4),
                // 打错了位的本来就没「吃掉多少」这回事，整段都算数。
                Tier::Fuzzy => (1, 1),
            };
            if hit.consumed < body.len() && hit.consumed * total <= body.len() * needed {
                continue;
            }
            seen.push(entry);
            hits.push(hit);
            if hits.len() >= limit {
                break;
            }
        }
        hits
    }

    /// 整字笔顺以 `body` 开头的字。
    fn collect_strokes(&self, body: &str, tier: Tier, out: &mut Vec<(Hit, u32)>) {
        let head = &body[..body.len().min(3)];
        let Some(bucket) = self.stroke_prefix.get(head) else {
            return;
        };
        for index in bucket {
            let (ch, reading, sequence, rank) = &self.stroke_order[*index as usize];
            if sequence.starts_with(body) {
                out.push((
                    Hit {
                        ch: *ch,
                        reading,
                        tier,
                        consumed: body.len(),
                        remaining: sequence.chars().count() - body.chars().count(),
                        complete: sequence.len() == body.len(),
                        whole: true,
                        traditional: false,
                        distance: 0,
                    },
                    *rank,
                ));
            }
        }
    }

    /// 笔画打错了位的字：整段长度对得上、差一两笔的字仍给出来，档位排在打得对的之后。
    fn collect_fuzzy_strokes(&self, body: &str, out: &mut Vec<(Hit, u32)>) {
        let typed = body.chars().count();
        for length in [typed.saturating_sub(1), typed, typed + 1] {
            let Some(bucket) = self.stroke_by_len.get(&length) else {
                continue;
            };
            self.fuzzy_in_bucket(body, bucket, out);
        }
    }

    /// 在一个长度桶里比编辑距离，差一两笔的字收进来。
    fn fuzzy_in_bucket(&self, body: &str, bucket: &[u32], out: &mut Vec<(Hit, u32)>) {
        for index in bucket {
            let (ch, reading, sequence, rank) = &self.stroke_order[*index as usize];
            let distance = edit_distance(body, sequence);
            if distance == 0 || distance > 2 {
                continue;
            }
            out.push((
                Hit {
                    ch: *ch,
                    reading,
                    tier: Tier::Fuzzy,
                    distance,
                    consumed: body.len(),
                    remaining: 0,
                    complete: false,
                    whole: false,
                    traditional: false,
                },
                *rank,
            ));
        }
    }

    /// 老的「整串读音」口径：`mumu` / `mu'mu` → 部件读音连写 `mumu` 的整串或前缀。
    pub fn has_reading_match(&self, keys: &str) -> bool {
        let stripped: String = keys.chars().filter(|&ch| ch != '\'').collect();
        let keys = stripped.as_str();
        if keys.is_empty() {
            return false;
        }
        if self.joined.contains_key(keys) {
            return true;
        }
        self.joined
            .range::<str, _>((std::ops::Bound::Excluded(keys), std::ops::Bound::Unbounded))
            .next()
            .is_some_and(|(key, _)| key.starts_with(keys))
    }

    /// 字本身。
    pub(super) fn char_of(&self, index: u32) -> char {
        self.entries[index as usize].0
    }

    /// 字的读音。
    pub(super) fn reading_of(&self, index: u32) -> &'static str {
        self.entries[index as usize].1
    }

    /// 一个部件的笔顺：先查笔顺表，再查部件别名的补录。
    pub fn strokes_of(&self, ch: char) -> Option<&str> {
        self.strokes.get(&ch).copied().or_else(|| {
            self.parts
                .get(&ch)
                .and_then(|alias| alias.strokes.as_deref())
        })
    }

    /// 一个部件额外的读音（`囗` 认 `kou`）。
    pub(super) fn alias_readings(&self, ch: char) -> &[&'static str] {
        self.parts
            .get(&ch)
            .map(|alias| &*alias.readings)
            .unwrap_or_default()
    }
}

/// 排序键：吃得最多 → 整字笔顺 → 还差几笔 → 档位 → 错笔距离 → 是否走完 → 繁体未走完 → 字频。
fn sort_key(
    scored: &(Hit, u32),
) -> (
    std::cmp::Reverse<usize>,
    bool,
    usize,
    Tier,
    usize,
    bool,
    bool,
    u32,
) {
    (
        std::cmp::Reverse(scored.0.consumed),
        !scored.0.whole,
        scored.0.remaining,
        scored.0.tier,
        scored.0.distance,
        !scored.0.complete,
        scored.0.traditional && !scored.0.complete,
        scored.1,
    )
}

/// 是不是笔画键。
pub(super) fn is_stroke(ch: char) -> bool {
    matches!(ch, 'h' | 's' | 'p' | 'n' | 'z')
}

/// 把部件读音列表连起来：`mu'mu` → `mumu`。多读音的部件取第一个。
fn joined_key(list: &str) -> String {
    if !list.contains('\'') && !list.contains(',') {
        return list.to_owned();
    }
    list.split('\'')
        .filter_map(|one| one.split(',').next())
        .collect()
}

fn single_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let ch = chars.next()?;
    chars.next().is_none().then_some(ch)
}
