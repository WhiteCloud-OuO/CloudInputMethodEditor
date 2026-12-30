use cloudime_dictionary::{Dictionary, WordList};

use super::Forgotten;
use crate::candidate::Candidate;
use crate::sentence::{Context, UserNgram};
use crate::shape::ShapeWordList;

/// 一次跳过首位用户词触发的隐式降权差值，供退格撤回时精确恢复。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SkippedDelta {
    /// 从当前输入串选择记忆扣掉的次数。
    pub choice_delta: u32,

    /// 从词频表扣掉的次数。
    pub count_delta: u32,
}

impl SkippedDelta {
    pub fn is_empty(self) -> bool {
        self.choice_delta == 0 && self.count_delta == 0
    }
}

/// 用户词频学习。
pub trait Learner: Send {
    /// 用户上屏了某个候选。
    fn record(&mut self, candidate: &Candidate);

    /// 形码用户词文件换一份（切形码方案时由壳调用：各方案学各的词）。
    /// 内存学习器 / 没实现的不需要处理，缺省什么都不做。
    fn set_shape_words_path(&mut self, _path: &std::path::Path) {}

    /// 该词被用户选择过的次数，没记录返回 0。
    fn weight(&self, text: &str) -> u32;

    /// 词级排序里的用户权重因子（乘在词频上），替代原来的「1 + 全局选过次数」。
    /// 自造词的权重写在用户词库的词频里（这里返回 1，不再叠加）；其余词按全局重复次数缓升。
    fn rank_weight(&self, _text: &str) -> f64 {
        1.0
    }

    /// 用户在输入串 `input`（候选覆盖的那段拼音，不含分隔符）下选了 `text`。
    /// 词级排序里同一输入串下选过的词排最前（`mgs` 选过 美国式，下次 `mgs` 它就是首选），与不分输入的 [`Self::weight`] 分开记：
    /// `ba` 下选的是 吧，`bazhege` 下选的是 把，混在一起数就分不清。
    fn record_choice(&mut self, _input: &str, _text: &str) {}

    /// `text` 在输入串 `input` 下被选过的次数，没记录返回 0。
    fn choice_weight(&self, _input: &str, _text: &str) -> u32 {
        0
    }

    /// 用户对输入串 `input` 按了回车原样上屏，而当时拼写纠错正生效：这个串就是要原样打的，以后不纠。
    fn record_raw(&mut self, _input: &str) {}

    /// `input` 被原样上屏过几次（见 [`Self::record_raw`]）。
    fn raw_count(&self, _input: &str) -> u32 {
        0
    }

    /// 撤销一次 [`Self::record`]：用户上屏后马上整个删掉重选了别的词，刚才那次不算数。
    fn unrecord(&mut self, _text: &str) {}

    /// 撤销一次 [`Self::record_choice`]。
    fn unrecord_choice(&mut self, _input: &str, _text: &str) {}

