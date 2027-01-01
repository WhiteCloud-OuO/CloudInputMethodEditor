//! `[candidate]` 分节：候选窗口（排布、个数、联想上限、三个字体、序号样式、最小宽度、按程序隐藏）。

use serde::{Deserialize, Serialize};

use super::LayoutMode;
use super::ZhiyiTier;

/// 候选个数的下限：CSV 规定滑轨是 5~9（数字键选词只有 1~9）。
pub const MIN_CANDIDATE_COUNT: usize = 5;

/// 候选个数的上限。
pub const MAX_CANDIDATE_COUNT: usize = 9;

/// 联想候选项目上限的下限：0 表示不显示联想候选（只留覆盖整段输入的词）。
pub const MIN_ASSOCIATION_COUNTS: usize = 0;

/// 联想候选项目上限的上限。
pub const MAX_ASSOCIATION_COUNTS: usize = 4;

/// 候选框最小宽度的缺省值（物理像素，竖排与横排都生效）。
pub const DEFAULT_CANDIDATE_BOX_MINIMUM_WIDTH: u32 = 180;

/// 「展开后每个候选项的最大宽度」的缺省值（物理像素）：展开成网格时每格不超过它，
/// 太长的候选项截断并显示 `…`。`0` 表示不限。
pub const DEFAULT_CANDIDATE_ITEM_MAXIMUM_WIDTH: u32 = 420;

/// 缺省让出候选绘制权的程序：新枫之谷（台服 MapleStory）经 CUAS 的 IMM32 桥读走候选串并自行绘制，
/// 不在缺省名单里会同时出现宿主候选框和我们的 Server 候选窗。用户显式改成 `[]` 可清空覆盖。
pub const DEFAULT_HOST_DRAWN_CANDIDATES: &[&str] = &["MapleStory.exe"];

/// 新用户缺省用 TSF 自绘候选窗的 Windows 10 / 11 系统界面宿主（搜索、开始菜单、Shell 浮层、设置等）：
/// 它们的 z-band 比 Server 的 uiAccess 分层窗高，候选窗必须画在宿主进程里。
pub const DEFAULT_IN_PROCESS_PROGRAMS: &[&str] = &[
    "ApplicationFrameHost.exe",
    "SearchApp.exe",
    "SearchExperienceHost.exe",
    "SearchHost.exe",
    "SearchUI.exe",
    "ShellExperienceHost.exe",
    "ShellHost.exe",
    "StartMenuExperienceHost.exe",
    "SystemSettings.exe",
    "TextInputHost.exe",
];

/// 知意模型 ONNX Runtime 的缺省线程数：2 线程偏省电，4 线程在这类 CPU 上快 20–25%。
pub const DEFAULT_ZHIYI_THREADS: usize = 4;

/// 知意模型线程数下限。
pub const MIN_ZHIYI_THREADS: usize = 1;

/// 知意模型线程数上限（再多的收益递减，还会和打字抢 CPU）。
pub const MAX_ZHIYI_THREADS: usize = 32;

/// 一种字体的用法：字族名 + 字号（点）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontChoice {
    /// 字族名（如 `微软雅黑`）；空为系统界面字体。
    pub family: String,

    /// 字号（点）。
    pub size: f32,
}

impl FontChoice {
    /// 按缺省值建一个。
    pub fn new(family: &str, size: f32) -> Self {
        Self {
            family: family.to_owned(),
            size,
        }
    }

    /// 界面上显示的样子：`微软雅黑 11pt`。
    pub fn label(&self) -> String {
        format!("{} {:.0}pt", self.family, self.size)
    }
}

impl Default for FontChoice {
    fn default() -> Self {
        Self::new(DEFAULT_FAMILY, 14.0)
    }
}

/// 候选窗口四个字体的缺省字族；未安装时渲染器回退到微软雅黑。
pub const DEFAULT_FAMILY: &str = "Sarasa UI SC";

/// u 模式符号窗口缺字时补用的字体。
pub const DEFAULT_SYMBOL_FONT: &str = "Segoe UI Symbol";

/// u 模式日文假名缺字时补用的字体。
pub const DEFAULT_JAPANESE_FONT: &str = "Yu Gothic UI";

fn default_symbol_font() -> String {
    DEFAULT_SYMBOL_FONT.to_owned()
}

fn default_japanese_font() -> String {
    DEFAULT_JAPANESE_FONT.to_owned()
}

/// 候选词序号的样式；类型在 `cloud-ui-types`，这里 re-export 给配置与设置页。
pub use cloud_ui_types::ItemNumberStyle;

