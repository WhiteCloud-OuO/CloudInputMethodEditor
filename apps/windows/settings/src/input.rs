//! 输入页：输入方案、三套方案面板、模糊音 / 符号映射 / 成对补全与状态提示。
//!
//! 全键拼音与公共项写 `config.toml`；双键拼音 / 形码的方案、辅助码与键位映射写各自目录的
//! `use_input_scheme.cfg`。方案文件本身不热加载，改完把 `[input] input_schemes` 原样再写一次，
//! Server 才会重读；「应用方案」另外重启输入法服务（重新装配词库）。

use cloudime_core::english::EnglishCorrection;
use cloudime_platform::input_schemes::{
    self, KeyMapHotkey, KeyMapKey, KeyMapModifiers, KeyMapReference, MODES, ShapeEntry,
    ShapeOptions,
};
use cloudime_platform::{
    InputScheme, MO_HU_YIN_BITS, PAIRWISE_COMPLETION_BITS, PUNCTUATION_MAPPING_BITS,
    PunctuationMode, SimpTrad, StatusTipMode, SwitchShiftSide,
};

use crate::config;
use crate::log;
use crate::shell;

pub(crate) const FUZZY_COUNT: usize = MO_HU_YIN_BITS.len();
pub(crate) const MAPPING_COUNT: usize = PUNCTUATION_MAPPING_BITS.len();
pub(crate) const PAIRWISE_COUNT: usize = PAIRWISE_COMPLETION_BITS.len();

pub(crate) struct DualState {
    entries: Vec<input_schemes::SchemeEntry>,
    pub(crate) names: Vec<String>,
    pub(crate) selected: Option<usize>,
    pub(crate) mixture: bool,
    pub(crate) auxiliary_files: Vec<String>,
    pub(crate) auxiliary_selected: Option<usize>,
    pub(crate) auxiliary_mode: usize,
    pub(crate) candidate_auxiliary: bool,
    pub(crate) using_auxiliary: bool,
    pub(crate) key_map_reference: usize,
    pub(crate) key_map_modifiers: usize,
    pub(crate) key_map_key: usize,
    pub(crate) problems: String,
}

impl DualState {
    fn load() -> Self {
        let mut state = Self {
            entries: Vec::new(),
            names: Vec::new(),
            selected: None,
            mixture: true,
            auxiliary_files: Vec::new(),
            auxiliary_selected: None,
            auxiliary_mode: 0,
            candidate_auxiliary: false,
            using_auxiliary: false,
            key_map_reference: 0,
            key_map_modifiers: 0,
            key_map_key: 0,
            problems: String::new(),
        };
        state.refresh();
        state
    }

    fn dir() -> Option<std::path::PathBuf> {
        input_schemes::double_keys_dir()
    }

    fn refresh(&mut self) {
        let Some(dir) = Self::dir() else {
            *self = Self {
                entries: Vec::new(),
                names: Vec::new(),
                selected: None,
                mixture: true,
                auxiliary_files: Vec::new(),
                auxiliary_selected: None,
                auxiliary_mode: 0,
                candidate_auxiliary: false,
                using_auxiliary: false,
                key_map_reference: 0,
                key_map_modifiers: 0,
                key_map_key: 0,
                problems: String::new(),
            };
            return;
        };
        if let Err(error) = input_schemes::ensure_sample(&dir) {
            log::warn(format!("写双键拼音样例失败：{error}"));
        }
        self.entries = input_schemes::list(&dir);
        self.names = self.entries.iter().map(|entry| entry.label()).collect();
        let current = input_schemes::resolve_current(&dir, &self.entries);
        self.selected = current
            .as_deref()
            .and_then(|id| self.entries.iter().position(|entry| entry.id == id))
            .or_else(|| (!self.entries.is_empty()).then_some(0));
        self.problems = self
            .selected
            .and_then(|index| self.entries.get(index))
            .map(|entry| entry.problems())
            .unwrap_or_default();
        self.using_auxiliary = self
            .selected
            .and_then(|index| self.entries.get(index))
            .and_then(|entry| entry.scheme.as_ref().ok())
            .is_some_and(|scheme| scheme.using_auxiliary_codes);
        self.auxiliary_files = input_schemes::list_auxiliary(&dir);
        self.auxiliary_selected = input_schemes::read_auxiliary(&dir)
            .and_then(|name| self.auxiliary_files.iter().position(|file| file == &name));
        let mode = input_schemes::read_auxiliary_mode(&dir);
        self.auxiliary_mode = MODES.iter().position(|item| *item == mode).unwrap_or(0);
        self.mixture = input_schemes::read_mixture_input(&dir);
        self.candidate_auxiliary = input_schemes::read_candidate_auxiliary(&dir);
        let reference = input_schemes::read_key_map_reference(&dir);
        self.key_map_reference = KeyMapReference::ALL
            .iter()
            .position(|item| *item == reference)
            .unwrap_or(0);
        let hotkey = input_schemes::read_key_map_hotkey(&dir);
        self.key_map_modifiers = KeyMapModifiers::ALL
            .iter()
            .position(|item| *item == hotkey.modifiers)
            .unwrap_or(0);
        self.key_map_key = KeyMapKey::ALL
            .iter()
            .position(|item| *item == hotkey.key)
            .unwrap_or(0);
    }

