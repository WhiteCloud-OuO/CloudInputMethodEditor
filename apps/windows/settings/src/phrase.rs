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
#[derive(Default)]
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
    pub(crate) form: PhraseForm,
    /// 正在编辑第几条（`None` 是新增）。
    pub(crate) editing: Option<usize>,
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
            form: PhraseForm::default(),
            editing: None,
            status,
        }
    }

    pub(crate) fn store_path(&self) -> PathBuf {
        self.store.path.clone()
    }

    pub(crate) fn page_count(&self) -> usize {
        self.phrases.len().div_ceil(PAGE_SIZE).max(1)
    }

    pub(crate) fn page_label(&self) -> String {
        let page = self.page.min(self.page_count() - 1);
        format!(
            "第 {} / {} 页 · 共 {} 条 · 每页最多 {PAGE_SIZE} 条",
            page + 1,
            self.page_count(),
            self.phrases.len()
        )
    }

    pub(crate) fn prev_enabled(&self) -> bool {
        self.page > 0
    }

    pub(crate) fn next_enabled(&self) -> bool {
        self.page + 1 < self.page_count()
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
                self.status = "已保存，输入法将自动加载。".to_owned();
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

    /// 点某一行的「编辑」：把内容填进表单。
    pub(crate) fn edit(&mut self, index: usize) {
        let Some(phrase) = self.phrases.get(index) else {
            return;
        };
        self.form = PhraseForm {
            text: phrase.text.clone(),
            title: phrase.title.clone().unwrap_or_default(),
            code: phrase.code.clone(),
            position: phrase.position.to_string(),
        };
        self.editing = Some(index);
        self.status.clear();
    }

    pub(crate) fn cancel(&mut self) {
        self.editing = None;
        self.form = PhraseForm::default();
    }

    /// 保存表单里这条：编辑中替换原来那条，否则追加。
    pub(crate) fn save(&mut self) {
        let title = self.form.title.trim();
        let candidate = CustomPhrase {
            code: self.form.code.trim().to_ascii_lowercase(),
            text: self.form.text.clone(),
            title: (!title.is_empty()).then(|| title.to_owned()),
            position: self
                .form
                .position
                .trim()
                .parse::<u32>()
                .unwrap_or(DEFAULT_POSITION)
                .clamp(MIN_POSITION, MAX_POSITION),
        };
        let mut phrases = self.phrases.clone();
        let target = match self.editing {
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
                self.form = PhraseForm::default();
                self.editing = None;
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
                if self.editing == Some(index) {
                    self.cancel();
                }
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
        let (root, page) = temp_page("empty");
        assert_eq!(page.page_count(), 1);
        assert_eq!(page.page_label(), "第 1 / 1 页 · 共 0 条 · 每页最多 50 条");
        assert!(!page.prev_enabled());
        assert!(!page.next_enabled());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn save_and_remove_roundtrip_through_the_store() {
        let (root, mut page) = temp_page("roundtrip");
        page.form.text = "hello".to_owned();
        page.form.title = "问候".to_owned();
        page.form.code = "AB".to_owned();
        page.form.position = "3".to_owned();
        page.save();
        assert!(page.status.contains("已保存"), "{}", page.status);
        let rows = page.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].content, "hello");
        assert_eq!(rows[0].title, "问候");
        assert_eq!(rows[0].code, "ab");
        assert_eq!(rows[0].position, 3);
        assert!(page.form.text.is_empty(), "保存成功后应清空表单");

        page.remove(0);
        assert!(page.rows().is_empty(), "{}", page.status);
        assert!(page.status.contains("已删除"), "{}", page.status);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn invalid_code_is_rejected_and_form_is_kept() {
        let (root, mut page) = temp_page("invalid");
        page.form.text = "hello".to_owned();
        page.form.code = "中文".to_owned();
        page.save();
        assert!(page.status.contains("保存失败"), "{}", page.status);
        assert_eq!(page.form.text, "hello", "失败时保留表单内容");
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