    /// 撤销 `times` 份 [`Self::record_transition`]。
    fn unrecord_transition(&mut self, _context: Context<'_>, _word: &str, _times: u32) {}

    /// 记一个词库里没有的词（自动造词、云联想），带全拼音节与初始用户权重；下次直接从本地出。
    /// `weight` 是它的用户权重，实现里当词频用（见 [`Self::rank_weight`]）。
    fn learn_word(&mut self, _text: &str, _syllables: &[String], _weight: f64) {}

    /// 记一个系统自动合成的低意图用户词（跨段自动拼词）：权重更低，被复用满阈值后自动转正。
    fn learn_auto_word(&mut self, text: &str, syllables: &[String], weight: f64) {
        self.learn_word(text, syllables, weight);
    }

    /// 该词是否是尚未转正的低意图系统自动造词。
    fn is_auto_user_word(&self, _text: &str) -> bool {
        false
    }

    /// 该文本是否已是用户词（手动或自动）。
    fn has_user_word(&self, _text: &str) -> bool {
        false
    }

    /// 用户又通过分次选词 / 整句上屏等方式完整打出了一个已有的用户词（不是直接选整词候选）：
    /// 给用户自造词库里的这条加一次复用权重；不在自造词库里就什么都不做。
    fn reuse_user_word(&mut self, _text: &str) {}

    /// 轻量隐式负反馈：同一输入串下用户跳过了首位的用户词改选别的候选。
    fn penalize_skipped(&mut self, _input: &str, _text: &str) -> SkippedDelta {
        SkippedDelta::default()
    }

    /// 撤销一次 [`Self::penalize_skipped`]。
    fn restore_skipped(&mut self, _input: &str, _text: &str, _delta: SkippedDelta) {}

    /// 记一个自造的英文词（Ctrl + 回车 记够两次），带初始权重；整串大小写不敏感地匹配。
    fn learn_english_word(&mut self, _text: &str, _weight: f64) {}

    /// 设置页直接把一条自造词的当前权重量成绝对值（写进 `base`、重选次数清 0）。
    /// 返回是否存在这个词。
    fn set_user_word_weight(&mut self, _text: &str, _weight: f64) -> bool {
        false
    }

    /// 设置页删除一条自造词。返回是否真的删掉了。
    fn remove_user_word(&mut self, _text: &str) -> bool {
        false
    }

    /// 用户词组成的小词库，与主词库一起查；没有就返回 `None`。
    fn user_words(&self) -> Option<&Dictionary> {
        None
    }

    /// 记一个形码用户词：`code` 是完整编码，`text` 是多字词；单字不记。
    fn learn_shape_word(&mut self, _code: &str, _text: &str, _weight: f64) {}

    /// 形码用户词表；没有就返回 `None`。
    fn shape_words(&self) -> Option<&ShapeWordList> {
        None
    }

    /// 这个词是不是用户词（用户自造词库或导入的用户词）。候选窗据此给它标来源。
    fn is_user_word(&self, _text: &str) -> bool {
        false
    }

    /// 用户原样上屏了一个像英文词的字母串（中文模式按回车、英文模式空格 / 回车直通），或选了一个英文候选：
    /// 记进个人英文词表，下次它就是英文候选，而且排在随包词表的同形词前面。随包词表里没有的词（`gist`）只能靠这里学。
    fn learn_english(&mut self, _word: &str) {}

    /// 个人英文词表，与随包词表一起给英文候选（它在前）；没有就返回 `None`。
    fn user_english(&self) -> Option<&WordList> {
        None
    }

    /// 记一条词序列转移：`word` 在上文 `context`（前一个词与再前一个词，句首都是 `None`）之后上屏。
    /// 整句上屏按路径上的词逐条记，连续选词上屏也记；喂个人 n-gram（二元与三元一起记）。
    /// `times` 是这次记几份：用户自己点选的词记双份（[`EXPLICIT_TRANSITION_WEIGHT`]），整句路径里顺带的记一份，
    /// 否则一次误按空格上屏的整句要用户改选两次才能翻回来。
    ///
    /// [`EXPLICIT_TRANSITION_WEIGHT`]: super::EXPLICIT_TRANSITION_WEIGHT
    fn record_transition(&mut self, _context: Context<'_>, _word: &str, _times: u32) {}

    /// 个人 n-gram，整句转换与词级排序用它与静态模型插值；没有就返回 `None`。
    fn user_ngram(&self) -> Option<&UserNgram> {
        None
    }

    /// 用户接受了一处音节级的敲错纠正：把 `typed`（敲的那段字母）当成了 `intended`（候选的音节）上屏。
    /// 记进个人敲错表，以后词图里这条边更便宜（见 `correction::TypoCosts::typo_cost`）。
    fn record_typo(&mut self, _typed: &str, _intended: &str) {}

    /// 撤销一次 [`Self::record_typo`]。
    fn unrecord_typo(&mut self, _typed: &str, _intended: &str) {}

    /// `typed` 被当成 `intended` 接受过几次。
    fn typo_count(&self, _typed: &str, _intended: &str) -> u32 {
        0
    }

    /// 清空全部个人学习数据（词频、用户词、自造词、输入串选择、个人 n-gram、个人英文词、敲错表、形码用户词）。
    /// 与学习开关无关：用户点「重置学习数据」时即使学习关闭也要清空。
    fn reset_learning(&mut self) {}

    /// 用户要求删掉这个词：它是用户词就删掉，同时清掉选择次数、各输入串下的选择、个人 n-gram 里与它有关的转移。
    /// 返回实际清掉了什么。
    fn forget(&mut self, _text: &str) -> Forgotten {
        Forgotten::default()
    }

    /// 用户要求删掉一个个人英文词。返回是否真有这个词。
    fn forget_english(&mut self, _word: &str) -> bool {
        false
    }

    /// 把学习数据落盘。壳在退出或停用输入法时调用；内存实现留空即可。
    ///
    /// 失败只记日志不返回错误：输入优先于学习，持久化失败不该影响壳的流程。
    fn flush(&mut self) {}
}

/// 不学习。
#[derive(Debug, Clone, Copy, Default)]
pub struct NoLearner;

impl Learner for NoLearner {
    fn record(&mut self, _candidate: &Candidate) {}

    fn weight(&self, _text: &str) -> u32 {
        0
    }
}
