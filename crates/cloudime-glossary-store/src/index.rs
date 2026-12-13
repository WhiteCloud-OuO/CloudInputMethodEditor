//! 下载索引：云朵主仓库里的 `assets/glossary/index.json`。

use serde::{Deserialize, Serialize};

/// 索引格式版本；格式变了就加一，旧客户端提示更新。
pub const INDEX_FORMAT: u32 = 1;

/// 云朵仓库里的索引地址：GitHub raw 优先，jsDelivr 兜底。
pub const INDEX_URLS: [&str; 2] = [
    "https://raw.githubusercontent.com/WhiteCloud-OuO/CloudInputMethodEditor/main/assets/glossary/index.json",
    "https://cdn.jsdelivr.net/gh/WhiteCloud-OuO/CloudInputMethodEditor@main/assets/glossary/index.json",
];

/// 一份可下载的释义表索引。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    pub version: u32,

    #[serde(default)]
    pub updated: String,

    #[serde(default)]
    pub glossaries: Vec<Entry>,
}

/// 索引里的一本释义表。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// 稳定标识，同时决定安装后的文件名（`glossary-de.qj`）。
    pub id: String,

    /// 设置页显示名。
    pub name: String,

    /// 语言代码（`de` / `es` / `ja` / `vi`）。
    #[serde(default)]
    pub language: String,

    /// 一句话说明。
    #[serde(default)]
    pub description: String,

    /// 数据版本，用于显示「可更新」。
    #[serde(default)]
    pub version: String,

    /// `.qjz` 的字节数。
    pub bytes: u64,

    /// `.qjz` 的 SHA-256（小写十六进制）。
    pub sha256: String,

    /// Release 文件地址，按顺序回退。
    #[serde(default)]
    pub urls: Vec<String>,

    /// 许可证（SPDX 表达式）。
    #[serde(default)]
    pub license: String,

    /// 作者。
    #[serde(default)]
    pub author: String,

    /// 数据来源。
    #[serde(default)]
    pub source: String,
}

impl Index {
    /// 解析并校验；坏索引不返回半份列表。
    pub fn parse(text: &str) -> Result<Self, crate::Error> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let index: Self = serde_json::from_str(text)?;
        index.validate()?;
        Ok(index)
    }

    /// 格式版本、重复 id 与每一条的字段。
    pub fn validate(&self) -> Result<(), crate::Error> {
        if self.version != INDEX_FORMAT {
            return Err(crate::Error::Invalid(format!(
                "不认识的释义表索引版本 {}（只支持 {INDEX_FORMAT}）",
                self.version
            )));
        }
        if self.glossaries.is_empty() {
            return Err(crate::Error::Invalid("释义表索引里没有条目".to_owned()));
        }
        let mut seen = std::collections::HashSet::new();
        for entry in &self.glossaries {
            entry.validate()?;
            if !seen.insert(entry.id.as_str()) {
                return Err(crate::Error::Invalid(format!(
                    "释义表 id 重复：{}",
                    entry.id
                )));
            }
        }
        Ok(())
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.glossaries.iter().find(|entry| entry.id == id)
    }
}

impl Entry {
    /// 安装后的文件名：`glossary-de.qj`。
    pub fn file(&self) -> String {
        format!("{}.qj", self.id)
    }

    /// 版本边车文件名：`glossary-de.qj.version`。
    pub fn version_file(&self) -> String {
        format!("{}.version", self.file())
    }

    pub fn validate(&self) -> Result<(), crate::Error> {
        let Some(language) = self.id.strip_prefix("glossary-") else {
            return Err(crate::Error::Invalid(format!(
                "释义表 id 必须以 glossary- 开头：{}",
                self.id
            )));
        };
        if !(2..=3).contains(&language.len())
            || !language.bytes().all(|byte| byte.is_ascii_lowercase())
        {
            return Err(crate::Error::Invalid(format!(
                "释义表 id 不合法：{}",
                self.id
            )));
        }
        if self.name.trim().is_empty() {
            return Err(crate::Error::Invalid(format!("{}：缺少 name", self.id)));
        }
        if self.bytes == 0 {
            return Err(crate::Error::Invalid(format!(
                "{}：bytes 不能为 0",
                self.id
            )));
        }
        if self.sha256.len() != 64 || !self.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(crate::Error::Invalid(format!(
                "{}：sha256 不是 64 位十六进制",
                self.id
            )));
        }
        if self.urls.is_empty() || !self.urls.iter().all(|url| url.starts_with("https://")) {
            return Err(crate::Error::Invalid(format!(
                "{}：urls 必须是非空 HTTPS 列表",
                self.id
            )));
        }
        for (field, value) in [
            ("license", self.license.as_str()),
            ("author", self.author.as_str()),
            ("source", self.source.as_str()),
        ] {
            if value.trim().is_empty() {
                return Err(crate::Error::Invalid(format!("{}：缺少 {field}", self.id)));
            }
        }
        Ok(())
    }
}

/// 编译进程序的兜底索引：网络取不到时至少能显示内置的这几本。
pub fn builtin_index() -> Index {
    Index::parse(include_str!("../../../assets/glossary/index.json")).expect("内置释义表索引坏了")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "version": 1,
      "updated": "2026-12-13T00:00:00Z",
      "glossaries": [{
        "id": "glossary-de",
        "name": "德语词典",
        "language": "de",
        "description": "中文词的德语释义",
        "version": "1.0.0",
        "bytes": 2357006,
        "sha256": "8657ea66e6919fa58aa9e78e8108eed7279f620e9ee5d2d04162ada2e0817b08",
        "urls": ["https://example.com/glossary-de.qjz"],
        "license": "GPL-3.0-or-later",
        "author": "Haoyu Xi",
        "source": "https://example.com"
      }]
    }"#;

    #[test]
    fn parses_the_shipped_index() {
        let index = builtin_index();
        assert!(!index.glossaries.is_empty());
        assert_eq!(index.entry("glossary-de").unwrap().file(), "glossary-de.qj");
    }

    #[test]
    fn rejects_unknown_versions_duplicate_ids_and_unsafe_ids() {
        let mut index = Index::parse(SAMPLE).unwrap();
        index.version = 2;
        assert!(index.validate().is_err());

        let mut index = Index::parse(SAMPLE).unwrap();
        index.glossaries.push(index.glossaries[0].clone());
        assert!(index.validate().is_err());

        for id in ["de", "glossary-DE", "glossary-d/e", "glossary-d"] {
            let mut index = Index::parse(SAMPLE).unwrap();
            index.glossaries[0].id = id.to_owned();
            assert!(index.validate().is_err(), "{id}");
        }
    }

    #[test]
    fn rejects_bad_hashes_and_urls() {
        let mut index = Index::parse(SAMPLE).unwrap();
        index.glossaries[0].sha256 = "abc".to_owned();
        assert!(index.validate().is_err());

        let mut index = Index::parse(SAMPLE).unwrap();
        index.glossaries[0].urls = vec!["http://example.com/a.qjz".to_owned()];
        assert!(index.validate().is_err());

        let mut index = Index::parse(SAMPLE).unwrap();
        index.glossaries[0].license.clear();
        assert!(index.validate().is_err());
    }
}
