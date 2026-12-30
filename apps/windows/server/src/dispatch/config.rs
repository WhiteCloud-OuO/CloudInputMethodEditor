use std::path::PathBuf;

use cloudime_platform::{
    Config, ItemNumberStyle, LayoutMode, MouseWordSelection, PreeditMode, PunctuationMode,
    SimpTrad, StatusTipMode, SwitchShiftSide,
    protocol::{MAX_SCRIPT_HOTKEYS, ScriptHotkey},
};

use super::RenderSettings;

/// Router 要用的配置项。
#[derive(Debug, Clone, PartialEq)]
pub struct RouterConfig {
    /// 候选项个数（`[candidate] candidate_count`，5–9）。
    pub page_size: usize,

    /// 候选排布（`[candidate] candidate_arrangement_direction`）。
    pub layout: LayoutMode,

    /// 竖排时，候选窗在光标上方就自动反向排列（`[candidate] auto_reverse_candidate_order`）。
    pub auto_reverse_candidate_order: bool,

    /// 横排时使用更紧凑的两行布局（`[candidate] compact_candidate_window`）。
    pub compact_candidate_window: bool,

    /// 拼音串字体：字族名（空为系统界面字体）+ 字号（点）。
    pub pinyin_font: (String, f32),

    /// 候选词字体。
    pub candidate_font: (String, f32),

    /// 序号字体。
    pub item_number_font: (String, f32),

    /// 翻译 Tip 的字体（`[candidate] translate_font`）。
    pub translate_font: (String, f32),

    /// u 模式符号窗口缺字时补用的字体（`[candidate] symbol_font`）。
    pub symbol_font: String,

    /// u 模式日文假名缺字时补用的字体（`[candidate] japanese_font`）。
    pub japanese_font: String,

    /// 序号的写法（`[candidate] item_number_style`）。
    pub item_number_style: ItemNumberStyle,

    /// 候选窗口的最小宽度（`[candidate] candidate_box_minimum_width`，物理像素）：竖排、横排都生效。
    pub min_width_pixels: f32,

    /// 展开（「展示更多候选项」）成网格时每格的最大宽度
    /// （`[candidate] candidate_item_maximum_width`，点；`0` 表示不限）。
    pub max_cell_width: f32,

    /// 拼音显示位置（`[candidate] preedit`）。
    pub preedit: PreeditMode,

    /// 输入字母串纠错显示（`[candidate] correction_display`）：开启时拼音行按纠错后的拼写显示，
    /// 错误字母加删除线并用额外内容颜色。
    pub correction_display: bool,

    /// 「展示更多候选项」（`[candidate] show_more_candidate_items`）：组句里 Tab 把候选窗展开成
    /// 一屏（竖排 5 列 / 横排 5 行）；关掉时 Tab 吃掉但什么也不做。
    pub show_more_candidate_items: bool,

    /// 使用鼠标选词（`[candidate] mouse_word_selection`）：鼠标能不能在候选窗里悬停 / 点选候选。
    /// `off` 一律不能（缺省）/ `more_candidates` 只有「展示更多候选项」展开成网格时能 / `always` 都能。
    pub mouse_word_selection: MouseWordSelection,

    /// 候选窗口显示时主键区翻页 / 输入光标键的分工（`[candidate] candidate_brackets_page`）：
    /// `false`（缺省）`[` / `]` 移输入光标、`-` / `=` 翻页；`true` 反过来。
    pub candidate_brackets_page: bool,

    /// 候选窗口尺寸变化过渡动画（`[candidate] candidate_size_transition`，缺省关）：
    /// 只影响候选项内容 / 数量变化导致的尺寸变化；模式切换的过渡不受影响。
    pub candidate_size_transition: bool,

    /// 在候选项显示辅助码（`use_input_scheme.cfg` 的 `candidate_auxiliary`，缺省关）：
    /// 候选词右边隔一个空格显示**光标前那个音节**对应的那个字的辅助码。只在双键拼音下有效。
    pub candidate_auxiliary: bool,

