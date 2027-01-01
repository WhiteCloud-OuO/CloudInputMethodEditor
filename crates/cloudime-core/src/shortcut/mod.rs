//! 快捷候选（搜狗「v 模式」的那一套）：不查词库、由输入本身直接算出来的候选。
//!
//! - `rq` / `sj` / `xq`：今天的日期、现在的时间、星期几，插在本地候选第二位起。
//! - 表达式键 `v`（[`EXPRESSION_PREFIX`]）开头进表达式模式：`v1+2` 出 `3` 与 `1+2=3`，
//!   `v123` 出中文数字与金额（小写与大写），`v123.5` 出小数读法与金额，同样各有小写与大写
//!   （一百二十三元五角 / 壹佰贰拾叁元伍角）。表达式模式下缓冲区允许数字与运算符，候选不走拼音解析。
//!
//! V 模式还接受 Lua 脚本在加载期注册的静态前缀与候选（[`ScriptVMode`]，见 `docs/design/v-mode-scripts.md`）：
//! 查询只读快照，不执行 Lua；前缀完全相等才命中。

mod calendar;
mod evaluator;
mod numeral;
mod radix;
mod scripted;
mod unicode;

use jiff::Zoned;

use crate::candidate::{Candidate, CandidateKind};

pub use calendar::{date_forms, now_forms, time_forms, weekday_forms};
pub use evaluator::{evaluate, evaluate_basic};
pub use numeral::{
    amount_lower, amount_upper, chinese_decimal_lower, chinese_decimal_upper, chinese_lower,
    chinese_upper,
};
pub use radix::conversion_forms;
pub use scripted::{ScriptVMode, ScriptVModeCandidate, ScriptVModeSet};
pub use unicode::{unicode_code_point, unicode_decimal};

/// 表达式模式的固定前缀。`v` 不是任何拼音音节的开头，用它不会和拼音冲突。
pub const EXPRESSION_PREFIX: char = 'v';

/// 表达式模式下允许敲进缓冲区的非字母字符：数字、四则运算（`-` 除外，V 模式里它是翻页键）、
/// 求余 `%`、阶乘 `!`、复数模 `@`、幂 `^`、`,`（函数参数分隔）、`#` 取名前缀。
/// 字母（函数名、虚数单位 `i`）本来就能进缓冲区；`x` 不是乘号，乘要敲 `*`。
/// `=` / `>` 只在高级计算界面里由“所有可打印 ASCII 都进算式”那条路进入，V 模式里 `=` 是翻页键。
pub fn is_expression_char(c: char) -> bool {
    c.is_ascii_digit()
        || matches!(
            c,
            '+' | '*' | '/' | '%' | '!' | '@' | '#' | '(' | ')' | ',' | '.' | '^'
        )
}

/// V 模式里时间类快捷候选的种类；拼音方案按 `sj/rq/xq/xz` 选，形码方案按这些词的五笔全码选。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TimeShortcut {
    Time,
    Date,
    Weekday,
    Now,
}

impl TimeShortcut {
    /// 拼音方案的固定码：`sj` / `rq` / `xq` / `xz`。
    pub fn from_pinyin(body: &str) -> Option<Self> {
        match body {
            "sj" => Some(Self::Time),
            "rq" => Some(Self::Date),
            "xq" => Some(Self::Weekday),
            "xz" => Some(Self::Now),
            _ => None,
        }
    }
}

/// V 模式（`v` 开头）的快捷候选：日期 / 时间 / 星期 / 现在，或算式与数字。
/// `input` 带前导 `v`；`seconds` 是设置里的「V 模式的时间显示秒数」。
pub fn v_mode_candidates(input: &str, now: &Zoned, seconds: bool) -> Vec<Candidate> {
    let body = input.strip_prefix(EXPRESSION_PREFIX).unwrap_or(input);
    v_mode_candidates_of(input, TimeShortcut::from_pinyin(body), now, seconds)
}

