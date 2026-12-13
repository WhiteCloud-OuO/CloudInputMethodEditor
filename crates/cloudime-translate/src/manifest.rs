//! `LocalDictionary\dictionaries.list`：一行一个 `显示名=文件名`，给设置页的「本地词典」下拉用。
//! 用户目录的清单优先，其次是安装目录的清单；同名的文件以用户目录那份为准。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// 清单里的一项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// 设置页上显示的名字（等号左边）。
    pub name: String,

    /// 文件名（等号右边，相对清单目录）。
    pub file: String,
}

/// 本地词典清单。
#[derive(Debug, Clone, Default)]
pub struct Manifest {
    /// 清单目录，按优先级从高到低。
    dirs: Vec<PathBuf>,

    /// 清单里的项，按文件里的顺序。
    items: Vec<Item>,
}

impl Manifest {
    /// 清单文件名。
    pub const FILE: &'static str = "dictionaries.list";

    /// 从单个目录读清单。文件不在 / 读不了就是空清单（设置页显示为空、翻译功能不可用），不报错。
    pub fn load(dir: impl Into<PathBuf>) -> Self {
        Self::load_layered([dir.into()])
    }

    /// 从多个目录读清单：前面的目录优先，同名文件不会重复列出。
    pub fn load_layered(dirs: impl IntoIterator<Item = PathBuf>) -> Self {
        let dirs: Vec<PathBuf> = dirs.into_iter().collect();
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for dir in &dirs {
            for item in read_items(dir) {
                if seen.insert(item.file.clone()) {
                    items.push(item);
                }
            }
        }
        Self { dirs, items }
    }

    /// 清单目录（最高优先级的那个）。
    pub fn dir(&self) -> &Path {
        self.dirs.first().map_or(Path::new(""), PathBuf::as_path)
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 一个文件名的完整路径：先在清单目录里找实际存在的文件，找不到就按最高优先级目录拼。
    pub fn path_of(&self, file: &str) -> PathBuf {
        for dir in &self.dirs {
            let path = dir.join(file);
            if path.is_file() {
                return path;
            }
        }
        self.dir().join(file)
    }

    /// 文件对应的显示名；清单里没有就是 `None`（设置页回落到文件名）。
    pub fn name_of(&self, file: &str) -> Option<&str> {
        self.items
            .iter()
            .find(|item| item.file == file)
            .map(|item| item.name.as_str())
    }
}

/// 往用户清单里加 / 改一条（按文件名），只写这一份目录。
pub fn upsert(dir: impl Into<PathBuf>, name: &str, file: &str) -> std::io::Result<()> {
    let dir = dir.into();
    let mut items = read_items(&dir);
    match items.iter_mut().find(|item| item.file == file) {
        Some(item) => item.name = name.to_owned(),
        None => items.push(Item {
            name: name.to_owned(),
            file: file.to_owned(),
        }),
    }
    save_items(&dir, &items)
}

/// 从用户清单里删掉一条；本来就没有也算成功。
pub fn remove_file(dir: impl Into<PathBuf>, file: &str) -> std::io::Result<()> {
    let dir = dir.into();
    let mut items = read_items(&dir);
    let before = items.len();
    items.retain(|item| item.file != file);
    if items.len() == before {
        return Ok(());
    }
    save_items(&dir, &items)
}

/// 只写用户目录自己的清单（不合并随包那份）。
fn save_items(dir: &Path, items: &[Item]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(Manifest::FILE);
    let temp = path.with_extension("list.tmp");
    let mut text = String::new();
    for item in items {
        text.push_str(&item.name);
        text.push('=');
        text.push_str(&item.file);
        text.push('\n');
    }
    std::fs::write(&temp, text)?;
    if let Err(error) = std::fs::rename(&temp, &path) {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

fn read_items(dir: &Path) -> Vec<Item> {
    let path = dir.join(Manifest::FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "本地词典清单读不了");
            Vec::new()
        }
    }
}

/// 拆清单文本：`显示名=文件名` 的行；空行与 `#` 跳过，坏行警告后跳过。
fn parse(text: &str) -> Vec<Item> {
    let mut items = Vec::new();
    for (number, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, file)) = line.split_once('=') else {
            tracing::warn!(
                line = number + 1,
                "本地词典清单这行看不懂（要 `显示名=文件名`），跳过"
            );
            continue;
        };
        let (name, file) = (name.trim(), file.trim());
        if name.is_empty() || file.is_empty() {
            continue;
        }
        items.push(Item {
            name: name.to_owned(),
            file: file.to_owned(),
        });
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_names_and_files_in_order() {
        let items = parse("# 注释\n\n英语词典=glossary-en.qj\n西语词典 = glossary-es.qj \n坏行\n");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "英语词典");
        assert_eq!(items[0].file, "glossary-en.qj");
        assert_eq!(items[1].name, "西语词典");
        assert_eq!(items[1].file, "glossary-es.qj");
    }

    #[test]
    fn a_missing_manifest_reads_as_empty() {
        let manifest = Manifest::load(std::env::temp_dir().join("cloudime-no-such-dir"));
        assert!(manifest.is_empty());
        assert_eq!(manifest.name_of("a.qj"), None);
    }

    #[test]
    fn layered_manifests_prefer_the_user_directory() {
        let root =
            std::env::temp_dir().join(format!("cloudime-manifest-layered-{}", std::process::id()));
        let bundled = root.join("bundled");
        let user = root.join("user");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&bundled).unwrap();
        std::fs::create_dir_all(&user).unwrap();
        std::fs::write(
            bundled.join(Manifest::FILE),
            "英语词典=glossary-en.db\n德语词典=glossary-de.qj\n",
        )
        .unwrap();
        std::fs::write(user.join(Manifest::FILE), "我的德语=glossary-de.qj\n").unwrap();
        std::fs::write(user.join("glossary-de.qj"), b"user").unwrap();
        std::fs::write(bundled.join("glossary-en.db"), b"en").unwrap();

        let manifest = Manifest::load_layered([user.clone(), bundled.clone()]);
        let files: Vec<&str> = manifest
            .items()
            .iter()
            .map(|item| item.file.as_str())
            .collect();
        assert_eq!(files, ["glossary-de.qj", "glossary-en.db"]);
        assert_eq!(manifest.name_of("glossary-de.qj"), Some("我的德语"));
        assert_eq!(
            manifest.path_of("glossary-de.qj"),
            user.join("glossary-de.qj")
        );
        assert_eq!(
            manifest.path_of("glossary-en.db"),
            bundled.join("glossary-en.db")
        );

        upsert(&user, "德语词典", "glossary-de.qj").unwrap();
        remove_file(&user, "glossary-de.qj").unwrap();
        assert!(
            !std::fs::read_to_string(user.join(Manifest::FILE))
                .unwrap()
                .contains("glossary-de.qj")
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