    /// 当前主题的文件名（`[theme] curr_theme`，`Themes\` 下）。
    pub curr_theme: String,

    /// 启用翻译 Tip（`[translate] enabled`）。
    pub translate_enabled: bool,

    /// 选中的本地词典文件名（`[translate] dictionary`）。
    pub translate_dictionary: String,

    /// 学会所需上屏次数（`[translate] need_times`，3–10）。
    pub translate_need_times: u32,
    /// 「重置学习内容」的次数（`[translate] reset_counter`）：变了就清空该词典的学习记录。
    pub translate_reset_counter: u64,

    /// 在「不显示候选框」名单里的程序（`[candidate] program_list_of_hiding_candidate`，exe 文件名）。
    pub hiding_candidates: Vec<String>,

    /// 「不显示候选框」名单里被设置页开关关掉的程序（`..._disabled`）：名字还在，但输入法照常接管。
    pub hiding_candidates_disabled: Vec<String>,

    /// 让出候选绘制权的程序（`[candidate] host_drawn_candidates`，exe 文件名）：
    /// 宿主读走候选串后不再弹我们自己的候选窗。
    pub host_drawn_candidates: Vec<String>,

    /// 系统界面宿主里由 DLL 自绘候选窗（`[candidate] in_process_candidates`）。
    pub in_process_candidates: bool,

    /// 额外由 DLL 自绘候选窗的程序（`[candidate] in_process_programs`，exe 文件名）。
    pub in_process_programs: Vec<String>,

    /// 名单里被设置页开关关掉的程序（`[candidate] in_process_disabled`）。
    pub in_process_disabled: Vec<String>,

    /// 中 / 英切换用哪一侧 Shift（`[input] switch_shift_side`）：缺省两侧，随 `InputSettings` 下发 DLL。
    pub switch_shift_side: SwitchShiftSide,

    /// `[input] chinese_western_punctuation_marks_toggle`：设置页的中文 / 西文标点选项。
    /// 热加载时对比它判断用户是否改了这项设置，改了就把下面两份会话内状态按新选项重置。
    pub punctuation_mode: PunctuationMode,

    /// 中文模式下不在组句时的标点转全角；不进配置文件，状态条 / 右键菜单可切，会话内有效、重启回缺省（开）。
    /// 初值来自 `[input] chinese_western_punctuation_marks_toggle`（follow 中文标点、英文西文标点）。
    pub full_width_punctuation: bool,

    /// 英文模式的那一份，中英各记一份；会话内有效、重启回缺省（半角）。
    pub english_full_width_punctuation: bool,

    /// 直通给应用的可打印 ASCII 转全角（状态条上的「全角 / 半角」开关）；同标点，会话内有效、重启回缺省（半角）。
    pub full_width_chars: bool,

    /// 智能符号：中文模式下按空格时按光标前的内容换成标点。
    /// **暂不接配置文件**，等设置页与配置项补上后再从这里改。
    pub smart_symbols: bool,

    /// 英文单词之间智能插入空格（`[input] smart_space_between_english_words`，缺省开）：
    /// 中文输入状态、中英文混合输入开启时，上屏纯英文单词若光标前是英文字母，先补一个半角空格。
    pub smart_space_between_english_words: bool,

    /// 在中文和英文 / 数字之间插入空格（`[input] smart_space_between_chinese_and_western`，缺省关）：
    /// 仅中文输入时有效，候选内部与上屏边界的中西文交界补半角空格。
    pub smart_space_between_chinese_and_western: bool,

    /// 繁体输出（`[input] simp_trad_chinese_chars_toggle`）；状态条「简 / 繁」按钮与设置页共用这一份。
    pub traditional: bool,

    /// 中文模式的符号映射（`[input] punctuation_marks_mapping`）。
    pub punctuation_mapping: cloudime_core::Mapping,

    /// 符号成对补全的位图（`[input] punctuation_marks_pairwise_completion`）。
    pub pairwise_completion: u32,

