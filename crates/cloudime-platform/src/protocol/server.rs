use serde::{Deserialize, Serialize};

use super::frame::Frame;
use super::indicator::IndicatorState;
use super::key::KeyOutcome;
use super::mode::InputMode;
use super::session::SessionId;
use crate::config::{SwitchKeys, SwitchShiftSide};

/// 脚本组合热键（由 Server 从脚本清单收集，DLL 用来登记 TSF 保留键）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ScriptHotkey {
    /// 修饰键位图：bit0 ctrl / bit1 alt / bit2 shift / bit3 win。
    pub modifiers: u16,
    /// 虚拟键码。
    pub key: u32,
}

/// 一次下发给 DLL 的脚本全局热键上限；超过的脚本键仍走普通按键 sink，不注册保留键。
pub const MAX_SCRIPT_HOTKEYS: usize = 32;

/// 进程内候选窗（TSF DLL 自己画）的紧凑样式。
///
/// 只在 z-band 宿主 / 配置为进程内自绘的程序里用；字体族固定用系统界面字体，
/// 这里只带字号、字重与主题色，保证 `InputSettings` 仍是 `Copy`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CandidateStyle {
    /// 候选字体族（空 = 系统界面字体）。
    pub candidate_family: String,
    /// 拼音行字体族（空 = 系统界面字体）；键位映射面板的符号也优先用它。
    pub pinyin_family: String,
    /// 序号 / 页码字体族（空 = 系统界面字体）。
    pub index_family: String,
    /// 候选字号（点）。
    pub candidate_size: f32,
    /// 拼音行字号（点，`[candidate] pinyin_font`）。
    pub pinyin_size: f32,
    /// 序号 / 页码字号（点）。
    pub index_size: f32,
    /// 序号写法（`1.` / `①` / `Ⅰ` / `❶` / `⑴`）。
    pub item_number_style: crate::ItemNumberStyle,
    /// 字重（100–900）。
    pub weight: u16,
    /// 窗口底色（ARGB）。
    pub background: u32,
    /// 普通候选文字颜色。
    pub text: u32,
    /// 高亮候选底色。
    pub highlight: u32,
    /// 高亮候选文字颜色。
    pub highlight_text: u32,
    /// 普通序号颜色。
    pub index: u32,
    /// 高亮序号颜色。
    pub highlight_index: u32,
    /// 来源角标颜色（短 / 句 / 造）。
    pub badge: u32,
    /// 页码颜色。
    pub page_number: u32,
    /// 翻译 Tip 的字体族 / 字号（点）。
    pub tip_family: String,
    /// 见 [`Self::tip_family`]。
    pub tip_size: f32,
    /// 翻译 Tip 已学会的颜色。
    pub tip_learned: u32,
    /// 翻译 Tip 还没学会的颜色。
    pub tip_fresh: u32,
    /// 翻译 Tip 里词性 / 分隔符的颜色。
    pub tip_meta: u32,
    /// 拼音串颜色。
    pub pinyin: u32,
    /// 拼音行里的光标颜色。
    pub pinyin_caret: u32,
    /// 额外内容（在线翻译 / 按键提示）的颜色。
    pub extra: u32,
    /// 描边颜色。
    pub border: u32,
    /// 圆角（点）；`0` = 直角。
    pub radius: f32,
    /// 窗口内边距（点）。
    pub padding: f32,
    /// 行内上下留白（点）。
    pub row_gap: f32,
    /// 窗口最小宽度（物理像素，`candidate_box_minimum_width`）。
    pub min_width: f32,
    /// 横排时使用更紧凑的两行布局（`compact_candidate_window`）。
    pub compact: bool,
    /// 竖排摆到光标上方时反向排列（`auto_reverse_candidate_order`）。
    pub reverse_above: bool,
    /// 展开成网格时每格的最大宽度（逻辑像素，`0` = 不限，`candidate_item_maximum_width`）。
    pub max_cell_width: f32,
}