/// 「使用鼠标选词」：鼠标能不能点候选窗里的候选来选词 / 上屏。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseWordSelection {
    /// 关闭（缺省）：鼠标不选词。
    #[default]
    Off,

    /// 仅「展示更多候选项」展开成网格时可用。
    MoreCandidates,

    /// 全部开启：常规候选窗与展开后的网格都能用鼠标选。
    Always,
}

impl MouseWordSelection {
    /// 全部取值，设置界面按这个顺序列出。
    pub const ALL: [Self; 3] = [Self::Off, Self::MoreCandidates, Self::Always];

    /// 配置文件里的写法。
    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::MoreCandidates => "more_candidates",
            Self::Always => "always",
        }
    }

    /// 界面上的名字。
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "关闭",
            Self::MoreCandidates => "仅更多候选项时",
            Self::Always => "全部开启",
        }
    }
}

/// 本地整句 / 智能补全模型：关闭 / 基本（含章）/ 增强（知意）/ 混合（含章+知意）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalModelMode {
    /// 全部不使用，只按词库与短语匹配。
    Off,

    /// 含章·知微本地整句模型。
    #[default]
    Basic,

    /// 知意：候选页重排 + 按音节出字。
    Enhanced,

    /// 含章 + 知意同时加载：短输入只走知意，长输入两个模型一起用。
    Hybrid,
}

impl LocalModelMode {
    /// 设置界面的顺序。
    pub const ALL: [Self; 4] = [Self::Off, Self::Basic, Self::Enhanced, Self::Hybrid];

    /// 配置文件里的写法。
    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Basic => "basic",
            Self::Enhanced => "enhanced",
            Self::Hybrid => "hybrid",
        }
    }

    /// 界面 / 日志里的名字。
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "关闭",
            Self::Basic => "基本（含章）",
            Self::Enhanced => "增强（知意）",
            Self::Hybrid => "混合（含章+知意）",
        }
    }
}

