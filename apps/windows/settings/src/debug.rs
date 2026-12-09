//! 调试页：输入统计、实验性开关、线程数，以及日志 / 数据目录入口。
//!
//! 统计只读本机数据目录里的 `usage.tsv` / `user-vocab.tsv`；日志打包交给 PowerShell 的
//! `Compress-Archive`，不为此引入压缩库。

use std::path::{Path, PathBuf};

use cloudime_core::{UsageSummary, VocabularySummary};
use cloudime_learning::{UsageStats, VocabularyBook};
use cloudime_platform::{LogLevel, MAX_ZHIYI_THREADS, MIN_ZHIYI_THREADS, PhraseStore, WordBank};
use jiff::Zoned;

use crate::config;

const VERSION: &str = env!("CLOUDIME_VERSION");
const BUILD: &str = match option_env!("CLOUDIME_BUILD") {
    Some(build) => build,
    None => "本地构建",
};
const REPOSITORY_URL: &str = "https://github.com/WhiteCloud-OuO/CloudInputMethodEditor";

pub(crate) struct DebugPage {
    pub(crate) auto_disable: bool,
    pub(crate) show_bar: bool,
    pub(crate) auto_hide_bar: bool,
    pub(crate) prefer_gpu: bool,
    pub(crate) zhiyi_threads: i64,
    pub(crate) verbose_log: bool,
    pub(crate) learning: bool,
    pub(crate) input_log: bool,
    /// 统计表：今天 / 最近一周 / 累计。
    pub(crate) usage_rows: Vec<Vec<String>>,
    pub(crate) since: String,
    pub(crate) vocabulary: String,
    /// 数据与组件说明，整段显示。
    pub(crate) data_text: String,
    pub(crate) notice: String,
}

impl DebugPage {
    pub(crate) fn load() -> Self {
        let config = config::load();
        let general = &config.general;
        let debugging = &config.debugging;
        let data_dir = data_dir();
        let root = cloudime_platform::resources::bundled_root().unwrap_or_else(|| data_dir.clone());
        let today = Zoned::now().date();
        let usage = UsageStats::open(data_dir.join("usage.tsv")).summary_on(today);
        let vocabulary = VocabularyBook::open(data_dir.join("user-vocab.tsv")).summary_on(today);
        Self {
            auto_disable: debugging.auto_disable_without_text_input,
            show_bar: config.status_bar.show_status_bar,
            auto_hide_bar: debugging.auto_hide_float_tool_bar,
            prefer_gpu: debugging.prefer_gpu_model,
            zhiyi_threads: config.candidate.zhiyi_threads() as i64,
            verbose_log: general.log_level == LogLevel::Debug,
            learning: general.learning,
            input_log: general.input_log,
            usage_rows: usage_rows(&usage),
            since: since_line(&usage),
            vocabulary: vocabulary_line(&vocabulary),
            data_text: data_lines(&data_dir, &root),
            notice: String::new(),
        }
    }

    pub(crate) fn set_auto_disable(&mut self, value: bool) {
        self.auto_disable = save_bool(
            "debugging",
            "auto_disable_without_text_input",
            value,
            &mut self.notice,
        );
    }

    pub(crate) fn set_show_bar(&mut self, value: bool) {
        self.show_bar = save_bool("status_bar", "show_status_bar", value, &mut self.notice);
    }

    pub(crate) fn set_auto_hide_bar(&mut self, value: bool) {
        self.auto_hide_bar = save_bool(
            "debugging",
            "auto_hide_float_tool_bar",
            value,
            &mut self.notice,
        );
    }

    pub(crate) fn set_prefer_gpu(&mut self, value: bool) {
        self.prefer_gpu = save_bool("debugging", "prefer_gpu_model", value, &mut self.notice);
    }

    pub(crate) fn set_verbose_log(&mut self, value: bool) {
        let level = if value {
            LogLevel::Debug
        } else {
            LogLevel::Info
        };
        match config::set_value("general", "log_level", level.key()) {
            Ok(()) => {
                self.verbose_log = value;
                self.notice = "已保存，输入法将自动加载。".to_owned();
            }
            Err(error) => self.notice = error,
        }
    }

    pub(crate) fn set_learning(&mut self, value: bool) {
        self.learning = save_bool("general", "learning", value, &mut self.notice);
    }

