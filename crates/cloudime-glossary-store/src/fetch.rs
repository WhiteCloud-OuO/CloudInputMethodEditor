//! 拉索引与本地缓存。

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use crate::index::{INDEX_URLS, Index};

/// 索引文件上限；几百条也远不到这个量。
const MAX_INDEX_BYTES: usize = 256 * 1024;

/// 当前应使用的索引地址：环境变量优先，其次 GitHub raw，最后 jsDelivr。
pub fn index_urls() -> Vec<String> {
    if let Ok(value) = std::env::var("CLOUDIME_GLOSSARY_INDEX") {
        let value = value.trim();
        if !value.is_empty() {
            return vec![value.to_owned()];
        }
    }
    INDEX_URLS.iter().map(|url| (*url).to_owned()).collect()
}

/// 依次尝试索引地址，第一个解析通过的用。
pub fn fetch_index() -> Result<Index, crate::Error> {
    let client = client()?;
    let mut last = None;
    for url in index_urls() {
        match fetch_one(&client, &url) {
            Ok(index) => return Ok(index),
            Err(error) => {
                tracing::warn!(url, %error, "释义表索引没取到");
                last = Some(error);
            }
        }
    }
    Err(last.unwrap_or_else(|| crate::Error::Invalid("没有可用的释义表索引地址".to_owned())))
}

fn fetch_one(client: &reqwest::blocking::Client, url: &str) -> Result<Index, crate::Error> {
    let mut response = client.get(url).send()?.error_for_status()?;
    if response
        .content_length()
        .is_some_and(|length| length > MAX_INDEX_BYTES as u64)
    {
        return Err(crate::Error::Invalid("释义表索引太大".to_owned()));
    }
    let mut bytes = Vec::new();
    response
        .by_ref()
        .take(MAX_INDEX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_INDEX_BYTES {
        return Err(crate::Error::Invalid("释义表索引太大".to_owned()));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|error| crate::Error::Invalid(format!("释义表索引不是 UTF-8：{error}")))?;
    Index::parse(text)
}

/// 上次成功取到的索引；文件不在或坏了就是 `None`。
pub fn load_cached_index(path: &Path) -> Option<Index> {
    let text = std::fs::read_to_string(path).ok()?;
    Index::parse(&text).ok()
}

/// 把索引写到缓存；先写临时文件再改名。
pub fn save_cached_index(path: &Path, index: &Index) -> Result<(), crate::Error> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(index)?;
    std::fs::write(&temp, format!("{text}\n"))?;
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(error.into());
    }
    Ok(())
}

pub(crate) fn client() -> Result<reqwest::blocking::Client, crate::Error> {
    Ok(reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("cloudime-settings")
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_round_trips_and_bad_files_are_ignored() {
        let dir =
            std::env::temp_dir().join(format!("cloudime-glossary-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("index.json");
        let index = crate::index::builtin_index();
        save_cached_index(&path, &index).unwrap();
        assert_eq!(load_cached_index(&path).unwrap(), index);

        std::fs::write(&path, "not json").unwrap();
        assert!(load_cached_index(&path).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
