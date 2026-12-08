//! 设置窗口根组件：左侧导航 + 右侧当前分节页。每改一项就原地写回 `config.toml`（保留注释）再重读，
//! 界面始终反映文件内容；Server 每秒看 mtime 热加载。
//! 状态在这里，消息在 [`message`]，生命周期在 [`component`]，表单零件在 [`controls`]，各页在 [`pages`]。

mod component;
mod controls;
mod font_dialog;
mod message;
mod notepad;
mod notice;
mod pages;
mod window;

use std::path::{Path, PathBuf};

use cloudime_platform::{Config, FontChoice, ThemeFile};
use windows_reactor::*;

use crate::color_dialog::ColorDialog;

pub(crate) use self::message::Message;
use self::notice::Notice;
use self::pages::candidates::FontRole;
use self::pages::phrase::PhraseForm;
use self::pages::theme::Slot;
use self::pages::{candidates, debugging, dictionaries, input, phrase, scripts, theme, translate};

/// CLOUDIME_VERSION 由 build.rs 给：-dev 版接 git 短哈希。
pub(crate) const VERSION: &str = env!("CLOUDIME_VERSION");

/// 项目 GitHub 仓库。
pub(crate) const REPOSITORY_URL: &str = "https://github.com/WhiteCloud-OuO/CloudInputMethodEditor";

/// 左侧标签列的下限宽度，让短标签行的控件对齐；超长标签会把本行控件往右顶
/// （见 `controls::labeled`）。
const LABEL_WIDTH: f64 = 140.0;

/// 由「新建名字框 + 当前选中的主题」定出要写的主题名（去 `.json`）。
///
/// 名字框空着就沿用选中的那份（改色保存）；都没有、或者与随包两份**内置主题**同名（`Default` /
/// `Panic`，大小写不敏感、带 `.json` 也认）则返回给用户看的原因 —— 内置那两份不该被用户目录里同名的盖掉。
fn theme_stem(typed: &str, selected: Option<&str>) -> Result<String, String> {
    let raw = if typed.trim().is_empty() {
        selected.unwrap_or_default()
    } else {
        typed
    };
    let stem = raw.trim().trim_end_matches(".json").trim();
    if stem.is_empty() {
        return Err("先给主题起个名字。".to_owned());
    }
    if stem.eq_ignore_ascii_case("default") || stem.eq_ignore_ascii_case("panic") {
        return Err("「Default」「Panic」是随包内置主题的名字，换一个。".to_owned());
    }
    Ok(stem.to_owned())
}

/// 设置窗口状态。
pub(crate) struct Settings {
    /// 当前配置，每次改动后从盘上重读。
    pub(super) config: Config,

    /// `config.toml` 路径。
    path: PathBuf,

    /// 当前导航分节 tag。
    page: String,

    /// 页面底部的临时提示（导入统计 / 失败原因）。
    notice: Notice,

    /// 最近一次词库操作的结果，显示在词库页。
    dictionary_status: String,

    /// 「不显示候选框」程序名单的输入框里正在敲的名字；`None` 显示空。
    program_query: Option<String>,

    /// 短语库里的短语（打开设置时读一次，每次增删改后更新）。
    phrases: Vec<cloudime_core::CustomPhrase>,

    /// 短语页表单里正在编辑的内容。
    phrase_form: PhraseForm,

    /// 正在编辑第几条短语（`None` 是新增）。
    phrase_edit: Option<usize>,

    /// 短语表格当前页（0 开始）。
    phrase_page: usize,

    /// 最近一次短语操作的结果，显示在短语页。
    phrase_status: String,

    /// 最近一次脚本操作的结果，显示在脚本页（新建 / 删除 / 改名）。
    script_status: String,

    /// 脚本页的在线脚本列表状态。
    remote_scripts: scripts::RemoteState,

    /// 「主题」页：可选主题名（去 `.json`）。
    theme_names: Vec<String>,