/// `[candidate]` 分节。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CandidateConfig {
    /// 本地模型模式：关闭 / 基本（含章）/ 增强（知意）/ 混合（含章+知意）。
    pub local_model: LocalModelMode,

    /// 知意模型 ONNX Runtime 的线程数（1–32）；缺省 4。
    #[serde(default = "default_zhiyi_threads")]
    pub zhiyi_threads: usize,

    /// 知意的运行档位：比几条候选、看多长的前文；只影响知意，换档不重载模型。
    pub zhiyi_tier: ZhiyiTier,

    /// 旧配置里的布尔开关（`use_local_sentence_organization_model`）：只读兼容，不再写回。
    /// `local_model` 不是「基本」时以它为准；是「基本」时旧值 `false` 仍按「关闭」读。
    #[serde(
        default,
        rename = "use_local_sentence_organization_model",
        skip_serializing
    )]
    legacy_local_model_enabled: Option<bool>,

    /// 应用读不到光标前文时，这个应用里多少秒内上屏的字还给模型当前文；0 表示一直算。
    pub context_memory_seconds: u64,

    /// 候选项排布方向。
    pub candidate_arrangement_direction: LayoutMode,

    /// 竖排时，候选窗在光标上方就自动反向排列（拼音行贴近光标在最下）。
    pub auto_reverse_candidate_order: bool,

    /// 横排时压紧成两行：翻译 Tip 放到拼音行右侧、页码放到候选行右侧。
    pub compact_candidate_window: bool,

    /// 候选项个数（5–9）。
    pub candidate_count: usize,

    /// 联想候选项目上限（0–4）：候选列表里「比读法更长的词」（联想）最多留几条，
    /// 免得单字输入时被大量联想候选淹没、看不到要选的那个字 / 词。
    pub candidate_association_counts: usize,

    /// 拼音串字体。
    pub pinyin_font: FontChoice,

    /// 候选项字体。
    pub candidate_font: FontChoice,

    /// 候选项序号字体。
    pub item_number_font: FontChoice,

    /// 翻译字体：候选窗底部那一行左侧的翻译 Tip。
    pub translate_font: FontChoice,

    /// 符号补充字体：u 模式符号窗口里主字体缺字时使用。
    #[serde(default = "default_symbol_font")]
    pub symbol_font: String,

    /// 日文补充字体：u 模式日文假名缺字时使用。
    #[serde(default = "default_japanese_font")]
    pub japanese_font: String,

    /// 候选项序号样式。
    pub item_number_style: ItemNumberStyle,

    /// 组句中的拼音显示在行内、候选窗口还是两处都显示。
    pub preedit: crate::config::PreeditMode,

    /// 输入字母串纠错显示：开启后拼音行按纠正后的拼写显示，原错误字母加删除线并用额外内容颜色；
    /// 关闭（缺省）时按敲的字母原样显示。
    pub correction_display: bool,

    /// 候选框最小宽度（物理像素，竖排与横排都生效）。
    pub candidate_box_minimum_width: u32,

    /// 展示更多候选项（按 Tab）：组句里 Tab 把候选窗展开成一整屏（竖排 5 列 / 横排 5 行，
    /// 另一个方向就是 [`candidate_count`](Self::candidate_count)）；关掉时 Tab 吃掉但不展开。
    pub show_more_candidate_items: bool,

    /// 使用鼠标选词：鼠标能不能点候选窗里的候选来选词 / 上屏。
    /// `off` 关闭（缺省）/ `more_candidates` 仅「展示更多候选项」展开时 / `always` 全部开启。
    pub mouse_word_selection: MouseWordSelection,

    /// 候选窗口显示时主键区翻页 / 输入光标键的分工：`false`（缺省）`[` / `]` 移输入光标、
    /// `-` / `=` 翻页；`true` 反过来（`[` / `]` 翻页、`-` / `=` 移输入光标）。
    pub candidate_brackets_page: bool,

    /// 候选窗口尺寸变化过渡动画（缺省关）：候选项内容 / 数量变化导致窗口尺寸变化时平滑过渡；
    /// 候选窗口发生模式变化（展开 / 收起、翻译释义选择、以词定字、高级计算面板等）的过渡不受它影响。
    pub candidate_size_transition: bool,

    /// 展开（「展示更多候选项」）后每个候选项的最大宽度（物理像素，`0` 表示不限）：
    /// 展开成网格时每格不超过它，太长的候选项截断并显示 `…`。
    pub candidate_item_maximum_width: u32,

    /// 在下列程序中不显示候选框（完全不接管输入，按键原样交给应用）。
    pub program_list_of_hiding_candidate: Vec<String>,

    /// 「不显示候选框」名单里被设置页每行开关关掉的程序（还在名单里，但输入法照常接管）。
    #[serde(default)]
    pub program_list_of_hiding_candidate_disabled: Vec<String>,

    /// 在下列程序中让出候选绘制权：宿主读走候选串（`GetString`）后收我们自己的候选窗。
    /// 只给 UI-less / IMM32 桥接这类真的会自己画候选的宿主用；普通宿主不要加（读候选串是常态）。
    /// 缺省带 [`DEFAULT_HOST_DRAWN_CANDIDATES`]；显式写 `[]` 可清空。
    #[serde(default = "default_host_drawn_candidates")]
    pub host_drawn_candidates: Vec<String>,

    /// 系统界面宿主（开始菜单 / 任务栏搜索 / 商店等）里使用文本服务框架（TSF）绘制候选窗口：
    /// 这些宿主的 z-band 比 Server 的 uiAccess 分层窗高，Server 窗会被盖住。
    #[serde(default = "default_in_process_candidates")]
    pub in_process_candidates: bool,

    /// 在下列程序中使用文本服务框架（TSF）绘制候选窗口（写 exe 文件名，不区分大小写）：
    /// 给无边框全屏游戏这类宿主自己声明 UI-less、又画不出候选的程序用。
    /// 新用户缺省带一份 Windows 10 / 11 的系统界面宿主名单。
    #[serde(default = "default_in_process_programs")]
    pub in_process_programs: Vec<String>,

    /// 名单里被用户关掉的那些程序（仍留在名单里，但不再用 TSF 自绘候选窗）。
    /// 设置页每行一个开关，关掉就记在这里；新加的程序缺省开启。
    #[serde(default)]
    pub in_process_disabled: Vec<String>,

    /// 停键多久之后才出整句候选（毫秒，`0` 立即出）。连着敲时只出词级候选，停下再补整句：
    /// 每键一次整句 Viterbi 在长输入上不划算，也免得候选窗边打边跳。
    #[serde(default = "default_sentence_delay_ms")]
    pub sentence_delay_ms: u64,
}

/// 停键延时的缺省值（毫秒），也就是「停键时再整句」滑轨的最后一档。
pub const DEFAULT_SENTENCE_DELAY_MS: u64 = 500;

