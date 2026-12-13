//! 翻译页的数据来源：`[translate]` 配置与 `LocalDictionary\dictionaries.list` 清单。
//!
//! 设置程序只写配置文件；「重置学习内容」把 `reset_counter` 加 1，Server 看到它变了就清掉
//! 那份词典的学习记录（学习库只有 Server 一个写入者）。

use std::path::{Path, PathBuf};

use cloudime_platform::{MAX_NEED_TIMES, MIN_NEED_TIMES};
use cloudime_translate::Manifest;

use crate::config;

pub(crate) struct TranslatePage {
    pub(crate) enabled: bool,
    pub(crate) need_times: i64,
    /// 清单里的显示名，给下拉用。
    pub(crate) names: Vec<String>,
    /// 与 `names` 一一对应的文件名。
    files: Vec<String>,
    /// 当前选中的下拉下标；清单为空时是 `None`。
    pub(crate) selected: Option<usize>,
    reset_counter: u64,
    /// 最近一次操作的结果。
    pub(crate) notice: String,
}

impl TranslatePage {
    pub(crate) fn load() -> Self {
        let config = config::load();
        let translate = &config.translate;
        let items = manifest().items().to_vec();
        let names: Vec<String> = items.iter().map(|item| item.name.clone()).collect();
        let files: Vec<String> = items.iter().map(|item| item.file.clone()).collect();
        Self {
            enabled: translate.enabled,
            need_times: i64::from(translate.need_times()),
            selected: selected_index(&files, &translate.dictionary),
            names,
            files,
            reset_counter: translate.reset_counter,
            notice: String::new(),
        }
    }

    pub(crate) fn reload_keep_selection(&mut self) {
        let config = config::load();
        let items = manifest().items().to_vec();
        self.names = items.iter().map(|item| item.name.clone()).collect();
        self.files = items.iter().map(|item| item.file.clone()).collect();
        self.enabled = config.translate.enabled;
        self.selected = if config.translate.dictionary.is_empty() {
            None
        } else {
            let selected = selected_index(&self.files, &config.translate.dictionary);
            // 当前词典被删了：回退到清单第一本（随包英文），并把选择写回配置。
            if selected.is_some_and(|index| self.files[index] != config.translate.dictionary)
                && let Some(file) = selected.and_then(|index| self.files.get(index))
                && let Err(error) = config::set_value("translate", "dictionary", file)
            {
                self.notice = error;
            }
            selected
        };
    }

    /// 清单为空：页面显示「没有找到本地词典」的提示。
    pub(crate) fn missing(&self) -> bool {
        self.names.is_empty()
    }

    pub(crate) fn set_enabled(&mut self, value: bool) {
        if let Err(error) = config::set_value("translate", "enabled", value) {
            self.notice = error;
            return;
        }
        self.enabled = value;
        self.notice = "".to_owned();
    }

    /// 下拉换词典：`index` 是清单下标，存文件名而不是显示名。
    pub(crate) fn select(&mut self, index: usize) {
        let Some(file) = self.files.get(index).cloned() else {
            return;
        };
        if let Err(error) = config::set_value("translate", "dictionary", file) {
            self.notice = error;
            return;
        }
        self.selected = Some(index);
        self.notice = "".to_owned();
    }

    pub(crate) fn set_need_times(&mut self, value: i64) {
        let times = value.clamp(i64::from(MIN_NEED_TIMES), i64::from(MAX_NEED_TIMES));
        if let Err(error) = config::set_value("translate", "need_times", times) {
            self.notice = error;
            return;
        }
        self.need_times = times;
        self.notice = "".to_owned();
    }

    /// 把「重置学习内容」计数加 1；Server 见到值变了就会清空这份词典的学习记录。
    pub(crate) fn reset_learning(&mut self) {
        let next = self.reset_counter.wrapping_add(1);
        if let Err(error) = config::set_value("translate", "reset_counter", next as i64) {
            self.notice = error;
            return;
        }
        self.reset_counter = next;
        self.notice = "已记录重置，输入法将清空这份词典的学习记录。".to_owned();
    }
}

/// 随包根；开发环境没有随包资源时退回 `%APPDATA%\CloudIME`。
fn root() -> PathBuf {
    cloudime_platform::resources::bundled_root()
        .or_else(|| config::path().parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 安装目录 `LocalDictionary\` 的清单（与 Server 同一份来源）；用户下载的优先。
pub(crate) fn manifest() -> Manifest {
    let mut dirs = Vec::new();
    if let Some(dir) = cloudime_platform::dirs::local_dictionary_dir() {
        dirs.push(dir);
    }
    dirs.push(root().join("LocalDictionary"));
    Manifest::load_layered(dirs)
}

/// 配置里的文件名对应清单第几项；找不到或清单为空时退回第一项。
fn selected_index(files: &[String], current: &str) -> Option<usize> {
    files
        .iter()
        .position(|file| file == current)
        .or_else(|| (!files.is_empty()).then_some(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_index_matches_file_or_falls_back_to_first() {
        let files = vec!["a.db".to_owned(), "b.db".to_owned()];
        assert_eq!(selected_index(&files, "b.db"), Some(1));
        assert_eq!(selected_index(&files, "missing.db"), Some(0));
        assert_eq!(selected_index(&[], "a.db"), None);
    }
}
