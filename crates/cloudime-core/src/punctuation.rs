//! 中文模式下的标点与符号映射。
//!
//! 组句期间 `-` `=` 是翻页键（由壳先处理）；这里只回答「这个字符该变成什么」：
//! 先是配置里的符号映射（`[input] punctuation_marks_mapping`），再是内置的全角标点表（`，。？！……` 与引号配对）。
//!
//! 两者都受「数字后标点保持半角」约束（配置 `[input] use_half_wide_punctuation_marks_after_digital`，
//! 缺省开）：上一个输入是数字时一律不转，`23:06`、`2.36`、`25+9` 里的标点才留得住半角。
//!
//! 符号映射里「先敲 A 再敲 B」的规则（`~=` → `≈`）要撤掉 A 那一键已经上屏的输出：`symbol` 把要撤掉的字符数
//! 一并返回，壳转成协议里的 `delete_before` 让 DLL 删掉。

/// 配置里的「中文模式下符号映射」。
///
/// 键的写法：单个字符就是那个键（`"/" = "、"`）；`{kp}` 前缀表示小键盘（`"{kp}*" = "×"`）；
/// 两个字符表示先敲前一个再敲后一个（`"~=" = "≈"`）。看不懂的条目直接丢掉。
///
/// 两键写法 Core 里仍然支持（CLI / 测试直接建表时能用），但**配置侧不再产生它**：
/// `[input] punctuation_marks_mapping` 现在是一个只含单键那 5 项的位图（见 `PUNCTUATION_MAPPING_BITS`）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Mapping {
    /// 单键：按键字符、是否小键盘、上屏文本。
    single: Vec<(char, bool, String)>,

    /// 两键：前一个按键、本按键、上屏文本。
    pair: Vec<(char, char, String)>,
}

/// 小键盘条目的前缀。
const KEYPAD_PREFIX: &str = "{kp}";

impl Mapping {
    /// 按配置里的写法建表。
    pub fn from_pairs<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut mapping = Self::default();
        for (notation, text) in pairs {
            let notation = notation.trim();
            let keypad = notation.starts_with(KEYPAD_PREFIX);
            let rest = notation.strip_prefix(KEYPAD_PREFIX).unwrap_or(notation);
            let mut chars = rest.chars();
            match (chars.next(), chars.next(), chars.next()) {
                (Some(key), None, _) => mapping.single.push((key, keypad, text.to_owned())),
                // 两键规则只在主键区有意义：小键盘上一个一个按算不上「先敲 A 再敲 B」
                (Some(first), Some(second), None) if !keypad => {
                    mapping.pair.push((first, second, text.to_owned()));
                }
                _ => {}
            }
        }
        mapping
    }

    /// 一条规则都没有。
    pub fn is_empty(&self) -> bool {
        self.single.is_empty() && self.pair.is_empty()
    }

    /// 单键规则。
    fn single(&self, key: char, keypad: bool) -> Option<&str> {
        self.single
            .iter()
            .find(|(key_, kp, _)| *key_ == key && *kp == keypad)
            .map(|(.., text)| text.as_str())
    }

    /// 两键规则：先敲 `first` 再敲 `key`。
    fn pair(&self, first: char, key: char) -> Option<&str> {
        self.pair
            .iter()
            .find(|(a, b, _)| *a == first && *b == key)
            .map(|(.., text)| text.as_str())
    }
}

/// 符号映射命中的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedSymbol {
    /// 上屏的文本。
    pub text: String,

    /// 先撤掉光标前这么多个字符：两键规则的第一个键已经上屏了，换掉才看得见 `≈`。
    pub delete_before: u16,
}

/// 智能符号：中文模式下，光标前一个字符决定按空格时上屏什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmartSymbol {
    /// 单个空格：全角逗号。
    Comma,
    /// 双击空格：`说` 后面的冒号与开引号。
    OpeningQuote,
    /// 双击空格：问号。
    Question,
    /// 双击空格：叹号。
    Exclamation,
    /// 双击空格：破折号。
    Dash,
    /// 双击空格：句号。
    FullStop,
}