    fn select(&mut self, index: usize) {
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        let id = entry.id.clone();
        let Some(dir) = Self::dir() else {
            self.problems = "找不到安装目录，换不了方案。".to_owned();
            return;
        };
        match input_schemes::set_current(&dir, &id) {
            Ok(()) => {
                self.selected = Some(index);
                self.problems = self.entries[index].problems();
                self.using_auxiliary = self.entries[index]
                    .scheme
                    .as_ref()
                    .ok()
                    .is_some_and(|scheme| scheme.using_auxiliary_codes);
            }
            Err(error) => self.problems = format!("写 use_input_scheme.cfg 失败：{error}"),
        }
    }
}

pub(crate) struct ShapeState {
    entries: Vec<ShapeEntry>,
    pub(crate) names: Vec<String>,
    pub(crate) selected: Option<usize>,
    /// 分组方案（声笔输入）下的子方案名；独立方案为空。
    pub(crate) sub_names: Vec<String>,
    /// 分组方案当前选中的子方案下标。
    pub(crate) sub_selected: Option<usize>,
    pub(crate) options: ShapeOptions,
    pub(crate) key_map_reference: usize,
    pub(crate) key_map_modifiers: usize,
    pub(crate) key_map_key: usize,
    /// 当前叶子方案导入的形码词库文件名（`banks\*.tsv` / `*.txt`）。
    pub(crate) banks: Vec<String>,
    /// 「Z 模式自动造词默认权重」编辑框里的原文（写入时再夹到 10–65535）。
    pub(crate) z_auto_weight: String,
    pub(crate) problems: String,
}

impl ShapeState {
    fn selected_entry(&self) -> Option<&ShapeEntry> {
        self.selected.and_then(|index| self.entries.get(index))
    }

    fn selected_leaf(&self) -> Option<&input_schemes::ShapeLeaf> {
        let entry = self.selected_entry()?;
        let index = if entry.grouped { self.sub_selected? } else { 0 };
        entry.leaves.get(index)
    }

    /// 当前顶层方案目录的 `config.toml` 所在目录（选项 / 声笔方案都写这里）。
    fn config_dir(&self) -> Option<std::path::PathBuf> {
        self.selected_entry().map(|entry| entry.dir.clone())
    }

    /// 当前方案支持的设置项；没选 / 读不出来时全都当作不支持。
    pub(crate) fn capabilities(&self) -> input_schemes::ShapeCapabilities {
        self.selected_leaf()
            .and_then(|leaf| leaf.scheme.as_ref().ok())
            .map(|scheme| scheme.capabilities)
            .unwrap_or_default()
    }

    /// 当前是不是分组方案（设置页显示「声笔方案」下拉）。
    pub(crate) fn has_sub_schemes(&self) -> bool {
        self.selected_entry().is_some_and(|entry| entry.grouped)
    }

    fn load() -> Self {
        let mut state = Self {
            entries: Vec::new(),
            names: Vec::new(),
            selected: None,
            sub_names: Vec::new(),
            sub_selected: None,
            options: ShapeOptions::default(),
            key_map_reference: 0,
            key_map_modifiers: 0,
            key_map_key: 0,
            banks: Vec::new(),
            z_auto_weight: String::new(),
            problems: String::new(),
        };
        state.refresh();
        state
    }

    /// 当前选中的叶子方案目录（还没「应用方案」时就是设置页里选的那份）。
    pub(crate) fn selected_dir(&self) -> Option<std::path::PathBuf> {
        self.selected_leaf().map(|leaf| leaf.dir.clone())
    }

    fn dir() -> Option<std::path::PathBuf> {
        input_schemes::shape_code_dir()
    }

