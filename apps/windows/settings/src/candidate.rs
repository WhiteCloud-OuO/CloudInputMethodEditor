//! 候选页：排布、字体、序号样式、程序名单与本地模型。
//!
//! 字体用 `font_box`（字族 + 字号）；补充字体只存字族。程序名单是
//! `[candidate] program_list_of_hiding_candidate`，写回时去重（不区分大小写）。

use std::path::{Path, PathBuf};

use cloudime_platform::{
    FontChoice, ItemNumberStyle, LayoutMode, LocalModelMode, MAX_ASSOCIATION_COUNTS,
    MAX_CANDIDATE_COUNT, MIN_ASSOCIATION_COUNTS, MIN_CANDIDATE_COUNT, MouseWordSelection,
    PreeditMode, SENTENCE_DELAY_STEP_MS, SENTENCE_DELAY_STEPS, ZhiyiTier,
};

use crate::config;

/// 四个主字体在配置里的分节，顺序与 `fonts` 一致。
const FONT_SECTIONS: [&str; 4] = [
    "candidate.pinyin_font",
    "candidate.candidate_font",
    "candidate.item_number_font",
    "candidate.translate_font",
];

/// 知意线程数在设置页可选的四个值；缺省 4。
const ZHIYI_THREAD_OPTIONS: [usize; 4] = [2, 4, 8, 16];

pub(crate) struct FontState {
    pub(crate) family: String,
    pub(crate) size: u32,
}

pub(crate) struct CandidatePage {
    /// 0 = 竖排，1 = 横排。
    pub(crate) arrangement: usize,
    pub(crate) auto_reverse: bool,
    pub(crate) compact: bool,
    pub(crate) count: i64,
    pub(crate) association: i64,
    /// 停键延时的档位：0 = 直接，1–5 = 100–500ms。
    pub(crate) sentence_delay: i64,
    pub(crate) item_number_style: usize,
    pub(crate) mouse_word: usize,
    pub(crate) preedit: usize,
    pub(crate) correction_display: bool,
    pub(crate) local_model: usize,
    /// 知意档位：0 = 流畅，1 = 均衡，2 = 精确。
    pub(crate) zhiyi_tier: usize,
    /// 知意模型最多用几个 ONNX Runtime 线程（设置页只列 2 / 4 / 8 / 16）。
    pub(crate) zhiyi_threads: usize,
    pub(crate) min_width: String,
    pub(crate) item_max_width: String,
    pub(crate) show_more: bool,
    /// 候选窗显示时 `[` / `]` 是否用于翻页（否则移输入光标）；`false` 是缺省。
    pub(crate) brackets_page: bool,
    /// 候选项内容 / 数量变化导致候选窗尺寸变化时是否播放过渡动画（缺省关）。
    pub(crate) size_transition: bool,
    pub(crate) fonts: Vec<FontState>,
    pub(crate) symbol_font: String,
    pub(crate) japanese_font: String,
    pub(crate) programs: Vec<String>,
    pub(crate) program_query: String,
    /// 「不显示候选框」名单里被每行开关关掉的程序。
    pub(crate) program_disabled: Vec<String>,
    /// 系统界面宿主里由 DLL 自绘候选窗（`[candidate] in_process_candidates`）。
    pub(crate) in_process: bool,
    /// 额外由 DLL 自绘候选窗的程序（`[candidate] in_process_programs`）。
    pub(crate) in_process_programs: Vec<String>,
    /// 名单里被开关关掉的程序（`[candidate] in_process_disabled`）。
    pub(crate) in_process_disabled: Vec<String>,
    pub(crate) in_process_query: String,
    /// 本地模型文件缺失时的红字提示；空串表示没有提示。
    pub(crate) model_warning: String,
    pub(crate) notice: String,
}