impl SmartSymbol {
    /// 上屏的文本（成对补全的右半边由壳按配置再补）。
    pub fn text(self) -> &'static str {
        match self {
            Self::Comma => "，",
            Self::OpeningQuote => "：“",
            Self::Question => "？",
            Self::Exclamation => "！",
            Self::Dash => "——",
            Self::FullStop => "。",
        }
    }

    /// 是不是「说」后面那个开引号：成对补全开着时要连右半边一起上屏、光标停在中间。
    pub fn opens_quote(self) -> bool {
        self == Self::OpeningQuote
    }
}

/// 单个空格：光标前是汉字时换成全角逗号；不是汉字就交还应用。
pub fn smart_space_single(before: Option<char>) -> Option<SmartSymbol> {
    before
        .filter(|c| crate::sentence::is_han(*c))
        .map(|_| SmartSymbol::Comma)
}

/// 连按两个空格：按光标前那个汉字选标点。不是汉字就交还应用（两次空格都不动）。
pub fn smart_space_double(before: Option<char>) -> Option<SmartSymbol> {
    let before = before.filter(|c| crate::sentence::is_han(*c))?;
    Some(match before {
        '说' | '說' => SmartSymbol::OpeningQuote,
        '吗' | '嗎' | '呢' | '嘛' => SmartSymbol::Question,
        '呀' | '啊' | '哟' | '喲' | '唷' | '哇' | '哦' | '喔' | '噢' => {
            SmartSymbol::Exclamation
        }
        '呜' | '嗚' | '嘶' | '吱' | '嘎' => SmartSymbol::Dash,
        _ => SmartSymbol::FullStop,
    })
}

/// 引号成对切换与「上一个按键」的状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Punctuation {
    /// 下一个 `"` 是左引号。
    double_quote_open: bool,

    /// 下一个 `'` 是左引号。
    single_quote_open: bool,

    /// 光标前紧挨着几个 ASCII 数字；不为零时 `.` 保持半角（`3.14`）。
    digits_before: usize,

    /// 上一个按键真正上屏的东西：`(敲的字符, 上了几个字符)`。两键规则要撤掉它，
    /// 所以只在「上一键原样上屏或转换上屏」时有效，上屏过词（`note_committed`）就作废。
    previous_key: Option<(char, usize)>,

    /// 配置的符号映射（中文模式）。
    mapping: Mapping,

    /// 数字后标点保持半角（缺省开，与配置的缺省一致）。
    half_after_digit: bool,
}

impl Default for Punctuation {
    fn default() -> Self {
        Self {
            double_quote_open: false,
            single_quote_open: false,
            digits_before: 0,
            previous_key: None,
            mapping: Mapping::default(),
            half_after_digit: true,
        }
    }
}

impl Punctuation {
    /// 换配置里的符号映射。
    pub fn set_mapping(&mut self, mapping: Mapping) {
        self.mapping = mapping;
    }

    /// 数字后标点是否保持半角（`[input] use_half_wide_punctuation_marks_after_digital`）。
    pub fn set_half_after_digit(&mut self, on: bool) {
        self.half_after_digit = on;
    }

    /// 配置的符号映射：`keypad` 的键只认 `{kp}` 条目，两键规则看上一个按键。
    /// 不需要转换返回 `None`，壳把原字符交给应用。
    pub fn symbol(&mut self, c: char, keypad: bool) -> Option<MappedSymbol> {
        let after_digit = self.after_digit();
        // 上一个按键的上下文用完即弃：中间隔了别的键就不再凑成两键规则
        let previous = self.previous_key.take();
        if after_digit {
            return None;
        }
        let (text, delete_before) = match previous.and_then(|(first, chars)| {
            self.mapping
                .pair(first, c)
                .map(|text| (text.to_owned(), chars))
        }) {
            Some((text, chars)) => (text, u16::try_from(chars).unwrap_or(u16::MAX)),
            None => (self.mapping.single(c, keypad)?.to_owned(), 0),
        };
        self.digits_before = 0;
        self.previous_key = Some((c, text.chars().count()));
        Some(MappedSymbol {
            text,
            delete_before,
        })
    }

