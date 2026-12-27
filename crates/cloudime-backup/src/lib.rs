//! 配置备份：把用户数据导出成无密码 zip，或从 zip 恢复到本机。
//!
//! 包内固定布局：`manifest.json`（应用名 + 格式版本）、`user-words/UserWordBank.db`、
//! `phrases/user-phrases.db`（只含 `user` 表的短语库）、`scripts/…`、`word-banks/…`、
//! `settings/config.toml`（及 `intelligent-symbol.json` / `ids.toml`，存在才带）、
//! `themes/…`、`dictionaries/…`（用户下载的本地词典）。
//!
//! 设置页与 `cloudime-mcp-server` 共用这一份实现：前者用 [`Paths::current`]，
//! 后者按自己的命令行目录参数构造 [`Paths`]。

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use cloudime_learning::user_word_bank;
use cloudime_platform::{Config, PhraseStore, ThemeFile, WordBank};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const MANIFEST_FILE: &str = "manifest.json";
const APP: &str = "CloudIME";
const FORMAT_VERSION: u32 = 1;

const USER_WORDS: &str = "user-words/UserWordBank.db";
const PHRASES: &str = "phrases/user-phrases.db";
const SCRIPTS: &str = "scripts";
const WORD_BANKS: &str = "word-banks";
const SETTINGS: &str = "settings";
const THEMES: &str = "themes";
const DICTIONARIES: &str = "dictionaries";

const SETTINGS_FILES: [&str; 3] = ["config.toml", "intelligent-symbol.json", "ids.toml"];

/// 单个文件与整个压缩包解压后的安全上限，防坏包 / 压缩炸弹。
const MAX_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// 一次导出 / 导入实际处理的文件数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    /// 处理的文件数。
    pub files: usize,
}

/// 本机与配置备份相关的根目录。
#[derive(Debug, Clone)]
pub struct Paths {
    /// 随包根（安装目录）：其下有 `WordBank\`、`Scripts\`、`LocalDictionary\`。
    pub root: PathBuf,

    /// 用户数据目录 `%APPDATA%\CloudIME`：配置文件在这里。
    pub user_dir: PathBuf,

    /// 用户下载的本地词典目录 `%LOCALAPPDATA%\CloudIME\LocalDictionary`。
    pub local_dictionary_dir: PathBuf,
}