/// 「停键时再整句」滑轨最高一档：0 是「直接出整句」，1–5 分别是 100–500 ms。
pub const SENTENCE_DELAY_STEPS: u64 = 5;

/// 滑轨每一档的毫秒数（0 档除外）。
pub const SENTENCE_DELAY_STEP_MS: u64 = 100;

fn default_sentence_delay_ms() -> u64 {
    DEFAULT_SENTENCE_DELAY_MS
}

fn default_host_drawn_candidates() -> Vec<String> {
    DEFAULT_HOST_DRAWN_CANDIDATES
        .iter()
        .map(|name| (*name).to_owned())
        .collect()
}

fn default_in_process_candidates() -> bool {
    true
}

fn default_in_process_programs() -> Vec<String> {
    DEFAULT_IN_PROCESS_PROGRAMS
        .iter()
        .map(|name| (*name).to_owned())
        .collect()
}

fn default_zhiyi_threads() -> usize {
    DEFAULT_ZHIYI_THREADS
}

impl Default for CandidateConfig {
    fn default() -> Self {
        Self {
            local_model: LocalModelMode::default(),
            zhiyi_threads: DEFAULT_ZHIYI_THREADS,
            zhiyi_tier: ZhiyiTier::default(),
            legacy_local_model_enabled: None,
            context_memory_seconds: cloudime_core::DEFAULT_FRESH_SECONDS,
            candidate_arrangement_direction: LayoutMode::default(),
            auto_reverse_candidate_order: false,
            compact_candidate_window: false,
            candidate_count: MAX_CANDIDATE_COUNT,
            candidate_association_counts: 2,
            pinyin_font: FontChoice::new(DEFAULT_FAMILY, 11.0),
            candidate_font: FontChoice::new(DEFAULT_FAMILY, 13.0),
            item_number_font: FontChoice::new(DEFAULT_FAMILY, 11.0),
            translate_font: FontChoice::new(DEFAULT_FAMILY, 11.0),
            symbol_font: DEFAULT_SYMBOL_FONT.to_owned(),
            japanese_font: DEFAULT_JAPANESE_FONT.to_owned(),
            item_number_style: ItemNumberStyle::default(),
            preedit: crate::config::PreeditMode::default(),
            correction_display: false,
            candidate_box_minimum_width: DEFAULT_CANDIDATE_BOX_MINIMUM_WIDTH,
            show_more_candidate_items: false,
            mouse_word_selection: MouseWordSelection::default(),
            candidate_brackets_page: false,
            candidate_size_transition: false,
            candidate_item_maximum_width: DEFAULT_CANDIDATE_ITEM_MAXIMUM_WIDTH,
            program_list_of_hiding_candidate: Vec::new(),
            program_list_of_hiding_candidate_disabled: Vec::new(),
            host_drawn_candidates: default_host_drawn_candidates(),
            in_process_candidates: default_in_process_candidates(),
            in_process_programs: default_in_process_programs(),
            in_process_disabled: Vec::new(),
            sentence_delay_ms: default_sentence_delay_ms(),
        }
    }
}

impl CandidateConfig {
    /// 实际生效的本地模型模式：新的 `local_model` 不是「基本」时以它为准，
    /// 否则兼容旧配置的布尔值（`false` = 关闭）。
    pub fn resolved_local_model(&self) -> LocalModelMode {
        if self.local_model != LocalModelMode::Basic {
            return self.local_model;
        }
        match self.legacy_local_model_enabled {
            Some(true) | None => LocalModelMode::Basic,
            Some(false) => LocalModelMode::Off,
        }
    }

    /// 夹到合法范围的候选项个数。
    pub fn candidate_count(&self) -> usize {
        self.candidate_count
            .clamp(MIN_CANDIDATE_COUNT, MAX_CANDIDATE_COUNT)
    }

    /// 夹到合法范围的联想候选项目上限。
    pub fn association_counts(&self) -> usize {
        self.candidate_association_counts
            .clamp(MIN_ASSOCIATION_COUNTS, MAX_ASSOCIATION_COUNTS)
    }

    /// 夹到合法范围的知意线程数。
    pub fn zhiyi_threads(&self) -> usize {
        self.zhiyi_threads
            .clamp(MIN_ZHIYI_THREADS, MAX_ZHIYI_THREADS)
    }