    /// 状态条记住的位置（`[status_bar] x` / `y`，内容左上角物理像素）。
    pub status_pos: Option<(i32, i32)>,

    /// 在屏幕上显示悬浮工具栏（`[status_bar] show_status_bar`）：关掉后桌面上不再出现那条工具条。
    pub show_status_bar: bool,

    /// 自动隐藏悬浮工具栏（`[debugging] auto_hide_float_tool_bar`）：前台全屏时收起。
    /// 切到别的输入法、云朵被禁用时始终收起，与这一项无关。
    pub auto_hide_float_tool_bar: bool,

    /// 不处于输入状态时自动禁用输入法（`[debugging] auto_disable_without_text_input`）。
    /// Server 只把它下发给 DLL，判断与动作都在 DLL（那边才拿得到 TSF 的焦点与上下文）。
    pub auto_disable_without_text_input: bool,

    /// 状态切换提示（`[input] show_status_change_tip`）：状态一变在光标附近弹一个 1 秒的提示条；
    /// 关闭 / 只显示被切换的那一项 / 四项全部显示。
    pub show_status_change_tip: StatusTipMode,

    /// 候选窗显示时 Caps Lock 临时当退格（`[input] caps_lock_as_backspace`）。缺省关。
    pub caps_lock_as_backspace: bool,

    /// 「键位映射参考」什么时候显示、用哪套组合键（`use_input_scheme.cfg` 的 `key_map_reference` /
    /// `key_map_hotkey`，设置页写）：
    ///
    /// - [`KeyMapReference::Off`]：不显示；
    /// - [`KeyMapReference::Hotkey`]：组句里按 [`Self::key_map_hotkey`] 弹出 / 收起；
    /// - [`KeyMapReference::Always`]：候选窗口一出现就跟着显示。
    ///
    /// 值来自**方案目录的 `.cfg`** 而不是 `config.toml`（与辅助码方案同一处），
    /// `RouterConfig::from` 从那儿读；热加载时会跟着刷新。选了别的输入方案时恒为 `Off`（不是双拼没有键位映射）。
    pub key_map_reference: cloudime_platform::input_schemes::KeyMapReference,

    /// 上面那种方式用的组合键（`Ctrl + F1` 之类）。
    pub key_map_hotkey: cloudime_platform::input_schemes::KeyMapHotkey,

    /// 用户脚本目录（**安装目录**的 `Scripts\`，与 `Phrases\`、`WordBank\` 同级），`None` = 不加载脚本。
    ///
    /// **不放**在 [`RouterConfig::from`] 里解析：测试与 `RouterConfig::default()` 会去读开发机上
    /// 真实的脚本目录。只有 Server 正式跑时经 [`RouterConfig::with_bundled_scripts`] 指过来。
    pub scripts_dir: Option<PathBuf>,

    /// 禁用的脚本文件夹名（`[script] disabled`，大小写不敏感）：加载时跳过它们。
    pub script_disabled: Vec<String>,

    /// 为脚本提供全局热键（`[script] global_hotkeys`）。
    pub script_global_hotkeys: bool,

    /// 后台 / 手动脚本实例的 worker 线程数（`[script] worker_threads`，启动时建池用）。
    pub script_worker_threads: usize,

    /// 当前输入方案是不是全拼：全拼直接按 `u` 进 u 模式，别的方案用 `Ctrl+Alt+U`。
    pub full_pinyin: bool,

    /// 当前输入方案（全键拼音 / 双键拼音 / 形码输入）：键位映射参考的版面按它选。
    pub input_scheme: cloudime_platform::InputScheme,

    /// 当前输入方案支持逐字输入模式（全拼 / 双拼逐音节，五笔逐字；声笔不支持）：候选窗口显示时用 `/` 切换。
    pub character_input: bool,

    /// 形码「四码唯一时自动上屏」（方案目录 `use_input_scheme.cfg` 的 `unique_commit`，缺省开）。
    pub shape_unique_commit: bool,