impl CandidatePage {
    pub(crate) fn load() -> Self {
        let config = config::load();
        let candidate = &config.candidate;
        let mode = candidate.resolved_local_model();
        let font = |choice: &FontChoice| FontState {
            family: choice.family.clone(),
            size: choice.size.round().max(1.0) as u32,
        };
        // 系统界面宿主（开始菜单 / 搜索 / Shell 浮层 / 设置等）固定列在名单里：老配置缺的补进来并写回。
        // 行内开关才是「用不用」的开关（关掉记进 `in_process_disabled`），这几项不能从名单里删掉。
        let mut in_process_programs = candidate.in_process_programs.clone();
        let mut notice = String::new();
        if add_missing_default_programs(&mut in_process_programs)
            && let Err(error) =
                config::set_array("candidate", "in_process_programs", &in_process_programs)
        {
            notice = error;
        }
        Self {
            arrangement: match candidate.candidate_arrangement_direction {
                LayoutMode::Vertical => 0,
                LayoutMode::Horizontal => 1,
            },
            auto_reverse: candidate.auto_reverse_candidate_order,
            compact: candidate.compact_candidate_window,
            count: candidate.candidate_count() as i64,
            association: candidate.association_counts() as i64,
            sentence_delay: sentence_delay_step(candidate.sentence_delay_ms),
            item_number_style: index_of(&ItemNumberStyle::ALL, candidate.item_number_style),
            mouse_word: index_of(&MouseWordSelection::ALL, candidate.mouse_word_selection),
            preedit: index_of(&PreeditMode::ALL, candidate.preedit),
            correction_display: candidate.correction_display,
            local_model: index_of(&LocalModelMode::ALL, mode),
            zhiyi_tier: index_of(&ZhiyiTier::ALL, candidate.zhiyi_tier),
            zhiyi_threads: nearest_threads(candidate.zhiyi_threads()),
            min_width: candidate.candidate_box_minimum_width.to_string(),
            item_max_width: candidate.candidate_item_maximum_width.to_string(),
            show_more: candidate.show_more_candidate_items,
            brackets_page: candidate.candidate_brackets_page,
            size_transition: candidate.candidate_size_transition,
            fonts: vec![
                font(&candidate.pinyin_font),
                font(&candidate.candidate_font),
                font(&candidate.item_number_font),
                font(&candidate.translate_font),
            ],
            symbol_font: candidate.symbol_font.clone(),
            japanese_font: candidate.japanese_font.clone(),
            programs: candidate.program_list_of_hiding_candidate.clone(),
            program_query: String::new(),
            program_disabled: candidate.program_list_of_hiding_candidate_disabled.clone(),
            in_process: candidate.in_process_candidates,
            in_process_programs,
            in_process_disabled: candidate.in_process_disabled.clone(),
            in_process_query: String::new(),
            model_warning: model_warning(mode).unwrap_or_default().to_owned(),
            notice,
        }
    }

    pub(crate) fn sentence_delay_text(&self) -> String {
        if self.sentence_delay == 0 {
            "直接".to_owned()
        } else {
            format!("{}ms", self.sentence_delay * SENTENCE_DELAY_STEP_MS as i64)
        }
    }