    fn refresh(&mut self) {
        let Some(dir) = Self::dir() else {
            self.entries.clear();
            self.names.clear();
            self.selected = None;
            self.sub_names.clear();
            self.sub_selected = None;
            self.options = ShapeOptions::default();
            self.key_map_reference = 0;
            self.key_map_modifiers = 0;
            self.key_map_key = 0;
            self.z_auto_weight = self.options.z_auto_learn_weight.to_string();
            self.problems.clear();
            self.banks.clear();
            return;
        };
        self.entries = input_schemes::list_shapes(&dir);
        self.names = self.entries.iter().map(|entry| entry.label()).collect();
        let current = input_schemes::resolve_shape_current(&dir, &self.entries);
        self.selected = current
            .as_deref()
            .and_then(|id| self.entries.iter().position(|entry| entry.id == id))
            .or_else(|| (!self.entries.is_empty()).then_some(0));
        self.sub_names.clear();
        self.sub_selected = None;
        self.problems.clear();
        self.banks.clear();
        self.options = ShapeOptions::default();
        self.key_map_reference = 0;
        self.key_map_modifiers = 0;
        self.key_map_key = 0;

        let Some(selected) = self.selected else {
            self.z_auto_weight = self.options.z_auto_learn_weight.to_string();
            return;
        };
        let Some(entry) = self.entries.get(selected) else {
            self.z_auto_weight = self.options.z_auto_learn_weight.to_string();
            return;
        };
        let config_dir = entry.dir.clone();
        let grouped = entry.grouped;
        let leaf_id = input_schemes::resolve_shape_leaf_current(&config_dir, entry);
        let leaf_index = leaf_id.as_deref().and_then(|id| {
            entry
                .leaves
                .iter()
                .position(|leaf| leaf.id.eq_ignore_ascii_case(id))
        });
        if grouped {
            self.sub_names = entry.leaves.iter().map(|leaf| leaf.label()).collect();
            self.sub_selected = leaf_index.or_else(|| (!entry.leaves.is_empty()).then_some(0));
        }
        if let Some(leaf) = leaf_index.and_then(|index| entry.leaves.get(index)) {
            self.banks = input_schemes::shape_bank_files(&leaf.dir)
                .iter()
                .filter_map(|path| path.file_name().and_then(|name| name.to_str()))
                .map(str::to_owned)
                .collect();
            self.problems = leaf.problems();
        }
        self.options = input_schemes::read_shape_options(&config_dir);
        self.z_auto_weight = self.options.z_auto_learn_weight.to_string();
        let reference = input_schemes::read_shape_key_map_reference(&config_dir);
        self.key_map_reference = KeyMapReference::ALL
            .iter()
            .position(|item| *item == reference)
            .unwrap_or(0);
        let hotkey = input_schemes::read_shape_key_map_hotkey(&config_dir);
        self.key_map_modifiers = KeyMapModifiers::ALL
            .iter()
            .position(|item| *item == hotkey.modifiers)
            .unwrap_or(0);
        self.key_map_key = KeyMapKey::ALL
            .iter()
            .position(|item| *item == hotkey.key)
            .unwrap_or(0);
    }
}

pub(crate) struct InputPage {
    pub(crate) input_scheme: usize,
    pub(crate) use_jian_pin: bool,
    pub(crate) show_raw_input: bool,
    pub(crate) switch_shift_side: usize,
    pub(crate) fuzzy: Vec<bool>,
    pub(crate) mixture_input: bool,
    pub(crate) smart_space_between_english_words: bool,
    pub(crate) english_correction: usize,
    pub(crate) simp_trad: usize,
    pub(crate) full_half: usize,
    pub(crate) smart_symbols: bool,
    pub(crate) mapping: Vec<bool>,
    pub(crate) pairwise: Vec<bool>,
    pub(crate) half_wide_after_digit: bool,
    pub(crate) character_input_word: bool,
    pub(crate) smart_space_between_chinese_and_western: bool,
    pub(crate) status_tip: usize,
    pub(crate) caps_lock_backspace: bool,
    pub(crate) v_mode_seconds: bool,
    pub(crate) v_name_word: bool,
    pub(crate) dual: DualState,
    pub(crate) shape: ShapeState,
    pub(crate) notice: String,
}

impl InputPage {
    pub(crate) fn load() -> Self {
        let config = config::load();
        let input = &config.input;
        Self {
            input_scheme: InputScheme::ALL
                .iter()
                .position(|scheme| *scheme == input.input_schemes)
                .unwrap_or(0),
            use_jian_pin: input.use_jian_pin,
            show_raw_input: input.show_raw_input,
            switch_shift_side: SwitchShiftSide::ALL
                .iter()
                .position(|side| *side == input.switch_shift_side)
                .unwrap_or(SwitchShiftSide::ALL.len() - 1),
            fuzzy: bit_flags(input.mo_hu_yin_list, FUZZY_COUNT, |index| {
                MO_HU_YIN_BITS[index].0
            }),
            mixture_input: input.mixture_input,
            smart_space_between_english_words: input.smart_space_between_english_words,
            english_correction: EnglishCorrection::ALL
                .iter()
                .position(|mode| *mode == input.english_correction)
                .unwrap_or(0),
            simp_trad: SimpTrad::ALL
                .iter()
                .position(|mode| *mode == input.simp_trad_chinese_chars_toggle)
                .unwrap_or(0),
            full_half: PunctuationMode::ALL
                .iter()
                .position(|mode| *mode == input.punctuation_mode())
                .unwrap_or(0),
            smart_symbols: input.smart_symbols,
            mapping: bit_flags(input.punctuation_marks_mapping, MAPPING_COUNT, |index| {
                PUNCTUATION_MAPPING_BITS[index].0
            }),
            pairwise: bit_flags(
                input.punctuation_marks_pairwise_completion,
                PAIRWISE_COUNT,
                |index| PAIRWISE_COMPLETION_BITS[index].0,
            ),
            half_wide_after_digit: input.use_half_wide_punctuation_marks_after_digital,
            character_input_word: input.character_input_word,
            smart_space_between_chinese_and_western: input.smart_space_between_chinese_and_western,
            status_tip: StatusTipMode::ALL
                .iter()
                .position(|mode| *mode == input.show_status_change_tip)
                .unwrap_or(0),
            caps_lock_backspace: input.caps_lock_as_backspace,
            v_mode_seconds: input.v_mode_time_seconds,
            v_name_word: input.v_mode_name_word,
            dual: DualState::load(),
            shape: ShapeState::load(),
            notice: String::new(),
        }
    }

