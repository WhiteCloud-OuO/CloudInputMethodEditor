//! 词库页的数据来源：目录里的第三方词库、移除与导入。
//!
//! 随包的 `Dict.db` / `UserWordBank.db` 是内置词库，始终加载，不列在页面里；
//! 页面只列用户导入的第三方词库。移除不真删，挪进 `WordBank\removed\`。

use std::path::{Path, PathBuf};

use cloudime_platform::{WordBank, WordBankFile};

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

/// 逐个导入 `.db` 词库；跳过非 `.db` 与内置同名文件，返回汇总文本。
pub(crate) fn import(bank: &WordBank, sources: &[PathBuf]) -> String {
    let mut lines = Vec::new();
    let mut succeeded = 0;
    for source in sources {
        let is_db = source
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("db"));
        if !is_db {
            lines.push(format!("{} 不是 .db 词库文件，已跳过。", source.display()));
            continue;
        }
        let file_name = source
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if WordBank::is_builtin(file_name) {
            lines.push(format!(
                "{} 与内置词库同名，已跳过；请改名后再导入。",
                source.display()
            ));
            continue;
        }
        match cloudime_core::dictionary::import::import(source, &bank.dir) {
            Ok(imported) => {
                succeeded += 1;
                lines.push(format!(
                    "已导入「{}」，共 {} 条。",
                    imported.name, imported.entries
                ));
            }
            Err(error) => {
                lines.push(format!("{} 导入失败：{error}", source.display()));
            }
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
    fn import_skips_non_db_files() {
        let (root, bank) = temp_bank("import");
        let source = root.join("note.txt");
        std::fs::write(&source, "x").unwrap();
        let summary = import(&bank, &[source]);
        assert!(summary.contains("成功 0 个"));
        assert!(summary.contains("不是 .db"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