    pub(crate) fn set_input_log(&mut self, value: bool) {
        self.input_log = save_bool("general", "input_log", value, &mut self.notice);
    }

    pub(crate) fn set_threads(&mut self, value: i64) {
        let threads = value.clamp(MIN_ZHIYI_THREADS as i64, MAX_ZHIYI_THREADS as i64);
        match config::set_value("candidate", "zhiyi_threads", threads) {
            Ok(()) => {
                self.zhiyi_threads = threads;
                self.notice = "已保存，输入法将自动加载。".to_owned();
            }
            Err(error) => self.notice = error,
        }
    }

    pub(crate) fn open_data_dir(&mut self) {
        open_with_explorer(&data_dir().to_string_lossy());
        self.notice = "已打开数据目录。".to_owned();
    }

    pub(crate) fn open_log_dir(&mut self) {
        let Some(dir) = log_dir() else {
            self.notice = "拿不到日志目录。".to_owned();
            return;
        };
        open_with_explorer(&dir.to_string_lossy());
        self.notice = "已打开日志目录。".to_owned();
    }

    /// 把日志目录与 `config.toml` 打成 zip 放到桌面，并在资源管理器里选中。
    pub(crate) fn export_logs(&mut self) {
        let Some(logs) = log_dir() else {
            self.notice = "拿不到日志目录，导不了。".to_owned();
            return;
        };
        let mut sources = vec![format!("'{}\\*'", logs.display())];
        let config_path = config::path();
        if config_path.is_file() {
            sources.push(format!("'{}'", config_path.display()));
        }
        let zip_name = format!("cloudime-logs-{}.zip", Zoned::now().strftime("%Y-%m-%d"));
        let script = format!(
            "$zip = Join-Path ([Environment]::GetFolderPath('Desktop')) '{zip_name}'\n\
             Compress-Archive -Path {} -DestinationPath $zip -Force\n\
             explorer.exe \"/select,`\"$zip`\"\"\n",
            sources.join(",")
        );
        let script_path = std::env::temp_dir().join("cloudime-export-logs.ps1");
        if let Err(error) = std::fs::write(&script_path, script) {
            self.notice = format!("写导出脚本失败：{error}");
            return;
        }
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let spawned = std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&script_path)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        match spawned {
            Ok(_) => self.notice = "正在把日志打包到桌面…".to_owned(),
            Err(error) => self.notice = format!("导出日志失败：{error}"),
        }
    }

    pub(crate) fn clear_input_log(&mut self) {
        let log = data_dir().join("input-log.jsonl");
        match std::fs::remove_file(&log) {
            Ok(()) => self.notice = "已清空输入日志。".to_owned(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.notice = "输入日志不存在，无需清空。".to_owned();
            }
            Err(error) => self.notice = format!("清空输入日志失败：{error}"),
        }
    }

    pub(crate) fn open_repository(&mut self) {
        open_with_explorer(REPOSITORY_URL);
        self.notice = "已在浏览器打开项目页面。".to_owned();
    }

    pub(crate) fn open_manual(&mut self) {
        self.notice = open_document("tutorial.md", "使用手册");
    }

    pub(crate) fn open_thanks(&mut self) {
        self.notice = open_document("thanks.md", "致谢清单");
    }
}

