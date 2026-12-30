//! 词库页的数据来源：目录里的第三方词库、移除与导入。
//!
//! 随包的 `Dict.db` / `UserWordBank.db` 是内置词库，始终加载，不列在页面里；
//! 页面只列用户导入的第三方词库。移除不真删，挪进 `WordBank\removed\`。

use std::path::{Path, PathBuf};

use cloudime_learning::user_word_bank;
use cloudime_platform::{WordBank, WordBankFile};

use crate::config;
use crate::server::UserWordError;

/// 词库页「用户自造词」的一行。
pub(crate) struct UserWordRow {
    pub(crate) text: String,
    pub(crate) pinyin: String,
    pub(crate) language: String,
    pub(crate) weight: f64,
}

/// 用户自造词每页多少条：列表只放 10 行，页面不至于被自造词撑太长。
pub(crate) const USER_WORD_PAGE_SIZE: usize = 10;

/// 用户自造词库的完整路径（`[word_bank] user_file`，与 Server 同一套解析）。
pub(crate) fn user_word_bank_path() -> PathBuf {
    let config = config::load();
    bank().user_file(&config.word_bank)
}

/// 读用户自造词（按拼音 A–Z 排；没有拼音的英文词排最后、内部按词排）；文件不在 / 读不出来就当空表。
pub(crate) fn user_word_rows() -> Vec<UserWordRow> {
    // 自造词平时留在 Server 内存里、到点才落盘：读文件前先请它落盘，否则刚学的词看不到。
    crate::server::flush_learning();
    let path = user_word_bank_path();
    let Ok(words) = user_word_bank::load(&path) else {
        return Vec::new();
    };
    let mut rows: Vec<UserWordRow> = words
        .into_iter()
        .map(|(text, word)| UserWordRow {
            text,
            weight: word.weight(),
            pinyin: word.pinyin,
            language: word.language.as_str().to_owned(),
        })
        .collect();
    sort_user_word_rows(&mut rows);
    rows
}

/// 拼音首字母 A–Z：拼音为空的（英文自造词）排在最后。
fn sort_user_word_rows(rows: &mut [UserWordRow]) {
    rows.sort_by(|left, right| {
        left.pinyin
            .is_empty()
            .cmp(&right.pinyin.is_empty())
            .then_with(|| left.pinyin.to_lowercase().cmp(&right.pinyin.to_lowercase()))
            .then_with(|| left.text.cmp(&right.text))
    });
}

/// 改一条自造词的权重 / 删除它。优先让 Server 改内存并立即落盘；服务没在跑时直接改文件。
pub(crate) fn change_user_word(text: &str, weight: Option<f64>) -> Result<String, String> {
    match crate::server::user_word(text, weight) {
        Ok(()) => Ok(format!(
            "{}「{text}」，立即生效。",
            if weight.is_some() {
                "已更新"
            } else {
                "已删除"
            }
        )),
        Err(UserWordError::Rejected(message)) => Err(message),
        Err(UserWordError::Unreachable(_)) => {
            edit_user_word_file(&user_word_bank_path(), text, weight)
        }
    }
}

/// 直接改自造词库文件（Server 没在跑时用）。
fn edit_user_word_file(path: &Path, text: &str, weight: Option<f64>) -> Result<String, String> {
    let mut words =
        user_word_bank::load(path).map_err(|error| format!("读取用户自造词库失败：{error}"))?;
    match weight {
        Some(weight) => {
            let Some(word) = words.get_mut(text) else {
                return Err(format!("用户自造词库里没有「{text}」"));
            };
            word.set_weight(weight);
        }
        None => {
            if words.remove(text).is_none() {
                return Err(format!("用户自造词库里没有「{text}」"));
            }
        }
    }
    user_word_bank::save(path, &words).map_err(|error| format!("保存用户自造词库失败：{error}"))?;
    Ok(format!(
        "{}「{text}」，立即生效。",
        if weight.is_some() {
            "已更新"
        } else {
            "已删除"
        }
    ))
}

/// 页面表格里的一行。
pub(crate) struct BankRow {
    /// 词库名（元数据里的名字）。
    pub(crate) title: String,
    /// `N 条 · 许可证`，坏文件写「文件损坏」。
    pub(crate) detail: String,
    /// 文件名；移除时按它找。
    pub(crate) file: String,
}