impl Default for CandidateStyle {
    fn default() -> Self {
        Self {
            candidate_family: "Microsoft YaHei UI".to_owned(),
            pinyin_family: "Microsoft YaHei UI".to_owned(),
            index_family: "Microsoft YaHei UI".to_owned(),
            candidate_size: 13.0,
            pinyin_size: 11.0,
            index_size: 11.0,
            item_number_style: crate::ItemNumberStyle::default(),
            weight: 400,
            background: 0xFFFF_FFFF,
            text: 0xD800_0000,
            highlight: 0xF0C8_F1FF,
            highlight_text: 0xD800_0000,
            index: 0xFF00_0000,
            highlight_index: 0xFF00_0000,
            badge: 0xFF88_8888,
            page_number: 0xFF88_8888,
            tip_family: "Microsoft YaHei UI".to_owned(),
            tip_size: 11.0,
            tip_learned: 0xFF33_3333,
            tip_fresh: 0xFFFF_7F27,
            tip_meta: 0xFF33_3333,
            pinyin: 0xFF00_0000,
            pinyin_caret: 0xD800_0000,
            extra: 0xFF0F_6CBD,
            border: 0xFFD8_D8DD,
            radius: 0.0,
            padding: 8.0,
            row_gap: 4.0,
            min_width: 180.0,
            compact: false,
            reverse_above: false,
            max_cell_width: 0.0,
        }
    }
}

/// Server 下发给 DLL 的「按键行为」设置。
///
/// DLL 跑在每个应用的进程里，拿不到 Server 那份 [`Config`](crate::Config)，但有几项在**按键到达之前**
/// 就得知道：单击切换键的判定在 `OnTestKeyUp` 里做，英文模式的登记决定要不要建语言栏按钮。
/// 所以由 Server 经协议下发，DLL 不读文件、不查 mtime——
/// `%APPDATA%\CloudIME` 对 AppContainer 里的商店应用本来也读不到。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputSettings {
    /// 中英切换键：固定单击 Shift（设置里已不再提供选择，Server 恒发这个缺省值）。
    pub switch_mode: SwitchKeys,

    /// 单击 Shift 切中英时认哪一侧（`[input] switch_shift_side`）：left 左 / right 右 / both 两侧。
    /// 可选字段：老 DLL 忽略它、仍按两侧处理；新 DLL 读不到时也回退两侧。
    #[serde(default)]
    pub switch_shift_side: SwitchShiftSide,

    /// 内置英文模式：固定开着（设置里已不再提供开关，Server 恒发 `true`，英文模式只由切换键进）。
    pub english_mode: bool,

    /// 中文模式下 Shift+字母进组句（`[general] shift_letter = "compose"`）。DLL 据此决定没在组句时
    /// 按住 Shift 敲的字母吃不吃：缺省交给应用，开着时送 Server 起一段组句（`⇧C` 接 `pan` 出「C盘」）。
    #[serde(default)]
    pub shift_letter_compose: bool,

    /// 全角字符（状态条上的「全角 / 半角」开关）。开着时可打印 ASCII 要转全角，而英文模式本来是纯直通、
    /// 字母根本到不了 Server，所以 DLL 得先把这类按键吃掉送来（`eats_key`）；半角时照旧不吃。
    #[serde(default)]
    pub full_width_chars: bool,

    /// 智能符号（中文模式下按空格按光标前的内容换标点）：DLL 要在**每个按键之前**现读一份光标前文，
    /// 否则 Server 不知道空格前一个字是什么。与 [`Self::script_wants_text`] 是同一份前文、同一个时机。
    #[serde(default)]
    pub smart_symbols: bool,

    /// 这个程序在「不显示候选框」名单里（`[candidate] program_list_of_hiding_candidate`）：输入法完全不接管，
    /// 所有按键原样交给应用（应用自己的补全列表照旧），也不出候选与拼音行。
    #[serde(default)]
    pub raw_input: bool,

    /// 这个程序在 `[candidate] host_drawn_candidates` 名单里：DLL 据此为它创建 UIElement，
    /// 观察宿主是否读走了候选串（`host_reads`）。`false` = 不创建，普通宿主行为不变。
    #[serde(default)]
    pub host_reads_opt_in: bool,

    /// 不处于输入状态时自动禁用输入法（`[debugging] auto_disable_without_text_input`）：焦点不在
    /// 可输入文本区域时关掉系统的「输入法开 / 关」，回到文本区域再放回来。DLL 需要它才能在焦点变化时动作。
    #[serde(default)]
    pub auto_disable_without_text_input: bool,

    /// 组合键脚本在清单里声明的那几套修饰键（`combination_modifiers`）的并集：
    /// 第 N 位置位 = 「修饰键位图 N」这套组合键要送上来（bit0 ctrl / bit1 alt / bit2 shift / bit3 win）。
    /// DLL 据此把命中的组合键送来问一趟 —— 脚本不吃就回 Passthrough、按键重放回应用。
    /// `0` = 一个组合键脚本都没有，按键路径与以前逐字节一致。
    #[serde(default)]
    pub script_key_modifiers: u16,

    /// 「为脚本提供全局热键」：把下面的脚本组合键注册成 TSF 保留键。
    #[serde(default)]
    pub script_global_hotkeys: bool,

    /// 脚本组合热键列表；`key == 0` 的空槽表示结束。只在 `script_global_hotkeys` 为真时使用。
    #[serde(default)]
    pub script_hotkeys: [ScriptHotkey; MAX_SCRIPT_HOTKEYS],

    /// 脚本声明的那些键（清单 `combination_key` 的 `keys`）：按虚拟键码占的位图
    /// （第 `vk / 64` 个 `u64` 的第 `vk % 64` 位）。DLL 据此在**没组句时**也把这些键送来问一趟 ——
    /// 脚本不吃就回 Passthrough、按键重放回应用。全 0 = 没有这类脚本，按键路径与以前逐字节一致。
    #[serde(default)]
    pub script_keys: [u64; 4],

    /// 有脚本要「按键那一刻的光标前文」（清单 `needs_context = true`）：DLL 据此在**每个按键之前**
    /// 现读一份光标前文送上来（`ClientMessage::Surrounding`），脚本的 `cloudime.text.*` 读到的就是它。
    /// `false` = 没有这类脚本，不读、不送。
    #[serde(default)]
    pub script_wants_text: bool,

    /// `cloud_input` 脚本清单声明的上屏组合键列表；`key == 0` 的空槽表示结束。
    /// DLL 据此在**组句里**把这几个组合键精确匹配着送来 Server 问一趟；脚本不吃就回 Passthrough、
    /// 按键重放回应用。空数组 = 没有云输入快捷键，按键路径不变。
    #[serde(default)]
    pub cloud_hotkeys: [ScriptHotkey; MAX_SCRIPT_HOTKEYS],

    /// 「键位映射参考」那套组合键（`use_input_scheme.cfg` 的 `key_map_hotkey`，设置页写）：修饰键位图
    /// （与 [`Self::script_key_modifiers`] 同一套位数）+ 虚拟键码。**只在「按下组合键时」那种显示方式下有用**
    /// （Server 那边不是那种方式就发 `0`），DLL 据此在**组句里**把这一个组合键送来问一趟 ——
    /// Server 不吃就回 Passthrough、按键重放回应用。`0` = 不用组合键，按键路径与以前逐字节一致
    /// （`Ctrl` 那一套本来就在 `eats_key` 的组合键规则里，不受影响）。
    #[serde(default)]
    pub key_map_modifiers: u16,

    /// 见 [`Self::key_map_modifiers`]。
    #[serde(default)]
    pub key_map_key: u32,

    /// 「系统界面宿主里由 DLL 自己画候选窗」（`[candidate] in_process_candidates`）：开始菜单 / 搜索 /
    /// 商店这类高 z-band 宿主里 Server 的 uiAccess 分层窗会被盖住，DLL 据此项在进程内画一扇候选窗。
    /// `false` = 一律由 Server 画。
    #[serde(default)]
    pub in_process_candidates: bool,

    /// 这个程序在 `[candidate] in_process_programs` 名单里：即使不是系统界面宿主（例如无边框全屏游戏），
    /// 也让 DLL 自己画候选窗。`false` = 不按名单处理。
    #[serde(default)]
    pub in_process_for_app: bool,

    /// 这个程序在名单里被用户关掉了（`[candidate] in_process_disabled`）：DLL 连系统界面宿主的自动判断
    /// 也不要走，交回 Server 画。
    #[serde(default)]
    pub in_process_excluded: bool,

    /// 进程内候选窗的紧凑样式；只有上面两项任一为真时才用。
    #[serde(default)]
    pub candidate_style: CandidateStyle,
}