impl Paths {
    /// 本机当前用户的目录约定。
    pub fn current() -> Self {
        let user_dir = cloudime_platform::dirs::user_dir()
            .or_else(|| {
                cloudime_platform::dirs::config_path()
                    .and_then(|path| path.parent().map(Path::to_path_buf))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        let root = cloudime_platform::resources::bundled_root().unwrap_or_else(|| user_dir.clone());
        let local_dictionary_dir = cloudime_platform::dirs::local_dictionary_dir()
            .unwrap_or_else(|| user_dir.join("LocalDictionary"));
        Self {
            root,
            user_dir,
            local_dictionary_dir,
        }
    }

    /// 配置文件 `config.toml` 的路径。
    pub fn config_path(&self) -> PathBuf {
        self.user_dir.join("config.toml")
    }

    fn user_word_bank(&self) -> PathBuf {
        let config = Config::load(&self.config_path()).unwrap_or_default();
        WordBank::locate(&self.root).user_file(&config.word_bank)
    }

    fn scripts_dir(&self) -> PathBuf {
        self.root.join("Scripts")
    }

    fn word_bank_dir(&self) -> PathBuf {
        self.root.join("WordBank")
    }

    fn themes_dir(&self) -> PathBuf {
        self.user_dir.join("Themes")
    }
}

/// 导出一份配置备份到 `destination`（覆盖已有文件）。
pub fn export(destination: &Path) -> Result<Summary, String> {
    export_to(destination, &Paths::current())
}

/// 按给定的目录约定导出一份配置备份到 `destination`（覆盖已有文件）。
pub fn export_to(destination: &Path, paths: &Paths) -> Result<Summary, String> {
    if let Some(parent) = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|error| format!("创建导出目录失败：{error}"))?;
    }
    let temporary = destination.with_file_name(format!(
        ".{}.part-{}",
        destination
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default(),
        std::process::id()
    ));
    let result = (|| -> Result<Summary, String> {
        let (files, phrase_temp) = collect_backup_files(paths)?;
        let outcome = (|| -> Result<Summary, String> {
            let count = files.len();
            let manifest = serde_json::json!({
                "app": APP,
                "version": FORMAT_VERSION,
                "exported_at": jiff::Zoned::now().strftime("%Y-%m-%d %H:%M:%S").to_string(),
                "files": count,
            });
            let file =
                File::create(&temporary).map_err(|error| format!("创建压缩包失败：{error}"))?;
            let mut zip = ZipWriter::new(file);
            zip.start_file(MANIFEST_FILE, file_options())
                .map_err(zip_error)?;
            let manifest = serde_json::to_string_pretty(&manifest)
                .map_err(|error| format!("生成配置清单失败：{error}"))?;
            zip.write_all(manifest.as_bytes())
                .map_err(|error| format!("写入压缩包失败：{error}"))?;

            for (name, source) in &files {
                zip.start_file(name.as_str(), file_options())
                    .map_err(zip_error)?;
                let mut input = File::open(source)
                    .map_err(|error| format!("打不开 {}：{error}", source.display()))?;
                io::copy(&mut input, &mut zip)
                    .map_err(|error| format!("写入压缩包失败：{error}"))?;
            }
            zip.finish()
                .map_err(|error| format!("生成压缩包失败：{error}"))?;
            fs::rename(&temporary, destination)
                .map_err(|error| format!("保存压缩包失败：{error}"))?;
            Ok(Summary { files: count })
        })();
        let _ = fs::remove_file(&phrase_temp);
        outcome
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// 按与导出配置相同的文件集合算内容指纹（不含 `manifest.json` 的导出时间），
/// 供在线配置同步判断本机配置有没有变化。
pub fn fingerprint_local(paths: &Paths) -> Result<String, String> {
    let (files, phrase_temp) = collect_backup_files(paths)?;
    let result = fingerprint_files(&files);
    let _ = fs::remove_file(&phrase_temp);
    result
}

/// 算一份配置备份 zip 的内容指纹（忽略 `manifest.json` 的导出时间），
/// 与 [`fingerprint_local`] 用同一套算法。
pub fn fingerprint_archive(path: &Path) -> Result<String, String> {
    let file = File::open(path).map_err(|error| format!("打不开配置文件：{error}"))?;
    let archive =
        ZipArchive::new(file).map_err(|error| format!("不是有效的 zip 配置文件：{error}"))?;
    fingerprint_archive_reader(archive)
}

/// 同 [`fingerprint_archive`]，直接算内存里一份 zip 字节的内容指纹。
pub fn fingerprint_archive_bytes(bytes: &[u8]) -> Result<String, String> {
    let archive = ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|error| format!("不是有效的 zip 配置文件：{error}"))?;
    fingerprint_archive_reader(archive)
}

fn fingerprint_archive_reader<R: Read + std::io::Seek>(
    mut archive: ZipArchive<R>,
) -> Result<String, String> {
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(zip_error)?;
        if entry.encrypted() {
            return Err("配置文件带密码，只支持无密码 zip".to_owned());
        }
        let name = entry
            .name()
            .map_err(|error| format!("压缩包文件名不是 UTF-8：{error}"))?
            .replace('\\', "/");
        if entry.is_dir() || !is_recognized(&name) || name == MANIFEST_FILE {
            continue;
        }
        let mut body = Vec::new();
        entry
            .read_to_end(&mut body)
            .map_err(|error| format!("读压缩包里的 {name} 失败：{error}"))?;
        entries.push((name, body));
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    entries.dedup_by(|left, right| left.0 == right.0);
    let mut hasher = Sha256::new();
    for (name, body) in &entries {
        hash_entry(&mut hasher, name, body);
    }
    Ok(hex(&hasher.finalize()))
}

fn collect_backup_files(paths: &Paths) -> Result<(Vec<(String, PathBuf)>, PathBuf), String> {
    let phrase_temp = work_file("phrases.db");
    let result = (|| -> Result<Vec<(String, PathBuf)>, String> {
        let mut files: Vec<(String, PathBuf)> = Vec::new();

        let user_bank = paths.user_word_bank();
        if user_bank.is_file() {
            files.push((USER_WORDS.to_owned(), user_bank));
        }

        let phrase_store = PhraseStore::locate(&paths.root);
        let phrases = phrase_store
            .load(false)
            .map_err(|error| format!("读取用户短语失败：{error}"))?;
        PhraseStore::export_user(&phrase_temp, &phrases)
            .map_err(|error| format!("打包用户短语失败：{error}"))?;
        files.push((PHRASES.to_owned(), phrase_temp.clone()));

        collect_files(&paths.scripts_dir(), SCRIPTS, &mut files)?;

        let bank = WordBank::locate(&paths.root);
        for entry in bank.imported() {
            if entry.path.is_file() {
                files.push((format!("{WORD_BANKS}/{}", entry.file), entry.path));
            }
        }

        for name in SETTINGS_FILES {
            let source = paths.user_dir.join(name);
            if source.is_file() {
                files.push((format!("{SETTINGS}/{name}"), source));
            }
        }

        collect_files(&paths.themes_dir(), THEMES, &mut files)?;
        collect_files(&paths.local_dictionary_dir, DICTIONARIES, &mut files)?;

        files.sort_by(|left, right| left.0.cmp(&right.0));
        files.dedup_by(|left, right| left.0 == right.0);
        Ok(files)
    })();
    match result {
        Ok(files) => Ok((files, phrase_temp)),
        Err(error) => {
            let _ = fs::remove_file(&phrase_temp);
            Err(error)
        }
    }
}

fn fingerprint_files(files: &[(String, PathBuf)]) -> Result<String, String> {
    let mut hasher = Sha256::new();
    for (name, path) in files {
        let body =
            fs::read(path).map_err(|error| format!("读 {} 失败：{error}", path.display()))?;
        hash_entry(&mut hasher, name, &body);
    }
    Ok(hex(&hasher.finalize()))
}

fn hash_entry(hasher: &mut Sha256, name: &str, body: &[u8]) {
    hasher.update(name.as_bytes());
    hasher.update([0u8]);
    hasher.update((body.len() as u64).to_le_bytes());
    hasher.update(body);
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 从 `source` 导入一份配置备份。
pub fn import(source: &Path) -> Result<Summary, String> {
    import_from(source, &Paths::current())
}

/// 按给定的目录约定从 `source` 导入一份配置备份。
pub fn import_from(source: &Path, paths: &Paths) -> Result<Summary, String> {
    let staging = work_dir();
    let result = (|| -> Result<Summary, String> {
        fs::create_dir_all(&staging).map_err(|error| format!("创建临时目录失败：{error}"))?;
        let file = File::open(source).map_err(|error| format!("打不开配置文件：{error}"))?;
        let mut archive =
            ZipArchive::new(file).map_err(|error| format!("不是有效的 zip 配置文件：{error}"))?;
        let mut total = 0u64;
        let mut extracted = 0usize;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(zip_error)?;
            if entry.encrypted() {
                return Err("配置文件带密码，只支持无密码 zip".to_owned());
            }
            let name = entry
                .name()
                .map_err(|error| format!("压缩包文件名不是 UTF-8：{error}"))?
                .replace('\\', "/");
            let Some(enclosed) = entry.enclosed_name() else {
                return Err("压缩包里有不安全的文件路径".to_owned());
            };
            if entry.is_dir() || !is_recognized(&name) {
                continue;
            }
            if entry.size() > MAX_ENTRY_BYTES {
                return Err(format!("压缩包里的 {name} 太大"));
            }
            total = total.saturating_add(entry.size());
            if total > MAX_TOTAL_BYTES {
                return Err("配置文件解压后太大".to_owned());
            }
            let target = staging.join(&enclosed);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|error| format!("创建临时目录失败：{error}"))?;
            }
            let mut output =
                File::create(&target).map_err(|error| format!("展开压缩包失败：{error}"))?;
            io::copy(&mut entry, &mut output)
                .map_err(|error| format!("展开压缩包失败：{error}"))?;
            extracted += 1;
        }
        if extracted == 0 {
            return Err("配置文件里没有可导入的数据".to_owned());
        }

        let manifest_text = fs::read_to_string(staging.join(MANIFEST_FILE))
            .map_err(|_| "配置文件缺少 manifest.json，不是云朵配置备份".to_owned())?;
        let manifest: serde_json::Value = serde_json::from_str(&manifest_text)
            .map_err(|error| format!("配置文件清单不合法：{error}"))?;
        if manifest.get("app").and_then(serde_json::Value::as_str) != Some(APP) {
            return Err("不是云朵输入法的配置备份".to_owned());
        }
        if manifest.get("version").and_then(serde_json::Value::as_u64)
            != Some(u64::from(FORMAT_VERSION))
        {
            return Err("不支持的配置备份版本".to_owned());
        }

        let phrases_path = staging.join(PHRASES);
        let phrases = if phrases_path.is_file() {
            Some(
                PhraseStore::import_file(&phrases_path)
                    .map_err(|error| format!("配置包里的用户短语不合法：{error}"))?,
            )
        } else {
            None
        };
        let user_words_path = staging.join(USER_WORDS);
        if user_words_path.is_file() {
            user_word_bank::load(&user_words_path)
                .map_err(|error| format!("配置包里的用户自造词不合法：{error}"))?;
        }
        let config_path = staging.join(SETTINGS).join("config.toml");
        let imported_config = if config_path.is_file() {
            Some(
                Config::load(&config_path)
                    .map_err(|error| format!("配置包里的 config.toml 不合法：{error}"))?,
            )
        } else {
            None
        };
        let staged_themes = staging.join(THEMES);
        let mut theme_files = Vec::new();
        collect_relative_files(&staged_themes, Path::new(""), &mut theme_files)?;
        for (relative, path) in &theme_files {
            if path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
            {
                ThemeFile::load(path).map_err(|error| {
                    format!("配置包里的主题 {} 不合法：{error}", relative.display())
                })?;
            }
        }
        let staged_banks = staging.join(WORD_BANKS);
        let mut bank_files = Vec::new();
        collect_relative_files(&staged_banks, Path::new(""), &mut bank_files)?;
        for (relative, _) in &bank_files {
            if relative.components().count() != 1 {
                return Err(format!("配置包里的词库路径不合法：{}", relative.display()));
            }
            let name = relative
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            if WordBank::is_builtin(name) {
                return Err(format!("配置包里的词库文件名与内置词库冲突：{name}"));
            }
        }

        let mut applied = 0usize;
        for name in SETTINGS_FILES {
            let source = staging.join(SETTINGS).join(name);
            if source.is_file() {
                copy_file(&source, &paths.user_dir.join(name))?;
                applied += 1;
            }
        }
        applied += copy_tree_overwrite(&staging.join(SCRIPTS), &paths.scripts_dir())?;
        applied += copy_tree_overwrite(&staged_banks, &paths.word_bank_dir())?;
        applied += copy_tree_overwrite(&staged_themes, &paths.themes_dir())?;
        applied += copy_tree_overwrite(&staging.join(DICTIONARIES), &paths.local_dictionary_dir)?;
        if let Some(phrases) = phrases {
            PhraseStore::locate(&paths.root)
                .save_user(&phrases)
                .map_err(|error| format!("恢复用户短语失败：{error}"))?;
            applied += 1;
        }
        if user_words_path.is_file() {
            let bank_config = imported_config
                .as_ref()
                .map(|config| config.word_bank.clone())
                .unwrap_or_else(|| {
                    Config::load(&paths.config_path())
                        .unwrap_or_default()
                        .word_bank
                });
            let target = WordBank::locate(&paths.root).user_file(&bank_config);
            copy_file(&user_words_path, &target)?;
            applied += 1;
        }
        Ok(Summary { files: applied })
    })();
    let _ = fs::remove_dir_all(&staging);
    result
}