/// 随包根；开发环境没有随包资源时退回 `%APPDATA%\CloudIME`（与旧设置页一致）。
fn root() -> PathBuf {
    cloudime_platform::resources::bundled_root()
        .or_else(|| {
            cloudime_platform::dirs::config_path()
                .and_then(|path| path.parent().map(Path::to_path_buf))
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 当前安装 / 数据目录下的词库目录。
pub(crate) fn bank() -> WordBank {
    WordBank::locate(&root())
}

/// 读取第三方词库列表。
pub(crate) fn rows(bank: &WordBank) -> Vec<BankRow> {
    bank.imported()
        .into_iter()
        .map(|file| {
            let detail = detail(&file);
            BankRow {
                title: file.name,
                detail,
                file: file.file,
            }
        })
        .collect()
}

fn detail(file: &WordBankFile) -> String {
    if file.broken {
        return "文件损坏，读不出来".to_owned();
    }
    let mut text = format!("{} 条", file.entries);
    if !file.license.is_empty() {
        text.push_str(" · ");
        text.push_str(&file.license);
    }
    text
}

/// 移除一个第三方词库：挪进 `WordBank\removed\`，不真删。
pub(crate) fn remove(bank: &WordBank, file: &str) -> Result<String, String> {
    if WordBank::is_builtin(file) {
        return Err(format!("「{file}」是内置词库，不能移除。"));
    }
    let Some(entry) = bank.files().into_iter().find(|(_, name, _)| name == file) else {
        return Err(format!("找不到词库「{file}」，可能在别处已经改过。"));
    };
    let removed = bank.dir.join("removed");
    std::fs::create_dir_all(&removed)
        .map_err(|error| format!("移除「{}」失败：{error}", entry.0))?;
    std::fs::rename(&entry.2, removed.join(&entry.1))
        .map_err(|error| format!("移除「{}」失败：{error}", entry.0))?;
    Ok(format!("已移除「{}」，输入法将自动更新。", entry.0))
}

/// 能自动转换的导入格式（`.db` 以外的第三方词库）。
const CONVERT_FORMATS: [&str; 8] = ["qj", "tsv", "txt", "yaml", "yml", "scel", "bcd", "bdict"];

/// 逐个导入词库：`.db` 直接校验后放进目录，其余格式先调随包的 `cloudime-dict-convert` 转成 `.db`。
/// 跳过不支持的格式与内置同名文件，返回汇总文本。
pub(crate) fn import(bank: &WordBank, sources: &[PathBuf]) -> String {
    let mut lines = Vec::new();
    let mut succeeded = 0;
    for source in sources {
        let extension = source
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let mut converted = false;
        let (db, cleanup) = if extension == "db" {
            (source.clone(), None)
        } else if CONVERT_FORMATS.contains(&extension.as_str()) {
            match convert_to_db(bank, source) {
                Ok((dir, out)) => {
                    converted = true;
                    (out, Some(dir))
                }
                Err(error) => {
                    lines.push(format!("{} 导入失败：{error}", source.display()));
                    continue;
                }
            }
        } else {
            lines.push(format!(
                "{} 不是支持的词库格式（.db / .qj / .tsv / .txt / Rime .yaml / 搜狗 .scel / 百度 .bcd），已跳过。",
                source.display()
            ));
            continue;
        };
        let file_name = db
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned();
        let builtin = WordBank::is_builtin(&file_name);
        if builtin {
            lines.push(format!(
                "{} 与内置词库同名，已跳过；请改名后再导入。",
                source.display()
            ));
        } else {
            match cloudime_core::dictionary::import::import(&db, &bank.dir) {
                Ok(imported) => {
                    succeeded += 1;
                    let verb = if converted {
                        "已转换并导入"
                    } else {
                        "已导入"
                    };
                    lines.push(format!(
                        "{verb}「{}」，共 {} 条。",
                        imported.name, imported.entries
                    ));
                }
                Err(error) => {
                    lines.push(format!("{} 导入失败：{error}", source.display()));
                }
            }
        }
        if let Some(dir) = cleanup {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    let mut summary = format!(
        "导入完成：成功 {succeeded} 个，失败 {} 个。",
        sources.len() - succeeded
    );
    if succeeded > 0 {
        summary.push_str("输入法将自动加载。");
    }
    if !lines.is_empty() {
        summary.push('\n');
        summary.push_str(&lines.join("\n"));
    }
    summary
}

/// 调随包的 `cloudime-dict-convert import` 把非 `.db` 的词库转成临时 `.db`，返回（临时目录、db 路径）。
fn convert_to_db(bank: &WordBank, source: &Path) -> Result<(PathBuf, PathBuf), String> {
    let installed = bank.dir.parent().unwrap_or(Path::new("."));
    let converter = installed.join("cloudime-dict-convert.exe");
    if !converter.is_file() {
        return Err(format!(
            "找不到词库转换工具 {}（安装目录里应随包带上）",
            converter.display()
        ));
    }
    let dir = std::env::temp_dir().join(format!("cloudime-import-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|error| format!("建临时目录失败：{error}"))?;
    let stem = source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("import");
    let out = dir.join(format!("{stem}.db"));
    let _ = std::fs::remove_file(&out);
    let mut command = std::process::Command::new(&converter);
    command
        .arg("import")
        .arg(source)
        .arg("--out")
        .arg(&out)
        .env("NO_COLOR", "1");
    // 只有文本格式可能缺拼音；scel / bcd / qj 自带读音，不用为它们加载整本 Dict.db。
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let lookup = bank.dir.join("Dict.db");
    if matches!(extension.as_str(), "tsv" | "txt" | "yaml" | "yml") && lookup.is_file() {
        command.arg("--lookup").arg(&lookup);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .map_err(|error| format!("启动词库转换工具失败：{error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("转换工具没有给出原因")
            .to_owned();
        return Err(format!("转换失败：{reason}"));
    }
    if !out.is_file() {
        return Err("转换工具没有写出 .db".to_owned());
    }
    Ok((dir, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_bank(name: &str) -> (PathBuf, WordBank) {
        let root = std::env::temp_dir().join(format!(
            "cloudime-settings-bank-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("WordBank")).unwrap();
        let bank = WordBank::locate(&root);
        (root, bank)
    }

    #[test]
    fn broken_file_is_listed_with_a_reason() {
        let (root, bank) = temp_bank("broken");
        std::fs::write(bank.dir.join("demo.db"), "not a db").unwrap();
        let rows = rows(&bank);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].file, "demo.db");
        assert_eq!(rows[0].detail, "文件损坏，读不出来");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remove_moves_imported_bank_into_removed() {
        let (root, bank) = temp_bank("remove");
        std::fs::write(bank.dir.join("demo.db"), "not a db").unwrap();
        let message = remove(&bank, "demo.db").unwrap();
        assert!(message.contains("已移除"));
        assert!(!bank.dir.join("demo.db").exists());
        assert!(bank.dir.join("removed").join("demo.db").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn builtin_banks_cannot_be_removed() {
        let (root, bank) = temp_bank("builtin");
        let error = remove(&bank, "Dict.db").unwrap_err();
        assert!(error.contains("内置词库"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn import_real_word_bank_copies_and_lists_it() {
        // 用仓库自带的样例词库跑一遍真实导入；没有样例数据时跳过（例如精简 clone）。
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../WordBank/Dict.db");
        if !source.is_file() {
            return;
        }
        let (root, bank) = temp_bank("real-import");
        let copy = root.join("demo-source.db");
        std::fs::copy(&source, &copy).unwrap();
        let summary = import(&bank, &[copy]);
        assert!(summary.contains("成功 1 个"), "{summary}");
        let rows = rows(&bank);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].file, "demo-source.db");
        assert!(rows[0].detail.contains("条"), "{}", rows[0].detail);
        assert!(!rows[0].detail.contains("损坏"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn import_reports_unsupported_formats_and_missing_converter() {
        let (root, bank) = temp_bank("import");
        let unsupported = root.join("note.csv");
        std::fs::write(&unsupported, "x").unwrap();
        let convertible = root.join("note.txt");
        std::fs::write(&convertible, "x").unwrap();
        let summary = import(&bank, &[unsupported, convertible]);
        assert!(summary.contains("成功 0 个"));
        assert!(summary.contains("不是支持的词库格式"));
        // 测试目录里没有 cloudime-dict-convert.exe：转换格式要报清楚，而不是静默跳过。
        assert!(summary.contains("找不到词库转换工具"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn user_rows_sort_by_pinyin_and_put_english_last() {
        let row = |text: &str, pinyin: &str| UserWordRow {
            text: text.to_owned(),
            pinyin: pinyin.to_owned(),
            language: if pinyin.is_empty() {
                "英文"
            } else {
                "中文"
            }
            .to_owned(),
            weight: 1.0,
        };
        let mut rows = vec![
            row("云朵", "yun duo"),
            row("github", ""),
            row("安装", "an zhuang"),
            row("阿里", "a li"),
        ];
        sort_user_word_rows(&mut rows);
        let texts: Vec<&str> = rows.iter().map(|row| row.text.as_str()).collect();
        assert_eq!(texts, ["阿里", "安装", "云朵", "github"]);
    }

    /// 服务没在跑时直接改文件：权重写成绝对值、重选次数清 0；删除要真的删掉。
    #[test]
    fn editing_the_user_word_file_sets_weight_and_removes() {
        use cloudime_learning::user_word_bank::{self, BankWord, WordLanguage};
        use std::collections::BTreeMap;

        let dir = std::env::temp_dir().join(format!(
            "cloudime-settings-user-bank-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("UserWordBank.db");
        let mut words = BTreeMap::new();
        words.insert(
            "云朵".to_owned(),
            BankWord::new(WordLanguage::Chinese, "yun duo".to_owned(), 100.0),
        );
        user_word_bank::save(&path, &words).unwrap();

        edit_user_word_file(&path, "云朵", Some(500.0)).unwrap();
        let loaded = user_word_bank::load(&path).unwrap();
        assert_eq!(loaded["云朵"].weight(), 500.0);

        edit_user_word_file(&path, "云朵", None).unwrap();
        assert!(user_word_bank::load(&path).unwrap().is_empty());
        assert!(edit_user_word_file(&path, "云朵", None).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