    /// 这个程序（exe 文件名，不区分大小写）在不在「不显示候选框」名单里、且没被设置页开关关掉。
    pub fn hides_candidate_for(&self, program: &str) -> bool {
        let program = program.trim();
        !program.is_empty()
            && self
                .program_list_of_hiding_candidate
                .iter()
                .any(|name| name.trim().eq_ignore_ascii_case(program))
            && !self
                .program_list_of_hiding_candidate_disabled
                .iter()
                .any(|name| name.trim().eq_ignore_ascii_case(program))
    }

    /// 这个程序（exe 文件名，不区分大小写）在不在 `host_drawn_candidates` 名单里。
    pub fn host_draws_candidates_for(&self, program: &str) -> bool {
        let program = program.trim();
        !program.is_empty()
            && self
                .host_drawn_candidates
                .iter()
                .any(|name| name.trim().eq_ignore_ascii_case(program))
    }

    /// 这个程序（exe 文件名，不区分大小写）在不在 `in_process_programs` 名单里、且没有被开关关掉。
    pub fn in_process_candidates_for(&self, program: &str) -> bool {
        let program = program.trim();
        !program.is_empty()
            && self
                .in_process_programs
                .iter()
                .any(|name| name.trim().eq_ignore_ascii_case(program))
            && !self.in_process_excluded_for(program)
    }