impl Default for InputSettings {
    fn default() -> Self {
        Self {
            switch_mode: SwitchKeys::default(),
            switch_shift_side: SwitchShiftSide::Both,
            english_mode: true,
            shift_letter_compose: false,
            full_width_chars: false,
            smart_symbols: false,
            raw_input: false,
            host_reads_opt_in: false,
            auto_disable_without_text_input: false,
            script_key_modifiers: 0,
            script_global_hotkeys: false,
            script_hotkeys: [ScriptHotkey::default(); MAX_SCRIPT_HOTKEYS],
            script_keys: [0; 4],
            script_wants_text: false,
            cloud_hotkeys: [ScriptHotkey::default(); MAX_SCRIPT_HOTKEYS],
            key_map_modifiers: 0,
            key_map_key: 0,
            in_process_candidates: false,
            in_process_for_app: false,
            in_process_excluded: false,
            candidate_style: CandidateStyle::default(),
        }
    }
}

/// Server 发给 DLL 的消息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ServerMessage {
    /// 对一次 [`super::ClientMessage::OpenSession`] 的答复：把 DLL 在按键到达之前就要知道的
    /// 设置带过去一次（之后 [`Self::ModeSync`] 的每一拍也带着，改了配置不用重开会话）。
    ///
    /// **只回过协议版本对得上的 DLL**：老的 `open` 是只写不读，多回一条会被它当成下一次
    /// `Poll` 的应答而报错（见 Server 侧 `handle`）。
    SessionOpened {
        /// 会话标识。
        session: SessionId,

        /// 按键行为设置。
        input: InputSettings,
    },

    /// 对一次 [`super::ClientMessage::Key`] 的处理结果。
    KeyResult {
        /// 会话标识。
        session: SessionId,

        /// 这次按键吃掉还是放行。
        outcome: KeyOutcome,

        /// 本次要立即上屏的文本（选词 / 空格上屏 / 标点等）；没有则为 `None`。
        commit: Option<String>,

        /// 上屏之后把光标再挪几个字符：负数是往回（成对补全要把光标停在括号中间）、正数是往前
        /// （右半边已经由补全写好、用户又敲了一次就跳过去）。0 表示停在 `commit` 末尾。
        #[serde(default)]
        caret_shift: i16,

        /// 上屏之前先删掉光标前这么多个字符：符号映射里「先敲 A 再敲 B」的规则要把 A 的输出换掉（`~=` → `≈`）。
        #[serde(default)]
        delete_before: u16,

        /// 上屏之前先删掉光标后这么多个字符（U 模式 Delete 保持符号窗口时用）。
        #[serde(default)]
        delete_after: u16,

        /// 脚本要光标位置（`cloudime.caret()`）：这次按键处理完请量一下插入点，用
        /// [`super::ClientMessage::Caret`] 送回来。老 Server 不带该字段 → 读成 `false`。
        #[serde(default)]
        want_caret: bool,

        /// 处理后要绘制的组句状态（preedit + 候选）；空 [`Frame`] 表示收起候选窗口。
        frame: Frame,
    },

    /// 对一次 [`super::ClientMessage::Commit`] 的答复：缓冲区里原样上屏的文本（拼音字母 / 英文模式下敲的字母）；
    /// 没在组句时为 `None`。Server 侧组句已清空，DLL 收到后把文本落进文档并收起组句。
    Committed {
        /// 会话标识。
        session: SessionId,

        /// 要原样上屏的文本。
        text: Option<String>,
    },

    /// 不由按键触发的重绘（本地整句模型重排到达）。
    Update {
        /// 会话标识。
        session: SessionId,

        /// 要重绘的状态。
        frame: Frame,

        /// 同样不由按键触发的上屏：鼠标点了 Server 自绘的候选窗上的候选。
        /// 窗口在 Server 手里、按键在 DLL 手里，所以只能等 DLL 这一拍 `Poll` 时把文本带回去落进文档。
        #[serde(default)]
        commit: Option<String>,
    },

    /// 对一次 [`super::ClientMessage::SyncMode`] 的答复：当前的全局状态，
    /// 外加当前的按键行为设置（每一拍都带，DLL 那边热加载就靠它）。
    ModeSync {
        /// 会话标识。
        session: SessionId,

        /// 全局状态；DLL 与自己不同就跟上；`None` 不动（老 Server 没有待切换时）。
        mode: Option<InputMode>,

        /// 按键行为设置；老 DLL 不认识这个字段，读到时忽略（serde 默认忽略多余字段）。
        #[serde(default)]
        input: InputSettings,

        /// 右键菜单打勾用的开关状态（v7 起）。
        #[serde(default)]
        indicator: IndicatorState,

        /// 请 DLL 在下一次 `Surrounding` 里带一份整篇文档快照（脚本的 `cloudime.text.*` 要用）。
        /// 只在**有脚本登记**且（还没拿到过、或脚本又要过）时为 `true`；老 DLL 不认识这个字段，
        /// 读到就忽略（serde 默认忽略多余字段），所以不用升协议版本。
        #[serde(default)]
        want_document: bool,
    },

    /// 对 [`super::ClientMessage::UserWord`] 的答复：设置页改完用户自造词（改权重 / 删除）后确认结果。
    UserWord {
        /// 操作成功。
        ok: bool,

        /// 失败原因（`ok == false` 时给设置页显示）。
        #[serde(default)]
        error: Option<String>,
    },

    /// 对 [`super::ClientMessage::ResetLearning`] 的答复。
    LearningReset {
        /// 操作成功。
        ok: bool,

        /// 失败原因（`ok == false` 时给设置页显示）。
        #[serde(default)]
        error: Option<String>,
    },
}
