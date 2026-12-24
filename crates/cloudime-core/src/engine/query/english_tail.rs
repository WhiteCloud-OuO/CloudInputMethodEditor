use super::*;

/// 「拼音头 + 英文尾」的切法：`woxiangxuehaorust` 切成头 `woxiangxuehao` 与尾 rust。
/// 见 [`Engine::split_english_tail`]。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EnglishTail {
    /// 头段（拼音）占作用域开头多少字节。
    pub head_len: usize,

    /// 尾段对应的英文词，按词表里的写法（`api` → API）。
    pub word: String,

    /// 整段字母也能读成拼音（`database` → da ta ba se，`woxiangxuehaorust` → … ru s… t… 简拼）：两种读法要比分，
    /// 见 [`Engine::mixed_beats_plain`]；整段根本切不成拼音的（`wodeid` 的 i、`woyongvim` 的 v）直接按英文读。
    pub competes: bool,

    /// 全拼下可与整段纠错比分：至少四个字母，或为随包词表里的全大写缩写。
    pub competes_with_correction: bool,

    /// 这个英文词的 log 概率（按词表词频估），比分用。
    pub log_prob: f64,
}

/// 纯拼音读法靠吃掉英文尾首字母改写头段边界、且末尾仍留下落单残缺音节时
/// （如 `wodeid` → `wo dei d…` 我得多）与 4+ 字母 / 全大写缩写英文尾比分时的附加省略代价。
const BOUNDARY_CROSSED_TRAILING_PARTIAL_PENALTY: f64 = 10.0;

/// wordfreq 的 Zipf 频率（词表里 ×1000 存）换成 log 概率：Zipf z 是每十亿词里 10^z 次，即 log P = (z − 9)·ln 10。
/// 没有词频的（个人表里的词、`kubectl` 这类技术词）按 Zipf 3（百万分之一）算。
pub(crate) fn english_log_prob(frequency: Option<u32>) -> f64 {
    let zipf = frequency
        .map(|f| f64::from(f) / 1000.0)
        .filter(|z| *z > 0.0)
        .unwrap_or(ENGLISH_ZIPF_FLOOR)
        .max(ENGLISH_ZIPF_FLOOR);
    (zipf - 9.0) * std::f64::consts::LN_10
}