    /// 「主题」页选中的主题名（去 `.json`）。
    theme_selected: Option<String>,

    /// 「输入」页：双键拼音方案目录里扫到的方案（按文件名升序；读不出来的也列着，带原因）。
    scheme_entries: Vec<cloudime_platform::input_schemes::SchemeEntry>,

    /// 「输入」页：当前用的双键拼音方案 id（存在 `use_input_scheme.cfg` 里）。
    scheme_current: Option<String>,

    /// 「输入」页：`AuxiliaryCodes\` 下的辅助码方案文件（含后缀，按名升序）。
    auxiliary_files: Vec<String>,

    /// 「输入」页：当前选的辅助码方案（`use_input_scheme.cfg` 的 `auxiliary` 行）；`None` = 不用。
    auxiliary_selected: Option<String>,

    /// 「输入」页：辅助码怎么对（`use_input_scheme.cfg` 的 `auxiliary_mode`，缺省逐字）。
    auxiliary_mode: cloudime_core::auxiliary::AuxiliaryMode,

    /// 「输入」页：双键拼音的「中英文混合输入」（`use_input_scheme.cfg` 的 `mixture_input`，缺省开）。
    scheme_mixture_input: bool,

    /// 「输入」页：双键拼音的「在候选项显示辅助码」（`use_input_scheme.cfg` 的 `candidate_auxiliary`，缺省关）。
    candidate_auxiliary: bool,

    /// 「输入」页：形码方案目录里扫到的方案（含 `scheme.toml` 的子目录，按目录名升序）。
    shape_entries: Vec<cloudime_platform::input_schemes::ShapeEntry>,

    /// 「输入」页：当前用的形码方案 id（形码目录的 `use_input_scheme.cfg`）。
    shape_current: Option<String>,

    /// 「输入」页：形码的几个用户级开关（同目录 `.cfg`）。
    shape_options: cloudime_platform::input_schemes::ShapeOptions,

    /// 「输入」页：形码的「键位映射参考」显示方式与组合键（同目录 `.cfg`）。
    shape_key_map_reference: cloudime_platform::input_schemes::KeyMapReference,
    shape_key_map_hotkey: cloudime_platform::input_schemes::KeyMapHotkey,

    /// 「输入」页：什么时候显示键位映射参考（`use_input_scheme.cfg` 的 `key_map_reference`）。
    key_map_reference: cloudime_platform::input_schemes::KeyMapReference,

    /// 「输入」页：键位映射参考的组合键（`use_input_scheme.cfg` 的 `key_map_hotkey`）。
    key_map_hotkey: cloudime_platform::input_schemes::KeyMapHotkey,

    /// 「主题」页正在编辑的草稿；点「确认保存」才落盘。
    theme_draft: ThemeFile,

    /// 「主题」页「新建主题」名字框里的字。
    theme_new_name: String,

    /// 「主题」页那一行状态提示（保存结果 / 校验失败）。
    theme_status: String,

    /// 改颜色用的对话框。
    color_dialog: ColorDialog,

    /// 颜色对话框现在改的是哪个槽。
    color_slot: Option<Slot>,
}

impl Settings {
    /// `%APPDATA%\CloudIME\config.toml`；取不到 `APPDATA` 退回工作目录。
    fn config_path() -> PathBuf {
        cloudime_platform::dirs::config_path().unwrap_or_else(|| PathBuf::from("config.toml"))
    }

    /// 配置文件不在就写出模板：这个账户下 Server 还没跑过时，打开数据目录前也要有文件。
    fn ensure_config_file(path: &Path) {
        if let Err(error) = Config::write_template_if_missing(path) {
            crate::log::warn(format!("写配置模板失败: {error}"));
        }
    }

    /// 数据目录 `%APPDATA%\CloudIME`。
    fn data_dir(&self) -> &Path {
        self.path.parent().unwrap_or_else(|| Path::new("."))
    }