    /// 下拉的初始选中项只能写常量：首帧构建后用这些值同步控件。
    pub(crate) fn combo_seeds(&self) -> [(&'static str, usize); 5] {
        [
            ("local-model", self.local_model),
            ("item-number-style", self.item_number_style),
            ("mouse-word", self.mouse_word),
            ("preedit", self.preedit),
            ("candidate-brackets", usize::from(self.brackets_page)),
        ]
    }

    pub(crate) fn set_arrangement(&mut self, index: usize) {
        let mode = if index == 0 {
            LayoutMode::Vertical
        } else {
            LayoutMode::Horizontal
        };
        if self.save_key("candidate_arrangement_direction", mode.key()) {
            self.arrangement = index.min(1);
        }
    }

    pub(crate) fn set_auto_reverse(&mut self, value: bool) {
        self.auto_reverse = save_bool("auto_reverse_candidate_order", value, &mut self.notice);
    }

    pub(crate) fn set_compact(&mut self, value: bool) {
        self.compact = save_bool("compact_candidate_window", value, &mut self.notice);
    }

    pub(crate) fn set_count(&mut self, value: i64) {
        let count = value.clamp(MIN_CANDIDATE_COUNT as i64, MAX_CANDIDATE_COUNT as i64);
        if self.save_value("candidate_count", count) {
            self.count = count;
        }
    }

    pub(crate) fn set_association(&mut self, value: i64) {
        let counts = value.clamp(MIN_ASSOCIATION_COUNTS as i64, MAX_ASSOCIATION_COUNTS as i64);
        if self.save_value("candidate_association_counts", counts) {
            self.association = counts;
        }
    }

    pub(crate) fn set_sentence_delay(&mut self, step: i64) {
        let step = step.clamp(0, SENTENCE_DELAY_STEPS as i64);
        let ms = step * SENTENCE_DELAY_STEP_MS as i64;
        if self.save_value("sentence_delay_ms", ms) {
            self.sentence_delay = step;
        }
    }

    pub(crate) fn set_item_number_style(&mut self, index: usize) {
        let Some(style) = ItemNumberStyle::ALL.get(index).copied() else {
            return;
        };
        if self.save_key("item_number_style", style.key()) {
            self.item_number_style = index;
        }
    }

    pub(crate) fn set_mouse_word(&mut self, index: usize) {
        let Some(selection) = MouseWordSelection::ALL.get(index).copied() else {
            return;
        };
        if self.save_key("mouse_word_selection", selection.key()) {
            self.mouse_word = index;
        }
    }

    pub(crate) fn set_preedit(&mut self, index: usize) {
        let Some(mode) = PreeditMode::ALL.get(index).copied() else {
            return;
        };
        if self.save_key("preedit", mode.key()) {
            self.preedit = index;
        }
    }

    pub(crate) fn set_correction_display(&mut self, value: bool) {
        self.correction_display = save_bool("correction_display", value, &mut self.notice);
    }

    pub(crate) fn set_brackets_page(&mut self, value: bool) {
        self.brackets_page = save_bool("candidate_brackets_page", value, &mut self.notice);
    }

    pub(crate) fn set_size_transition(&mut self, value: bool) {
        self.size_transition = save_bool("candidate_size_transition", value, &mut self.notice);
    }

    pub(crate) fn set_local_model(&mut self, index: usize) {
        let Some(mode) = LocalModelMode::ALL.get(index).copied() else {
            return;
        };
        if self.save_key("local_model", mode.key()) {
            self.local_model = index;
            self.model_warning = model_warning(mode).unwrap_or_default().to_owned();
        }
    }

    pub(crate) fn set_zhiyi_tier(&mut self, index: usize) {
        let Some(tier) = ZhiyiTier::ALL.get(index).copied() else {
            return;
        };
        if self.save_key("zhiyi_tier", tier.key()) {
            self.zhiyi_tier = index;
        }
    }

    pub(crate) fn set_zhiyi_threads(&mut self, index: usize) {
        let Some(&threads) = ZHIYI_THREAD_OPTIONS.get(index) else {
            return;
        };
        if self.save_value("zhiyi_threads", threads as i64) {
            self.zhiyi_threads = threads;
        }
    }

    pub(crate) fn set_min_width(&mut self, text: String) {
        self.save_width("candidate_box_minimum_width", &text);
        self.min_width = text;
    }

    pub(crate) fn set_item_max_width(&mut self, text: String) {
        self.save_width("candidate_item_maximum_width", &text);
        self.item_max_width = text;
    }

    pub(crate) fn set_show_more(&mut self, value: bool) {
        self.show_more = save_bool("show_more_candidate_items", value, &mut self.notice);
    }

    /// 字体框回调：`index` 0–3 是主字体，4 / 5 是补充字体（只存字族）。
    pub(crate) fn set_font(&mut self, index: usize, family: String, size: u32) {
        let family = family.trim();
        if family.is_empty() {
            return;
        }
        let result = if let Some(section) = FONT_SECTIONS.get(index) {
            config::set_value(section, "family", family.to_owned())
                .and_then(|()| config::set_value(section, "size", f64::from(size.max(1))))
        } else if index == 4 {
            config::set_value("candidate", "symbol_font", family.to_owned())
        } else if index == 5 {
            config::set_value("candidate", "japanese_font", family.to_owned())
        } else {
            return;
        };
        match result {
            Ok(()) => {
                if let Some(font) = self.fonts.get_mut(index) {
                    font.family = family.to_owned();
                    font.size = size;
                } else if index == 4 {
                    self.symbol_font = family.to_owned();
                } else if index == 5 {
                    self.japanese_font = family.to_owned();
                }
                self.notice = "".to_owned();
            }
            Err(error) => self.notice = error,
        }
    }

    pub(crate) fn add_program(&mut self) {
        let name = self.program_query.trim().to_owned();
        self.program_query.clear();
        if name.is_empty()
            || self
                .programs
                .iter()
                .any(|program| program.eq_ignore_ascii_case(&name))
        {
            return;
        }
        // 新加的程序缺省启用：从禁用名单里摘掉同名项。
        self.program_disabled
            .retain(|program| !program.eq_ignore_ascii_case(&name));
        self.programs.push(name);
        self.save_programs();
    }

    pub(crate) fn remove_program(&mut self, index: usize) {
        let Some(name) = self.programs.get(index).cloned() else {
            return;
        };
        self.programs.remove(index);
        self.program_disabled
            .retain(|program| !program.eq_ignore_ascii_case(&name));
        self.save_programs();
    }

    /// 每行开关：关 → 记进禁用名单（名字还留着，随时可以再打开）。
    pub(crate) fn set_program_enabled(&mut self, index: usize, enabled: bool) {
        let Some(name) = self.programs.get(index).cloned() else {
            return;
        };
        if enabled {
            self.program_disabled
                .retain(|program| !program.eq_ignore_ascii_case(&name));
        } else if !self
            .program_disabled
            .iter()
            .any(|program| program.eq_ignore_ascii_case(&name))
        {
            self.program_disabled.push(name);
        }
        self.save_programs();
    }

    fn save_programs(&mut self) {
        if let Err(error) = config::set_array(
            "candidate",
            "program_list_of_hiding_candidate",
            &self.programs,
        ) {
            self.notice = error;
            return;
        }
        match config::set_array(
            "candidate",
            "program_list_of_hiding_candidate_disabled",
            &self.program_disabled,
        ) {
            Ok(()) => self.notice = "".to_owned(),
            Err(error) => self.notice = error,
        }
    }

    pub(crate) fn set_in_process(&mut self, value: bool) {
        self.in_process = save_bool("in_process_candidates", value, &mut self.notice);
    }

    pub(crate) fn add_in_process_program(&mut self) {
        let name = self.in_process_query.trim().to_owned();
        self.in_process_query.clear();
        if name.is_empty()
            || self
                .in_process_programs
                .iter()
                .any(|program| program.eq_ignore_ascii_case(&name))
        {
            return;
        }
        // 新加的程序缺省开启：从禁用名单里摘掉同名项。
        self.in_process_disabled
            .retain(|program| !program.eq_ignore_ascii_case(&name));
        self.in_process_programs.push(name);
        self.save_in_process_programs();
    }

    pub(crate) fn remove_in_process_program(&mut self, index: usize) {
        let Some(name) = self.in_process_programs.get(index).cloned() else {
            return;
        };
        if is_default_in_process_program(&name) {
            // 系统界面宿主固定留在名单里：删除按钮等于把它关掉（老配置里缺的也正是这几项）。
            self.set_in_process_enabled(index, false);
            return;
        }
        self.in_process_programs.remove(index);
        self.in_process_disabled
            .retain(|program| !program.eq_ignore_ascii_case(&name));
        self.save_in_process_programs();
    }

    /// 设置页每行的开关：开 → 从禁用名单里摘掉；关 → 记进禁用名单。
    pub(crate) fn set_in_process_enabled(&mut self, index: usize, enabled: bool) {
        let Some(name) = self.in_process_programs.get(index).cloned() else {
            return;
        };
        if enabled {
            self.in_process_disabled
                .retain(|program| !program.eq_ignore_ascii_case(&name));
        } else if !self
            .in_process_disabled
            .iter()
            .any(|program| program.eq_ignore_ascii_case(&name))
        {
            self.in_process_disabled.push(name);
        }
        self.save_in_process_programs();
    }

    fn save_in_process_programs(&mut self) {
        if let Err(error) = config::set_array(
            "candidate",
            "in_process_programs",
            &self.in_process_programs,
        ) {
            self.notice = error;
            return;
        }
        match config::set_array(
            "candidate",
            "in_process_disabled",
            &self.in_process_disabled,
        ) {
            Ok(()) => self.notice = "".to_owned(),
            Err(error) => self.notice = error,
        }
    }

    fn save_key(&mut self, key: &str, value: &str) -> bool {
        match config::set_value("candidate", key, value.to_owned()) {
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
        match config::set_value("candidate", key, value) {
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

    /// 宽度输入框：空串不写；能解析就夹到 0–2000 再写回。
    fn save_width(&mut self, key: &str, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let Ok(value) = trimmed.parse::<u32>() else {
            return;
        };
        let value = value.min(2000);
        if let Err(error) = config::set_value("candidate", key, i64::from(value)) {
            self.notice = error;
            return;
        }
        self.notice = "".to_owned();
    }
}

fn index_of<T: PartialEq + Copy>(all: &[T], value: T) -> usize {
    all.iter().position(|item| *item == value).unwrap_or(0)
}

/// 配置里的线程数不一定在设置页的四个选项里（手改过配置），显示时取最接近的一个。
fn nearest_threads(value: usize) -> usize {
    ZHIYI_THREAD_OPTIONS
        .iter()
        .copied()
        .min_by_key(|option| option.abs_diff(value))
        .unwrap_or(4)
}

/// 把系统界面宿主名单补进列表（不区分大小写、保留原有顺序、追加在末尾）；返回是否补过。
fn add_missing_default_programs(programs: &mut Vec<String>) -> bool {
    let mut added = false;
    for name in cloudime_platform::DEFAULT_IN_PROCESS_PROGRAMS {
        if !programs
            .iter()
            .any(|program| program.eq_ignore_ascii_case(name))
        {
            programs.push((*name).to_owned());
            added = true;
        }
    }
    added
}

/// 是不是内置的系统界面宿主（这几项固定占一行，只能关开关、不能删）。
fn is_default_in_process_program(name: &str) -> bool {
    cloudime_platform::DEFAULT_IN_PROCESS_PROGRAMS
        .iter()
        .any(|program| program.eq_ignore_ascii_case(name.trim()))
}

/// 停键延时毫秒 → 档位（0–5）；手改过的非整百值按最近一档算。
fn sentence_delay_step(ms: u64) -> i64 {
    let half = SENTENCE_DELAY_STEP_MS / 2;
    (((ms + half) / SENTENCE_DELAY_STEP_MS).min(SENTENCE_DELAY_STEPS)) as i64
}

fn save_bool(key: &str, value: bool, notice: &mut String) -> bool {
    match config::set_value("candidate", key, value) {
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

/// 数据目录 / 随包根。
fn data_dir() -> PathBuf {
    config::path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn root() -> PathBuf {
    cloudime_platform::resources::bundled_root().unwrap_or_else(data_dir)
}

/// 基本模型的文件在不在这里。
fn local_model_present() -> bool {
    let data_dir = data_dir();
    let root = root();
    [
        data_dir.join("local_models"),
        root.join("Models"),
        root.join("data/local_models"),
    ]
    .into_iter()
    .any(|dir| dir_has_model(&dir))
}

fn dir_has_model(dir: &Path) -> bool {
    if dir.join("model.safetensors").is_file() {
        return true;
    }
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_file())
                && entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("qjm"))
        })
    })
}

/// 知意模型与 ONNX Runtime 在不在这里。
fn zhiyi_present() -> bool {
    let data_dir = data_dir();
    let root = root();
    let model = [
        root.join("Models/laya-zhen-long-l12-int8g"),
        data_dir.join("models/zhiyi-onnx"),
    ]
    .into_iter()
    .any(|dir| dir.join("laya.int8g.onnx").is_file());
    model
        && [
            root.join("onnxruntime.dll"),
            root.join("target/installer/onnxruntime/onnxruntime.dll"),
        ]
        .into_iter()
        .any(|path| path.is_file())
}

fn model_warning(mode: LocalModelMode) -> Option<&'static str> {
    let basic = local_model_present();
    let zhiyi = zhiyi_present();
    match mode {
        LocalModelMode::Off => None,
        LocalModelMode::Basic if !basic => Some(
            "未找到基本模型文件，本地模型将保持关闭：把 .qjm 模型放进 %APPDATA%\\CloudIME\\local_models\\，或让安装包带上 Models\\。",
        ),
        LocalModelMode::Enhanced if !zhiyi => Some(
            "未找到知意模型或 onnxruntime.dll，会退到基本模型（基本模型也不在则只用词库）：确认安装目录下有 Models\\laya-zhen-long-l12-int8g\\ 与 onnxruntime.dll。",
        ),
        LocalModelMode::Hybrid => match (basic, zhiyi) {
            (true, true) => None,
            (false, false) => Some(
                "混合模式需要基本模型和知意模型，两个都没有时只用词库：确认安装目录 Models\\ 里的 .qjm 与 Models\\laya-zhen-long-l12-int8g\\、onnxruntime.dll 都在。",
            ),
            (false, true) => Some(
                "混合模式缺少基本模型，会先按增强（知意）工作：把 .qjm 模型放进 %APPDATA%\\CloudIME\\local_models\\，或让安装包带上 Models\\。",
            ),
            (true, false) => Some(
                "混合模式缺少知意模型或 onnxruntime.dll，会先按基本（含章）工作：确认安装目录下有 Models\\laya-zhen-long-l12-int8g\\ 与 onnxruntime.dll。",
            ),
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zhiyi_thread_options_cover_two_through_sixteen() {
        assert_eq!(ZHIYI_THREAD_OPTIONS, [2, 4, 8, 16]);
        assert_eq!(nearest_threads(1), 2);
        assert_eq!(nearest_threads(6), 4);
        assert_eq!(nearest_threads(12), 8);
        assert_eq!(nearest_threads(32), 16);
    }

    #[test]
    fn sentence_delay_rounds_to_nearest_step() {
        assert_eq!(sentence_delay_step(0), 0);
        assert_eq!(sentence_delay_step(49), 0);
        assert_eq!(sentence_delay_step(50), 1);
        assert_eq!(sentence_delay_step(250), 3);
        assert_eq!(sentence_delay_step(9999), 5);
    }

    #[test]
    fn combo_indexes_fall_back_to_first() {
        assert_eq!(index_of(&LayoutMode::ALL, LayoutMode::Horizontal), 1);
        assert_eq!(
            index_of(&MouseWordSelection::ALL, MouseWordSelection::Off),
            0
        );
    }

    /// 系统界面宿主在设置页里固定占一行：老配置缺的补进来，大小写不重复；补齐后再补不变。
    #[test]
    fn system_hosts_are_merged_into_the_program_list() {
        let mut programs = vec!["game.exe".to_owned(), "searchapp.exe".to_owned()];
        assert!(add_missing_default_programs(&mut programs));
        assert_eq!(programs[0], "game.exe", "原有顺序不动");
        assert_eq!(programs[1], "searchapp.exe", "已有项不重复追加");
        for name in cloudime_platform::DEFAULT_IN_PROCESS_PROGRAMS {
            assert!(
                programs
                    .iter()
                    .any(|program| program.eq_ignore_ascii_case(name)),
                "名单里应有 {name}"
            );
        }
        assert!(
            !add_missing_default_programs(&mut programs),
            "补齐后再补不变"
        );
        assert!(is_default_in_process_program("StartMenuExperienceHost.exe"));
        assert!(!is_default_in_process_program("game.exe"));
    }
}