impl Engine {
    /// 整段输入的末尾是不是一个英文词：`woxiangxuehaorust` → 我想学好 + rust。
    ///
    /// 尾段要在英文词表里（个人表或随包表），头段要能切成每个音节都完整的拼音。
    /// 尾段自己就是完整拼音的（`database`、`fan`）要至少 [`MIN_PINYIN_LIKE_TAIL_LETTERS`] 个字母；
    /// 两个字母的尾段只认缩写词（ID / TV / OK）和个人表里的词：`to` / `it` 这类太容易撞上简拼。
    /// 同时满足的取最长的尾段（`wodedatabase` 取 database 不取 base）；带 `'` 的输入不切；
    /// 整段本身是英文词（`agent`）、拼音不像话时纠错能纠通（`shiide` → 是的）或有英文补全（`releas` → release）的也不切，
    /// 那几条路本来就排第一。
    /// 切出来只说明「可以这么读」，与拼音读法谁排前面看 `competes` 与比分。
    pub(crate) fn split_english_tail(&self, scope: &str) -> Option<EnglishTail> {
        // 关掉中英混输就整条路不走：整段按拼音读
        if !self.mixture_input {
            return None;
        }
        if scope.len() < MIN_ENGLISH_TAIL_HEAD_LETTERS + MIN_ENGLISH_TAIL_LETTERS
            || !scope.bytes().all(|b| b.is_ascii_lowercase())
        {
            return None;
        }
        let lists = self.english_lists();
        if lists.is_empty() {
            return None;
        }
        if lists.iter().any(|words| words.get(scope).is_some()) {
            return None;
        }
        let full = parser::segment_with(scope, self.use_jian_pin).ok();
        let unlikely = correction::unlikely_pinyin(full.as_ref().and_then(|s| s.first()), "")
            || correction::trailing_single_letter(full.as_ref().and_then(|s| s.first()));
        if (full.is_none() || unlikely)
            && scope.len() >= MIN_COMPLETION_LETTERS
            && lists
                .iter()
                .any(|words| !words.complete(scope, 1).is_empty())
        {
            return None;
        }
        let personal = self.learner.user_english();
        let bundled = self.english.as_ref();
        let longest = scope.len() - MIN_ENGLISH_TAIL_HEAD_LETTERS;
        let tail = (MIN_ENGLISH_TAIL_LETTERS..=longest).rev().find_map(|len| {
            let head_len = scope.len() - len;
            let tail = &scope[head_len..];
            let words = lists.iter().find(|words| words.get(tail).is_some())?;
            let word = words.get(tail)?;
            let acronym = word.bytes().any(|b| b.is_ascii_uppercase());
            let known = personal.is_some_and(|words| words.get(tail).is_some());
            if len == MIN_ENGLISH_TAIL_LETTERS && !acronym && !known {
                return None;
            }
            if parser::is_fully_segmentable(tail) && len < MIN_PINYIN_LIKE_TAIL_LETTERS {
                return None;
            }
            if !parser::is_fully_segmentable(&scope[..head_len]) {
                return None;
            }
            let long_tail = len >= MIN_PINYIN_LIKE_TAIL_LETTERS;
            let competes_with_correction = long_tail
                || bundled
                    .and_then(|words| words.get(tail))
                    .is_some_and(|word| word.bytes().all(|b| b.is_ascii_uppercase()));
            Some(EnglishTail {
                head_len,
                word: word.to_owned(),
                competes: full.is_some(),
                competes_with_correction,
                // 词频只问随包表：个人表存的是使用次数，当 Zipf×1000 读会一律塌到兜底。
                log_prob: english_log_prob(bundled.and_then(|words| words.frequency(tail))),
            })
        })?;
        // 拼写纠错能把整段纠成通顺的拼音（`shiide` → 是的，`yingagi` → 应该）：纠错胜出时不当英文；
        // 但 4+ 字母或全大写缩写英文尾与整段纠错按静态分竞争，句末英文足够合理时仍按混输读。
        if self.has_correction(scope) {
            let correction = self
                .best_correction_score(scope)
                .unwrap_or(f64::NEG_INFINITY);
            let mixed = self
                .mixed_score_against_correction(scope, &tail)
                .unwrap_or(f64::NEG_INFINITY);
            if !tail.competes_with_correction || mixed <= correction {
                return None;
            }
        }
        Some(tail)
    }

    /// 头段整句的静态路径分加英文词概率减切到英文的代价；与整段纠错比分用。
    fn mixed_score_against_correction(&self, scope: &str, tail: &EnglishTail) -> Option<f64> {
        if self.shuangpin.is_some() {
            return None;
        }
        let segmentations =
            parser::segment_with(&scope[..tail.head_len], self.use_jian_pin).ok()?;
        let head = self.convert_sentence_with(&segmentations.first()?.patterns(), false)?;
        if head.has_placeholder() {
            return None;
        }
        Some(head.static_score - head.penalty + tail.log_prob - ENGLISH_SWITCH_PENALTY)
    }

    /// 句末英文比分里，纯拼音靠吃掉英文尾首字母改写头段边界、且末尾只留下单个落单残缺音节时的附加省略代价；
    /// 末尾多个连续声母简拼（如 `bujiuss` → 不就是说）不扣。
    fn boundary_crossed_partial_penalty(
        &self,
        segmentation: &Segmentation,
        head_len: usize,
    ) -> f64 {
        if self.shuangpin.is_some()
            || segmentation.incomplete_count() != 1
            || !segmentation.last_is_partial()
        {
            return 0.0;
        }
        let mut offset = 0;
        let respects_head_boundary = segmentation.syllables.iter().any(|syllable| {
            offset += syllable.text.len();
            offset == head_len
        });
        if respects_head_boundary {
            0.0
        } else {
            BOUNDARY_CROSSED_TRAILING_PARTIAL_PENALTY
        }
    }