/// `%APPDATA%\CloudIME`（配置文件所在目录）。
fn data_dir() -> PathBuf {
    config::path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn save_bool(section: &str, key: &str, value: bool, notice: &mut String) -> bool {
    match config::set_value(section, key, value) {
        Ok(()) => {
            *notice = "已保存，输入法将自动加载。".to_owned();
            value
        }
        Err(error) => {
            *notice = error;
            !value
        }
    }
}

fn usage_rows(usage: &UsageSummary) -> Vec<Vec<String>> {
    [
        ("今天", &usage.today),
        ("最近一周", &usage.week),
        ("累计", &usage.total),
    ]
    .into_iter()
    .map(|(label, values)| {
        vec![
            label.to_owned(),
            group_digits(values.hanzi),
            group_digits(values.words),
            group_digits(values.english_words),
            group_digits(values.commits),
        ]
    })
    .collect()
}

fn since_line(summary: &UsageSummary) -> String {
    match &summary.since {
        Some(date) => format!(
            "从 {date} 开始，云朵输入法一共陪伴了您 {} 天。",
            summary.days
        ),
        None => "暂无输入记录。".to_owned(),
    }
}

fn vocabulary_line(summary: &VocabularySummary) -> String {
    if summary.seen == 0 {
        return "还没记录词汇：打中文时候选窗口里的词就是词汇的来源。".to_owned();
    }
    format!(
        "见过 {} 个词，上屏过 {} 个；本周新见 {} 个。",
        group_digits(summary.seen),
        group_digits(summary.committed),
        group_digits(summary.new_this_week)
    )
}

fn data_lines(data_dir: &Path, root: &Path) -> String {
    let bank = WordBank::locate(root);
    let files = bank.files();
    let main = bank
        .main()
        .map(|(stem, _)| stem)
        .unwrap_or_else(|| "无（回落样例）".to_owned());
    let phrases = PhraseStore::locate(root)
        .load(false)
        .map_or(0, |phrases| phrases.len());
    [
        format!(
            "词库目录 {}：{} 个文件，主词库 {}。",
            bank.dir.display(),
            files.len(),
            main
        ),
        format!("用户短语：{phrases} 条。"),
        format!(
            "随包数据：主词库{} · 语言模型{} · 基本模型{} · 知意模型{}。",
            yes_no(bank.path().is_file()),
            yes_no(root.join("data/generated/lm.qj").is_file()),
            yes_no(
                has_files(&root.join("Models"))
                    || has_files(&root.join("data/local_models"))
                    || has_files(&data_dir.join("local_models"))
            ),
            yes_no(
                root.join("Models/laya-zhen-long-l12-int8g/laya.int8g.onnx")
                    .is_file()
                    || data_dir.join("models/zhiyi-onnx/laya.int8g.onnx").is_file()
            ),
        ),
        format!("版本：{VERSION}（{BUILD}）。"),
    ]
    .join("\n")
}

fn yes_no(present: bool) -> &'static str {
    if present { "✅" } else { "❎" }
}

fn has_files(path: &Path) -> bool {
    std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some())
}

/// 千位分隔。
fn group_digits(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// 日志目录；没有就建出来（Server 没跑过时它还不存在）。
pub(crate) fn log_dir() -> Option<PathBuf> {
    let dir = cloudime_platform::dirs::log_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// 在资源管理器里打开目录或网址。
fn open_with_explorer(target: &str) {
    if let Err(error) = std::process::Command::new("explorer").arg(target).spawn() {
        crate::log::warn(format!("打开 {target} 失败：{error}"));
    }
}

/// 随包根下的文档；老版本安装包可能没有，返回一句给用户看的原因。
fn document_path(name: &str) -> Option<PathBuf> {
    let path = cloudime_platform::resources::bundled_root()?.join(name);
    path.is_file().then_some(path)
}

/// 用系统默认程序打开文档；没有默认打开方式时退回记事本。
fn open_document(name: &str, label: &str) -> String {
    let Some(path) = document_path(name) else {
        return format!("找不到{label}（{name}），老版本安装包可能没有。");
    };
    if has_open_association(&path) {
        open_with_explorer(&path.to_string_lossy());
    } else if let Err(error) = std::process::Command::new("notepad.exe").arg(&path).spawn() {
        return format!("打开{label}失败：{error}");
    }
    format!("已打开{label}。")
}

/// 这个文件类型在系统里有没有「默认打开方式」。
fn has_open_association(path: &Path) -> bool {
    use windows::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW};
    use windows::core::PCWSTR;

    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
        return false;
    };
    let extension: Vec<u16> = extension.encode_utf16().chain([0]).collect();
    let mut size = 0u32;
    let queried = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            PCWSTR(extension.as_ptr()),
            PCWSTR::null(),
            None,
            &mut size,
        )
    };
    queried.is_ok() && size > 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_are_grouped() {
        assert_eq!(group_digits(0), "0");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1000), "1,000");
        assert_eq!(group_digits(82_431), "82,431");
    }

    #[test]
    fn usage_rows_keep_columns_aligned() {
        let summary = UsageSummary {
            today: cloudime_core::Usage {
                hanzi: 1,
                words: 2,
                english_words: 3,
                commits: 4,
            },
            ..UsageSummary::default()
        };
        let rows = usage_rows(&summary);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], ["今天", "1", "2", "3", "4"]);
    }
}