    /// 落盘一个配置值再重读。失败只打印。
    fn save(&mut self, section: &str, key: &str, value: impl Into<toml_edit::Value>) {
        if let Err(error) = Config::set_value(&self.path, section, key, value) {
            crate::log::warn(format!("保存 [{section}] {key} 失败: {error}"));
            return;
        }
        self.reload();
    }

    /// 落盘一个字符串数组再重读。
    fn save_array(&mut self, section: &str, key: &str, values: &[String]) {
        if let Err(error) = Config::set_array(&self.path, section, key, values) {
            crate::log::warn(format!("保存 [{section}] {key} 失败: {error}"));
            return;
        }
        self.reload();
    }

    /// 落盘一个字体项：`[candidate]` 下的 `pinyin_font` / `candidate_font` / `item_number_font` 两个键。
    fn save_font(&mut self, role: FontRole, choice: &FontChoice) {
        let section = match role {
            FontRole::Pinyin => "candidate.pinyin_font",
            FontRole::Candidate => "candidate.candidate_font",
            FontRole::ItemNumber => "candidate.item_number_font",
            FontRole::Translate => "candidate.translate_font",
        };
        let family = choice.family.trim();
        if let Err(error) = Config::set_value(&self.path, section, "family", family) {
            crate::log::warn(format!("保存 {section} 的字族失败: {error}"));
            return;
        }
        let size = f64::from(choice.size.max(1.0));
        if let Err(error) = Config::set_value(&self.path, section, "size", size) {
            crate::log::warn(format!("保存 {section} 的字号失败: {error}"));
            return;
        }
        self.reload();
    }

    fn reload(&mut self) {
        if let Ok(config) = Config::load(&self.path) {
            self.config = config;
        }
    }

    /// 重扫 `Themes\` 两个目录，刷新「主题」页的可选列表（选中的没了就清掉）。
    fn refresh_theme_names(&mut self) {
        let root = cloudime_platform::resources::bundled_root();
        self.theme_names = cloudime_platform::list_themes(root.as_deref())
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        if self
            .theme_selected
            .as_ref()
            .is_some_and(|name| !self.theme_names.contains(name))
        {
            self.theme_selected = None;
        }
    }

    /// 扫一遍双键拼音方案目录，并定下当前方案：目录空（或不存在）先把内置样例写出来。
    /// 顺带列一遍辅助码方案（`AuxiliaryCodes\`）与当前选的那份。
    fn refresh_schemes(&mut self) {
        let Some(dir) = cloudime_platform::input_schemes::double_keys_dir() else {
            self.scheme_entries.clear();
            self.scheme_current = None;
            self.auxiliary_files.clear();
            self.auxiliary_selected = None;
            self.auxiliary_mode = cloudime_core::auxiliary::AuxiliaryMode::PerChar;
            self.scheme_mixture_input = true;
            self.candidate_auxiliary = false;
            self.key_map_reference = cloudime_platform::input_schemes::KeyMapReference::Off;
            self.key_map_hotkey = cloudime_platform::input_schemes::KeyMapHotkey::default();
            return;
        };
        if let Err(error) = cloudime_platform::input_schemes::ensure_sample(&dir) {
            crate::log::warn(format!("写双键拼音样例失败: {error}"));
        }
        self.scheme_entries = cloudime_platform::input_schemes::list(&dir);
        self.scheme_current =
            cloudime_platform::input_schemes::resolve_current(&dir, &self.scheme_entries);
        self.auxiliary_files = cloudime_platform::input_schemes::list_auxiliary(&dir);
        self.auxiliary_selected = cloudime_platform::input_schemes::read_auxiliary(&dir);
        self.auxiliary_mode = cloudime_platform::input_schemes::read_auxiliary_mode(&dir);
        self.scheme_mixture_input = cloudime_platform::input_schemes::read_mixture_input(&dir);
        self.candidate_auxiliary = cloudime_platform::input_schemes::read_candidate_auxiliary(&dir);
        self.key_map_reference = cloudime_platform::input_schemes::read_key_map_reference(&dir);
        self.key_map_hotkey = cloudime_platform::input_schemes::read_key_map_hotkey(&dir);
    }