    /// 输入页所有下拉的初始值；页面第一次建出来后逐个同步。
    pub(crate) fn combo_seeds(&self) -> Vec<(&'static str, Option<usize>)> {
        vec![
            ("dual-scheme", self.dual.selected),
            ("aux-file", self.dual.auxiliary_selected),
            ("aux-mode", Some(self.dual.auxiliary_mode)),
            ("dual-key-map-mod", Some(self.dual.key_map_modifiers)),
            ("dual-key-map-key", Some(self.dual.key_map_key)),
            ("shape-scheme", self.shape.selected),
            ("shape-sub-scheme", self.shape.sub_selected),
            ("shape-key-map-mod", Some(self.shape.key_map_modifiers)),
            ("shape-key-map-key", Some(self.shape.key_map_key)),
        ]
    }

    pub(crate) fn set_input_scheme(&mut self, index: usize) {
        let Some(scheme) = InputScheme::ALL.get(index).copied() else {
            return;
        };
        if self.save_key("input_schemes", scheme.key()) {
            self.input_scheme = index;
        }
    }

    pub(crate) fn set_use_jian_pin(&mut self, value: bool) {
        self.use_jian_pin = save_bool("use_jian_pin", value, &mut self.notice);
    }

    pub(crate) fn set_mixture(&mut self, value: bool) {
        self.mixture_input = save_bool("mixture_input", value, &mut self.notice);
    }

    pub(crate) fn set_smart_space_between_english_words(&mut self, value: bool) {
        self.smart_space_between_english_words =
            save_bool("smart_space_between_english_words", value, &mut self.notice);
    }

    pub(crate) fn set_english_correction(&mut self, index: usize) {
        let Some(mode) = EnglishCorrection::ALL.get(index).copied() else {
            return;
        };
        if self.save_key("english_correction", mode.key()) {
            self.english_correction = index;
        }
    }

    pub(crate) fn set_switch_shift_side(&mut self, index: usize) {
        let Some(side) = SwitchShiftSide::ALL.get(index).copied() else {
            return;
        };
        if self.save_key("switch_shift_side", side.key()) {
            self.switch_shift_side = index;
        }
    }

    pub(crate) fn set_simp_trad(&mut self, index: usize) {
        let Some(mode) = SimpTrad::ALL.get(index).copied() else {
            return;
        };
        if self.save_key("simp_trad_chinese_chars_toggle", mode.key()) {
            self.simp_trad = index;
        }
    }

    pub(crate) fn set_full_half(&mut self, index: usize) {
        let Some(mode) = PunctuationMode::ALL.get(index).copied() else {
            return;
        };
        if self.save_key("chinese_western_punctuation_marks_toggle", mode.key()) {
            self.full_half = index;
        }
    }

    pub(crate) fn set_smart_symbols(&mut self, value: bool) {
        self.smart_symbols = save_bool("smart_symbols", value, &mut self.notice);
    }

    pub(crate) fn set_half_wide_after_digit(&mut self, value: bool) {
        self.half_wide_after_digit = save_bool(
            "use_half_wide_punctuation_marks_after_digital",
            value,
            &mut self.notice,
        );
    }

    pub(crate) fn set_character_input_word(&mut self, value: bool) {
        self.character_input_word = save_bool("character_input_word", value, &mut self.notice);
    }

    pub(crate) fn set_smart_space_between_chinese_and_western(&mut self, value: bool) {
        self.smart_space_between_chinese_and_western = save_bool(
            "smart_space_between_chinese_and_western",
            value,
            &mut self.notice,
        );
    }

    pub(crate) fn set_status_tip(&mut self, index: usize) {
        let Some(mode) = StatusTipMode::ALL.get(index).copied() else {
            return;
        };
        if self.save_key("show_status_change_tip", mode.key()) {
            self.status_tip = index;
        }
    }

    pub(crate) fn set_caps_lock_backspace(&mut self, value: bool) {
        self.caps_lock_backspace = save_bool("caps_lock_as_backspace", value, &mut self.notice);
    }

    pub(crate) fn set_v_mode_seconds(&mut self, value: bool) {
        self.v_mode_seconds = save_bool("v_mode_time_seconds", value, &mut self.notice);
    }

    pub(crate) fn set_v_name_word(&mut self, value: bool) {
        self.v_name_word = save_bool("v_mode_name_word", value, &mut self.notice);
    }

