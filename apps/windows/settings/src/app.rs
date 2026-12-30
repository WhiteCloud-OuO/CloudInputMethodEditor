//! 设置页外壳：顶部导航、页面切换、窗口几何记忆，以及各页的事件路由。
//!
//! 页面本体在 `app.json` + `pages/*.json`；这里只维护当前页状态与事件，
//! 配置 / 词库等数据读写放在 `bank` 这类小模块里。逐页迁移会把占位页换成真实表单。

use std::collections::HashSet;

use cloud_ui::{
    AppEvent, AppLayout, Application, Context, LayoutEvent, MessageDialog, TextInputDialog, View,
};
use cloud_ui_render::Document;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;

use crate::bank::{self, BankRow};
use crate::candidate::CandidatePage;
use crate::config;
use crate::debug::DebugPage;
use crate::file_dialog::{OpenFile, Outcome};
use crate::geometry::Geometry;
use crate::input::InputPage;
use crate::log;
use crate::phrase::{PhraseForm, PhrasePage};
use crate::scripts::{PAGE_SIZE as SCRIPT_PAGE_SIZE, ScriptsPage};
use crate::theme::{ThemePage, preview_images};
use crate::translate::TranslatePage;

/// 与 `app.json` 的 8 个可滚动页面、按钮滑轨项目数一致。
const PAGE_COUNT: usize = 8;

/// 「词库」页在导航里的下标：切到它时重新读一遍自造词库。
const DICTIONARY_PAGE: usize = 2;

/// 页面布局的固定占高（点）：与 `app.json` 里的 page padding / 导航高度 / 列间距保持一致。
const PAGE_PADDING: f32 = 16.0;
const RAIL_HEIGHT: f32 = 40.0;
const COLUMN_GAP: f32 = 12.0;

/// 一次打开中的短语编辑辅助窗口。
struct PhraseEditorSession {
    window: cloud_ui::WindowId,
    result: std::sync::Arc<std::sync::Mutex<Option<PhraseForm>>>,
    editing: Option<usize>,
}

/// 短语编辑窗口关掉后，设置页遮罩的淡出（0.35 → 0，220ms）。
struct MaskFade {
    started: std::time::Instant,
    from: f32,
    to: f32,
}

pub(crate) struct SettingsApp {
    layout: AppLayout,
    page: usize,
    pointer: Option<(f32, f32)>,
    /// `[word_bank] rare_items`。
    rare_items: bool,
    /// 词库页的第三方词库列表。
    word_banks: Vec<BankRow>,
    /// 词库页「用户自造词」：全部自造词（翻页在界面里做）。
    user_words: Vec<bank::UserWordRow>,
    user_page: usize,
    /// 每行权重输入框正在编辑的文本（按页内下标），点「保存」时用。
    user_weight_edits: std::collections::HashMap<usize, String>,
    user_word_notice: String,
    /// 翻译页状态。
    translate: TranslatePage,
    /// 翻译页下拉是否已经把配置里的选中项同步到控件。
    translate_combo_seeded: bool,
    /// 调试页状态。
    debug: DebugPage,
    /// 短语页状态。
    phrase: PhrasePage,
    /// 短语编辑辅助窗口。
    phrase_editor: Option<PhraseEditorSession>,
    /// 「下载其他词典」辅助窗口。
    glossary_download: Option<crate::glossary_download::Session>,
    /// 「在线脚本」辅助窗口。
    scripts_online: Option<crate::scripts_online::Session>,
    /// 「管理在线配置」辅助窗口。
    online_config: Option<crate::online_config::Session>,
    /// 编辑侧遮罩的淡出。
    aux_mask_fade: Option<MaskFade>,
    /// 候选页状态。
    candidate: CandidatePage,
    /// 候选页下拉是否已经把配置里的选中项同步到控件。
    candidate_combo_seeded: bool,
    /// 输入页状态。
    input: InputPage,
    /// 输入页已经同步过的下拉（方案面板按需出现，逐个记录）。
    input_seeded: HashSet<&'static str>,
    /// 主题页状态。
    theme: ThemePage,
    /// 主题页下拉是否已经把配置里的选中项同步到控件。
    theme_combo_seeded: bool,
    /// 脚本页状态。
    scripts: ScriptsPage,
    /// 最近一次操作的结果，显示在对应页底部。
    status: String,
    /// 最近一帧的正常窗口几何；关闭时写盘（最大化 / 最小化期间不更新）。
    last_geometry: Option<Geometry>,
}

impl SettingsApp {
    pub(crate) fn new(mut layout: AppLayout) -> Self {
        crate::icons::register(&mut layout);
        if let Err(error) = cloudime_platform::Config::write_template_if_missing(&config::path()) {
            log::warn(format!("初始化 config.toml 失败：{error}"));
        }
        let rare_items = config::load().word_bank.rare_items;
        let word_banks = bank::rows(&bank::bank());
        let user_words = bank::user_word_rows();
        let translate = TranslatePage::load();
        let debug = DebugPage::load();
        let phrase = PhrasePage::load();
        let candidate = CandidatePage::load();
        let input = InputPage::load();
        let theme = ThemePage::load();
        let scripts = ScriptsPage::load();
        Self {
            layout,
            page: 0,
            pointer: None,
            rare_items,
            word_banks,
            user_words,
            user_page: 0,
            user_weight_edits: std::collections::HashMap::new(),
            user_word_notice: String::new(),
            translate,
            translate_combo_seeded: false,
            debug,
            phrase,
            phrase_editor: None,
            glossary_download: None,
            scripts_online: None,
            online_config: None,
            aux_mask_fade: None,
            candidate,
            candidate_combo_seeded: false,
            input,
            input_seeded: HashSet::new(),
            theme,
            theme_combo_seeded: false,
            scripts,
            status: String::new(),
            last_geometry: None,
        }
    }

    /// 布局校验测试用。
    #[cfg(test)]
    pub(crate) fn layout_for_test(&self) -> &AppLayout {
        &self.layout
    }

    /// 布局校验测试用。
    #[cfg(test)]
    pub(crate) fn data_for_test(&self, page_height: f32) -> serde_json::Value {
        self.data(page_height)
    }