    /// 扫一遍形码方案目录，定下当前方案并读几个开关。
    fn refresh_shape_schemes(&mut self) {
        let Some(dir) = cloudime_platform::input_schemes::shape_code_dir() else {
            self.shape_entries.clear();
            self.shape_current = None;
            self.shape_options = cloudime_platform::input_schemes::ShapeOptions::default();
            self.shape_key_map_reference = cloudime_platform::input_schemes::KeyMapReference::Off;
            self.shape_key_map_hotkey = cloudime_platform::input_schemes::KeyMapHotkey::default();
            return;
        };
        self.shape_entries = cloudime_platform::input_schemes::list_shapes(&dir);
        self.shape_current =
            cloudime_platform::input_schemes::resolve_shape_current(&dir, &self.shape_entries);
        self.shape_options = cloudime_platform::input_schemes::read_shape_options(&dir);
        self.shape_key_map_reference =
            cloudime_platform::input_schemes::read_key_map_reference(&dir);
        self.shape_key_map_hotkey = cloudime_platform::input_schemes::read_key_map_hotkey(&dir);
    }

    /// 换当前形码方案：写形码目录 `use_input_scheme.cfg` 的 `scheme` 行。
    fn pick_shape_scheme(&mut self, index: usize) {
        let Some(entry) = self.shape_entries.get(index) else {
            return;
        };
        let (id, label) = (entry.id.clone(), entry.label());
        let Some(dir) = cloudime_platform::input_schemes::shape_code_dir() else {
            self.notice.error = Some("找不到安装目录，换不了形码方案。".to_owned());
            return;
        };
        match cloudime_platform::input_schemes::set_shape_current(&dir, &id) {
            Ok(()) => {
                self.shape_current = Some(id);
                self.notice.note = Some(format!("形码方案已记下「{label}」；点「应用方案」生效。"));
            }
            Err(error) => {
                self.notice.error = Some(format!("写 use_input_scheme.cfg 失败：{error}"));
            }
        }
    }

    /// 形码的某个开关：写 `use_input_scheme.cfg` 的一行，再让 Server 重读。
    fn set_shape_option(&mut self, key: &str, on: bool, label: &str) {
        let Some(dir) = cloudime_platform::input_schemes::shape_code_dir() else {
            self.notice.error = Some("找不到安装目录，改不了。".to_owned());
            return;
        };
        match cloudime_platform::input_schemes::set_shape_option(&dir, key, on) {
            Ok(()) => {
                self.shape_options = cloudime_platform::input_schemes::read_shape_options(&dir);
                let state = if on { "打开" } else { "关闭" };
                self.reload_scheme_for_server(&format!("已{state}「{label}」；"));
            }
            Err(error) => {
                self.notice.error = Some(format!("写 use_input_scheme.cfg 失败：{error}"));
            }
        }
    }

    /// 形码的「键位映射参考」显示方式：写 `use_input_scheme.cfg` 的 `key_map_reference` 行，再让 Server 重读。
    fn set_shape_key_map_reference(
        &mut self,
        mode: cloudime_platform::input_schemes::KeyMapReference,
    ) {
        let Some(dir) = cloudime_platform::input_schemes::shape_code_dir() else {
            self.notice.error = Some("找不到安装目录，改不了。".to_owned());
            return;
        };
        match cloudime_platform::input_schemes::set_shape_key_map_reference(&dir, mode) {
            Ok(()) => {
                self.shape_key_map_reference = mode;
                self.reload_scheme_for_server(&format!("键位映射参考：{}；", mode.label()));
            }
            Err(error) => {
                self.notice.error = Some(format!("写 use_input_scheme.cfg 失败：{error}"));
            }
        }
    }