    pub(crate) fn set_fuzzy(&mut self, index: usize, value: bool) {
        if index >= self.fuzzy.len() {
            return;
        }
        let mut flags = self.fuzzy.clone();
        flags[index] = value;
        let bits = bits_of(&flags, |i| MO_HU_YIN_BITS[i].0);
        if self.save_value("mo_hu_yin_list", i64::from(bits)) {
            self.fuzzy = flags;
        }
    }

    pub(crate) fn set_mapping(&mut self, index: usize, value: bool) {
        if index >= self.mapping.len() {
            return;
        }
        let mut flags = self.mapping.clone();
        flags[index] = value;
        let bits = bits_of(&flags, |i| PUNCTUATION_MAPPING_BITS[i].0);
        if self.save_value("punctuation_marks_mapping", i64::from(bits)) {
            self.mapping = flags;
        }
    }

    pub(crate) fn set_pairwise(&mut self, index: usize, value: bool) {
        if index >= self.pairwise.len() {
            return;
        }
        let mut flags = self.pairwise.clone();
        flags[index] = value;
        let bits = bits_of(&flags, |i| PAIRWISE_COMPLETION_BITS[i].0);
        if self.save_value("punctuation_marks_pairwise_completion", i64::from(bits)) {
            self.pairwise = flags;
        }
    }

    pub(crate) fn open_smart_symbols(&mut self) {
        let path = config::path()
            .parent()
            .map(|dir| dir.to_path_buf())
            .unwrap_or_default()
            .join(cloudime_platform::smart_symbol::SMART_SYMBOL_FILE);
        if !path.exists()
            && let Err(error) = std::fs::write(
                &path,
                cloudime_platform::smart_symbol::SMART_SYMBOL_TEMPLATE,
            )
        {
            log::warn(format!("写 {} 失败：{error}", path.display()));
        }
        shell::open_document(&path);
        self.notice = "已打开智能符号配置。".to_owned();
    }

    pub(crate) fn refresh_dual(&mut self) {
        self.dual.refresh();
        self.notice = "已重新扫描双键拼音方案目录。".to_owned();
    }

    pub(crate) fn select_dual(&mut self, index: usize) {
        self.dual.select(index);
        self.notice = "已记下双键拼音方案；点「应用方案」生效。".to_owned();
    }

    pub(crate) fn apply_dual(&mut self) {
        self.dual.refresh();
        self.reload_scheme_for_server("已应用双键拼音方案；");
        match crate::server::restart() {
            Ok(()) => self.notice = "已应用：正在重启输入法服务（顺带重新装配词库）。".to_owned(),
            Err(message) => self.notice = format!("已写入配置，但重启输入法服务失败：{message}"),
        }
    }

    pub(crate) fn open_dual_dir(&mut self) {
        let Some(dir) = DualState::dir() else {
            self.notice = "找不到安装目录。".to_owned();
            return;
        };
        if let Err(error) = input_schemes::ensure_sample(&dir) {
            log::warn(format!("写双键拼音样例失败：{error}"));
        }
        shell::open_with_explorer(&dir.to_string_lossy());
    }

    pub(crate) fn set_raw_input(&mut self, value: bool) {
        self.show_raw_input = save_bool("show_raw_input", value, &mut self.notice);
    }

    pub(crate) fn set_dual_mixture(&mut self, value: bool) {
        let Some(dir) = DualState::dir() else {
            self.notice = "找不到安装目录，改不了。".to_owned();
            return;
        };
        match input_schemes::set_mixture_input(&dir, value) {
            Ok(()) => {
                self.dual.mixture = value;
                self.reload_scheme_for_server(if value {
                    "已打开双键拼音的中英文混合输入；"
                } else {
                    "已关闭双键拼音的中英文混合输入；"
                });
            }
            Err(error) => self.notice = format!("写 use_input_scheme.cfg 失败：{error}"),
        }
    }

    pub(crate) fn set_auxiliary_using(&mut self, value: bool) {
        let Some(index) = self.dual.selected else {
            self.notice = "还没有正在使用的方案，先点「刷新方案」。".to_owned();
            return;
        };
        let Some(entry) = self.dual.entries.get(index) else {
            return;
        };
        if let Err(error) = input_schemes::set_using_auxiliary_codes(&entry.path, value) {
            self.notice = format!("写方案文件失败：{error}");
            return;
        }
        self.dual.refresh();
        let mut prefix = if value {
            "已打开辅助码；".to_owned()
        } else {
            "已关闭辅助码；".to_owned()
        };
        if value
            && self.dual.auxiliary_selected.is_none()
            && let Some(name) = self.dual.auxiliary_files.first().cloned()
            && let Some(dir) = DualState::dir()
            && input_schemes::set_auxiliary(&dir, Some(&name)).is_ok()
        {
            self.dual.auxiliary_selected = Some(0);
            prefix.push_str(&format!("（已自动选「{name}」）"));
        }
        self.reload_scheme_for_server(&prefix);
    }

