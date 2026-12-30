//! 一次要绘制的组句状态：preedit 行加候选页。

pub mod preedit;

pub use preedit::{PreeditKind, PreeditSegment};

use serde::{Deserialize, Serialize};

use crate::input_schemes::KeyMapLayout;

use cloudime_core::CandidateList;

use crate::{LayoutMode, PreeditMode};

/// Server 告诉 DLL「现在屏幕上该是什么样」：组句的拼音行、候选页、高亮与页码。
/// 空 [`Frame`]（`preedit` 与 `candidates` 都空）表示没有在组句，DLL 收起候选窗口。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    /// 组句拼音行的分段，按顺序拼成整行。
    pub preedit: Vec<PreeditSegment>,

    /// 拼音显示在哪（`[general] preedit`）：DLL 按 [`PreeditMode::inline`] 决定要不要往应用里放行内拼音，
    /// 窗口顶部画不画拼音行由 Server 自己按 [`PreeditMode::in_window`] 定。
    #[serde(default)]
    pub preedit_mode: PreeditMode,

    /// 光标在拼音行里的位置，按 `preedit` 拼接后的字符（`char`）数算。
    pub cursor: usize,

    /// 当前页的候选（已排好序、不带译文由后续 [`super::ServerMessage::Update`] 补）。
    pub candidates: CandidateList,

    /// 每个候选右侧的来源角标（用户短语「短」/ 整句「句」/ 用户自造词「造」），
    /// 与 [`candidates`](Self::candidates) 下标对齐；空列表 / `None` = 没有角标。
    /// 常规候选窗口自己算一份；特殊候选窗口（TSF 进程内自绘）直接读这里。
    #[serde(default)]
    pub badges: Vec<Option<char>>,

    /// 当前页里高亮的候选下标（页内，从 0 起）。
    pub highlight: usize,

    /// 当前页码（从 0 起）。
    pub page: usize,

    /// 总页数；翻页键是否可用看它。
    pub page_count: usize,

    /// 候选排布（竖排 / 横排）。DLL 是纯渲染端，布局由 Server 按 `[general] layout` 配置随帧下发。
    pub layout: LayoutMode,

    /// 展开「更多候选项」时一行排几格（矩阵）：竖排展开成 5 列、横排展开成 5 行时这里给的是列数。
    /// `0` = 没展开，渲染端按 `layout` 竖排 / 横排画，忽略本字段。
    #[serde(default)]
    pub columns: usize,

    /// 候选窗底部那一行左侧的翻译 Tip：高亮候选在本地词典里的释义 + 学没学会。
    /// 只给 Server 自绘的候选窗用（DLL 是纯渲染端、候选窗不在它手里，忽略不影响行为），
    /// 与 [`columns`](Self::columns) 同理，不单独升协议版本。`None` = 这个词条没有译文。
    #[serde(default)]
    pub tip: Option<cloudime_translate::Tip>,

    /// 底部翻译 Tip 位置显示的纯文本标签（以词定字模式的「以词定字模式」）：有值时替代 `tip`，
    /// 用候选项文本颜色画；同样只给自绘候选窗用，旧 DLL 忽略不影响候选。
    #[serde(default)]
    pub tip_label: Option<String>,

    /// 多释义选择：`Some` 时自绘的候选窗整屏换成「词条 + 各条释义」（Ctr + 反引号进去，
    /// 数字键选、Esc 退出）。同样只给自绘窗用，发给 DLL 的那份不带。
    #[serde(default)]
    pub tip_choices: Option<TipChoices>,

    /// 候选窗底部**单独一行**的在线翻译（`Ctrl+T`）：等待 / 译文 / 失败原因。
    /// 与 [`tip`](Self::tip) 同理，只给 Server 自绘的候选窗用，不单独升协议版本。
    #[serde(default)]
    pub online: Option<OnlineLine>,

    /// 不画候选项序号：表达式计算面板只有一条「结果」候选，给它编号没有意义。
    /// 与 [`online`](Self::online) 同理，只给 Server 自绘的候选窗用，不单独升协议版本。
    #[serde(default)]
    pub hide_index: bool,

    /// 屏幕提示：画在 preedit 行下方，显示到下一次按键。脚本可以写（`cloudime.notice`），
    /// 双键拼音的辅助码筛到一个候选都不剩时 Server 也会写一行。无则 `None`。
    /// 不参与 [`is_empty`](Self::is_empty)：单有提示不算在组句，否则空组句也会撑开候选窗口。
    #[serde(default)]
    pub notice: Option<String>,

    /// 自绘候选窗「额外内容」区的提示行（翻译 Tip / 页码下面那一块），逐行画。
    /// 与 [`tip`](Self::tip) 同理，只给自绘窗口用，DLL 忽略，不单独升协议版本；内置 u 模式提示已改走
    /// [`v_help`](Self::v_help) 的说明面板，不再占用这一栏。
    #[serde(default)]
    pub hints: Vec<String>,

    /// 每行额外内容右侧的角标（如云输入候选的「云」/「☁️」），与 [`hints`](Self::hints) 下标对齐；
    /// 空列表 / `None` = 没有角标。与 [`hints`](Self::hints) 同理，不单独升协议版本。
    #[serde(default)]
    pub hint_badges: Vec<Option<String>>,

    /// 不画页码：需要把额外内容区当成一段整块时用。同样只给自绘窗口用；内置 u 模式提示不再因此隐藏页码。
    #[serde(default)]
    pub hide_page: bool,

    /// u 模式符号窗口右侧要画的键位映射面板（特殊候选窗口把辅助窗口合进来画；
    /// 常规候选窗口仍用独立的辅助窗口，忽略本字段）。`None` = 没有面板。
    #[serde(default)]
    pub symbol_aux: Option<KeyMapLayout>,

    /// 说明面板（u 模式提示 / V 模式 / 高级计算界面，标题 + 正文段落 + 退出提示）。
    /// 同 [`symbol_aux`](Self::symbol_aux)：特殊候选窗口并进主窗口画，常规窗口仍用独立辅助窗口。
    #[serde(default)]
    pub v_help: Option<VHelp>,
}