    /// 形码的「键位映射参考组合键」：同上，只写 `key_map_hotkey` 那一行。
    fn set_shape_key_map_hotkey(&mut self, hotkey: cloudime_platform::input_schemes::KeyMapHotkey) {
        let Some(dir) = cloudime_platform::input_schemes::shape_code_dir() else {
            self.notice.error = Some("找不到安装目录，改不了。".to_owned());
            return;
        };
        match cloudime_platform::input_schemes::set_shape_key_map_hotkey(&dir, hotkey) {
            Ok(()) => {
                self.shape_key_map_hotkey = hotkey;
                self.reload_scheme_for_server(&format!("键位映射参考组合键：{}；", hotkey.value()));
            }
            Err(error) => {
                self.notice.error = Some(format!("写 use_input_scheme.cfg 失败：{error}"));
            }
        }
    }

    /// 「应用形码方案」：重新扫一遍，再把 `input_schemes` 原样写一遍让 Server 重读。
    fn apply_shape_scheme(&mut self) {
        self.refresh_shape_schemes();
        self.reload_scheme_for_server("已应用形码方案；");
    }

    /// 打开形码方案目录。
    fn open_shape_scheme_dir(&mut self) {
        let Some(dir) = cloudime_platform::input_schemes::shape_code_dir() else {
            self.notice.error = Some("找不到安装目录。".to_owned());
            return;
        };
        if let Err(error) = std::fs::create_dir_all(&dir) {
            crate::log::warn(format!("建形码方案目录失败: {error}"));
        }
        crate::panel::controls::open_with_explorer(&dir.to_string_lossy());
    }

    /// 方案 / 辅助码方案一改：把 `input_schemes` **原样再写一遍**，Server 才会顺着配置热加载重读方案文件。
    fn reload_scheme_for_server(&mut self, prefix: &str) {
        let scheme = self.config.input.input_schemes;
        self.save("input", "input_schemes", scheme.key());
        self.notice.note = Some(format!("{prefix}输入法服务会重读方案文件。"));
    }

    /// 换当前双键拼音方案：写 `use_input_scheme.cfg`（`config.toml` 只管「哪一类输入方案」，不动它）。
    fn pick_dual_key_scheme(&mut self, index: usize) {
        let Some(entry) = self.scheme_entries.get(index) else {
            return;
        };
        let (id, label) = (entry.id.clone(), entry.label());
        let Some(dir) = cloudime_platform::input_schemes::double_keys_dir() else {
            self.notice.error = Some("找不到安装目录，换不了方案。".to_owned());
            return;
        };
        match cloudime_platform::input_schemes::set_current(&dir, &id) {
            Ok(()) => {
                self.scheme_current = Some(id);
                self.notice.note = Some(format!("双键拼音已记下「{label}」；点「应用方案」生效。"));
            }
            Err(error) => {
                self.notice.error = Some(format!("写 use_input_scheme.cfg 失败：{error}"));
            }
        }
    }

    /// 「应用方案」：把 `input_schemes` **原样再写一遍** —— 文件 mtime 一变，Server 就顺着「配置热加载」
    /// 那条路重读方案文件并重挂表（同值也写，否则 Server 不会重读）。**方案文件本身不做热加载**。
    /// 顺便**重启输入法服务**：方案里 `WordBank` 指的词库只有重新装配才接得上（热加载不重装配词库）。
    fn apply_dual_key_scheme(&mut self) {
        self.refresh_schemes();
        let scheme = self.config.input.input_schemes;
        self.save("input", "input_schemes", scheme.key());
        self.notice.note = match crate::server::restart() {
            Ok(()) => Some("已应用：正在重启输入法服务（顺带重新装配词库）。".to_owned()),
            Err(message) => {
                self.notice.error = Some(format!("已写入配置，但重启输入法服务失败：{message}"));
                None
            }
        };
    }

