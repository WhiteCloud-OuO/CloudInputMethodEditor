//! 设置页外壳：顶部导航、页面切换、窗口几何记忆，以及各页的事件路由。
//!
//! 页面本体在 `app.json` + `pages/*.json`；这里只维护当前页状态与事件，
//! 配置 / 词库等数据读写放在 `bank` 这类小模块里。逐页迁移会把占位页换成真实表单。

use std::collections::HashSet;

use cloud_ui::{AppEvent, AppLayout, Application, Context, LayoutEvent, TextInputDialog, View};
use cloud_ui_render::Document;

use crate::bank::{self, BankRow};
use crate::candidate::CandidatePage;
use crate::config;
use crate::debug::DebugPage;
use crate::file_dialog::{OpenFile, Outcome};
use crate::geometry::Geometry;
use crate::input::InputPage;
use crate::log;
use crate::phrase::{PAGE_SIZE as PHRASE_PAGE_SIZE, PhrasePage};
use crate::scripts::{RemoteState, ScriptEvent, ScriptsPage};
use crate::theme::{ThemePage, preview_images};
use crate::translate::TranslatePage;

/// 与 `app.json` 的 8 个可滚动页面、按钮滑轨项目数一致。
const PAGE_COUNT: usize = 8;

/// 页面布局的固定占高（点）：与 `app.json` 里的 page padding / 导航高度 / 列间距保持一致。
const PAGE_PADDING: f32 = 16.0;
const RAIL_HEIGHT: f32 = 40.0;
const COLUMN_GAP: f32 = 12.0;