    pub(crate) fn select_auxiliary(&mut self, index: usize) {
        let Some(name) = self.dual.auxiliary_files.get(index).cloned() else {
            return;
        };
        let Some(dir) = DualState::dir() else {
            self.notice = "找不到安装目录，换不了辅助码方案。".to_owned();
            return;
        };
        match input_schemes::set_auxiliary(&dir, Some(&name)) {
            Ok(()) => {
                self.dual.auxiliary_selected = Some(index);
                self.reload_scheme_for_server(&format!("辅助码方案已记下「{name}」；"));
            }
            Err(error) => self.notice = format!("写 use_input_scheme.cfg 失败：{error}"),
        }
    }

    pub(crate) fn select_auxiliary_mode(&mut self, index: usize) {
        let Some(mode) = MODES.get(index).copied() else {
            return;
        };
        let Some(dir) = DualState::dir() else {
            self.notice = "找不到安装目录，换不了辅助码匹配方式。".to_owned();
            return;
        };
        match input_schemes::set_auxiliary_mode(&dir, mode) {
            Ok(()) => {
                self.dual.auxiliary_mode = index;
                let label = input_schemes::mode_label(mode);
                self.reload_scheme_for_server(&format!("辅助码匹配方式已记下「{label}」；"));
            }
            Err(error) => self.notice = format!("写 use_input_scheme.cfg 失败：{error}"),
        }
    }

    pub(crate) fn set_candidate_auxiliary(&mut self, value: bool) {
        let Some(dir) = DualState::dir() else {
            self.notice = "找不到安装目录，改不了。".to_owned();
            return;
        };
        match input_schemes::set_candidate_auxiliary(&dir, value) {
            Ok(()) => {
                self.dual.candidate_auxiliary = value;
                self.reload_scheme_for_server(if value {
                    "已打开「在候选项显示辅助码」；"
                } else {
                    "已关闭「在候选项显示辅助码」；"
                });
            }
            Err(error) => self.notice = format!("写 use_input_scheme.cfg 失败：{error}"),
        }
    }

    pub(crate) fn set_dual_key_map_reference(&mut self, index: usize) {
        let Some(mode) = KeyMapReference::ALL.get(index).copied() else {
            return;
        };
        let Some(dir) = DualState::dir() else {
            self.notice = "找不到安装目录，改不了。".to_owned();
            return;
        };
        match input_schemes::set_key_map_reference(&dir, mode) {
            Ok(()) => {
                self.dual.key_map_reference = index;
                self.reload_scheme_for_server(&format!("键位映射参考：{}；", mode.label()));
            }
            Err(error) => self.notice = format!("写 use_input_scheme.cfg 失败：{error}"),
        }
    }

    pub(crate) fn set_dual_key_map_modifiers(&mut self, index: usize) {
        self.dual.key_map_modifiers = index;
        self.save_dual_hotkey();
    }

    pub(crate) fn set_dual_key_map_key(&mut self, index: usize) {
        self.dual.key_map_key = index;
        self.save_dual_hotkey();
    }

    fn save_dual_hotkey(&mut self) {
        let Some(modifiers) = KeyMapModifiers::ALL
            .get(self.dual.key_map_modifiers)
            .copied()
        else {
            return;
        };
        let Some(key) = KeyMapKey::ALL.get(self.dual.key_map_key).copied() else {
            return;
        };
        let Some(dir) = DualState::dir() else {
            self.notice = "找不到安装目录，改不了。".to_owned();
            return;
        };
        let hotkey = KeyMapHotkey { modifiers, key };
        match input_schemes::set_key_map_hotkey(&dir, hotkey) {
            Ok(()) => {
                self.reload_scheme_for_server(&format!("键位映射参考组合键：{}；", hotkey.value()))
            }
            Err(error) => self.notice = format!("写 use_input_scheme.cfg 失败：{error}"),
        }
    }

    pub(crate) fn refresh_shape(&mut self) {
        self.shape.refresh();
        self.notice = "已重新扫描形码方案目录。".to_owned();
    }

    pub(crate) fn select_shape(&mut self, index: usize) {
        let Some(entry) = self.shape.entries.get(index) else {
            return;
        };
        let (id, label) = (entry.id.clone(), entry.label());
        let Some(dir) = ShapeState::dir() else {
            self.notice = "找不到安装目录，换不了形码方案。".to_owned();
            return;
        };
        match input_schemes::set_shape_current(&dir, &id) {
            Ok(()) => {
                self.shape.refresh();
                self.notice = format!("形码方案已记下「{label}」；点「应用方案」生效。");
            }
            Err(error) => self.notice = format!("写 use_input_scheme.cfg 失败：{error}"),
        }
    }

    /// 选分组方案（声笔输入）下的子方案：写 `shengbi/config.toml` 的 `scheme`，写好后自动应用方案。
    pub(crate) fn select_shape_sub(&mut self, index: usize) {
        let Some(entry) = self.shape.selected_entry() else {
            self.notice = "还没有选中的形码方案。".to_owned();
            return;
        };
        let Some(leaf) = entry.leaves.get(index) else {
            return;
        };
        let (dir, id) = (entry.dir.clone(), leaf.id.clone());
        match input_schemes::set_shape_leaf_current(&dir, &id) {
            Ok(()) => self.apply_shape(),
            Err(error) => self.notice = format!("写 config.toml 失败：{error}"),
        }
    }