    /// 内置的全角标点表：`c` 对应的全角标点；不需要转换的返回 `None`，壳把原字符交给应用。
    pub fn convert(&mut self, c: char) -> Option<String> {
        let after_digit = self.after_digit();
        // 数字自己不转换，接着由 `note_passthrough` 续上计数；别的字符都把它断开
        if !c.is_ascii_digit() {
            self.digits_before = 0;
        }
        if after_digit {
            return None;
        }
        let converted = match c {
            ',' => "，",
            '.' => "。",
            '?' => "？",
            '!' => "！",
            ':' => "：",
            ';' => "；",
            '(' => "（",
            ')' => "）",
            '[' => "【",
            ']' => "】",
            '<' => "《",
            '>' => "》",
            '\\' => "、",
            '^' => "……",
            '_' => "——",
            '$' => "￥",
            '~' => "～",
            '"' => {
                self.double_quote_open = !self.double_quote_open;
                if self.double_quote_open { "“" } else { "”" }
            }
            '\'' => {
                self.single_quote_open = !self.single_quote_open;
                if self.single_quote_open { "‘" } else { "’" }
            }
            _ => return None,
        };
        let text = converted.to_owned();
        self.previous_key = Some((c, text.chars().count()));
        Some(text)
    }

    /// 壳把没有转换的字符原样交给应用后调用。
    pub fn note_passthrough(&mut self, c: char) {
        self.count_digits(c.encode_utf8(&mut [0; 4]));
        self.previous_key = Some((c, 1));
    }

    /// 组句缓冲区收进了一个按键：断开数字计数，不再等着跳过右半边。
    pub fn note_composing(&mut self) {
        self.digits_before = 0;
        self.previous_key = None;
    }

    /// 有文本上屏后调用（候选、拼音、英文词）。
    pub fn note_committed(&mut self, text: &str) {
        self.count_digits(text);
        // 上屏了词，两键规则的前一键就无从谈起了
        self.previous_key = None;
    }

    /// 光标前删掉了一个字符：删完还是数字才接着算，再往前是什么不知道就当不是。
    pub fn note_backspace(&mut self) {
        self.digits_before = self.digits_before.saturating_sub(1);
        self.previous_key = None;
    }

    /// 光标离开了刚才的位置（方向键、换输入框、切应用）：不知道前面是不是数字，当作不是。
    pub fn note_caret_moved(&mut self) {
        self.digits_before = 0;
        self.previous_key = None;
    }

    /// 光标前又多了 `text`：数它末尾连着的数字，整段都是数字时接在原来的后面。
    fn count_digits(&mut self, text: &str) {
        let tail = text.bytes().rev().take_while(u8::is_ascii_digit).count();
        self.digits_before = if tail == text.len() {
            self.digits_before + tail
        } else {
            tail
        };
    }