/// 指定时间类（或 `None` 按算式 / 中文数字）出 V 模式候选；形码方案用它把词的五笔全码映射进来。
pub fn v_mode_candidates_of(
    input: &str,
    kind: Option<TimeShortcut>,
    now: &Zoned,
    seconds: bool,
) -> Vec<Candidate> {
    let body = input.strip_prefix(EXPRESSION_PREFIX).unwrap_or(input);
    let texts = match kind {
        Some(TimeShortcut::Time) => time_forms(now, seconds),
        Some(TimeShortcut::Date) => date_forms(now),
        Some(TimeShortcut::Weekday) => weekday_forms(now),
        Some(TimeShortcut::Now) => now_forms(now, seconds),
        None => expression_forms(body),
    };
    texts.into_iter().map(shortcut_candidate).collect()
}

/// 表达式计算面板（V 模式里按 Tab 进来）的候选：**只有结果这一条** —— 算式空着显示 `0`，
/// 算错 / 溢出就是空表（面板那边显示成没有候选）。`=>` 进制转换仍给三条转换结果。
pub fn result_candidates(body: &str) -> Vec<Candidate> {
    if let Some(forms) = conversion_forms(body) {
        return forms.into_iter().map(shortcut_candidate).collect();
    }
    let text = if body.trim().is_empty() {
        "0".to_owned()
    } else {
        match evaluate(body) {
            Some(result) => result,
            None => return Vec::new(),
        }
    };
    vec![shortcut_candidate(text)]
}

fn shortcut_candidate(text: String) -> Candidate {
    Candidate {
        text,
        display: None,
        kind: CandidateKind::Shortcut,
        syllables: Vec::new(),
        reading: None,
        auxiliary: None,
        auxiliary_typed: None,
        syllable_correction: None,
    }
}

/// 金额最多几位小数（角、分）。
const AMOUNT_FRACTION_DIGITS: usize = 2;

/// 表达式键之后的部分：一个数出中文数字与金额，四则运算出结果与「算式=结果」。
fn expression_forms(body: &str) -> Vec<String> {
    if let Some(forms) = conversion_forms(body) {
        return forms;
    }
    if let Some(forms) = number_forms(body) {
        return forms;
    }
    match evaluate_basic(body) {
        Some(result) => vec![result.clone(), format!("{body}={result}")],
        None => Vec::new(),
    }
}