    pub(crate) fn apply_shape(&mut self) {
        self.shape.refresh();
        self.reload_scheme_for_server("已应用形码方案；");
    }

    pub(crate) fn open_shape_dir(&mut self) {
        let Some(dir) = ShapeState::dir() else {
            self.notice = "找不到安装目录。".to_owned();
            return;
        };
        if let Err(error) = std::fs::create_dir_all(&dir) {
            log::warn(format!("建形码方案目录失败：{error}"));
        }
        shell::open_with_explorer(&dir.to_string_lossy());
    }

    /// 导入形码词库：每行「编码 + 制表符 + 文字 + 制表符 + 权重」，放进当前方案的 `banks\`。
    /// 跟拼音词库分开：导入的只给当前这个形码方案用。
    pub(crate) fn import_shape_banks(&mut self, sources: &[std::path::PathBuf]) -> String {
        let Some(scheme_dir) = self.shape.selected_dir() else {
            return "还没有可用的形码方案，导入不了。".to_owned();
        };
        let banks = input_schemes::shape_banks_dir(&scheme_dir);
        if let Err(error) = std::fs::create_dir_all(&banks) {
            return format!("建方案词库目录失败：{error}");
        }
        let mut lines = Vec::new();
        let mut succeeded = 0usize;
        for source in sources {
            let name = source
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            match std::fs::read_to_string(source) {
                Ok(text) => {
                    let valid = text
                        .lines()
                        .filter(|line| {
                            let line = line.trim();
                            !line.is_empty()
                                && !line.starts_with('#')
                                && line.matches('\t').count() >= 1
                        })
                        .count();
                    if valid == 0 {
                        lines.push(format!(
                            "{name} 里没有「编码 + 制表符 + 文字」的行，已跳过。"
                        ));
                        continue;
                    }
                    match std::fs::copy(source, banks.join(name)) {
                        Ok(_) => {
                            succeeded += 1;
                            lines.push(format!("已导入「{name}」，{valid} 行。"));
                        }
                        Err(error) => lines.push(format!("{name} 复制失败：{error}")),
                    }
                }
                Err(error) => lines.push(format!("{name} 读不出来：{error}")),
            }
        }
        self.shape.refresh();
        self.reload_scheme_for_server("形码词库已更新；");
        let mut summary = format!(
            "形码词库导入：成功 {succeeded} 个，失败 {} 个。",
            sources.len() - succeeded
        );
        if !lines.is_empty() {
            summary.push('\n');
            summary.push_str(&lines.join("\n"));
        }
        summary
    }

    /// 移除当前方案的一个导入词库（挪进 `banks\removed\`，不真删）。
    pub(crate) fn remove_shape_bank(&mut self, index: usize) -> String {
        let Some(scheme_dir) = self.shape.selected_dir() else {
            return "还没有可用的形码方案。".to_owned();
        };
        let Some(name) = self.shape.banks.get(index).cloned() else {
            return "找不到这个词库。".to_owned();
        };
        let banks = input_schemes::shape_banks_dir(&scheme_dir);
        let removed = banks.join("removed");
        if let Err(error) = std::fs::create_dir_all(&removed) {
            return format!("建 removed 目录失败：{error}");
        }
        match std::fs::rename(banks.join(&name), removed.join(&name)) {
            Ok(()) => {
                self.shape.refresh();
                self.reload_scheme_for_server("形码词库已更新；");
                format!("已移除「{name}」，挪进了 banks\\removed\\。")
            }
            Err(error) => format!("移除「{name}」失败：{error}"),
        }
    }

    pub(crate) fn set_shape_option(&mut self, key: &'static str, value: bool, label: &str) {
        let Some(dir) = self.shape.config_dir() else {
            self.notice = "找不到安装目录，改不了。".to_owned();
            return;
        };
        match input_schemes::set_shape_option(&dir, key, value) {
            Ok(()) => {
                self.shape.options = input_schemes::read_shape_options(&dir);
                let state = if value { "打开" } else { "关闭" };
                self.reload_scheme_for_server(&format!("已{state}「{label}」；"));
            }
            Err(error) => self.notice = format!("写 config.toml 失败：{error}"),
        }
    }

    /// 切换仓颉模式：写方案目录 `config.toml` 的 `mode`（`standard` / `quick`），Server 热加载重读码表。
    pub(crate) fn set_shape_cangjie_mode(&mut self, quick: bool) {
        let Some(dir) = self.shape.config_dir() else {
            self.notice = "找不到安装目录，改不了。".to_owned();
            return;
        };
        match input_schemes::set_shape_cangjie_mode(&dir, quick) {
            Ok(()) => {
                self.shape.options = input_schemes::read_shape_options(&dir);
                let label = if quick {
                    "速成仓颉"
                } else {
                    "标准仓颉"
                };
                self.reload_scheme_for_server(&format!("已切换为「{label}」；"));
            }
            Err(error) => self.notice = format!("写 config.toml 失败：{error}"),
        }
    }