fn is_recognized(name: &str) -> bool {
    name == MANIFEST_FILE
        || name == USER_WORDS
        || name == PHRASES
        || [SCRIPTS, WORD_BANKS, SETTINGS, THEMES, DICTIONARIES]
            .iter()
            .any(|prefix| name.starts_with(&format!("{prefix}/")))
}

fn file_options() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)
}

fn zip_error(error: zip::result::ZipError) -> String {
    format!("压缩包处理失败：{error}")
}

fn collect_files(
    dir: &Path,
    archive_prefix: &str,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("读目录 {} 失败：{error}", dir.display())),
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| format!("读 {} 失败：{error}", path.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if file_type.is_dir() {
            collect_files(&path, &format!("{archive_prefix}/{name}"), out)?;
        } else if file_type.is_file() {
            out.push((format!("{archive_prefix}/{name}"), path));
        }
    }
    Ok(())
}

fn collect_relative_files(
    dir: &Path,
    base: &Path,
    out: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<(), String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("读目录 {} 失败：{error}", dir.display())),
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| format!("读 {} 失败：{error}", path.display()))?;
        let relative = base.join(entry.file_name());
        if file_type.is_dir() {
            collect_relative_files(&path, &relative, out)?;
        } else if file_type.is_file() {
            out.push((relative, path));
        }
    }
    Ok(())
}