impl Frame {
    /// 没有在组句：DLL 据此收起候选窗口。提示不算数（见 [`notice`](Self::notice)）。
    pub fn is_empty(&self) -> bool {
        self.preedit.is_empty() && self.candidates.items.is_empty()
    }
}

/// 说明面板（u 模式提示 / V 模式 / 高级计算界面）的内容。
///
/// 常规候选窗口把它渲染成一扇独立的辅助窗口；特殊候选窗口（TSF 进程内自绘）把它并到主窗口右侧，
/// 所以文本原样随帧下发，由渲染端按自己的字族折行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VHelp {
    /// 标题（例如「V模式」「高级数学计算界面」）。
    pub title: String,

    /// 正文段落，按顺序一段一行；空段落已经被去掉。
    pub paragraphs: Vec<String>,

    /// 退出提示（例如「按Tab/Esc退出高级数学计算」），没有就是 `None`。
    pub footer: Option<String>,
}

/// 多释义选择：这个词条有好几条释义，让用户先挑一条（Ctrl + 反引号之后）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TipChoices {
    /// 被翻译的词条：画在候选窗顶部那一行当标题。
    pub word: String,

    /// 各条释义，序号按顺序从 1 起。
    pub senses: Vec<cloudime_translate::Sense>,
}

/// 候选窗底部单独一行的在线翻译（`Ctrl+T`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnlineLine {
    /// 这一行要画什么：「在线翻译中…」/ 译文 / 失败原因。
    pub text: String,

    /// 现在处在哪一步（渲染端据此上色）。
    pub state: OnlineState,
}

/// 在线翻译那一行处在哪一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OnlineState {
    /// 请求已经发出去，还没回来。
    Waiting,

    /// 拿到了译文。
    Done,

    /// 失败（超时 / 网络 / 服务端报错），[`OnlineLine::text`] 里带原因。
    Failed,
}