    /// 形码「第五码顶字上屏」（`.cfg` 的 `fifth_key_commit`，缺省开；英文混输开着时不用它）。
    pub shape_fifth_key_commit: bool,

    /// 形码「英文混输」（`.cfg` 的 `mixture_input`，缺省关）：第五码顶字在它开着时跳过。
    pub shape_mixture_input: bool,

    /// 脚本在本组句里要的候选窗**最小宽度**（`cloudime.candidate.set_min_width`，物理像素）：
    /// `None` = 用配置里的 `min_width_pixels`。**只在本次组句内有效**，组句结束清掉。
    pub script_min_width: Option<f32>,

    /// 脚本在本组句里要的**一页候选数**（`cloudime.candidate.set_page_size`，5–9）：
    /// `None` = 用配置里的 `page_size`。同样组句结束清掉。
    pub script_page_size: Option<usize>,

    /// 脚本在本组句里要的**缩放倍数**（`cloudime.candidate.set_scale`）：`None` = 按用户 `Ctrl + 滚轮`。
    pub script_scale: Option<f32>,

    /// 脚本要换的主题（`cloudime.apply_theme` / 动作表的 `theme`）：`None` = 用配置里的 `curr_theme`。
    ///
    /// **会话内状态**：不写 `config.toml`，热加载时保留（与 `script_scale` 同样处理），重启回配置值。
    pub script_theme: Option<String>,
}

/// 脚本声明的组合热键 → DLL 的定长数组（空槽 `key == 0`）。
pub(super) fn script_hotkeys(hotkeys: &[(u8, u32)]) -> [ScriptHotkey; MAX_SCRIPT_HOTKEYS] {
    let mut result = [ScriptHotkey::default(); MAX_SCRIPT_HOTKEYS];
    for (slot, (modifiers, key)) in hotkeys.iter().take(MAX_SCRIPT_HOTKEYS).enumerate() {
        result[slot] = ScriptHotkey {
            modifiers: u16::from(*modifiers),
            key: *key,
        };
    }
    result
}

/// 脚本声明的按键（虚拟键码）→ 256 位位图（`InputSettings.script_keys`）。
pub(super) fn script_key_bits(keys: &[u32]) -> [u64; 4] {
    let mut bits = [0u64; 4];
    for vk in keys {
        let vk = *vk as usize;
        if vk < 256 {
            bits[vk / 64] |= 1u64 << (vk % 64);
        }
    }
    bits
}

impl RouterConfig {
    /// 把脚本目录指到**安装目录**的 `Scripts\`（与 `Phrases\`、`WordBank\` 同级）。
    pub fn with_bundled_scripts(mut self) -> Self {
        self.scripts_dir = cloudime_platform::resources::bundled_root()
            .map(|root| root.join(cloudime_script::DIRECTORY));
        self
    }

    /// 交给 UI 线程的渲染设置。
    pub fn render_settings(&self) -> RenderSettings {
        RenderSettings {
            pinyin_font: self.pinyin_font.clone(),
            candidate_font: self.candidate_font.clone(),
            item_number_font: self.item_number_font.clone(),
            translate_font: self.translate_font.clone(),
            symbol_font: self.symbol_font.clone(),
            japanese_font: self.japanese_font.clone(),
            root_font: if self.input_scheme == cloudime_platform::InputScheme::ShapeCode {
                cloudime_platform::input_schemes::current_shape_root_font()
            } else {
                None
            },
            min_width_pixels: self.script_min_width.unwrap_or(self.min_width_pixels),
            item_number_style: self.item_number_style,
            scale: self.script_scale,
            max_cell_width: self.max_cell_width,
            candidate_auxiliary: self.candidate_auxiliary,
            auto_reverse_candidate_order: self.auto_reverse_candidate_order,
            compact_candidate_window: self.compact_candidate_window,
            candidate_size_transition: self.candidate_size_transition,
            theme: load_theme(self.script_theme.as_deref().unwrap_or(&self.curr_theme)),
        }
    }

