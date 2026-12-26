//! 调试页：输入统计、实验性开关、线程数，以及日志 / 数据目录入口。
//!
//! 统计只读本机数据目录里的 `usage.tsv` / `user-vocab.tsv`；日志打包交给 PowerShell 的
//! `Compress-Archive`，不为此引入压缩库。

use std::path::{Path, PathBuf};

use cloud_ui::MessageDialog;
use cloudime_core::{UsageSummary, VocabularySummary};
use cloudime_learning::{UsageStats, VocabularyBook};
use cloudime_platform::{LogLevel, PhraseStore, WordBank};
use jiff::Zoned;
use windows::Win32::Foundation::HWND;

use crate::config;
use crate::file_dialog::{OpenFile, Outcome, SaveFile};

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
    pub(crate) verbose_log: bool,
    pub(crate) learning: bool,
    pub(crate) record_vocabulary: bool,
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
            verbose_log: general.log_level == LogLevel::Debug,
            learning: general.learning,
            record_vocabulary: general.vocabulary,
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

    pub(crate) fn set_verbose_log(&mut self, value: bool) {
        let level = if value {
            LogLevel::Debug
        } else {
            LogLevel::Info
        };
        match config::set_value("general", "log_level", level.key()) {
            Ok(()) => {
                self.verbose_log = value;
                self.notice = "".to_owned();
            }
            Err(error) => self.notice = error,
        }
    }

    pub(crate) fn set_learning(&mut self, value: bool) {
        self.learning = save_bool("general", "learning", value, &mut self.notice);
    }

    pub(crate) fn set_record_vocabulary(&mut self, value: bool) {
        self.record_vocabulary = save_bool("general", "vocabulary", value, &mut self.notice);
    }

    pub(crate) fn set_input_log(&mut self, value: bool) {
        self.input_log = save_bool("general", "input_log", value, &mut self.notice);
    }

    pub(crate) fn open_data_dir(&mut self) {
        crate::shell::open_with_explorer(&data_dir().to_string_lossy());
        self.notice = "已打开数据目录。".to_owned();
    }

    pub(crate) fn open_log_dir(&mut self) {
        let Some(dir) = log_dir() else {
            self.notice = "拿不到日志目录。".to_owned();
            return;
        };
        crate::shell::open_with_explorer(&dir.to_string_lossy());
        self.notice = "已打开日志目录。".to_owned();
    }

    /// 导出配置备份：用户自造词、短语、脚本及数据、词库、设置、主题与词典。
    pub(crate) fn export_config(&mut self, owner: HWND) {
        let path = match SaveFile::new("导出配置")
            .filter("云朵配置备份（.zip）", &["zip"])
            .default_name(format!(
                "cloudime-config-{}.zip",
                Zoned::now().strftime("%Y-%m-%d")
            ))
            .default_extension("zip")
            .show(owner)
        {
            Outcome::Selected(paths) if !paths.is_empty() => paths[0].clone(),
            Outcome::Selected(_) => {
                self.notice = "导出配置：没有选择文件。".to_owned();
                return;
            }
            Outcome::Cancelled => {
                self.notice = "导出配置：已取消。".to_owned();
                return;
            }
            Outcome::Failed(error) => {
                self.notice = format!("导出配置：{error}");
                return;
            }
        };
        match crate::config_backup::export(&path) {
            Ok(summary) => {
                self.notice.clear();
                export_done_dialog(summary.files, &path).show();
            }
            Err(error) => self.notice = format!("导出配置失败：{error}"),
        }
    }

    /// 导入配置备份：先确认，再覆盖本机用户数据并重启输入法服务。
    pub(crate) fn import_config(&mut self, owner: HWND) -> bool {
        let path = match OpenFile::new("导入配置")
            .filter("云朵配置备份（.zip）", &["zip"])
            .show(owner)
        {
            Outcome::Selected(paths) if !paths.is_empty() => paths[0].clone(),
            Outcome::Selected(_) => {
                self.notice = "导入配置：没有选择文件。".to_owned();
                return false;
            }
            Outcome::Cancelled => {
                self.notice = "导入配置：已取消。".to_owned();
                return false;
            }
            Outcome::Failed(error) => {
                self.notice = format!("导入配置：{error}");
                return false;
            }
        };
        let mut dialog = MessageDialog::new(
            "导入配置",
            "导入配置会覆盖现有的用户自造词、用户短语、用户脚本及数据、用户词库、软件设置、用户主题和用户词典，确定继续吗？",
            "query",
            &["取消", "导入"],
        );
        style_dialog(&mut dialog);
        if dialog.show() != 1 {
            self.notice = "已取消导入配置。".to_owned();
            return false;
        }
        crate::server::flush_learning();
        match crate::config_backup::import(&path) {
            Ok(summary) => {
                self.notice.clear();
                let restart = crate::server::restart();
                import_done_dialog(summary.files, restart).show();
                true
            }
            Err(error) => {
                self.notice = format!("导入配置失败：{error}");
                false
            }
        }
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

    /// 重置学习数据：确认后请 Server 清空内存与磁盘上的个人学习数据，成功后刷新本页统计。
    pub(crate) fn reset_learning(&mut self) {
        let mut dialog = MessageDialog::new(
            "重置学习数据",
            "会清空本机全部学习数据：词频、用户词、自造词、输入串选择、个人 n-gram、敲错纠正、个人英文词、形码用户词、生词本与输入统计。配置、短语、脚本、词库和输入日志不受影响，且无法恢复。确定继续吗？",
            "query",
            &["取消", "重置"],
        );
        style_dialog(&mut dialog);
        if dialog.show() != 1 {
            self.notice = "已取消重置学习数据。".to_owned();
            return;
        }
        match crate::server::reset_learning() {
            Ok(()) => {
                *self = Self::load();
                self.notice = "已重置学习数据。".to_owned();
            }
            Err(error) => self.notice = format!("重置学习数据失败：{error}"),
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
        crate::shell::open_with_explorer(REPOSITORY_URL);
        self.notice = "已在浏览器打开项目页面。".to_owned();
    }

    pub(crate) fn open_manual(&mut self) {
        self.notice = open_document("tutorial.md", "使用手册");
    }

    pub(crate) fn open_thanks(&mut self) {
        self.notice = open_document("thanks.md", "致谢清单");
    }
}

fn style_dialog(dialog: &mut MessageDialog) {
    crate::ui_theme::style_dialog(&mut dialog.style);
    dialog.style.button_background = Some(crate::ui_theme::BUTTON_BACKGROUND_COLOR);
    dialog.style.button_border = Some(crate::ui_theme::BUTTON_BORDER);
    dialog.style.button_text_color = Some(crate::ui_theme::BUTTON_TEXT_COLOR);
    dialog.style.button_background_hovered = Some(crate::ui_theme::ACCENT);
    dialog.style.button_text_color_hovered = Some(crate::ui_theme::BUTTON_TEXT_COLOR_HOVERED);
    dialog.style.button_border_hovered = Some(crate::ui_theme::BUTTON_BORDER_HOVERED);
}

fn success_dialog(title: &str, text: String) -> MessageDialog {
    let mut dialog = MessageDialog::new(title, text, "success", &["确定"]);
    style_dialog(&mut dialog);
    dialog
}

/// 导出配置成功提示：绿色打勾图标 + 一个「确定」按钮。
fn export_done_dialog(files: usize, path: &Path) -> MessageDialog {
    success_dialog(
        "导出配置",
        format!("已导出 {files} 个文件到 {}。", path.display()),
    )
}

/// 导入配置成功提示：绿色打勾图标 + 一个「确定」按钮。
fn import_done_dialog(files: usize, restart: Result<(), String>) -> MessageDialog {
    let text = match restart {
        Ok(()) => format!("已导入 {files} 个文件，输入法服务正在重启以应用新配置。"),
        Err(error) => format!("已导入 {files} 个文件，但重启输入法服务失败：{error}"),
    };
    success_dialog("导入配置", text)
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
            *notice = "".to_owned();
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
    crate::shell::open_document(&path);
    format!("已打开{label}。")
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
    fn export_done_dialog_shows_success_icon_and_path() {
        let dialog = export_done_dialog(7, Path::new(r"D:\backup\cloudime.zip"));
        assert_eq!(dialog.title, "导出配置");
        assert_eq!(dialog.icon, "success");
        assert_eq!(dialog.buttons, ["确定"]);
        assert!(dialog.text.contains("7 个文件"));
        assert!(dialog.text.contains(r"D:\backup\cloudime.zip"));
    }

    #[test]
    fn import_done_dialog_shows_success_icon_and_counts() {
        let dialog = import_done_dialog(5, Ok(()));
        assert_eq!(dialog.title, "导入配置");
        assert_eq!(dialog.icon, "success");
        assert_eq!(dialog.buttons, ["确定"]);
        assert!(dialog.text.contains("5 个文件"));
        assert!(dialog.text.contains("重启"));

        let failed = import_done_dialog(5, Err("管道不存在".to_owned()));
        assert_eq!(failed.icon, "success");
        assert!(failed.text.contains("管道不存在"));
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