    /// 「使用辅助码」开关：改写当前方案文件的 `[Auxiliary] UsingAuxiliaryCodes`，再让 Server 重读。
    fn set_auxiliary_codes(&mut self, on: bool) {
        let Some(path) = self.scheme_current.as_ref().and_then(|current| {
            self.scheme_entries
                .iter()
                .find(|entry| &entry.id == current)
                .map(|entry| entry.path.clone())
        }) else {
            self.notice.error = Some("还没有正在使用的方案，先点「刷新方案」。".to_owned());
            return;
        };
        if let Err(error) = cloudime_platform::input_schemes::set_using_auxiliary_codes(&path, on) {
            self.notice.error = Some(format!("写方案文件失败：{error}"));
            return;
        }
        self.refresh_schemes();
        // 方案文件本身不热加载：把 `input_schemes` 原样再写一遍，Server 才会重读它
        let mut prefix = format!("已{}辅助码", if on { "打开" } else { "关闭" });
        if on && self.auxiliary_selected.is_none() {
            // 下拉里不再有「（不使用）」：打开开关时自动选列表第一份，写进 use_input_scheme.cfg。
            if let Some(name) = self.auxiliary_files.first().cloned()
                && let Some(dir) = cloudime_platform::input_schemes::double_keys_dir()
                && cloudime_platform::input_schemes::set_auxiliary(&dir, Some(&name)).is_ok()
            {
                self.auxiliary_selected = Some(name.clone());
                prefix.push_str(&format!("（已自动选「{name}」）"));
            } else {
                prefix.push_str("（AuxiliaryCodes\\ 下还没有辅助码表）");
            }
        }
        prefix.push('；');
        self.reload_scheme_for_server(&prefix);
    }

    /// 「中英文混合输入」（双键拼音那份）：写 `use_input_scheme.cfg` 的 `mixture_input` 行，再让 Server 重读。
    fn set_scheme_mixture_input(&mut self, on: bool) {
        let Some(dir) = cloudime_platform::input_schemes::double_keys_dir() else {
            self.notice.error = Some("找不到安装目录，改不了。".to_owned());
            return;
        };
        match cloudime_platform::input_schemes::set_mixture_input(&dir, on) {
            Ok(()) => {
                self.scheme_mixture_input = on;
                let state = if on { "打开" } else { "关闭" };
                self.reload_scheme_for_server(&format!("已{state}双键拼音的中英文混合输入；"));
            }
            Err(error) => {
                self.notice.error = Some(format!("写 use_input_scheme.cfg 失败：{error}"));
            }
        }
    }

    /// 「辅助码方案」下拉：写 `use_input_scheme.cfg` 的 `auxiliary` 行（只列文件，是否使用由开关控制）。
    fn pick_auxiliary_scheme(&mut self, index: usize) {
        let Some(name) = self.auxiliary_files.get(index).cloned() else {
            return;
        };
        let Some(dir) = cloudime_platform::input_schemes::double_keys_dir() else {
            self.notice.error = Some("找不到安装目录，换不了辅助码方案。".to_owned());
            return;
        };
        match cloudime_platform::input_schemes::set_auxiliary(&dir, Some(&name)) {
            Ok(()) => {
                self.auxiliary_selected = Some(name.clone());
                self.reload_scheme_for_server(&format!("辅助码方案已记下「{name}」；"));
            }
            Err(error) => {
                self.notice.error = Some(format!("写 use_input_scheme.cfg 失败：{error}"));
            }
        }
    }

    /// 「辅助码怎么对」下拉：写 `use_input_scheme.cfg` 的 `auxiliary_mode` 行，再让 Server 重读。
    fn pick_auxiliary_mode(&mut self, index: usize) {
        let mode = cloudime_platform::input_schemes::MODES
            .get(index)
            .copied()
            .unwrap_or_default();
        let Some(dir) = cloudime_platform::input_schemes::double_keys_dir() else {
            self.notice.error = Some("找不到安装目录，换不了辅助码的匹配方式。".to_owned());
            return;
        };
        match cloudime_platform::input_schemes::set_auxiliary_mode(&dir, mode) {
            Ok(()) => {
                self.auxiliary_mode = mode;
                let label = cloudime_platform::input_schemes::mode_label(mode);
                self.reload_scheme_for_server(&format!("辅助码匹配方式已记下「{label}」；"));
            }
            Err(error) => {
                self.notice.error = Some(format!("写 use_input_scheme.cfg 失败：{error}"));
            }
        }
    }