    /// 这个程序在不在「不显示候选框」名单里、且没被设置页开关关掉。
    pub fn hides_candidate_for(&self, program: &str) -> bool {
        let program = program.trim();
        !program.is_empty()
            && self
                .hiding_candidates
                .iter()
                .any(|name| name.trim().eq_ignore_ascii_case(program))
            && !self
                .hiding_candidates_disabled
                .iter()
                .any(|name| name.trim().eq_ignore_ascii_case(program))
    }

    /// 这个程序在不在 `host_drawn_candidates` 名单里（宿主读走候选串后让出绘制权）。
    pub fn host_draws_candidates_for(&self, program: &str) -> bool {
        let program = program.trim();
        !program.is_empty()
            && self
                .host_drawn_candidates
                .iter()
                .any(|name| name.trim().eq_ignore_ascii_case(program))
    }

    /// 这个程序在不在 `in_process_programs` 名单里（DLL 在进程内自绘候选窗），且没有被开关关掉。
    pub fn in_process_candidates_for(&self, program: &str) -> bool {
        let program = program.trim();
        !program.is_empty()
            && self
                .in_process_programs
                .iter()
                .any(|name| name.trim().eq_ignore_ascii_case(program))
            && !self.in_process_excluded_for(program)
    }

    /// 这个程序在名单里但被设置页的开关关掉了。
    pub fn in_process_excluded_for(&self, program: &str) -> bool {
        let program = program.trim();
        !program.is_empty()
            && self
                .in_process_disabled
                .iter()
                .any(|name| name.trim().eq_ignore_ascii_case(program))
    }

    /// 下发给 DLL 的进程内候选窗样式：字号 / 字重取候选、拼音与序号字体，配色取当前主题。
    /// 主题里没有描边色，按「背景 85% + 文字 15%」调一个，深浅主题都能看。
    pub fn candidate_style(&self) -> cloudime_platform::protocol::CandidateStyle {
        let theme = load_theme(self.script_theme.as_deref().unwrap_or(&self.curr_theme));
        let candidate = theme.candidate;
        cloudime_platform::protocol::CandidateStyle {
            candidate_family: self.candidate_font.0.clone(),
            pinyin_family: self.pinyin_font.0.clone(),
            index_family: self.item_number_font.0.clone(),
            candidate_size: self.candidate_font.1,
            pinyin_size: self.pinyin_font.1,
            index_size: self.item_number_font.1,
            item_number_style: self.item_number_style,
            weight: 400,
            background: argb(candidate.background),
            text: argb(candidate.text),
            highlight: argb(candidate.highlight),
            highlight_text: argb(candidate.highlight_text),
            index: argb(candidate.index),
            highlight_index: argb(candidate.highlight_index),
            badge: argb(candidate.badge),
            page_number: argb(candidate.page_number),
            tip_family: self.translate_font.0.clone(),
            tip_size: self.translate_font.1,
            tip_learned: argb(candidate.translate_learned),
            tip_fresh: argb(candidate.translate_fresh),
            tip_meta: argb(candidate.translate_meta),
            pinyin: argb(candidate.pinyin),
            pinyin_caret: argb(candidate.pinyin_caret),
            extra: argb(candidate.extra),
            // 特殊候选窗口的边框用主题里的「角标」色。
            border: argb(candidate.badge),
            min_width: self.min_width_pixels,
            compact: self.compact_candidate_window,
            reverse_above: self.auto_reverse_candidate_order,
            max_cell_width: self.max_cell_width,
            ..cloudime_platform::protocol::CandidateStyle::default()
        }
    }
}

/// `ThemeColor` → `0xAARRGGBB`。
fn argb(color: cloudime_platform::ThemeColor) -> u32 {
    (u32::from(color.a) << 24)
        | (u32::from(color.r) << 16)
        | (u32::from(color.g) << 8)
        | u32::from(color.b)
}