fn copy_tree_overwrite(source: &Path, destination: &Path) -> Result<usize, String> {
    let mut files = Vec::new();
    collect_relative_files(source, Path::new(""), &mut files)?;
    let mut count = 0usize;
    for (relative, path) in files {
        copy_file(&path, &destination.join(relative))?;
        count += 1;
    }
    Ok(count)
}

fn copy_file(source: &Path, target: &Path) -> Result<(), String> {
    if let Some(parent) = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|error| format!("创建目录失败：{error}"))?;
    }
    fs::copy(source, target).map_err(|error| format!("写入 {} 失败：{error}", target.display()))?;
    Ok(())
}

fn work_file(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "cloudime-config-{}-{}-{name}",
        std::process::id(),
        unique_suffix()
    ))
}

fn work_dir() -> PathBuf {
    std::env::temp_dir().join(format!(
        "cloudime-config-import-{}-{}",
        std::process::id(),
        unique_suffix()
    ))
}

fn unique_suffix() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloudime_core::CustomPhrase;
    use cloudime_learning::user_word_bank::{BankWord, WordLanguage};
    use std::collections::BTreeMap;

    fn fixture(name: &str) -> (PathBuf, Paths) {
        let root = std::env::temp_dir().join(format!(
            "cloudime-config-backup-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = Paths {
            root: root.join("app"),
            user_dir: root.join("user"),
            local_dictionary_dir: root.join("local"),
        };
        fs::create_dir_all(&paths.root).unwrap();
        fs::create_dir_all(&paths.user_dir).unwrap();
        fs::create_dir_all(&paths.local_dictionary_dir).unwrap();
        (root, paths)
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    #[test]
    fn round_trips_all_user_categories() {
        let (root, paths) = fixture("roundtrip");
        let mut words = BTreeMap::new();
        words.insert(
            "云朵".to_owned(),
            BankWord::new(WordLanguage::Chinese, "yun duo".to_owned(), 1000.0),
        );
        user_word_bank::save(&paths.user_word_bank(), &words).unwrap();
        PhraseStore::locate(&paths.root)
            .save_user(&[CustomPhrase {
                code: "aa".to_owned(),
                text: "你好".to_owned(),
                title: Some("问候".to_owned()),
                position: 1,
            }])
            .unwrap();
        write(&paths.scripts_dir().join("demo/demo.lua"), "-- demo");
        write(&paths.scripts_dir().join("demo/saved/state.txt"), "keep me");
        write(&paths.word_bank_dir().join("extra.tsv"), "词\tci\t100\n");
        write(&paths.config_path(), "[input]\nuse_jian_pin = false\n");
        write(&paths.user_dir.join("intelligent-symbol.json"), "{}");
        write(&paths.user_dir.join("ids.toml"), "[font]\n");
        write(
            &paths.themes_dir().join("Mine.json"),
            r##"{"candidate":{"background":"#FF112233"}}"##,
        );
        write(
            &paths.local_dictionary_dir.join("dictionaries.list"),
            "中文=zh.db\n",
        );
        fs::write(paths.local_dictionary_dir.join("zh.db"), b"dict").unwrap();

        let archive = root.join("backup.zip");
        let exported = export_to(&archive, &paths).unwrap();
        assert!(exported.files >= 9, "{}", exported.files);
        assert!(archive.is_file());

        // 清掉 / 改坏原数据，再导入应恢复。
        user_word_bank::save(&paths.user_word_bank(), &BTreeMap::new()).unwrap();
        PhraseStore::locate(&paths.root).save_user(&[]).unwrap();
        fs::remove_dir_all(paths.scripts_dir()).unwrap();
        fs::remove_file(paths.word_bank_dir().join("extra.tsv")).unwrap();
        write(&paths.config_path(), "[input]\nuse_jian_pin = true\n");
        fs::remove_dir_all(paths.themes_dir()).unwrap();
        fs::remove_file(paths.local_dictionary_dir.join("zh.db")).unwrap();

        let imported = import_from(&archive, &paths).unwrap();
        assert!(imported.files >= 9, "{}", imported.files);
        let loaded_words = user_word_bank::load(&paths.user_word_bank()).unwrap();
        assert!(loaded_words["云朵"].weight() >= 1000.0);
        let phrases = PhraseStore::locate(&paths.root).load(false).unwrap();
        assert_eq!(phrases.len(), 1);
        assert_eq!(phrases[0].text, "你好");
        assert_eq!(phrases[0].title.as_deref(), Some("问候"));
        assert_eq!(
            fs::read_to_string(paths.scripts_dir().join("demo/saved/state.txt")).unwrap(),
            "keep me"
        );
        assert!(paths.word_bank_dir().join("extra.tsv").is_file());
        assert!(
            fs::read_to_string(paths.config_path())
                .unwrap()
                .contains("use_jian_pin = false")
        );
        assert!(paths.themes_dir().join("Mine.json").is_file());
        assert_eq!(
            fs::read(paths.local_dictionary_dir.join("zh.db")).unwrap(),
            b"dict"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn local_fingerprint_matches_exported_archive_and_tracks_changes() {
        let (root, paths) = fixture("fingerprint");
        write(&paths.config_path(), "[input]\nuse_jian_pin = false\n");
        PhraseStore::locate(&paths.root)
            .save_user(&[CustomPhrase {
                code: "aa".to_owned(),
                text: "你好".to_owned(),
                title: None,
                position: 1,
            }])
            .unwrap();
        let archive = root.join("fingerprint.zip");
        export_to(&archive, &paths).unwrap();
        let local = fingerprint_local(&paths).unwrap();
        let remote = fingerprint_archive(&archive).unwrap();
        assert_eq!(local, remote);
        // manifest 的导出时间不参与指纹：再导出一次仍然相同。
        export_to(&archive, &paths).unwrap();
        assert_eq!(fingerprint_archive(&archive).unwrap(), local);
        // 配置内容变化后指纹跟着变。
        write(&paths.config_path(), "[input]\nuse_jian_pin = true\n");
        assert_ne!(fingerprint_local(&paths).unwrap(), local);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_archives_without_a_valid_manifest_without_touching_files() {
        let (root, paths) = fixture("bad-manifest");
        write(&paths.config_path(), "keep");
        let archive = root.join("bad.zip");
        let file = File::create(&archive).unwrap();
        let mut zip = ZipWriter::new(file);
        zip.start_file("settings/config.toml", file_options())
            .unwrap();
        zip.write_all(b"overwrite").unwrap();
        zip.finish().unwrap();

        let error = import_from(&archive, &paths).unwrap_err();
        assert!(error.contains("manifest.json"), "{error}");
        assert_eq!(fs::read_to_string(paths.config_path()).unwrap(), "keep");
        let _ = fs::remove_dir_all(root);
    }
}