pub(crate) struct SettingsApp {
    layout: AppLayout,
    page: usize,
    pointer: Option<(f32, f32)>,
    /// `[word_bank] rare_items`。
    rare_items: bool,
    /// 词库页的第三方词库列表。
    word_banks: Vec<BankRow>,
    /// 翻译页状态。
    translate: TranslatePage,
    /// 翻译页下拉是否已经把配置里的选中项同步到控件。
    translate_combo_seeded: bool,
    /// 调试页状态。
    debug: DebugPage,
    /// 短语页状态。
    phrase: PhrasePage,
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
    pub(crate) fn new(layout: AppLayout) -> Self {
        if let Err(error) = cloudime_platform::Config::write_template_if_missing(&config::path()) {
            log::warn(format!("初始化 config.toml 失败：{error}"));
        }
        let rare_items = config::load().word_bank.rare_items;
        let word_banks = bank::rows(&bank::bank());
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
            translate,
            translate_combo_seeded: false,
            debug,
            phrase,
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
        let shape_caps = self.input.shape.capabilities();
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
            .map(|program| serde_json::json!({ "name": program }))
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
            .rows
            .iter()
            .map(|script| {
                serde_json::json!({
                    "name": script.name,
                    "description": script.description,
                    "enabled": script.enabled,
                })
            })
            .collect();
        let mut remote_rows = Vec::new();
        let mut remote_idle = false;
        let mut remote_loading = false;
        let mut remote_loaded = false;
        let mut remote_empty = false;
        let mut remote_failed = false;
        let mut remote_error = String::new();
        match &self.scripts.remote {
            RemoteState::Idle => remote_idle = true,
            RemoteState::Loading => remote_loading = true,
            RemoteState::Loaded(catalog) if catalog.scripts.is_empty() => {
                remote_empty = true;
            }
            RemoteState::Loaded(catalog) => {
                remote_loaded = true;
                remote_rows = catalog
                    .scripts
                    .iter()
                    .map(|script| {
                        serde_json::json!({
                            "name": script.name,
                            "description": script.description,
                        })
                    })
                    .collect();
            }
            RemoteState::Failed(error) => {
                remote_failed = true;
                remote_error = error.clone();
            }
        }
        serde_json::json!({
            "page_visible": visible,
            "page_height": page_height,
            "rare_items": self.rare_items,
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
            "prefer_gpu": self.debug.prefer_gpu,
            "zhiyi_threads": self.debug.zhiyi_threads,
            "zhiyi_threads_text": self.debug.zhiyi_threads.to_string(),
            "verbose_log": self.debug.verbose_log,
            "learning": self.debug.learning,
            "input_log": self.debug.input_log,
            "debug_usage_rows": self.debug.usage_rows,
            "debug_since": self.debug.since,
            "debug_vocabulary": self.debug.vocabulary,
            "debug_data_text": self.debug.data_text,
            "debug_status": self.debug.notice,
            "use_default_phrases": self.phrase.use_default_phrases,
            "phrase_store_path": self.phrase.store_path().display().to_string(),
            "phrase_rows": phrase_rows,
            "phrase_page_label": self.phrase.page_label(),
            "phrase_prev_enabled": self.phrase.prev_enabled(),
            "phrase_next_enabled": self.phrase.next_enabled(),
            "phrase_text": self.phrase.form.text,
            "phrase_title": self.phrase.form.title,
            "phrase_code": self.phrase.form.code,
            "phrase_position": self.phrase.form.position,
            "phrase_save_label": if self.phrase.editing.is_some() {
                "保存修改"
            } else {
                "添加短语"
            },
            "phrase_editing": self.phrase.editing.is_some(),
            "phrase_status": self.phrase.status,
            "candidate_arr_v": self.candidate.arrangement == 0,
            "candidate_arr_h": self.candidate.arrangement == 1,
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
            "candidate_full_pinyin": self.candidate.full_pinyin,
            "candidate_full_pinyin_accessibility": if self.candidate.full_pinyin {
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
            "input_fuzzy": self.input.fuzzy,
            "input_mixture": self.input.mixture_input,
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
            "input_special_input_word": self.input.special_input_word,
            "input_status_tip": [
                self.input.status_tip == 0,
                self.input.status_tip == 1,
                self.input.status_tip == 2,
            ],
            "input_caps_lock_backspace": self.input.caps_lock_backspace,
            "input_v_mode_seconds": self.input.v_mode_seconds,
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
            "shape_problems": self.input.shape.problems,
            "shape_problems_visible": !self.input.shape.problems.is_empty(),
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
            "shape_key_map_options": [
                self.input.shape.key_map_reference == 0,
                self.input.shape.key_map_reference == 1,
                self.input.shape.key_map_reference == 2,
            ],
            "theme_names": self.theme.names,
            "theme_colors": self.theme.colors,
            "theme_status": self.theme.status,
            "script_dir": self.scripts.directory().display().to_string(),
            "script_rows": script_rows,
            "script_hotkeys": self.scripts.global_hotkeys,
            "script_status": self.scripts.status,
            "remote_idle": remote_idle,
            "remote_loading": remote_loading,
            "remote_loaded": remote_loaded,
            "remote_empty": remote_empty,
            "remote_failed": remote_failed,
            "remote_rows": remote_rows,
            "remote_error": remote_error,
        })
    }

    fn handle(&mut self, event: LayoutEvent, ctx: &Context) {
        match event {
            LayoutEvent::ButtonSlideRailSelectedIndexChanged {
                name,
                selected_index,
            } if name == "settings-nav" => {
                self.page = usize::from(selected_index).min(PAGE_COUNT - 1);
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
            LayoutEvent::SwitchChanged { name, value } if name == "script-global-hotkeys" => {
                self.scripts.set_global_hotkeys(value);
            }
            LayoutEvent::SwitchChanged { name, value }
                if row_action(&name, "script-enabled").is_some() =>
            {
                if let Some(index) = row_action(&name, "script-enabled") {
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
                } else if name.starts_with("input-english-") || name.starts_with("shape-english-") {
                    self.input.set_english_correction(index);
                } else if name.starts_with("input-simp-") {
                    self.input.set_simp_trad(index);
                } else if name.starts_with("input-status-tip-") {
                    self.input.set_status_tip(index);
                } else if name.starts_with("input-scheme-") {
                    self.input.set_input_scheme(index);
                } else if name.starts_with("input-full-half-") {
                    self.input.set_full_half(index);
                } else if name.starts_with("dual-key-map-") {
                    self.input.set_dual_key_map_reference(index);
                } else if name.starts_with("shape-key-map-") {
                    self.input.set_shape_key_map_reference(index);
                }
            }
            LayoutEvent::ComboChanged { name, index } if name == "translate-dictionary" => {
                self.translate.select(index);
            }
            LayoutEvent::ComboChanged { name, index } if name == "local-model" => {
                self.candidate.set_local_model(index);
            }
            LayoutEvent::ComboChanged { name, index } if name == "item-number-style" => {
                self.candidate.set_item_number_style(index);
            }
            LayoutEvent::ComboChanged { name, index } if name == "mouse-word" => {
                self.candidate.set_mouse_word(index);
            }
            LayoutEvent::ComboChanged { name, index } if name == "preedit" => {
                self.candidate.set_preedit(index);
            }
            LayoutEvent::ComboChanged { name, index } if name == "theme-select" => {
                self.theme.select(index);
            }
            LayoutEvent::ComboChanged { name, index } => self.set_input_combo(&name, index),
            LayoutEvent::NumericSlideRailChanged { name, value }
                if name == "translate-need-times" =>
            {
                self.translate.set_need_times(value);
            }
            LayoutEvent::NumericSlideRailChanged { name, value } if name == "zhiyi-threads" => {
                self.debug.set_threads(value);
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
                "phrase-text" => self.phrase.form.text = text,
                "phrase-title" => self.phrase.form.title = text,
                "phrase-code" => self.phrase.form.code = text,
                "phrase-position" => self.phrase.form.position = text,
                "candidate-min-width" => self.candidate.set_min_width(text),
                "candidate-item-max-width" => self.candidate.set_item_max_width(text),
                "candidate-program-query" => self.candidate.program_query = text,
                "shape-z-auto-weight" => self.input.set_shape_z_auto_weight(text),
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
                if let Some(index) = row_action(&name, "script-remove") {
                    self.scripts.remove(index);
                    return;
                }
                if let Some(index) = row_action(&name, "script-edit") {
                    self.scripts.edit(index);
                    return;
                }
                if let Some(index) = row_action(&name, "script-install") {
                    self.scripts.install_online(index, ctx);
                    return;
                }
                if let Some(index) = row_action(&name, "program-remove") {
                    self.candidate.remove_program(index);
                    return;
                }
                if let Some(index) = row_action(&name, "phrase-edit") {
                    self.phrase
                        .edit(self.phrase.page * PHRASE_PAGE_SIZE + index);
                    return;
                }
                if let Some(index) = row_action(&name, "phrase-remove") {
                    self.phrase
                        .remove(self.phrase.page * PHRASE_PAGE_SIZE + index);
                    return;
                }
                if let Some(index) = row_action(&name, "remove") {
                    self.remove_word_bank(index);
                    return;
                }
                match name.as_str() {
                    "import-word-bank" => self.import_word_bank(ctx.hwnd()),
                    "translate-reset" => self.translate.reset_learning(),
                    "phrase-prev" => self.phrase.prev(),
                    "phrase-next" => self.phrase.next(),
                    "phrase-save" => self.phrase.save(),
                    "phrase-cancel" => self.phrase.cancel(),
                    "candidate-program-add" => self.candidate.add_program(),
                    "smart-symbols-open" => self.input.open_smart_symbols(),
                    "dual-refresh" => self.input.refresh_dual(),
                    "dual-apply" => self.input.apply_dual(),
                    "dual-open-dir" => self.input.open_dual_dir(),
                    "shape-refresh" => self.input.refresh_shape(),
                    "shape-apply" => self.input.apply_shape(),
                    "shape-open-dir" => self.input.open_shape_dir(),
                    "theme-new" => {
                        let mut dialog = TextInputDialog::new(
                            "新建主题",
                            "输入主题名称，会用当前默认配色保存为一份新主题。",
                            false,
                            "新主题",
                        );
                        dialog.style.button_background =
                            Some(crate::ui_theme::BUTTON_BACKGROUND_COLOR);
                        dialog.style.button_border = Some(crate::ui_theme::BUTTON_BORDER);
                        dialog.style.button_text_color = Some(crate::ui_theme::BUTTON_TEXT_COLOR);
                        dialog.style.button_background_hovered = Some(crate::ui_theme::ACCENT);
                        dialog.style.button_text_color_hovered =
                            Some(crate::ui_theme::BUTTON_TEXT_COLOR_HOVERED);
                        dialog.style.button_border_hovered = Some(crate::ui_theme::BUTTON_BORDER);
                        let name = dialog.show();
                        let name = name.trim();
                        if !name.is_empty() {
                            self.theme.create(name.to_owned());
                        }
                    }
                    "theme-refresh" => self.theme.refresh(),
                    "theme-apply" => self.theme.apply(),
                    "theme-import" => self.theme.import(ctx.hwnd()),
                    "theme-export" => self.theme.export(ctx.hwnd()),
                    "script-refresh-online" => self.scripts.fetch_online(ctx),
                    "script-open-dir" => self.scripts.open_dir(),
                    "script-restart" => self.scripts.restart(),
                    "open-data-dir" => self.debug.open_data_dir(),
                    "open-log-dir" => self.debug.open_log_dir(),
                    "export-logs" => self.debug.export_logs(),
                    "clear-log" => self.debug.clear_input_log(),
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
            "input-use-jian-pin" => self.input.set_use_jian_pin(value),
            "input-show-raw-input" => self.input.set_raw_input(value),
            "input-mixture" => self.input.set_mixture(value),
            "input-smart-symbols" => self.input.set_smart_symbols(value),
            "input-half-wide" => self.input.set_half_wide_after_digit(value),
            "input-special-word" => self.input.set_special_input_word(value),
            "input-caps-lock" => self.input.set_caps_lock_backspace(value),
            "input-v-seconds" => self.input.set_v_mode_seconds(value),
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
            "shape-scheme" => self.input.select_shape(index),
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
            "prefer-gpu" => self.debug.set_prefer_gpu(value),
            "verbose-log" => self.debug.set_verbose_log(value),
            "learning" => self.debug.set_learning(value),
            "input-log" => self.debug.set_input_log(value),
            _ => {}
        }
    }

    fn import_word_bank(&mut self, owner: windows::Win32::Foundation::HWND) {
        match OpenFile::new("导入词库")
            .filter("词库文件（.db）", &["db"])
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
fn row_action(name: &str, action: &str) -> Option<usize> {
    let rest = name.strip_prefix("table.rows[")?;
    let (index, rest) = rest.split_once(']')?;
    let (_, tail) = rest.split_once("]/")?;
    (tail == action).then(|| index.parse().ok()).flatten()
}

impl Application for SettingsApp {
    fn update(&mut self, ctx: &mut Context) {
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
            if let Ok(event) = event.into_inner::<ScriptEvent>() {
                self.scripts.handle_event(event);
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