/// 主题文件的内容缓存：同一个文件、mtime 没变就直接用上次读的，省掉一次读盘 + JSON 解析。
/// （目录扫描还是每次都做 —— 它决定「用户目录盖过随包」的优先级。）
static THEME_CACHE: std::sync::Mutex<
    Option<(
        std::path::PathBuf,
        std::time::SystemTime,
        cloudime_platform::ThemeFile,
    )>,
> = std::sync::Mutex::new(None);

/// 读当前主题文件（用户目录优先）；找不到 / 读不动就用缺省主题。
pub(super) fn load_theme(name: &str) -> cloudime_platform::ThemeFile {
    let root = cloudime_platform::resources::bundled_root();
    let Some(entry) = cloudime_platform::find_theme(root.as_deref(), name) else {
        return cloudime_platform::ThemeFile::default();
    };
    let modified = std::fs::metadata(&entry.path)
        .and_then(|meta| meta.modified())
        .ok();
    // 命中缓存：路径与 mtime 都没变
    if let Ok(cache) = THEME_CACHE.lock()
        && let Some((path, cached, theme)) = cache.as_ref()
        && *path == entry.path
        && Some(*cached) == modified
    {
        return *theme;
    }
    match cloudime_platform::ThemeFile::load(&entry.path) {
        Ok(theme) => {
            if let (Some(modified), Ok(mut cache)) = (modified, THEME_CACHE.lock()) {
                *cache = Some((entry.path, modified, theme));
            }
            theme
        }
        Err(error) => {
            tracing::warn!(%error, path = %entry.path.display(), "主题文件读不动，用缺省主题");
            cloudime_platform::ThemeFile::default()
        }
    }
}

