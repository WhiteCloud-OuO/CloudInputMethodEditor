use super::Transition;
use crate::engine::learning::SkippedDelta;

/// 一次跳过首位用户词触发的隐式降权，退格撤回时按差值还原。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedPenalty {
    pub input: String,
    pub text: String,
    pub delta: SkippedDelta,
}

/// 最近一次上屏记了哪些学习：用户把它退格删掉、再打同一段拼音换选别的词时，把这些记录退回去。
/// 没记学习的上屏（英文词、标点、原样上屏）也留一条只有长度的记录，退格数过它才能数到更早的词。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastCommit {
    /// 上屏的文本。
    pub text: String,

    /// 文本的字符数：退格这么多次就算整个删掉了。
    pub chars: usize,

    /// 消耗掉的那段拼音（按输入串记选择用的键）。
    pub input: String,

    /// 这次上屏候选的音节；只删了尾部、接着补选别的词时，用来对齐被删掉的那几个音节。
    pub syllables: Vec<String>,

    /// 记过一次选择次数（`Learner::record`）与输入串选择（`record_choice`）的词；整句上屏没有。
    pub chosen: Option<String>,

    /// 这次选择另外按候选完整全拼记下的键（与 `input` 不同时才有）；撤销时一并退回。
    pub full_choice: Option<String>,

    /// 记过的词转移（含上文与份数）。
    pub transitions: Vec<Transition>,

    /// 记进个人敲错表的 (敲的, 要的) 音节对。
    pub typos: Vec<(String, String)>,

    /// 上屏之后已经退格了几个字符。
    pub erased: usize,

    /// 输入日志里这次上屏的序号，撤销时指回去。
    pub log_id: u64,

    /// 整段拼音分几次选完时记的「整段 → 合成词」选择（学习键, 合成词），撤销时一并退回。
    pub phrase: Option<(String, String)>,

    /// 整段合成词另外按完整拼音记下的键；撤销时一并退回。
    pub phrase_full: Option<String>,

    /// 跳过首位用户词触发的隐式降权，退格撤回时还原。
    pub skipped_penalty: Option<SkippedPenalty>,
}

impl LastCommit {
    /// 没记任何学习的上屏：只记文本长度。
    pub fn plain(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            chars: text.chars().count(),
            input: String::new(),
            syllables: Vec::new(),
            chosen: None,
            full_choice: None,
            transitions: Vec::new(),
            typos: Vec::new(),
            erased: 0,
            log_id: 0,
            phrase: None,
            phrase_full: None,
            skipped_penalty: None,
        }
    }

    /// 已经整个删掉了。
    pub fn is_erased(&self) -> bool {
        self.chars > 0 && self.erased == self.chars
    }

    /// 再打的这段拼音是不是同一段：完全相同，或是它的前缀（重打后只选了前面一个短词）。
    pub fn same_input(&self, input: &str) -> bool {
        !input.is_empty() && self.input.starts_with(input)
    }
}