    /// 整段也能读成拼音时两种读法比分：头段整句的得分加英文词的 log 概率、扣掉切到英文的代价，高过整段按拼音读的整句就按英文读。
    /// 拼音读法末尾的单字母也读（`huoz` → 或者，不是 或 + 丢掉 z），两边覆盖同样多的字母才公平。
    /// `wodedatabase`：我的 + database 赢过 我的大塔巴瑟；`womenqubeijing`：我们去北京 赢过 我们去 + Beijing；
    /// `taida`：太大 赢过 他 + Ida；`huoz`：或者 赢过 和 + Oz。
    pub(super) fn mixed_beats_plain(&self, scope: &str, tail: &EnglishTail) -> bool {
        let convert = |text: &str, whole: bool| {
            let segmentations = parser::segment_with(text, self.use_jian_pin).ok()?;
            let segmentation = segmentations.first()?.clone();
            let conversion = self.convert_sentence_with(&segmentation.patterns(), whole)?;
            Some((segmentation, conversion))
        };
        let (Some((_, head)), Some((plain_segmentation, plain))) = (
            convert(&scope[..tail.head_len], false),
            convert(scope, true),
        ) else {
            return false;
        };
        if head.has_placeholder() {
            return false;
        }
        let boundary_penalty = if tail.competes_with_correction {
            self.boundary_crossed_partial_penalty(&plain_segmentation, tail.head_len)
        } else {
            0.0
        };
        let comparable = |conversion: &Conversion| conversion.static_score - conversion.penalty;
        let mixed = comparable(&head) + tail.log_prob - ENGLISH_SWITCH_PENALTY;
        let plain_score = comparable(&plain) - boundary_penalty;
        tracing::debug!(
            word = %tail.word,
            head = %head.text, head_score = comparable(&head),
            plain = %plain.text, plain_score, boundary_penalty,
            tail_log_prob = tail.log_prob, mixed,
            wins = mixed > plain_score,
            "句末英文与拼音整句比分"
        );
        mixed > plain_score
    }

    /// 头段拼音转成的汉字加上英文尾段：候选的音节是头段的全拼音节加上敲的尾段字母（上屏按它们消耗拼音）。
    /// 头段有占位音节的不出。权重用头段路径的整句权重。
    pub(super) fn mixed_sentence(
        &self,
        head: &Segmentation,
        tail: &EnglishTail,
    ) -> Option<(Candidate, f64)> {
        let conversion = self.convert_sentence(&head.patterns())?;
        if conversion.has_placeholder() {
            return None;
        }
        let weight = conversion.weight();
        let typed = &self.composition.scope()[tail.head_len..];
        let mut syllables = conversion.syllables;
        // 反引号轮换的英文大小写两个读法都要跟：句末英文词这里单独拼，`mixed_candidate` 那边另算。
        // 尾段整段按 Shift 敲的（`kaifaRUST`）保留大写，不跟轮换。
        let upper = self
            .composition
            .is_shifted_span(tail.head_len, tail.head_len + typed.len());
        let word = if upper {
            typed.to_ascii_uppercase()
        } else {
            self.english_case().apply(&tail.word)
        };
        syllables.push(typed.to_owned());
        Some((
            Candidate {
                text: format!("{}{}", conversion.text, word),
                display: None,
                kind: CandidateKind::Sentence,
                syllables,
                reading: None,
                auxiliary: None,
                auxiliary_typed: None,
                syllable_correction: None,
            },
            weight,
        ))
    }
}