impl From<&Config> for RouterConfig {
    fn from(config: &Config) -> Self {
        let input = &config.input;
        let candidate = &config.candidate;
        let punctuation = input.punctuation_mode();
        let shape_options = if input.input_schemes == cloudime_platform::InputScheme::ShapeCode {
            cloudime_platform::input_schemes::current_shape_options()
        } else {
            cloudime_platform::input_schemes::ShapeOptions::default()
        };
        // 键位映射参考的显示方式 / 组合键：双键拼音读自己的方案目录；形码读当前方案目录的 config.toml。
        let (key_map_reference, key_map_hotkey) = match input.input_schemes {
            cloudime_platform::InputScheme::DualKeyPinyin => {
                let dir = cloudime_platform::input_schemes::double_keys_dir();
                let reference = dir.as_deref().map_or(
                    cloudime_platform::input_schemes::KeyMapReference::Off,
                    cloudime_platform::input_schemes::read_key_map_reference,
                );
                let hotkey = dir.as_deref().map_or_else(
                    cloudime_platform::input_schemes::KeyMapHotkey::default,
                    cloudime_platform::input_schemes::read_key_map_hotkey,
                );
                (reference, hotkey)
            }
            cloudime_platform::InputScheme::ShapeCode
                if cloudime_platform::input_schemes::current_shape_capabilities().key_map =>
            {
                (
                    cloudime_platform::input_schemes::current_shape_key_map_reference(),
                    cloudime_platform::input_schemes::current_shape_key_map_hotkey(),
                )
            }
            _ => (
                cloudime_platform::input_schemes::KeyMapReference::Off,
                cloudime_platform::input_schemes::KeyMapHotkey::default(),
            ),
        };
        Self {
            page_size: candidate.candidate_count(),
            layout: candidate.candidate_arrangement_direction,
            auto_reverse_candidate_order: candidate.auto_reverse_candidate_order,
            compact_candidate_window: candidate.compact_candidate_window,
            pinyin_font: (
                candidate.pinyin_font.family.clone(),
                candidate.pinyin_font.size,
            ),
            candidate_font: (
                candidate.candidate_font.family.clone(),
                candidate.candidate_font.size,
            ),
            item_number_font: (
                candidate.item_number_font.family.clone(),
                candidate.item_number_font.size,
            ),
            translate_font: (
                candidate.translate_font.family.clone(),
                candidate.translate_font.size,
            ),
            symbol_font: candidate.symbol_font.clone(),
            japanese_font: candidate.japanese_font.clone(),
            item_number_style: candidate.item_number_style,
            min_width_pixels: candidate.candidate_box_minimum_width as f32,
            max_cell_width: candidate.candidate_item_maximum_width as f32,
            preedit: candidate.preedit,
            correction_display: candidate.correction_display,
            show_more_candidate_items: candidate.show_more_candidate_items,
            mouse_word_selection: candidate.mouse_word_selection,
            candidate_brackets_page: candidate.candidate_brackets_page,
            candidate_size_transition: candidate.candidate_size_transition,
            // 值在方案目录的 `.cfg` 里（与辅助码方案同一处），不走 `config.toml`；只有双键拼音才认它。
            // 形码恒开：z 模式的五笔反查与一级简码的 [①] 都靠候选右侧的辅助码那一段画。
            candidate_auxiliary: match input.input_schemes {
                cloudime_platform::InputScheme::DualKeyPinyin => {
                    cloudime_platform::input_schemes::candidate_auxiliary()
                }
                cloudime_platform::InputScheme::ShapeCode => true,
                cloudime_platform::InputScheme::FullPinyin => false,
            },
            curr_theme: config.theme.curr_theme.clone(),
            translate_enabled: config.translate.enabled,
            translate_dictionary: config.translate.dictionary.clone(),
            translate_need_times: config.translate.need_times(),
            translate_reset_counter: config.translate.reset_counter,
            hiding_candidates: candidate.program_list_of_hiding_candidate.clone(),
            hiding_candidates_disabled: candidate.program_list_of_hiding_candidate_disabled.clone(),
            host_drawn_candidates: candidate.host_drawn_candidates.clone(),
            in_process_candidates: candidate.in_process_candidates,
            in_process_programs: candidate.in_process_programs.clone(),
            in_process_disabled: candidate.in_process_disabled.clone(),
            // 中 / 英单击切换用哪一侧 Shift：缺省两侧；改了由下一拍 SyncMode 下发 DLL。
            switch_shift_side: input.switch_shift_side,
            // 中文 / 西文标点的初值：follow 中文标点、英文西文标点，chinese / western 一律；之后还能用状态条那一格会话内切
            punctuation_mode: punctuation,
            full_width_punctuation: punctuation.full_width(false),
            english_full_width_punctuation: punctuation.full_width(true),
            full_width_chars: false,
            smart_symbols: input.smart_symbols,
            smart_space_between_english_words: input.smart_space_between_english_words,
            smart_space_between_chinese_and_western: input.smart_space_between_chinese_and_western,
            traditional: input.simp_trad_chinese_chars_toggle == SimpTrad::Traditional,
            punctuation_mapping: input.punctuation_mapping(),
            pairwise_completion: input.punctuation_marks_pairwise_completion,
            status_pos: config.status_bar.x.zip(config.status_bar.y),
            show_status_bar: config.status_bar.show_status_bar,
            auto_hide_float_tool_bar: config.debugging.auto_hide_float_tool_bar,
            auto_disable_without_text_input: config.debugging.auto_disable_without_text_input,
            show_status_change_tip: input.show_status_change_tip,
            caps_lock_as_backspace: input.caps_lock_as_backspace,
            // 值在方案目录的 `.cfg` 里（与辅助码方案同一处），不走 `config.toml`；双键拼音 / 形码各读各的
            key_map_reference,
            key_map_hotkey,
            scripts_dir: None,
            script_disabled: config.script.disabled.clone(),
            script_global_hotkeys: config.script.global_hotkeys,
            script_worker_threads: config.script.worker_count(),
            full_pinyin: input.input_schemes == cloudime_platform::InputScheme::FullPinyin,
            input_scheme: input.input_schemes,
            character_input: matches!(
                input.input_schemes,
                cloudime_platform::InputScheme::FullPinyin
                    | cloudime_platform::InputScheme::DualKeyPinyin
                    | cloudime_platform::InputScheme::ShapeCode
            ),
            shape_unique_commit: shape_options.unique_commit,
            shape_fifth_key_commit: shape_options.fifth_key_commit,
            shape_mixture_input: shape_options.mixture_input,
            // 脚本设的候选窗尺寸：会话内状态，配置（热）加载时保留，只有 `Router::reset_composition` 清
            script_min_width: None,
            script_page_size: None,
            script_scale: None,
            script_theme: None,
        }
    }
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self::from(&Config::default())
    }
}