    /// 「在候选项显示辅助码」：写 `use_input_scheme.cfg` 的 `candidate_auxiliary` 行，再让 Server 重读。
    fn set_candidate_auxiliary(&mut self, on: bool) {
        let Some(dir) = cloudime_platform::input_schemes::double_keys_dir() else {
            self.notice.error = Some("找不到安装目录，改不了。".to_owned());
            return;
        };
        match cloudime_platform::input_schemes::set_candidate_auxiliary(&dir, on) {
            Ok(()) => {
                self.candidate_auxiliary = on;
                let state = if on { "打开" } else { "关闭" };
                self.reload_scheme_for_server(&format!("已{state}「在候选项显示辅助码」；"));
            }
            Err(error) => {
                self.notice.error = Some(format!("写 use_input_scheme.cfg 失败：{error}"));
            }
        }
    }

    /// 「键位映射参考」开关：写 `use_input_scheme.cfg` 的 `key_map_reference` 行，再让 Server 重读。
    fn set_key_map_reference(&mut self, mode: cloudime_platform::input_schemes::KeyMapReference) {
        let Some(dir) = cloudime_platform::input_schemes::double_keys_dir() else {
            self.notice.error = Some("找不到安装目录，改不了。".to_owned());
            return;
        };
        match cloudime_platform::input_schemes::set_key_map_reference(&dir, mode) {
            Ok(()) => {
                self.key_map_reference = mode;
                self.reload_scheme_for_server(&format!("键位映射参考：{}；", mode.label()));
            }
            Err(error) => {
                self.notice.error = Some(format!("写 use_input_scheme.cfg 失败：{error}"));
            }
        }
    }

    /// 「键位映射参考组合键」：同上，只是写 `key_map_hotkey` 那一行。
    fn set_key_map_hotkey(&mut self, hotkey: cloudime_platform::input_schemes::KeyMapHotkey) {
        let Some(dir) = cloudime_platform::input_schemes::double_keys_dir() else {
            self.notice.error = Some("找不到安装目录，改不了。".to_owned());
            return;
        };
        match cloudime_platform::input_schemes::set_key_map_hotkey(&dir, hotkey) {
            Ok(()) => {
                self.key_map_hotkey = hotkey;
                self.reload_scheme_for_server(&format!("键位映射参考组合键：{}；", hotkey.value()));
            }
            Err(error) => {
                self.notice.error = Some(format!("写 use_input_scheme.cfg 失败：{error}"));
            }
        }
    }

    /// 打开双键拼音方案目录：不存在就建，空目录先写出内置样例（免得打开一看是空的）。
    fn open_dual_key_scheme_dir(&mut self) {
        let Some(dir) = cloudime_platform::input_schemes::double_keys_dir() else {
            self.notice.error = Some("找不到用户目录（%APPDATA%）。".to_owned());
            return;
        };
        if let Err(error) = cloudime_platform::input_schemes::ensure_sample(&dir) {
            crate::log::warn(format!("写双键拼音样例失败: {error}"));
        }
        crate::panel::controls::open_with_explorer(&dir.to_string_lossy());
    }

    /// 选中某个主题：读进草稿，清掉「新建」名字框。
    fn select_theme(&mut self, name: &str) {
        self.theme_new_name.clear();
        self.theme_selected = Some(name.to_owned());
        let root = cloudime_platform::resources::bundled_root();
        match cloudime_platform::find_theme(root.as_deref(), name) {
            Some(entry) => match ThemeFile::load(&entry.path) {
                Ok(theme) => {
                    self.theme_draft = theme;
                    self.theme_status = format!("已载入 {}。", entry.path.display());
                }
                Err(error) => {
                    self.theme_status = format!("读 {} 失败：{error}", entry.path.display());
                }
            },
            None => self.theme_status = format!("找不到主题「{name}」。"),
        }
    }