    fn data(&self, page_height: f32) -> serde_json::Value {
        let mut visible = [false; PAGE_COUNT];
        visible[self.page.min(PAGE_COUNT - 1)] = true;
        let full_pinyin = self.input.input_scheme == 0;
        let shape_caps = self.input.shape.capabilities();
        let user_total = self.user_words.len();
        let user_pages = user_total.div_ceil(bank::USER_WORD_PAGE_SIZE).max(1);
        let user_page = self.user_page.min(user_pages.saturating_sub(1));
        let user_word_rows: Vec<serde_json::Value> = self
            .user_words
            .iter()
            .enumerate()
            .skip(user_page * bank::USER_WORD_PAGE_SIZE)
            .take(bank::USER_WORD_PAGE_SIZE)
            .map(|(index, row)| {
                let local = index - user_page * bank::USER_WORD_PAGE_SIZE;
                // 用户正在输入的新权重优先，否则用词库里的当前权重。
                let weight = self
                    .user_weight_edits
                    .get(&local)
                    .cloned()
                    .unwrap_or_else(|| format!("{:.0}", row.weight));
                serde_json::json!({
                    "text": row.text,
                    "pinyin": row.pinyin,
                    "language": row.language,
                    "weight": weight,
                })
            })
            .collect();
        let word_banks: Vec<serde_json::Value> = self
            .word_banks
            .iter()
            .map(|row| {
                serde_json::json!({
                    "title": row.title,
                    "detail": row.detail,
                })
            })
            .collect();
        let phrase_rows: Vec<serde_json::Value> = self
            .phrase
            .rows()
            .iter()
            .map(|row| {
                serde_json::json!({
                    "content": row.content,
                    "title": row.title,
                    "code": row.code,
                    "position": row.position,
                })
            })
            .collect();
        let program_rows: Vec<serde_json::Value> = self
            .candidate
            .programs
            .iter()
            .map(|program| {
                let enabled = !self
                    .candidate
                    .program_disabled
                    .iter()
                    .any(|disabled| disabled.eq_ignore_ascii_case(program));
                serde_json::json!({ "name": program, "enabled": enabled })
            })
            .collect();
        let in_process_rows: Vec<serde_json::Value> = self
            .candidate
            .in_process_programs
            .iter()
            .map(|program| {
                let enabled = !self
                    .candidate
                    .in_process_disabled
                    .iter()
                    .any(|disabled| disabled.eq_ignore_ascii_case(program));
                serde_json::json!({ "name": program, "enabled": enabled })
            })
            .collect();
        let candidate_family: Vec<&str> = self
            .candidate
            .fonts
            .iter()
            .map(|font| font.family.as_str())
            .collect();
        let candidate_size: Vec<u32> = self.candidate.fonts.iter().map(|font| font.size).collect();
        let script_rows: Vec<serde_json::Value> = self
            .scripts
            .page_rows()
            .iter()
            .map(|script| {
                serde_json::json!({
                    "name": script.name,
                    "description": script.description,
                    "enabled": script.enabled,
                })
            })
            .collect();
        serde_json::json!({
            "page_visible": visible,
            "page_height": page_height,
            "rare_items": self.rare_items,
            "user_word_rows": user_word_rows,
            "user_word_has_rows": user_total > 0,
            "user_word_empty": user_total == 0,
            "user_word_pages": user_pages,
            "user_word_page_value": user_page + 1,
            "user_word_more_pages": user_pages > 1,
            "user_word_page": format!(
                "第 {} / {} 页 · 共 {} 条",
                user_page + 1,
                user_pages,
                user_total
            ),
            "user_word_notice": self.user_word_notice,
            "word_banks": word_banks,
            "word_bank_has_rows": !self.word_banks.is_empty(),
            "word_bank_empty": self.word_banks.is_empty(),
            "dictionary_status": self.status,
            "translate_enabled": self.translate.enabled,
            "translate_need_times": self.translate.need_times,
            "translate_need_times_text": self.translate.need_times.to_string(),
            "translate_dictionary_names": self.translate.names,
            "translate_dictionary_missing": self.translate.missing(),
            "translate_dictionary_has_items": !self.translate.missing(),
            "translate_notice": self.translate.notice,
            "auto_disable": self.debug.auto_disable,
            "show_bar": self.debug.show_bar,
            "auto_hide_bar": self.debug.auto_hide_bar,
            "verbose_log": self.debug.verbose_log,
            "learning": self.debug.learning,
            "record_vocabulary": self.debug.record_vocabulary,
            "input_log": self.debug.input_log,
            "debug_usage_rows": self.debug.usage_rows,
            "debug_since": self.debug.since,
            "debug_vocabulary": self.debug.vocabulary,
            "debug_data_text": self.debug.data_text,
            "use_default_phrases": self.phrase.use_default_phrases,
            "phrase_query": self.phrase.query,
            "phrase_rows": phrase_rows,
            "phrase_page_label": self.phrase.page_label(),
            "phrase_pages": self.phrase.page_count(),
            "phrase_page_value": self.phrase.current_page() + 1,
            "phrase_more_pages": self.phrase.page_count() > 1,
            "phrase_status": self.phrase.status,
            "candidate_arr_v": self.candidate.arrangement == 0,
            "candidate_arr_h": self.candidate.arrangement == 1,
            "candidate_local_model_off": self.candidate.local_model == 0,
            "candidate_local_model_basic": self.candidate.local_model == 1,
            "candidate_local_model_enhanced": self.candidate.local_model == 2,
            "candidate_local_model_hybrid": self.candidate.local_model == 3,
            "candidate_zhiyi_tier_smooth": self.candidate.zhiyi_tier == 0,
            "candidate_zhiyi_tier_balanced": self.candidate.zhiyi_tier == 1,
            "candidate_zhiyi_tier_precise": self.candidate.zhiyi_tier == 2,
            "candidate_zhiyi_enabled": self.candidate.local_model >= 2,
            "candidate_zhiyi_thread_2": self.candidate.zhiyi_threads == 2,
            "candidate_zhiyi_thread_4": self.candidate.zhiyi_threads == 4,
            "candidate_zhiyi_thread_8": self.candidate.zhiyi_threads == 8,
            "candidate_zhiyi_thread_16": self.candidate.zhiyi_threads == 16,
            "candidate_mouse_word_off": self.candidate.mouse_word == 0,
            "candidate_mouse_word_more": self.candidate.mouse_word == 1,
            "candidate_mouse_word_always": self.candidate.mouse_word == 2,
            "candidate_preedit_both": self.candidate.preedit == 0,
            "candidate_preedit_inline": self.candidate.preedit == 1,
            "candidate_preedit_window": self.candidate.preedit == 2,
            "candidate_correction_display": self.candidate.correction_display,
            "candidate_size_transition": self.candidate.size_transition,
            "candidate_auto_reverse": self.candidate.auto_reverse,
            "candidate_compact": self.candidate.compact,
            "candidate_count": self.candidate.count,
            "candidate_count_text": self.candidate.count.to_string(),
            "candidate_association": self.candidate.association,
            "candidate_association_text": self.candidate.association.to_string(),
            "candidate_sentence_delay": self.candidate.sentence_delay,
            "candidate_sentence_delay_text": self.candidate.sentence_delay_text(),
            "candidate_min_width": self.candidate.min_width,
            "candidate_item_max_width": self.candidate.item_max_width,
            "candidate_show_more": self.candidate.show_more,
            "candidate_full_pinyin": full_pinyin,
            "candidate_full_pinyin_accessibility": if full_pinyin {
                "full"
            } else {
                "disabled"
            },
            "candidate_font_family": candidate_family,
            "candidate_font_size": candidate_size,
            "candidate_symbol_font": self.candidate.symbol_font,
            "candidate_japanese_font": self.candidate.japanese_font,
            "candidate_program_rows": program_rows,
            "candidate_program_query": self.candidate.program_query,
            "candidate_in_process": self.candidate.in_process,
            "candidate_in_process_rows": in_process_rows,
            "candidate_in_process_query": self.candidate.in_process_query,
            "candidate_model_warning": self.candidate.model_warning,
            "candidate_model_warning_visible": !self.candidate.model_warning.is_empty(),
            "candidate_notice": self.candidate.notice,
            "input_scheme_full": self.input.input_scheme == 0,
            "input_scheme_dual": self.input.input_scheme == 1,
            "input_scheme_shape": self.input.input_scheme == 2,
            "input_scheme_options": [
                self.input.input_scheme == 0,
                self.input.input_scheme == 1,
                self.input.input_scheme == 2,
            ],
            "input_use_jian_pin": self.input.use_jian_pin,
            "input_show_raw_input": self.input.show_raw_input,
            "input_shift_side_options": [
                self.input.switch_shift_side == 0,
                self.input.switch_shift_side == 1,
                self.input.switch_shift_side == 2,
            ],
            "input_fuzzy": self.input.fuzzy,
            "input_mixture": self.input.mixture_input,
            "input_smart_english_space": self.input.smart_space_between_english_words,
            "input_english_correction": [
                self.input.english_correction == 0,
                self.input.english_correction == 1,
                self.input.english_correction == 2,
            ],
            "input_simp_trad": [self.input.simp_trad == 0, self.input.simp_trad == 1],
            "input_full_half_options": [
                self.input.full_half == 0,
                self.input.full_half == 1,
                self.input.full_half == 2,
            ],
            "input_smart_symbols": self.input.smart_symbols,
            "input_mapping": self.input.mapping,
            "input_pairwise": self.input.pairwise,
            "input_half_wide_after_digit": self.input.half_wide_after_digit,
            "input_character_input_word": self.input.character_input_word,
            "input_smart_chinese_western_space": self
                .input
                .smart_space_between_chinese_and_western,
            "input_status_tip": [
                self.input.status_tip == 0,
                self.input.status_tip == 1,
                self.input.status_tip == 2,
            ],
            "input_caps_lock_backspace": self.input.caps_lock_backspace,
            "input_v_mode_seconds": self.input.v_mode_seconds,
            "input_v_name_word": self.input.v_name_word,
            "input_notice": self.input.notice,
            "dual_names": self.input.dual.names,
            "dual_missing": self.input.dual.names.is_empty(),
            "dual_has_items": !self.input.dual.names.is_empty(),
            "dual_problems": self.input.dual.problems,
            "dual_problems_visible": !self.input.dual.problems.is_empty(),
            "dual_mixture": self.input.dual.mixture,
            "dual_using_auxiliary": self.input.dual.using_auxiliary,
            "dual_candidate_auxiliary": self.input.dual.candidate_auxiliary,
            "dual_key_map_options": [
                self.input.dual.key_map_reference == 0,
                self.input.dual.key_map_reference == 1,
                self.input.dual.key_map_reference == 2,
            ],
            "aux_names": self.input.dual.auxiliary_files,
            "aux_missing": self.input.dual.auxiliary_files.is_empty(),
            "aux_has_items": !self.input.dual.auxiliary_files.is_empty(),
            "aux_mode_names": cloudime_platform::input_schemes::MODES
                .iter()
                .map(|mode| cloudime_platform::input_schemes::mode_label(*mode))
                .collect::<Vec<_>>(),
            "shape_names": self.input.shape.names,
            "shape_missing": self.input.shape.names.is_empty(),
            "shape_has_items": !self.input.shape.names.is_empty(),
            "shape_sub_names": self.input.shape.sub_names,
            "shape_sub_visible": self.input.shape.has_sub_schemes(),
            "shape_sub_has_items": !self.input.shape.sub_names.is_empty(),
            "shape_problems": self.input.shape.problems,
            "shape_problems_visible": !self.input.shape.problems.is_empty(),
            "shape_bank_rows": self
                .input
                .shape
                .banks
                .iter()
                .map(|name| serde_json::json!({ "name": name }))
                .collect::<Vec<_>>(),
            "shape_banks_has_rows": !self.input.shape.banks.is_empty(),
            "shape_banks_empty": self.input.shape.banks.is_empty(),
            "shape_mixture": self.input.shape.options.mixture_input,
            "shape_unique": self.input.shape.options.unique_commit,
            "shape_fifth": self.input.shape.options.fifth_key_commit,
            "shape_mixture_supported": shape_caps.mixture_input,
            "shape_unique_supported": shape_caps.unique_commit,
            "shape_fifth_supported": shape_caps.fifth_key_commit,
            "shape_key_map_supported": shape_caps.key_map,
            "shape_english_supported": shape_caps.english_correction,
            "shape_remaining_supported": shape_caps.remaining_codes,
            "shape_remaining_codes": self.input.shape.options.remaining_codes,
            "shape_z_auto_supported": shape_caps.z_auto_learn,
            "shape_z_auto_learn": self.input.shape.options.z_auto_learn,
            "shape_z_auto_weight": self.input.shape.z_auto_weight,
            "shape_cangjie_mode_supported": shape_caps.cangjie_mode,
            "shape_cangjie_mode": [
                !self.input.shape.options.cangjie_quick,
                self.input.shape.options.cangjie_quick,
            ],
            "shape_extended_supported": shape_caps.extended_chars,
            "shape_extended_chars": self.input.shape.options.extended_chars,
            "shape_key_map_options": [
                self.input.shape.key_map_reference == 0,
                self.input.shape.key_map_reference == 1,
                self.input.shape.key_map_reference == 2,
            ],
            "theme_names": self.theme.names,
            "theme_colors": self.theme.colors,
            "theme_status": self.theme.status,
            "theme_delete_enabled": self.theme.can_delete(),
            "script_rows": script_rows,
            "script_page_label": self.scripts.page_label(),
            "script_pages": self.scripts.page_count(),
            "script_page_value": self.scripts.current_page() + 1,
            "script_more_pages": self.scripts.page_count() > 1,
            "script_hotkeys": self.scripts.global_hotkeys,
            "script_status": self.scripts.status,
        })
    }