    /// 这个程序在名单里但被用户关掉了（设置页每行的开关）。
    pub fn in_process_excluded_for(&self, program: &str) -> bool {
        let program = program.trim();
        !program.is_empty()
            && self
                .in_process_disabled
                .iter()
                .any(|name| name.trim().eq_ignore_ascii_case(program))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_number_styles_format_digits() {
        assert_eq!(ItemNumberStyle::Decimal.format(3), "3.");
        assert_eq!(ItemNumberStyle::Circled.format(1), "①");
        assert_eq!(ItemNumberStyle::Circled.format(9), "⑨");
        assert_eq!(ItemNumberStyle::Roman.format(4), "Ⅳ");
        assert_eq!(ItemNumberStyle::Dingbat.format(7), "❼");
        assert_eq!(ItemNumberStyle::Parenthesized.format(9), "⑼");
    }

    #[test]
    fn local_model_modes_have_the_settings_labels() {
        assert_eq!(LocalModelMode::ALL.len(), 4);
        assert_eq!(LocalModelMode::default(), LocalModelMode::Basic);
        assert_eq!(LocalModelMode::Basic.label(), "基本（含章）");
        assert_eq!(LocalModelMode::Hybrid.key(), "hybrid");
        assert_eq!(LocalModelMode::Hybrid.label(), "混合（含章+知意）");
    }

    #[test]
    fn compact_and_reverse_default_to_off() {
        let config = CandidateConfig::default();
        assert!(!config.auto_reverse_candidate_order);
        assert!(!config.compact_candidate_window);
        assert!(!config.correction_display, "输入字母串纠错显示缺省关闭");
        let parsed: CandidateConfig = toml::from_str("correction_display = true\n").unwrap();
        assert!(parsed.correction_display);
        assert!(
            !config.candidate_brackets_page,
            "缺省方括号移光标、减号等号翻页"
        );
        assert!(
            !config.candidate_size_transition,
            "尺寸变化过渡动画缺省关闭"
        );
    }

    #[test]
    fn candidate_count_is_clamped_to_five_through_nine() {
        let config = CandidateConfig {
            candidate_count: 1,
            ..CandidateConfig::default()
        };
        assert_eq!(config.candidate_count(), MIN_CANDIDATE_COUNT);
        let config = CandidateConfig {
            candidate_count: 42,
            ..CandidateConfig::default()
        };
        assert_eq!(config.candidate_count(), MAX_CANDIDATE_COUNT);
    }

    #[test]
    fn association_counts_are_clamped_to_zero_through_four() {
        let config = CandidateConfig {
            candidate_association_counts: 42,
            ..CandidateConfig::default()
        };
        assert_eq!(config.association_counts(), MAX_ASSOCIATION_COUNTS);
        let config = CandidateConfig {
            candidate_association_counts: MIN_ASSOCIATION_COUNTS,
            ..CandidateConfig::default()
        };
        assert_eq!(config.association_counts(), MIN_ASSOCIATION_COUNTS);
    }

    #[test]
    fn mouse_word_selection_defaults_to_off() {
        assert_eq!(
            CandidateConfig::default().mouse_word_selection,
            MouseWordSelection::Off
        );
        assert_eq!(MouseWordSelection::ALL.len(), 3);
        assert_eq!(MouseWordSelection::MoreCandidates.key(), "more_candidates");
        assert_eq!(MouseWordSelection::Always.label(), "全部开启");
    }

    #[test]
    fn hiding_list_matches_program_names_case_insensitively() {
        let config = CandidateConfig {
            program_list_of_hiding_candidate: vec!["Code.exe".to_owned()],
            ..CandidateConfig::default()
        };
        assert!(config.hides_candidate_for("code.exe"));
        assert!(config.hides_candidate_for(" Code.EXE "));
        assert!(!config.hides_candidate_for("notepad.exe"));
        assert!(!config.hides_candidate_for(""));
    }

    #[test]
    fn host_drawn_list_matches_program_names_case_insensitively() {
        let config = CandidateConfig {
            host_drawn_candidates: vec!["MapleStory.exe".to_owned()],
            ..CandidateConfig::default()
        };
        assert!(config.host_draws_candidates_for("maplestory.exe"));
        assert!(config.host_draws_candidates_for(" MapleStory.EXE "));
        assert!(!config.host_draws_candidates_for("notepad.exe"));
        assert!(!config.host_draws_candidates_for(""));
    }

    #[test]
    fn maplestory_is_in_default_host_drawn_list_and_can_be_cleared() {
        let config = CandidateConfig::default();
        assert!(config.host_draws_candidates_for("MapleStory.exe"));
        assert!(config.host_draws_candidates_for("maplestory.exe"));
        let parsed: CandidateConfig = toml::from_str("").unwrap();
        assert!(parsed.host_draws_candidates_for("MapleStory.exe"));
        let cleared: CandidateConfig = toml::from_str("host_drawn_candidates = []").unwrap();
        assert!(!cleared.host_draws_candidates_for("MapleStory.exe"));
    }

    #[test]
    fn in_process_list_matches_program_names_case_insensitively() {
        assert!(CandidateConfig::default().in_process_candidates);
        let config = CandidateConfig {
            in_process_programs: vec!["Game.exe".to_owned()],
            ..CandidateConfig::default()
        };
        assert!(config.in_process_candidates_for("game.exe"));
        assert!(config.in_process_candidates_for(" Game.EXE "));
        assert!(!config.in_process_candidates_for("notepad.exe"));
        assert!(!config.in_process_candidates_for(""));
    }

    #[test]
    fn default_in_process_programs_cover_system_hosts() {
        let config = CandidateConfig::default();
        assert_eq!(
            config.in_process_programs.len(),
            DEFAULT_IN_PROCESS_PROGRAMS.len()
        );
        for name in DEFAULT_IN_PROCESS_PROGRAMS {
            assert!(
                config
                    .in_process_programs
                    .iter()
                    .any(|program| program.eq_ignore_ascii_case(name)),
                "缺省名单应包含 {name}"
            );
            assert!(config.in_process_candidates_for(name));
        }
    }

    #[test]
    fn disabled_in_process_program_is_not_used() {
        let config = CandidateConfig {
            in_process_disabled: vec!["searchhost.exe".to_owned()],
            ..CandidateConfig::default()
        };
        assert!(!config.in_process_candidates_for("SearchHost.exe"));
        assert!(config.in_process_excluded_for(" SEARCHHOST.EXE "));
        assert!(config.in_process_candidates_for("SearchApp.exe"));
    }

    #[test]
    fn zhiyi_threads_default_to_four_and_clamp() {
        assert_eq!(CandidateConfig::default().zhiyi_threads(), 4);
        let config = CandidateConfig {
            zhiyi_threads: 0,
            ..CandidateConfig::default()
        };
        assert_eq!(config.zhiyi_threads(), MIN_ZHIYI_THREADS);
        let config = CandidateConfig {
            zhiyi_threads: 99,
            ..CandidateConfig::default()
        };
        assert_eq!(config.zhiyi_threads(), MAX_ZHIYI_THREADS);
    }

    #[test]
    fn zhiyi_tier_defaults_to_balanced_and_parses_from_config() {
        assert_eq!(CandidateConfig::default().zhiyi_tier, ZhiyiTier::Balanced);
        let config: CandidateConfig = toml::from_str("zhiyi_tier = \"smooth\"").unwrap();
        assert_eq!(config.zhiyi_tier, ZhiyiTier::Smooth);
        let config: CandidateConfig = toml::from_str("").unwrap();
        assert_eq!(config.zhiyi_tier, ZhiyiTier::Balanced);
        let config: CandidateConfig = toml::from_str("zhiyi_tier = \"precise\"").unwrap();
        assert_eq!(config.zhiyi_tier, ZhiyiTier::Precise);
    }
}
