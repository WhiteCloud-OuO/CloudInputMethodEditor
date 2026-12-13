//! 短语页：安装目录 `Phrases\Phrase.db` 里用户自己的短语（内容 + 候选显示 + 输入码 + 位置）。
//!
//! 增删改都写短语库的 `user` 表；Server 每秒看一次文件 mtime，改完自动生效。
//! 「启用软件自带短语」写 `[phrase] use_default_phrases`，自带的短语不列在表格里。

use std::path::{Path, PathBuf};

use cloudime_core::CustomPhrase;
use cloudime_core::custom_phrase::{DEFAULT_POSITION, MAX_POSITION, MIN_POSITION};
use cloudime_platform::PhraseStore;

use crate::config;

/// 表格每页最多多少条。
pub(crate) const PAGE_SIZE: usize = 50;

/// 表格里的一行。
pub(crate) struct PhraseRow {
    pub(crate) content: String,
    pub(crate) title: String,
    pub(crate) code: String,
    pub(crate) position: u32,
}

/// 表单里正在编辑的一条短语。
#[derive(Default, Clone)]
pub(crate) struct PhraseForm {
    pub(crate) text: String,
    pub(crate) title: String,
    pub(crate) code: String,
    pub(crate) position: String,
}

pub(crate) struct PhrasePage {
    store: PhraseStore,
    pub(crate) use_default_phrases: bool,
    /// 全部用户短语；表格只显示当前页。
    phrases: Vec<CustomPhrase>,
    pub(crate) page: usize,
    pub(crate) status: String,
}

impl PhrasePage {
    pub(crate) fn load() -> Self {
        let config = config::load();
        Self::open(store(), config.phrase.use_default_phrases)
    }

    fn open(store: PhraseStore, use_default_phrases: bool) -> Self {
        let (phrases, status) = match store.load(false) {
            Ok(phrases) => (phrases, String::new()),
            Err(error) => (Vec::new(), format!("短语库读不出来：{error}")),
        };
        Self {
            store,
            use_default_phrases,
            phrases,
            page: 0,
            status,
        }
    }

    pub(crate) fn page_count(&self) -> usize {
        self.phrases.len().div_ceil(PAGE_SIZE).max(1)
    }

    pub(crate) fn page_label(&self) -> String {
        let page = self.current_page();
        format!(
            "第 {} / {} 页 · 共 {} 条 · 每页最多 {PAGE_SIZE} 条",
            page + 1,
            self.page_count(),
            self.phrases.len()
        )
    }

    /// 当前页（0 基），越界时夹到最后一页。
    pub(crate) fn current_page(&self) -> usize {
        self.page.min(self.page_count() - 1)
    }

    /// 跳到第 `page` 页（0 基）；越界时夹到有效范围。
    pub(crate) fn set_page(&mut self, page: usize) {
        self.page = page.min(self.page_count() - 1);
    }

    /// 当前页的行。
    pub(crate) fn rows(&self) -> Vec<PhraseRow> {
        let page = self.page.min(self.page_count() - 1);
        let start = page * PAGE_SIZE;
        let end = (start + PAGE_SIZE).min(self.phrases.len());
        self.phrases[start..end]
            .iter()
            .map(|phrase| PhraseRow {
                content: phrase.text.clone(),
                title: phrase.title.clone().unwrap_or_default(),
                code: phrase.code.clone(),
                position: phrase.position,
            })
            .collect()
    }

    pub(crate) fn set_use_default(&mut self, value: bool) {
        match config::set_value("phrase", "use_default_phrases", value) {
            Ok(()) => {
                self.use_default_phrases = value;
                self.status = "".to_owned();
            }
            Err(error) => self.status = error,
        }
    }

    pub(crate) fn prev(&mut self) {
        self.page = self.page.saturating_sub(1);
    }

    pub(crate) fn next(&mut self) {
        self.page = (self.page + 1).min(self.page_count() - 1);
    }

    /// 打开编辑窗口时用的初始内容：`None` 是新增（空表单），`Some(index)` 是编辑第几条。
    pub(crate) fn draft_form(&self, index: Option<usize>) -> PhraseForm {
        let Some(phrase) = index.and_then(|index| self.phrases.get(index)) else {
            return PhraseForm::default();
        };
        PhraseForm {
            text: phrase.text.clone(),
            title: phrase.title.clone().unwrap_or_default(),
            code: phrase.code.clone(),
            position: phrase.position.to_string(),
        }
    }