    fn handle(&mut self, event: LayoutEvent, ctx: &Context) {
        match event {
            LayoutEvent::ButtonSlideRailSelectedIndexChanged {
                name,
                selected_index,
            } if name == "settings-nav" => {
                self.page = usize::from(selected_index).min(PAGE_COUNT - 1);
                if self.page == DICTIONARY_PAGE {
                    // 自造词库可能被输入法改了：每次进页面都重新读，别显示上次的旧状态。
                    self.reload_user_words();
                }
            }
            LayoutEvent::SwitchChanged { name, value } if name == "rare-items" => {
                self.save_rare_items(value);
            }
            LayoutEvent::SwitchChanged { name, value } if name == "translate-enabled" => {
                self.translate.set_enabled(value);
            }
            LayoutEvent::SwitchChanged { name, value } if name == "use-default-phrases" => {
                self.phrase.set_use_default(value);
            }
            LayoutEvent::SwitchChanged { name, value } if name == "candidate-auto-reverse" => {
                self.candidate.set_auto_reverse(value);
            }
            LayoutEvent::SwitchChanged { name, value } if name == "candidate-compact" => {
                self.candidate.set_compact(value);
            }
            LayoutEvent::SwitchChanged { name, value } if name == "candidate-show-more" => {
                self.candidate.set_show_more(value);
            }
            LayoutEvent::SwitchChanged { name, value } if name == "candidate-size-transition" => {
                self.candidate.set_size_transition(value);
            }
            LayoutEvent::SwitchChanged { name, value }
                if name == "candidate-correction-display" =>
            {
                self.candidate.set_correction_display(value);
            }
            LayoutEvent::SwitchChanged { name, value } if name == "candidate-in-process" => {
                self.candidate.set_in_process(value);
            }
            LayoutEvent::SwitchChanged { name, value }
                if row_action(&name, "in-process-enabled").is_some() =>
            {
                if let Some(index) = row_action(&name, "in-process-enabled") {
                    self.candidate.set_in_process_enabled(index, value);
                }
            }
            LayoutEvent::SwitchChanged { name, value }
                if row_action(&name, "program-enabled").is_some() =>
            {
                if let Some(index) = row_action(&name, "program-enabled") {
                    self.candidate.set_program_enabled(index, value);
                }
            }
            LayoutEvent::SwitchChanged { name, value } if name == "script-global-hotkeys" => {
                self.scripts.set_global_hotkeys(value);
            }
            LayoutEvent::SwitchChanged { name, value }
                if row_action(&name, "script-enabled").is_some() =>
            {
                if let Some(index) = row_action(&name, "script-enabled") {
                    let index = self.scripts.current_page() * SCRIPT_PAGE_SIZE + index;
                    self.scripts.toggle(index, value);
                }
            }
            LayoutEvent::SwitchChanged { name, value } => self.set_switch(&name, value),
            LayoutEvent::CheckBoxChanged { name, value } => self.set_input_check(&name, value),
            LayoutEvent::RadioButtonChanged {
                name, index, value, ..
            } => {
                if !value {
                    return;
                }
                let index = usize::try_from(index).unwrap_or(0);
                if name.starts_with("candidate-arrangement-") {
                    self.candidate.set_arrangement(index);
                } else if name.starts_with("candidate-local-model-") {
                    self.candidate.set_local_model(index);
                } else if name.starts_with("candidate-zhiyi-tier-") {
                    self.candidate.set_zhiyi_tier(index);
                } else if name.starts_with("candidate-zhiyi-threads-") {
                    self.candidate.set_zhiyi_threads(index);
                } else if name.starts_with("candidate-mouse-word-") {
                    self.candidate.set_mouse_word(index);
                } else if name.starts_with("candidate-preedit-") {
                    self.candidate.set_preedit(index);
                } else if name.starts_with("input-english-") || name.starts_with("shape-english-") {
                    self.input.set_english_correction(index);
                } else if name.starts_with("input-simp-") {
                    self.input.set_simp_trad(index);
                } else if name.starts_with("input-status-tip-") {
                    self.input.set_status_tip(index);
                } else if name.starts_with("input-shift-side-") {
                    self.input.set_switch_shift_side(index);
                } else if name.starts_with("input-scheme-") {
                    self.input.set_input_scheme(index);
                } else if name.starts_with("input-full-half-") {
                    self.input.set_full_half(index);
                } else if name.starts_with("dual-key-map-") {
                    self.input.set_dual_key_map_reference(index);
                } else if name.starts_with("shape-key-map-") {
                    self.input.set_shape_key_map_reference(index);
                } else if name.starts_with("shape-cangjie-mode-") {
                    self.input.set_shape_cangjie_mode(index == 1);
                }
            }
            LayoutEvent::ComboChanged { name, index } if name == "translate-dictionary" => {
                self.translate.select(index);
            }
            LayoutEvent::ComboChanged { name, index } if name == "item-number-style" => {
                self.candidate.set_item_number_style(index);
            }
            LayoutEvent::ComboChanged { name, index } if name == "candidate-brackets" => {
                self.candidate.set_brackets_page(index == 1);
            }
            LayoutEvent::ComboChanged { name, index } if name == "theme-select" => {
                self.theme.select(index);
            }
            LayoutEvent::ComboChanged { name, index } => self.set_input_combo(&name, index),
            LayoutEvent::NumericSlideRailChanged { name, value }
                if name == "user-word-page-rail" =>
            {
                let page = usize::try_from(value.saturating_sub(1)).unwrap_or(0);
                self.set_user_page(page);
            }
            LayoutEvent::NumericSlideRailChanged { name, value } if name == "phrase-page-rail" => {
                let page = usize::try_from(value.saturating_sub(1)).unwrap_or(0);
                self.phrase.set_page(page);
            }
            LayoutEvent::NumericSlideRailChanged { name, value } if name == "script-page-rail" => {
                let page = usize::try_from(value.saturating_sub(1)).unwrap_or(0);
                self.scripts.set_page(page);
            }
            LayoutEvent::NumericSlideRailChanged { name, value }
                if name == "translate-need-times" =>
            {
                self.translate.set_need_times(value);
            }
            LayoutEvent::NumericSlideRailChanged { name, value } if name == "candidate-count" => {
                self.candidate.set_count(value);
            }
            LayoutEvent::NumericSlideRailChanged { name, value }
                if name == "candidate-association" =>
            {
                self.candidate.set_association(value);
            }
            LayoutEvent::NumericSlideRailChanged { name, value }
                if name == "candidate-sentence-delay" =>
            {
                self.candidate.set_sentence_delay(value);
            }
            LayoutEvent::TextChanged { name, text } => match name.as_str() {
                "candidate-min-width" => self.candidate.set_min_width(text),
                "candidate-item-max-width" => self.candidate.set_item_max_width(text),
                "candidate-program-query" => self.candidate.program_query = text,
                "candidate-in-process-query" => self.candidate.in_process_query = text,
                "phrase-query" => self.phrase.query = text,
                "shape-z-auto-weight" => self.input.set_shape_z_auto_weight(text),
                _ if row_action(&name, "user-weight").is_some() => {
                    if let Some(index) = row_action(&name, "user-weight") {
                        self.user_weight_edits.insert(index, text);
                    }
                }
                _ => {}
            },
            LayoutEvent::ColorChanged { name, color } => {
                if let Some(index) = name.strip_prefix("theme-color-")
                    && let Ok(index) = index.parse::<usize>()
                {
                    self.theme.set_color(index, color);
                }
            }
            LayoutEvent::FontChanged { name, selection } => {
                if let Some(index) = name.strip_prefix("cfont-")
                    && let Ok(index) = index.parse::<usize>()
                {
                    self.candidate
                        .set_font(index, selection.family, selection.size);
                }
            }
            LayoutEvent::ButtonClicked { name } => {
                if let Some(index) = row_action(&name, "user-weight-save") {
                    // 没改过就按列表里的当前权重重写一次（等同「取整并清空重选次数」）。
                    let raw = self.user_weight_edits.get(&index).cloned().or_else(|| {
                        self.user_words
                            .get(self.user_page * bank::USER_WORD_PAGE_SIZE + index)
                            .map(|row| format!("{:.0}", row.weight))
                    });
                    match raw.and_then(|text| text.trim().parse::<f64>().ok()) {
                        Some(weight) if weight > 0.0 => self.change_user_word(index, Some(weight)),
                        _ => self.user_word_notice = "权重请填大于 0 的数字。".to_owned(),
                    }
                    return;
                }
                if let Some(index) = row_action(&name, "user-word-remove") {
                    self.change_user_word(index, None);
                    return;
                }
                if name == "user-word-prev-icon" {
                    self.set_user_page(self.user_page.saturating_sub(1));
                    return;
                }
                if name == "user-word-next-icon" {
                    self.set_user_page(self.user_page + 1);
                    return;
                }
                if name == "user-word-refresh" {
                    self.reload_user_words();
                    self.user_word_notice =
                        format!("已重新载入 {} 条用户自造词。", self.user_words.len());
                    return;
                }
                if let Some(index) = row_action(&name, "shape-bank-remove") {
                    self.input.notice = self.input.remove_shape_bank(index);
                    return;
                }
                if let Some(index) = row_action(&name, "script-remove") {
                    let index = self.scripts.current_page() * SCRIPT_PAGE_SIZE + index;
                    self.scripts.remove(index);
                    return;
                }
                if let Some(index) = row_action(&name, "script-edit") {
                    let index = self.scripts.current_page() * SCRIPT_PAGE_SIZE + index;
                    self.scripts.edit(index);
                    return;
                }
                if name == "script-prev-icon" {
                    self.scripts.prev();
                    return;
                }
                if name == "script-next-icon" {
                    self.scripts.next();
                    return;
                }
                if let Some(index) = row_action(&name, "program-remove") {
                    self.candidate.remove_program(index);
                    return;
                }
                if let Some(index) = row_action(&name, "in-process-remove") {
                    self.candidate.remove_in_process_program(index);
                    return;
                }
                if let Some(index) = row_action(&name, "phrase-edit") {
                    if let Some(index) = self.phrase.absolute_index(index) {
                        self.open_phrase_editor(ctx, Some(index));
                    }
                    return;
                }
                if let Some(index) = row_action(&name, "phrase-remove") {
                    if let Some(index) = self.phrase.absolute_index(index) {
                        self.phrase.remove(index);
                    }
                    return;
                }
                if let Some(index) = row_action(&name, "remove") {
                    self.remove_word_bank(index);
                    return;
                }
                match name.as_str() {
                    "import-word-bank" => self.import_word_bank(ctx.hwnd()),
                    "glossary-download-open" => self.open_glossary_download(ctx),
                    "translate-reset" => self.translate.reset_learning(),
                    "phrase-prev-icon" => self.phrase.prev(),
                    "phrase-next-icon" => self.phrase.next(),
                    "phrase-search" => self.phrase.search(),
                    "phrase-reset-search" => self.phrase.reset_search(),
                    "phrase-add" => self.open_phrase_editor(ctx, None),
                    "phrase-import" => self.phrase.import(ctx.hwnd()),
                    "phrase-export" => self.phrase.export(ctx.hwnd()),
                    "candidate-program-add" => self.candidate.add_program(),
                    "candidate-in-process-add" => self.candidate.add_in_process_program(),
                    "smart-symbols-open" => self.input.open_smart_symbols(),
                    "dual-refresh" => self.input.refresh_dual(),
                    "dual-apply" => self.input.apply_dual(),
                    "dual-open-dir" => self.input.open_dual_dir(),
                    "shape-refresh" => self.input.refresh_shape(),
                    "shape-apply" => self.input.apply_shape(),
                    "shape-open-dir" => self.input.open_shape_dir(),
                    "shape-import-bank" => {
                        match OpenFile::new("导入形码词库")
                            .filter(
                                "形码词表（.tsv / .txt，编码 + 制表符 + 文字）",
                                &["tsv", "txt"],
                            )
                            .multiple()
                            .show(ctx.hwnd())
                        {
                            Outcome::Selected(paths) if !paths.is_empty() => {
                                self.input.notice = self.input.import_shape_banks(&paths);
                            }
                            _ => {}
                        }
                    }
                    "theme-new" => {
                        let mut dialog = TextInputDialog::new(
                            "新建主题",
                            "输入主题名称，会用当前默认配色保存为一份新主题。",
                            false,
                            "新主题",
                        );
                        crate::ui_theme::style_dialog(&mut dialog.style);
                        dialog.style.button_background =
                            Some(crate::ui_theme::BUTTON_BACKGROUND_COLOR);
                        dialog.style.button_border = Some(crate::ui_theme::BUTTON_BORDER);
                        dialog.style.button_text_color = Some(crate::ui_theme::BUTTON_TEXT_COLOR);
                        dialog.style.button_background_hovered = Some(crate::ui_theme::ACCENT);
                        dialog.style.button_text_color_hovered =
                            Some(crate::ui_theme::BUTTON_TEXT_COLOR_HOVERED);
                        dialog.style.button_border_hovered =
                            Some(crate::ui_theme::BUTTON_BORDER_HOVERED);
                        let name = dialog.show();
                        let name = name.trim();
                        if !name.is_empty() {
                            self.theme.create(name.to_owned());
                            self.theme_combo_seeded = false;
                        }
                    }
                    "theme-refresh" => self.theme.refresh(),
                    "theme-delete" => {
                        if let Some(name) = self.theme.selected_name().map(str::to_owned) {
                            let mut dialog = MessageDialog::new(
                                "删除主题",
                                format!(
                                    "确定删除主题「{name}」吗？文件会从用户主题目录删掉，找不回来。"
                                ),
                                "query",
                                &["取消", "删除"],
                            );
                            crate::ui_theme::style_dialog(&mut dialog.style);
                            dialog.style.button_background =
                                Some(crate::ui_theme::BUTTON_BACKGROUND_COLOR);
                            dialog.style.button_border = Some(crate::ui_theme::BUTTON_BORDER);
                            dialog.style.button_text_color =
                                Some(crate::ui_theme::BUTTON_TEXT_COLOR);
                            dialog.style.button_background_hovered = Some(crate::ui_theme::ACCENT);
                            dialog.style.button_text_color_hovered =
                                Some(crate::ui_theme::BUTTON_TEXT_COLOR_HOVERED);
                            dialog.style.button_border_hovered =
                                Some(crate::ui_theme::BUTTON_BORDER_HOVERED);
                            if dialog.show() == 1 {
                                self.theme.status = match self.theme.delete_selected() {
                                    Ok(message) => message,
                                    Err(error) => error,
                                };
                                self.theme_combo_seeded = false;
                            }
                        }
                    }
                    "theme-apply" => self.theme.apply(),
                    "theme-import" => {
                        self.theme.import(ctx.hwnd());
                        self.theme_combo_seeded = false;
                    }
                    "theme-export" => self.theme.export(ctx.hwnd()),
                    "script-online-open" => self.open_scripts_online(ctx),
                    "script-open-dir" => self.scripts.open_dir(),
                    "script-restart" => self.scripts.restart(),
                    "open-data-dir" => self.debug.open_data_dir(),
                    "import-config" => {
                        if self.debug.import_config(ctx.hwnd()) {
                            self.reload_after_config_import();
                        }
                    }
                    "export-config" => self.debug.export_config(ctx.hwnd()),
                    "online-config-manage" => self.open_online_config(ctx),
                    "open-log-dir" => self.debug.open_log_dir(),
                    "export-logs" => self.debug.export_logs(),
                    "clear-log" => self.debug.clear_input_log(),
                    "reset-learning" => self.debug.reset_learning(),
                    "open-github" => self.debug.open_repository(),
                    "open-manual" => self.debug.open_manual(),
                    "open-thanks" => self.debug.open_thanks(),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// `[word_bank] rare_items`：写入 `config.toml`（保留注释），Server 看 mtime 热加载。
    fn save_rare_items(&mut self, value: bool) {
        match config::set_value("word_bank", "rare_items", value) {
            Ok(()) => {
                self.rare_items = value;
                self.status = "".to_owned();
            }
            Err(error) => self.status = error,
        }
    }

    fn set_switch(&mut self, name: &str, value: bool) {
        match name {
            "input-use-jian-pin" | "dual-use-jian-pin" => self.input.set_use_jian_pin(value),
            "input-show-raw-input" => self.input.set_raw_input(value),
            "input-mixture" => self.input.set_mixture(value),
            "input-smart-english-space" | "dual-smart-english-space" => {
                self.input.set_smart_space_between_english_words(value)
            }
            "input-smart-symbols" => self.input.set_smart_symbols(value),
            "input-half-wide" => self.input.set_half_wide_after_digit(value),
            "input-character-word" => self.input.set_character_input_word(value),
            "input-smart-chinese-western-space" => self
                .input
                .set_smart_space_between_chinese_and_western(value),
            "input-caps-lock" => self.input.set_caps_lock_backspace(value),
            "input-v-seconds" => self.input.set_v_mode_seconds(value),
            "input-v-name-word" => self.input.set_v_name_word(value),
            "dual-mixture" => self.input.set_dual_mixture(value),
            "dual-aux-using" => self.input.set_auxiliary_using(value),
            "dual-candidate-aux" => self.input.set_candidate_auxiliary(value),
            "shape-mixture" => {
                self.input
                    .set_shape_option("mixture_input", value, "英文混输");
            }
            "shape-unique" => {
                self.input
                    .set_shape_option("unique_commit", value, "四码唯一时自动上屏");
            }
            "shape-fifth" => {
                self.input
                    .set_shape_option("fifth_key_commit", value, "第五码顶字上屏");
            }
            "shape-remaining-codes" => {
                self.input
                    .set_shape_option("remaining_codes", value, "在候选项显示剩余编码");
            }
            "shape-z-auto-learn" => {
                self.input
                    .set_shape_option("z_auto_learn", value, "Z模式（临时拼音）自动造词");
            }
            "shape-extended-chars" => {
                self.input
                    .set_shape_option("extended_chars", value, "包括扩展区字符");
            }
            _ => self.set_debug_switch(name, value),
        }
    }

    fn set_input_combo(&mut self, name: &str, index: usize) {
        match name {
            "dual-scheme" => self.input.select_dual(index),
            "aux-file" => self.input.select_auxiliary(index),
            "aux-mode" => self.input.select_auxiliary_mode(index),
            "dual-key-map-mod" => self.input.set_dual_key_map_modifiers(index),
            "dual-key-map-key" => self.input.set_dual_key_map_key(index),
            "shape-scheme" => {
                self.input.select_shape(index);
                self.input_seeded.remove("shape-sub-scheme");
            }
            "shape-sub-scheme" => self.input.select_shape_sub(index),
            "shape-key-map-mod" => self.input.set_shape_key_map_modifiers(index),
            "shape-key-map-key" => self.input.set_shape_key_map_key(index),
            _ => {}
        }
    }

    fn set_input_check(&mut self, name: &str, value: bool) {
        if let Some(rest) = name.strip_prefix("input-fuzzy-")
            && let Ok(index) = rest.parse::<usize>()
        {
            self.input.set_fuzzy(index, value);
        } else if let Some(rest) = name.strip_prefix("input-mapping-")
            && let Ok(index) = rest.parse::<usize>()
        {
            self.input.set_mapping(index, value);
        } else if let Some(rest) = name.strip_prefix("input-pairwise-")
            && let Ok(index) = rest.parse::<usize>()
        {
            self.input.set_pairwise(index, value);
        }
    }

    fn set_debug_switch(&mut self, name: &str, value: bool) {
        match name {
            "auto-disable" => self.debug.set_auto_disable(value),
            "show-bar" => self.debug.set_show_bar(value),
            "auto-hide-bar" => self.debug.set_auto_hide_bar(value),
            "verbose-log" => self.debug.set_verbose_log(value),
            "learning" => self.debug.set_learning(value),
            "record-vocabulary" => self.debug.set_record_vocabulary(value),
            "input-log" => self.debug.set_input_log(value),
            _ => {}
        }
    }

    /// 改一条自造词的权重 / 删除：页内下标 → 全部列表的下标。
    fn change_user_word(&mut self, local: usize, weight: Option<f64>) {
        let index = self.user_page * bank::USER_WORD_PAGE_SIZE + local;
        let Some(row) = self.user_words.get(index) else {
            return;
        };
        let text = row.text.clone();
        match bank::change_user_word(&text, weight) {
            Ok(message) => {
                self.user_word_notice = message;
                self.reload_user_words();
            }
            Err(error) => self.user_word_notice = error,
        }
    }

    fn reload_user_words(&mut self) {
        self.user_words = bank::user_word_rows();
        self.user_weight_edits.clear();
        let pages = self
            .user_words
            .len()
            .div_ceil(bank::USER_WORD_PAGE_SIZE)
            .max(1);
        self.user_page = self.user_page.min(pages - 1);
    }

    /// 翻到第 `page` 页（0 基）：夹到有效范围，换页时丢掉各行正在编辑的权重。
    fn set_user_page(&mut self, page: usize) {
        let pages = self
            .user_words
            .len()
            .div_ceil(bank::USER_WORD_PAGE_SIZE)
            .max(1);
        let page = page.min(pages - 1);
        if page == self.user_page {
            return;
        }
        self.user_page = page;
        self.user_weight_edits.clear();
    }

    /// 打开「新增/编辑短语」辅助窗口：设置窗口加遮罩并禁用，等它打勾 / 取消后收回结果。
    fn open_phrase_editor(&mut self, ctx: &Context, editing: Option<usize>) {
        if self.phrase_editor.is_some() {
            return;
        }
        let form = self.phrase.draft_form(editing);
        match crate::phrase_editor::open(ctx, form) {
            Some((window, result)) => {
                self.phrase_editor = Some(PhraseEditorSession {
                    window,
                    result,
                    editing,
                });
                // 上一次的遮罩淡出还没跑完就重新打开：取消它，直接恢复满强度。
                self.aux_mask_fade = None;
                ctx.set_mask(Some(cloud_ui::WindowMask::dim(0.35)));
                unsafe {
                    let _ = EnableWindow(ctx.hwnd(), false);
                }
            }
            None => self.phrase.status = "打不开短语编辑窗口。".to_owned(),
        }
    }

    /// 编辑窗口关掉后收回结果：打勾就写库，取消什么都不做；顺便解遮罩、恢复设置窗口。
    fn poll_phrase_editor(&mut self, ctx: &Context) {
        let Some(session) = self.phrase_editor.as_ref() else {
            return;
        };
        let result = session
            .result
            .lock()
            .ok()
            .and_then(|mut result| result.take());
        let open = session.window.is_open();
        if result.is_none() && open {
            // 编辑窗口还开着：等它的关闭事件（`PhraseEditorClosed`）再收尾。
            // 设置窗口被禁用期间不要定时重绘——它的箭头光标会盖掉编辑窗口里的 I 型光标。
            return;
        }
        let editing = session.editing;
        let window = session.window;
        self.phrase_editor = None;
        if open {
            window.close();
        }
        // 先别撤遮罩：等编辑窗口淡出完、它消失的那一刻再让遮罩淡掉，
        // 否则背景会从「暗」一下跳到「亮」，看起来像闪一下。
        self.aux_mask_fade = Some(MaskFade {
            started: std::time::Instant::now(),
            from: 0.35,
            to: 0.0,
        });
        ctx.request_redraw_after(std::time::Duration::from_millis(16));
        unsafe {
            let _ = EnableWindow(ctx.hwnd(), true);
            let _ = SetForegroundWindow(ctx.hwnd());
        }
        if let Some(form) = result {
            self.phrase.save_form(form, editing);
        }
    }

    /// 打开「下载其他词典」辅助窗口：设置窗口加遮罩并禁用，关闭后刷新本地词典下拉。
    fn open_glossary_download(&mut self, ctx: &Context) {
        if self.glossary_download.is_some() {
            return;
        }
        match crate::glossary_download::open(ctx) {
            Some(session) => {
                self.glossary_download = Some(session);
                // 上一次的遮罩淡出还没跑完就重新打开：取消它，直接恢复满强度。
                self.aux_mask_fade = None;
                ctx.set_mask(Some(cloud_ui::WindowMask::dim(0.35)));
                unsafe {
                    let _ = EnableWindow(ctx.hwnd(), false);
                }
            }
            None => self.translate.notice = "打不开下载词典窗口。".to_owned(),
        }
    }

    /// 下载窗口关掉后解遮罩、恢复设置窗口；文件有变化就刷新「本地词典」下拉。
    fn poll_glossary_download(&mut self, ctx: &Context) {
        let Some(session) = self.glossary_download.as_ref() else {
            return;
        };
        if session.window.is_open() {
            return;
        }
        let changed = session.changed.load(std::sync::atomic::Ordering::Relaxed);
        self.glossary_download = None;
        // 先别撤遮罩：等窗口的收起动画结束、它消失的那一刻再让遮罩淡掉。
        self.aux_mask_fade = Some(MaskFade {
            started: std::time::Instant::now(),
            from: 0.35,
            to: 0.0,
        });
        ctx.request_redraw_after(std::time::Duration::from_millis(16));
        unsafe {
            let _ = EnableWindow(ctx.hwnd(), true);
            let _ = SetForegroundWindow(ctx.hwnd());
        }
        if changed {
            self.translate.reload_keep_selection();
            self.translate_combo_seeded = false;
        }
    }

    /// 导入配置后本机数据都换了：各页重新从盘上读一遍。
    fn reload_after_config_import(&mut self) {
        self.rare_items = config::load().word_bank.rare_items;
        self.word_banks = bank::rows(&bank::bank());
        self.user_words = bank::user_word_rows();
        self.user_page = 0;
        self.user_weight_edits.clear();
        self.user_word_notice.clear();
        self.translate = TranslatePage::load();
        self.translate_combo_seeded = false;
        self.debug = DebugPage::load();
        self.phrase = PhrasePage::load();
        self.candidate = CandidatePage::load();
        self.candidate_combo_seeded = false;
        self.input = InputPage::load();
        self.input_seeded.clear();
        self.theme = ThemePage::load();
        self.theme_combo_seeded = false;
        self.scripts = ScriptsPage::load();
    }

    /// 打开「在线脚本」辅助窗口：设置窗口加遮罩并禁用，关闭后刷新本地脚本列表。
    fn open_scripts_online(&mut self, ctx: &Context) {
        if self.scripts_online.is_some() {
            return;
        }
        match crate::scripts_online::open(ctx) {
            Some(session) => {
                self.scripts_online = Some(session);
                // 上一次的遮罩淡出还没跑完就重新打开：取消它，直接恢复满强度。
                self.aux_mask_fade = None;
                ctx.set_mask(Some(cloud_ui::WindowMask::dim(0.35)));
                unsafe {
                    let _ = EnableWindow(ctx.hwnd(), false);
                }
            }
            None => self.scripts.status = "打不开在线脚本窗口。".to_owned(),
        }
    }

    /// 在线脚本窗口关掉后解遮罩、恢复设置窗口；装过脚本就刷新本地列表。
    fn poll_scripts_online(&mut self, ctx: &Context) {
        let Some(session) = self.scripts_online.as_ref() else {
            return;
        };
        if session.window.is_open() {
            return;
        }
        let changed = session.changed.load(std::sync::atomic::Ordering::Relaxed);
        self.scripts_online = None;
        // 先别撤遮罩：等窗口的收起动画结束、它消失的那一刻再让遮罩淡掉。
        self.aux_mask_fade = Some(MaskFade {
            started: std::time::Instant::now(),
            from: 0.35,
            to: 0.0,
        });
        ctx.request_redraw_after(std::time::Duration::from_millis(16));
        unsafe {
            let _ = EnableWindow(ctx.hwnd(), true);
            let _ = SetForegroundWindow(ctx.hwnd());
        }
        if changed {
            self.scripts.refresh();
        }
    }

    /// 打开独立「管理在线配置」窗口：暂时隐藏设置窗口，等它销毁前一刻再显示设置窗口。
    fn open_online_config(&mut self, ctx: &Context) {
        if self.online_config.is_some() {
            return;
        }
        if let Some(session) = crate::online_config::open(ctx) {
            self.online_config = Some(session);
            ctx.hide();
        }
    }

    /// 在线配置窗口关掉后收尾；拉取应用过配置就重新读各页。
    fn poll_online_config(&mut self, ctx: &Context) {
        let Some(session) = self.online_config.as_ref() else {
            return;
        };
        if session.window.is_open() {
            return;
        }
        let changed = session.changed.load(std::sync::atomic::Ordering::Relaxed);
        self.online_config = None;
        unsafe {
            let _ = SetForegroundWindow(ctx.hwnd());
        }
        if changed {
            self.reload_after_config_import();
        }
    }

    /// 推进设置页遮罩的淡出（辅助窗口关掉后用）。
    fn advance_aux_mask(&mut self, ctx: &Context) {
        let Some(fade) = &self.aux_mask_fade else {
            return;
        };
        let t = (fade.started.elapsed().as_secs_f32() / 0.220).min(1.0);
        let strength = fade.from + (fade.to - fade.from) * t;
        if t >= 1.0 {
            self.aux_mask_fade = None;
            ctx.set_mask(None);
        } else {
            ctx.set_mask(Some(cloud_ui::WindowMask::dim(strength)));
            ctx.request_redraw_after(std::time::Duration::from_millis(16));
        }
    }

    fn import_word_bank(&mut self, owner: windows::Win32::Foundation::HWND) {
        match OpenFile::new("导入词库")
            .filter(
                "词库文件（.db / .qj / .tsv / .txt / Rime .yaml / 搜狗 .scel / 百度 .bcd）",
                &[
                    "db", "qj", "tsv", "txt", "yaml", "yml", "scel", "bcd", "bdict",
                ],
            )
            .multiple()
            .show(owner)
        {
            Outcome::Selected(paths) if paths.is_empty() => {
                self.status = "导入词库：没有选择文件。".to_owned();
            }
            Outcome::Selected(paths) => {
                self.status = bank::import(&bank::bank(), &paths);
                self.refresh_word_banks();
            }
            Outcome::Cancelled => self.status = "导入词库：已取消。".to_owned(),
            Outcome::Failed(error) => self.status = format!("导入词库：{error}"),
        }
    }

    fn remove_word_bank(&mut self, index: usize) {
        let Some(row) = self.word_banks.get(index) else {
            return;
        };
        match bank::remove(&bank::bank(), &row.file) {
            Ok(message) => {
                self.status = message;
                self.refresh_word_banks();
            }
            Err(error) => self.status = error,
        }
    }

    fn refresh_word_banks(&mut self) {
        self.word_banks = bank::rows(&bank::bank());
    }

    /// 记住正常状态下的客户区几何；最大化 / 最小化时不覆盖上次的正常值。
    fn remember(&mut self, ctx: &Context) {
        if ctx.is_maximized() {
            return;
        }
        let (width, height) = ctx.size();
        if width < 240.0 || height < 180.0 {
            return;
        }
        let Some((x, y)) = ctx.position() else {
            return;
        };
        self.last_geometry = Some(Geometry {
            x,
            y,
            width,
            height,
        });
    }
}

impl Drop for SettingsApp {
    fn drop(&mut self) {
        if let Some(geometry) = self.last_geometry {
            geometry.save();
        }
    }
}

/// 识别 `table.rows[12][2]/remove` 这类带行号的控件名。
pub(crate) fn row_action(name: &str, action: &str) -> Option<usize> {
    let rest = name.strip_prefix("table.rows[")?;
    let (index, rest) = rest.split_once(']')?;
    let (_, tail) = rest.split_once("]/")?;
    (tail == action).then(|| index.parse().ok()).flatten()
}

impl Application for SettingsApp {
    fn update(&mut self, ctx: &mut Context) {
        self.advance_aux_mask(ctx);
        self.poll_phrase_editor(ctx);
        self.poll_glossary_download(ctx);
        self.poll_scripts_online(ctx);
        self.poll_online_config(ctx);
        for event in ctx.events() {
            match event {
                AppEvent::Key { vk, pressed: true } if *vk == 0x1B => {
                    if self.layout.popup_open() {
                        self.layout.close_popups();
                        return;
                    }
                    ctx.close();
                    return;
                }
                AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                AppEvent::MouseLeft => self.pointer = None,
                _ => {}
            }
        }
        for event in self.layout.update(ctx) {
            self.handle(event, ctx);
        }
        for event in ctx.take_user_events() {
            match event.into_inner::<crate::glossary_download::Closed>() {
                Ok(_) => {
                    self.poll_glossary_download(ctx);
                    return;
                }
                Err(original) => match original.into_inner::<crate::scripts_online::Closed>() {
                    Ok(_) => {
                        self.poll_scripts_online(ctx);
                        return;
                    }
                    Err(original) => match original.into_inner::<crate::online_config::Closed>() {
                        Ok(_) => {
                            self.poll_online_config(ctx);
                            return;
                        }
                        Err(original) => {
                            // 短语编辑窗口关掉了（✓ / ✕ / Alt+F4）：解遮罩、恢复设置窗口并取回结果。
                            if original
                                .into_inner::<crate::phrase_editor::PhraseEditorClosed>()
                                .is_ok()
                            {
                                self.poll_phrase_editor(ctx);
                            }
                        }
                    },
                },
            }
        }
    }

    fn view(&mut self, ctx: &Context) -> Document {
        let theme = crate::ui_theme::theme();
        let (width, height) = ctx.size();
        // 页面高度 = 客户区 − 标题栏 − 页面上下 padding − 导航高度 − 导航与页面的间距。
        let page_height =
            (height - theme.title_bar().height - PAGE_PADDING * 2.0 - RAIL_HEIGHT - COLUMN_GAP)
                .max(120.0);
        let data = self.data(page_height);
        let mut view = View::new(width, height);
        view.set_dpi(ctx.dpi());
        if let Some((x, y)) = self.pointer {
            view.pointer(x, y);
        }
        self.layout
            .build(&mut view, &theme, &data, ctx.is_maximized());
        // JSON 的 `selected` 只能写常量：首帧构建后把配置里的词典同步到下拉，再请求一帧重画。
        if !self.translate_combo_seeded {
            if self
                .layout
                .set_combo_selected("translate-dictionary", self.translate.selected)
            {
                self.translate_combo_seeded = true;
                ctx.request_redraw();
            } else if self.translate.missing() {
                self.translate_combo_seeded = true;
            }
        }
        // 候选页的下拉同样只能写常量：页面第一次建出来后同步一次配置里的选中项。
        if !self.candidate_combo_seeded {
            let mut all = true;
            for (name, index) in self.candidate.combo_seeds() {
                if !self.layout.set_combo_selected(name, Some(index)) {
                    all = false;
                }
            }
            if all {
                self.candidate_combo_seeded = true;
                ctx.request_redraw();
            }
        }
        // 输入页的下拉分散在按方案出现的面板里：哪个建出来了就先同步哪个。
        let seeds = self.input.combo_seeds();
        for (name, index) in seeds {
            if !self.input_seeded.contains(name) && self.layout.set_combo_selected(name, index) {
                self.input_seeded.insert(name);
                ctx.request_redraw();
            }
        }
        if !self.theme_combo_seeded
            && self
                .layout
                .set_combo_selected("theme-select", self.theme.selected)
        {
            self.theme_combo_seeded = true;
            ctx.request_redraw();
        }
        // 主题页可见时才渲染三块预览。
        if self.page == 5 {
            self.theme.ensure_previews();
            let images = self.theme.previews().map(preview_images);
            if let Some(images) = images {
                for (name, image) in images {
                    self.layout.set_image(name, image);
                }
            }
        }
        let document = view.build_with_shaper(ctx);
        self.remember(ctx);
        document
    }
}