    pub(crate) fn set_shape_z_auto_weight(&mut self, text: String) {
        self.shape.z_auto_weight = text.clone();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let Ok(weight) = trimmed.parse::<u32>() else {
            return;
        };
        let Some(dir) = self.shape.config_dir() else {
            self.notice = "找不到安装目录，改不了。".to_owned();
            return;
        };
        match input_schemes::set_z_auto_learn_weight(&dir, weight) {
            Ok(()) => {
                self.shape.options = input_schemes::read_shape_options(&dir);
                self.reload_scheme_for_server("已更新 Z 模式自动造词权重；");
            }
            Err(error) => self.notice = format!("写 config.toml 失败：{error}"),
        }
    }

    pub(crate) fn set_shape_key_map_reference(&mut self, index: usize) {
        let Some(mode) = KeyMapReference::ALL.get(index).copied() else {
            return;
        };
        let Some(dir) = self.shape.config_dir() else {
            self.notice = "找不到安装目录，改不了。".to_owned();
            return;
        };
        match input_schemes::set_shape_key_map_reference(&dir, mode) {
            Ok(()) => {
                self.shape.key_map_reference = index;
                self.reload_scheme_for_server(&format!("键位映射参考：{}；", mode.label()));
            }
            Err(error) => self.notice = format!("写 config.toml 失败：{error}"),
        }
    }

    pub(crate) fn set_shape_key_map_modifiers(&mut self, index: usize) {
        self.shape.key_map_modifiers = index;
        self.save_shape_hotkey();
    }

    pub(crate) fn set_shape_key_map_key(&mut self, index: usize) {
        self.shape.key_map_key = index;
        self.save_shape_hotkey();
    }

    fn save_shape_hotkey(&mut self) {
        let Some(modifiers) = KeyMapModifiers::ALL
            .get(self.shape.key_map_modifiers)
            .copied()
        else {
            return;
        };
        let Some(key) = KeyMapKey::ALL.get(self.shape.key_map_key).copied() else {
            return;
        };
        let Some(dir) = self.shape.config_dir() else {
            self.notice = "找不到安装目录，改不了。".to_owned();
            return;
        };
        let hotkey = KeyMapHotkey { modifiers, key };
        match input_schemes::set_shape_key_map_hotkey(&dir, hotkey) {
            Ok(()) => {
                self.reload_scheme_for_server(&format!("键位映射参考组合键：{}；", hotkey.value()))
            }
            Err(error) => self.notice = format!("写 config.toml 失败：{error}"),
        }
    }

    /// 方案文件改完：把 `[input] input_schemes` 原样再写一次，触发 Server 热加载。
    fn reload_scheme_for_server(&mut self, prefix: &str) {
        let scheme = InputScheme::ALL[self.input_scheme.min(InputScheme::ALL.len() - 1)];
        match config::set_value("input", "input_schemes", scheme.key()) {
            Ok(()) => self.notice = format!("{prefix}输入法服务会重读方案文件。"),
            Err(error) => self.notice = error,
        }
    }

    fn save_key(&mut self, key: &str, value: &str) -> bool {
        match config::set_value("input", key, value.to_owned()) {
            Ok(()) => {
                self.notice = "".to_owned();
                true
            }
            Err(error) => {
                self.notice = error;
                false
            }
        }
    }

    fn save_value(&mut self, key: &str, value: i64) -> bool {
        match config::set_value("input", key, value) {
            Ok(()) => {
                self.notice = "".to_owned();
                true
            }
            Err(error) => {
                self.notice = error;
                false
            }
        }
    }
}

fn bit_flags(bits: u32, count: usize, bit: impl Fn(usize) -> u32) -> Vec<bool> {
    (0..count).map(|index| bits & bit(index) != 0).collect()
}

fn bits_of(flags: &[bool], bit: impl Fn(usize) -> u32) -> u32 {
    flags
        .iter()
        .enumerate()
        .filter(|(_, on)| **on)
        .fold(0u32, |bits, (index, _)| bits | bit(index))
}

fn save_bool(key: &str, value: bool, notice: &mut String) -> bool {
    match config::set_value("input", key, value) {
        Ok(()) => {
            *notice = "".to_owned();
            value
        }
        Err(error) => {
            *notice = error;
            !value
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_and_flags_roundtrip() {
        let bit = |index: usize| 1u32 << index;
        let flags = vec![true, false, true, true];
        let bits = bits_of(&flags, bit);
        assert_eq!(bits, 0b1101);
        assert_eq!(bit_flags(bits, 4, bit), flags);
    }

    #[test]
    fn counts_match_the_bit_tables() {
        assert_eq!(FUZZY_COUNT, 12);
        assert_eq!(MAPPING_COUNT, 5);
        assert_eq!(PAIRWISE_COUNT, 10);
    }
}