    /// 软件默认主题（`Themes\default.json`，找不到就用内置缺省）：「新建主题」拿它当底。
    fn default_theme_draft() -> ThemeFile {
        let root = cloudime_platform::resources::bundled_root();
        cloudime_platform::find_theme(root.as_deref(), cloudime_platform::DEFAULT_THEME_FILE)
            .and_then(|entry| ThemeFile::load(&entry.path).ok())
            .unwrap_or_default()
    }

    /// 「确认保存」：草稿写到用户目录 `%APPDATA%\CloudIME\Themes\<名字>.json`。
    /// **只存不换** —— 要让三个窗口换上它，还得点「应用主题」。
    fn save_theme(&mut self) {
        let stem = match theme_stem(&self.theme_new_name, self.theme_selected.as_deref()) {
            Ok(stem) => stem,
            Err(reason) => {
                self.theme_status = reason;
                return;
            }
        };
        let Some(dir) =
            cloudime_platform::dirs::user_dir().map(|dir| dir.join(cloudime_platform::THEMES_DIR))
        else {
            self.theme_status = "找不到用户目录（%APPDATA%），主题存不了。".to_owned();
            return;
        };
        let path = dir.join(format!("{stem}.json"));
        if let Err(error) = self.theme_draft.save(&path) {
            self.theme_status = format!("写主题文件失败：{error}");
            return;
        }
        self.theme_new_name.clear();
        self.theme_selected = Some(stem.clone());
        self.refresh_theme_names();
        self.theme_status = format!(
            "已保存到 {}；点「应用主题」让三个窗口换上。",
            path.display()
        );
    }

    /// 「应用主题」：把选中的主题写进 `[theme] curr_theme`，再**立刻重启输入法服务**——
    /// 新实例起来后按配置换上它。重启（而不是等热加载）是为了稳：脚本临时换过的主题（`cloudime.apply_theme`
    /// / 动作表 `theme`）只活在本进程里，热加载会保留它，重启才会清掉、让配置里的这一份说了算。
    fn apply_theme(&mut self) {
        let Some(name) = self.theme_selected.clone() else {
            self.theme_status =
                "先在「选择主题」里选一份，或保存一份新的，再点「应用主题」。".to_owned();
            return;
        };
        let value = format!("{name}.json");
        self.save("theme", "curr_theme", value.as_str());
        self.theme_status = match crate::server::restart() {
            Ok(()) => format!("已应用「{name}」并重启输入法服务：几秒后三个窗口换上它。"),
            Err(message) => format!("已写入配置，但重启输入法服务失败：{message}"),
        };
    }

    fn page_content(&self, context: &mut ViewContext<Self>) -> View {
        match self.page.as_str() {
            "candidates" => candidates::view(self, context),
            "dictionaries" => dictionaries::view(self, context),
            "phrase" => phrase::view(self, context),
            "scripts" => scripts::view(self, context),
            "theme" => theme::view(self, context),
            "translate" => translate::view(self, context),
            "debugging" => debugging::view(self, context),
            _ => input::view(self, context),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_typed_name_wins_and_drops_the_json_suffix() {
        assert_eq!(
            theme_stem("my-theme.json", Some("default")),
            Ok("my-theme".to_owned())
        );
    }

    #[test]
    fn an_empty_name_falls_back_to_the_selected_theme() {
        assert_eq!(theme_stem("  ", Some("custom")), Ok("custom".to_owned()));
        assert_eq!(theme_stem("", None), Err("先给主题起个名字。".to_owned()));
    }

    #[test]
    fn the_reserved_names_are_rejected() {
        for name in ["default", "default.json", "Default", "panic", "PANIC.json"] {
            assert!(theme_stem(name, None).is_err(), "{name} 应该被拒");
        }
    }
}