    /// 保存编辑窗口里填好的这条：`editing` 有值替换原来那条，否则追加。
    pub(crate) fn save_form(&mut self, form: PhraseForm, editing: Option<usize>) {
        let title = form.title.trim();
        let candidate = CustomPhrase {
            code: form.code.trim().to_ascii_lowercase(),
            text: form.text.clone(),
            title: (!title.is_empty()).then(|| title.to_owned()),
            position: form
                .position
                .trim()
                .parse::<u32>()
                .unwrap_or(DEFAULT_POSITION)
                .clamp(MIN_POSITION, MAX_POSITION),
        };
        let mut phrases = self.phrases.clone();
        let target = match editing {
            Some(index) if index < phrases.len() => {
                phrases[index] = candidate;
                index
            }
            _ => {
                phrases.push(candidate);
                phrases.len() - 1
            }
        };
        match self.store.save_user(&phrases) {
            Ok(()) => {
                self.phrases = phrases;
                self.page = target / PAGE_SIZE;
                self.status = "已保存，输入法将自动更新。".to_owned();
            }
            Err(error) => self.status = format!("保存失败：{error}"),
        }
    }

    /// 删除第 `index` 条。
    pub(crate) fn remove(&mut self, index: usize) {
        let Some(removed) = self.phrases.get(index).cloned() else {
            return;
        };
        let mut phrases = self.phrases.clone();
        phrases.remove(index);
        match self.store.save_user(&phrases) {
            Ok(()) => {
                let preview = CustomPhrase::preview(&removed.text, 24);
                self.phrases = phrases;
                self.page = self.page.min(self.page_count() - 1);
                self.status = format!("已删除「{preview}」，输入法将自动更新。");
            }
            Err(error) => self.status = format!("删除失败：{error}"),
        }
    }
}

/// 随包根；开发环境没有随包资源时退回 `%APPDATA%\CloudIME`。
fn root() -> PathBuf {
    cloudime_platform::resources::bundled_root()
        .or_else(|| config::path().parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn store() -> PhraseStore {
    PhraseStore::locate(&root())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_page(name: &str) -> (PathBuf, PhrasePage) {
        let root = std::env::temp_dir().join(format!(
            "cloudime-settings-phrase-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let page = PhrasePage::open(PhraseStore::locate(&root), true);
        (root, page)
    }

    #[test]
    fn page_count_rounds_up_and_never_zero() {
        let (root, mut page) = temp_page("empty");
        assert_eq!(page.page_count(), 1);
        assert_eq!(page.page_label(), "第 1 / 1 页 · 共 0 条 · 每页最多 50 条");
        assert_eq!(page.current_page(), 0);
        // 越界也夹在唯一一页里
        page.set_page(5);
        assert_eq!(page.current_page(), 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn save_and_remove_roundtrip_through_the_store() {
        let (root, mut page) = temp_page("roundtrip");
        let form = PhraseForm {
            text: "hello".to_owned(),
            title: "问候".to_owned(),
            code: "AB".to_owned(),
            position: "3".to_owned(),
        };
        page.save_form(form, None);
        assert!(page.status.contains("已保存"), "{}", page.status);
        let rows = page.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].content, "hello");
        assert_eq!(rows[0].title, "问候");
        assert_eq!(rows[0].code, "ab");
        assert_eq!(rows[0].position, 3);
        assert_eq!(page.draft_form(Some(0)).code, "ab", "编辑时能取回原文");

        page.remove(0);
        assert!(page.rows().is_empty(), "{}", page.status);
        assert!(page.status.contains("已删除"), "{}", page.status);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn invalid_code_is_rejected_and_nothing_is_saved() {
        let (root, mut page) = temp_page("invalid");
        let form = PhraseForm {
            text: "hello".to_owned(),
            code: "中文".to_owned(),
            ..PhraseForm::default()
        };
        page.save_form(form, None);
        assert!(page.status.contains("保存失败"), "{}", page.status);
        assert!(page.rows().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn position_falls_back_to_default_and_clamps() {
        let parse = |text: &str| {
            text.trim()
                .parse::<u32>()
                .unwrap_or(DEFAULT_POSITION)
                .clamp(MIN_POSITION, MAX_POSITION)
        };
        assert_eq!(parse(""), DEFAULT_POSITION);
        assert_eq!(parse("99"), MAX_POSITION);
        assert_eq!(parse("0"), MIN_POSITION);
    }
}