    /// 光标前紧挨着数字，且配着「数字后标点保持半角」。
    fn after_digit(&self) -> bool {
        self.half_after_digit && self.digits_before > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping(pairs: [(&str, &str); 4]) -> Mapping {
        Mapping::from_pairs(pairs)
    }

    #[test]
    fn converts_common_marks_and_toggles_quotes() {
        let mut p = Punctuation::default();
        assert_eq!(p.convert(',').as_deref(), Some("，"));
        assert_eq!(p.convert('"').as_deref(), Some("“"));
        assert_eq!(p.convert('"').as_deref(), Some("”"));
        assert_eq!(p.convert('\'').as_deref(), Some("‘"));
        assert_eq!(p.convert('\'').as_deref(), Some("’"));
        assert_eq!(p.convert('a'), None);
        assert_eq!(p.convert('-'), None);
    }

    #[test]
    fn period_after_digit_stays_ascii() {
        let mut p = Punctuation::default();
        p.note_passthrough('3');
        assert_eq!(p.convert('.'), None);
        // 壳把上一个键原样交给应用（`note_passthrough`）之后，数字的状态就过去了
        p.note_passthrough('.');
        assert_eq!(p.convert('.').as_deref(), Some("。"));
        p.note_committed("第1");
        assert_eq!(p.convert('.'), None);
        p.note_committed("开发");
        assert_eq!(p.convert('.').as_deref(), Some("。"));
    }

    /// 数字后隔了空格、换行或挪了光标，`.` 就是句号；退格后按剩下的数字算。
    #[test]
    fn period_is_full_width_once_the_digit_is_no_longer_before_the_caret() {
        // 壳对每个直通字符先问 `convert` 再 `note_passthrough`
        fn typed(p: &mut Punctuation, text: &str) {
            for c in text.chars() {
                assert_eq!(p.convert(c), None);
                p.note_passthrough(c);
            }
        }
        for gap in [" ", "  ", "\n"] {
            let mut p = Punctuation::default();
            typed(&mut p, "3");
            typed(&mut p, gap);
            assert_eq!(p.convert('.').as_deref(), Some("。"), "{gap:?}");
        }
        let mut p = Punctuation::default();
        typed(&mut p, "3");
        p.note_caret_moved();
        assert_eq!(p.convert('.').as_deref(), Some("。"));
        typed(&mut p, "35");
        p.note_backspace();
        assert_eq!(p.convert('.'), None);
        typed(&mut p, "3");
        p.note_backspace();
        assert_eq!(p.convert('.').as_deref(), Some("。"));
        p.note_committed("第12");
        p.note_backspace();
        assert_eq!(p.convert('.'), None);
    }

    #[test]
    fn composing_breaks_digit_count() {
        let mut p = Punctuation::default();
        p.note_passthrough('3');
        p.note_composing();
        assert_eq!(p.convert('.').as_deref(), Some("。"));
    }

    #[test]
    fn every_mark_after_a_digit_stays_half_width() {
        let mut p = Punctuation::default();
        p.note_passthrough('3');
        assert_eq!(p.convert(':'), None);
        p.note_passthrough(':');
        // 只压住紧跟数字的那一个：再下一个就恢复转换
        assert_eq!(p.convert(',').as_deref(), Some("，"));
        p.note_passthrough('3');
        assert_eq!(p.convert(','), None);
        // 关掉之后恢复逐字符转换
        p.set_half_after_digit(false);
        p.note_passthrough('3');
        assert_eq!(p.convert(':').as_deref(), Some("："));
    }

    #[test]
    fn configured_mapping_adds_keys_and_keypad() {
        let mut p = Punctuation::default();
        p.set_mapping(mapping([
            ("/", "、"),
            ("~", "～"),
            ("{kp}*", "×"),
            ("{kp}/", "÷"),
        ]));
        assert_eq!(p.symbol('/', false).map(|m| m.text), Some("、".to_owned()));
        // 主键区的条目不管小键盘：小键盘的 / 走自己的规则
        assert_eq!(p.symbol('/', true).map(|m| m.text), Some("÷".to_owned()));
        assert_eq!(p.symbol('*', true).map(|m| m.text), Some("×".to_owned()));
        assert_eq!(p.symbol('*', false), None);
        // 内置表不受影响（映射里没有的键照旧转换）
        assert_eq!(p.convert(',').as_deref(), Some("，"));
    }

    #[test]
    fn two_key_rule_replaces_the_previous_key() {
        let mut p = Punctuation::default();
        // `~` 由内置表转成 `～`（上屏 1 个字），`=` 再敲时把它换成 ≈
        p.set_mapping(Mapping::from_pairs([("~=", "≈"), ("!=", "≠")]));
        assert_eq!(p.convert('~').as_deref(), Some("～"));
        let mapped = p.symbol('=', false).expect("两键规则命中");
        assert_eq!((mapped.text.as_str(), mapped.delete_before), ("≈", 1));
        // 中间隔了别的键就不再命中：上一键的上下文用完即弃
        p.note_passthrough('!');
        p.note_passthrough('a');
        assert_eq!(p.symbol('=', false), None);
        // 上屏过词之后也不命中（那一键的输出不该被当垫背的删掉）
        p.note_passthrough('!');
        p.note_committed("开发");
        assert_eq!(p.symbol('=', false), None);
    }

    #[test]
    fn smart_space_single_only_fires_after_han() {
        assert_eq!(smart_space_single(Some('说')), Some(SmartSymbol::Comma));
        assert_eq!(smart_space_single(Some('說')), Some(SmartSymbol::Comma));
        assert_eq!(smart_space_single(Some('a')), None);
        assert_eq!(smart_space_single(Some('，')), None);
        assert_eq!(smart_space_single(None), None);
    }

    #[test]
    fn smart_space_double_picks_the_symbol_from_the_last_han() {
        assert_eq!(
            smart_space_double(Some('说')),
            Some(SmartSymbol::OpeningQuote)
        );
        assert_eq!(
            smart_space_double(Some('說')),
            Some(SmartSymbol::OpeningQuote)
        );
        assert_eq!(smart_space_double(Some('吗')), Some(SmartSymbol::Question));
        assert_eq!(smart_space_double(Some('呢')), Some(SmartSymbol::Question));
        assert_eq!(smart_space_double(Some('嘛')), Some(SmartSymbol::Question));
        assert_eq!(
            smart_space_double(Some('呀')),
            Some(SmartSymbol::Exclamation)
        );
        assert_eq!(
            smart_space_double(Some('啊')),
            Some(SmartSymbol::Exclamation)
        );
        assert_eq!(
            smart_space_double(Some('哟')),
            Some(SmartSymbol::Exclamation)
        );
        assert_eq!(
            smart_space_double(Some('唷')),
            Some(SmartSymbol::Exclamation)
        );
        assert_eq!(
            smart_space_double(Some('哇')),
            Some(SmartSymbol::Exclamation)
        );
        assert_eq!(
            smart_space_double(Some('哦')),
            Some(SmartSymbol::Exclamation)
        );
        assert_eq!(
            smart_space_double(Some('喔')),
            Some(SmartSymbol::Exclamation)
        );
        assert_eq!(
            smart_space_double(Some('噢')),
            Some(SmartSymbol::Exclamation)
        );
        assert_eq!(smart_space_double(Some('呜')), Some(SmartSymbol::Dash));
        assert_eq!(smart_space_double(Some('嘶')), Some(SmartSymbol::Dash));
        assert_eq!(smart_space_double(Some('吱')), Some(SmartSymbol::Dash));
        assert_eq!(smart_space_double(Some('嘎')), Some(SmartSymbol::Dash));
        assert_eq!(smart_space_double(Some('好')), Some(SmartSymbol::FullStop));
        assert_eq!(smart_space_double(Some('a')), None);
        assert_eq!(smart_space_double(None), None);
    }

    #[test]
    fn smart_symbol_text_matches_the_rules() {
        assert_eq!(SmartSymbol::Comma.text(), "，");
        assert_eq!(SmartSymbol::OpeningQuote.text(), "：“");
        assert_eq!(SmartSymbol::Question.text(), "？");
        assert_eq!(SmartSymbol::Exclamation.text(), "！");
        assert_eq!(SmartSymbol::Dash.text(), "——");
        assert_eq!(SmartSymbol::FullStop.text(), "。");
        assert!(SmartSymbol::OpeningQuote.opens_quote());
        assert!(!SmartSymbol::Comma.opens_quote());
    }

    #[test]
    fn mapping_ignores_unreadable_entries() {
        let mapping = mapping([("", "、"), ("abc", "×"), ("{kp}~=", "≈"), ("[", "【")]);
        assert_eq!(mapping.single.len(), 1);
        assert!(mapping.pair.is_empty());
        assert!(!mapping.is_empty());
    }
}