/// 单个非负数（`123`、`123.5`）：中文数字在前，金额在后；小数超过两位没有金额写法。
/// 末尾刚敲了 `.`（`123.`）按整数给，候选不闪。
fn number_forms(body: &str) -> Option<Vec<String>> {
    let (integer, fraction) = body.split_once('.').unwrap_or((body, ""));
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    if integer.is_empty() || !digits(integer) || !digits(fraction) {
        return None;
    }
    let mut forms = if fraction.is_empty() {
        vec![chinese_lower(integer), chinese_upper(integer)]
    } else {
        vec![
            chinese_decimal_lower(integer, fraction),
            chinese_decimal_upper(integer, fraction),
        ]
    };
    if fraction.len() <= AMOUNT_FRACTION_DIGITS {
        forms.push(amount_lower(integer, fraction));
        forms.push(amount_upper(integer, fraction));
    }
    Some(forms)
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;
    use jiff::tz::TimeZone;

    use super::*;

    fn now() -> Zoned {
        date(2026, 5, 4)
            .at(14, 8, 36, 0)
            .to_zoned(TimeZone::UTC)
            .unwrap()
    }

    fn texts(input: &str, seconds: bool) -> Vec<String> {
        v_mode_candidates(input, &now(), seconds)
            .into_iter()
            .map(|c| c.text)
            .collect()
    }

    #[test]
    fn calendar_shortcuts() {
        assert_eq!(
            texts("vrq", false),
            [
                "2026年5月4日",
                "2026年05月04日",
                "2026-5-4",
                "2026-05-04",
                "2026/5/4",
                "2026/05/04",
                "5月4日",
                "05月04日",
                "5-4",
                "05-04",
                "5/4",
                "05/04",
            ]
        );
        assert_eq!(
            texts("vsj", false),
            [
                "14时08分",
                "下午2时08分",
                "14:08",
                "14-08",
                "2:08 p.m.",
                "2-08 p.m.",
                "2:08 pm",
                "2-08 pm",
            ]
        );
        assert_eq!(texts("vxq", false), ["星期一", "周一", "礼拜一"]);
        assert_eq!(
            texts("vxz", false),
            [
                "2026年5月4日14时08分",
                "2026年05月04日14时08分",
                "2026-5-4 14:08",
                "2026-05-04 14:08",
                "2026/5/4 14:08",
                "2026/05/04 14:08",
                "2026-5-4 2:08 p.m.",
                "2026-05-04 2:08 p.m.",
                "2026/5/4 2:08 p.m.",
                "2026/05/04 2:08 p.m.",
                "2026-5-4 2:08pm",
                "2026-05-04 2:08pm",
                "2026/5/4 2:08pm",
                "2026/05/04 2:08pm",
            ]
        );
        // 普通输入不再给日期 / 时间 / 星期快捷候选（见 engine::tests::lookup）。
    }

    #[test]
    fn seconds_follow_the_setting() {
        let all = texts("vsj", true);
        assert_eq!(
            &all[..4],
            ["14时08分36秒", "下午2时08分36秒", "14:08:36", "14-08-36"]
        );
        assert!(all.contains(&"2:08:36 p.m.".to_owned()));
        assert!(all.contains(&"2-08-36 p.m.".to_owned()));
        let now = texts("vxz", true);
        assert_eq!(now[0], "2026年5月4日14时08分36秒");
        assert!(now.contains(&"2026-05-04 2:08:36pm".to_owned()));
    }

    #[test]
    fn sunday_uses_礼拜天() {
        let sunday = date(2026, 5, 10)
            .at(6, 8, 0, 0)
            .to_zoned(TimeZone::UTC)
            .unwrap();
        let forms: Vec<String> = v_mode_candidates("vxq", &sunday, false)
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(forms, ["星期日", "周日", "礼拜天"]);

        let morning: Vec<String> = v_mode_candidates("vsj", &sunday, false)
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(&morning[..4], ["06时08分", "上午6时08分", "06:08", "06-08"]);
        assert!(morning.contains(&"6:08 a.m.".to_owned()));
        assert!(morning.contains(&"6-08 am".to_owned()));
    }

    #[test]
    fn expression_shortcuts() {
        assert_eq!(texts("v1+2", false), ["3", "1+2=3"]);
        // V 模式没进高级面板：函数不算，四则 / 取余 / 幂 / 阶乘照常
        assert!(texts("vsin(30)", false).is_empty());
        assert_eq!(texts("v2^10", false), ["1024", "2^10=1024"]);
        assert_eq!(texts("v5!", false), ["120", "5!=120"]);
        assert_eq!(texts("v7%3", false), ["1", "7%3=1"]);
        // `=>` 进制转换：源进制之外三种（只在高级计算界面里能输入 `=` / `>`）
        assert_eq!(
            result_candidates("=>255")
                .into_iter()
                .map(|candidate| candidate.text)
                .collect::<Vec<_>>(),
            ["0b11111111", "0o377", "0xff"]
        );
        assert_eq!(
            result_candidates("sin(30)")
                .into_iter()
                .map(|candidate| candidate.text)
                .collect::<Vec<_>>(),
            ["0.5"]
        );
        assert_eq!(
            texts("v123", false),
            [
                "一百二十三",
                "壹佰贰拾叁",
                "一百二十三元整",
                "壹佰贰拾叁元整"
            ]
        );
        assert_eq!(
            texts("v123.5", false),
            [
                "一百二十三点五",
                "壹佰贰拾叁点伍",
                "一百二十三元五角",
                "壹佰贰拾叁元伍角"
            ]
        );
        assert_eq!(texts("v123.", false), texts("v123", false));
        // 超过角分的小数只有读法；带运算符的照常算
        assert_eq!(
            texts("v3.14159", false),
            ["三点一四一五九", "叁点壹肆壹伍玖"]
        );
        assert_eq!(texts("v1.5*2", false), ["3", "1.5*2=3"]);
        assert!(texts("v", false).is_empty());
        assert!(texts("v1+", false).is_empty());
        assert!(texts("very", false).is_empty());
    }

    #[test]
    fn expression_chars() {
        assert!(is_expression_char('7'));
        assert!(is_expression_char('('));
        assert!(!is_expression_char('='));
        assert!(!is_expression_char('-'));
        assert!(!is_expression_char('>'));
        assert!(!is_expression_char('x'));
    }
}