#[cfg(test)]
mod tests {
    use super::{RouterConfig, SwitchShiftSide};

    #[test]
    fn smart_space_between_chinese_and_western_follows_the_config() {
        let mut config = cloudime_platform::Config::default();
        assert!(!RouterConfig::from(&config).smart_space_between_chinese_and_western);
        config.input.smart_space_between_chinese_and_western = true;
        assert!(RouterConfig::from(&config).smart_space_between_chinese_and_western);
    }

    #[test]
    fn switch_shift_side_follows_the_config() {
        let mut config = cloudime_platform::Config::default();
        assert_eq!(
            RouterConfig::from(&config).switch_shift_side,
            SwitchShiftSide::Both
        );
        config.input.switch_shift_side = SwitchShiftSide::Left;
        assert_eq!(
            RouterConfig::from(&config).switch_shift_side,
            SwitchShiftSide::Left
        );
        config.input.switch_shift_side = SwitchShiftSide::Right;
        assert_eq!(
            RouterConfig::from(&config).switch_shift_side,
            SwitchShiftSide::Right
        );
    }

    #[test]
    fn script_worker_threads_follow_the_config() {
        let mut config = cloudime_platform::Config::default();
        config.script.worker_threads = 2;
        assert_eq!(RouterConfig::from(&config).script_worker_threads, 2);
        config.script.worker_threads = 99;
        assert_eq!(RouterConfig::from(&config).script_worker_threads, 16);
    }

    #[test]
    fn host_drawn_candidates_matches_program_names_case_insensitively() {
        let config = RouterConfig {
            host_drawn_candidates: vec!["MapleStory.exe".to_owned()],
            ..RouterConfig::default()
        };
        assert!(config.host_draws_candidates_for("maplestory.exe"));
        assert!(config.host_draws_candidates_for(" MapleStory.EXE "));
        assert!(!config.host_draws_candidates_for("notepad.exe"));
        assert!(!config.host_draws_candidates_for(""));
    }

    #[test]
    fn default_host_drawn_candidates_cover_maplestory() {
        assert!(RouterConfig::default().host_draws_candidates_for("MapleStory.exe"));
    }

    #[test]
    fn in_process_programs_match_case_insensitively() {
        let config = RouterConfig {
            in_process_programs: vec!["Game.exe".to_owned()],
            ..RouterConfig::default()
        };
        assert!(config.in_process_candidates_for("game.exe"));
        assert!(config.in_process_candidates_for(" GAME.EXE "));
        assert!(!config.in_process_candidates_for("notepad.exe"));
        assert!(!config.in_process_candidates_for(""));
    }

    #[test]
    fn disabled_in_process_program_is_skipped() {
        let config = RouterConfig {
            in_process_programs: vec!["SearchHost.exe".to_owned()],
            in_process_disabled: vec!["searchhost.exe".to_owned()],
            ..RouterConfig::default()
        };
        assert!(!config.in_process_candidates_for("SearchHost.exe"));
        assert!(config.in_process_excluded_for(" SEARCHHOST.EXE "));
    }

    #[test]
    fn candidate_style_uses_candidate_font_size_and_theme_colors() {
        let style = RouterConfig::default().candidate_style();
        assert!(style.candidate_size > 0.0);
        assert!(style.index_size > 0.0);
        // 配色来自主题：文字与底色不是同一个值。
        assert_ne!(style.background, style.text);
    }
}
