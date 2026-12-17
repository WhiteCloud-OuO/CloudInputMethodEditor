//! 短语页：安装目录 `Phrases\Phrase.db` 里用户自己的短语（内容 + 候选显示 + 输入码 + 位置）。
//!
//! 增删改都写短语库的 `user` 表；Server 每秒看一次文件 mtime，改完自动生效。
//! 「启用软件自带短语」写 `[phrase] use_default_phrases`，自带的短语不列在表格里。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use cloudime_core::CustomPhrase;
use cloudime_core::custom_phrase::{DEFAULT_POSITION, MAX_POSITION, MIN_POSITION};
use cloudime_platform::PhraseStore;
use windows::Win32::Foundation::HWND;

use crate::config;
use crate::file_dialog::{OpenFile, Outcome, SaveFile};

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
    /// 全部用户短语；表格只显示当前筛选后的一页。
    phrases: Vec<CustomPhrase>,
    /// 当前查找条件命中的短语在 `phrases` 里的下标。
    visible: Vec<usize>,
    /// 已应用的查找条件（空串表示不筛选）。
    filter: String,
    /// 查找输入框里的文本。
    pub(crate) query: String,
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
        let mut page = Self {
            store,
            use_default_phrases,
            phrases,
            visible: Vec::new(),
            filter: String::new(),
            query: String::new(),
            page: 0,
            status,
        };
        page.rebuild_visible();
        page
    }

    /// 按当前已应用的查找条件重建可见下标；关键字为空时就是全部。
    fn rebuild_visible(&mut self) {
        if self.filter.is_empty() {
            self.visible = (0..self.phrases.len()).collect();
            return;
        }
        let needle = self.filter.to_lowercase();
        self.visible = self
            .phrases
            .iter()
            .enumerate()
            .filter_map(|(index, phrase)| {
                let matches_text = phrase.text.to_lowercase().contains(&needle);
                let matches_title = phrase
                    .title
                    .as_deref()
                    .is_some_and(|title| title.to_lowercase().contains(&needle));
                (matches_text || matches_title).then_some(index)
            })
            .collect();
    }

    pub(crate) fn page_count(&self) -> usize {
        self.visible.len().div_ceil(PAGE_SIZE).max(1)
    }

    pub(crate) fn page_label(&self) -> String {
        let page = self.current_page();
        let pages = self.page_count();
        let total = self.visible.len();
        if self.filter.is_empty() {
            format!(
                "第 {} / {} 页 · 共 {total} 条 · 每页最多 {PAGE_SIZE} 条",
                page + 1,
                pages
            )
        } else {
            format!(
                "第 {} / {} 页 · 共 {total} 条（筛选自 {} 条） · 每页最多 {PAGE_SIZE} 条",
                page + 1,
                pages,
                self.phrases.len()
            )
        }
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
        let page = self.current_page();
        let start = page * PAGE_SIZE;
        let end = (start + PAGE_SIZE).min(self.visible.len());
        self.visible[start..end]
            .iter()
            .map(|&index| {
                let phrase = &self.phrases[index];
                PhraseRow {
                    content: phrase.text.clone(),
                    title: phrase.title.clone().unwrap_or_default(),
                    code: phrase.code.clone(),
                    position: phrase.position,
                }
            })
            .collect()
    }

    /// 当前页第 `local` 行对应 `phrases` 里的下标；筛选后编辑 / 删除靠它找对条目。
    pub(crate) fn absolute_index(&self, local: usize) -> Option<usize> {
        let start = self.current_page() * PAGE_SIZE;
        self.visible.get(start + local).copied()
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

    /// 按输入框内容查找：短语内容或候选显示内容包含关键字即命中（不区分英文大小写）。
    pub(crate) fn search(&mut self) {
        self.filter = self.query.trim().to_owned();
        self.rebuild_visible();
        self.page = 0;
        if self.filter.is_empty() {
            self.status = format!("已显示全部 {} 条短语。", self.phrases.len());
        } else {
            self.status = format!("找到 {} 条匹配短语。", self.visible.len());
        }
    }

    /// 清空查找输入和筛选结果，回到全部短语的第一页。
    pub(crate) fn reset_search(&mut self) {
        self.query.clear();
        self.filter.clear();
        self.rebuild_visible();
        self.page = 0;
        self.status = "已重置查找。".to_owned();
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
                self.rebuild_visible();
                if let Some(position) = self.visible.iter().position(|&index| index == target) {
                    self.page = position / PAGE_SIZE;
                } else {
                    self.page = self.page.min(self.page_count() - 1);
                }
                self.status = "已保存，输入法将自动更新。".to_owned();
            }
            Err(error) => self.status = format!("保存失败：{error}"),
        }
    }

    /// 删除第 `index` 条（`phrases` 里的下标）。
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
                self.rebuild_visible();
                self.page = self.page.min(self.page_count() - 1);
                self.status = format!("已删除「{preview}」，输入法将自动更新。");
            }
            Err(error) => self.status = format!("删除失败：{error}"),
        }
    }

    /// 导入对话框：选一份 `.db` 短语库，合并进当前用户短语（同输入码同内容跳过）。
    pub(crate) fn import(&mut self, owner: HWND) {
        let path = match OpenFile::new("导入短语")
            .filter("短语库文件（.db）", &["db"])
            .show(owner)
        {
            Outcome::Selected(paths) if !paths.is_empty() => paths[0].clone(),
            Outcome::Selected(_) => {
                self.status = "导入短语：没有选择文件。".to_owned();
                return;
            }
            Outcome::Cancelled => {
                self.status = "导入短语：已取消。".to_owned();
                return;
            }
            Outcome::Failed(error) => {
                self.status = format!("导入短语：{error}");
                return;
            }
        };
        let incoming = match PhraseStore::import_file(&path) {
            Ok(phrases) => phrases,
            Err(error) => {
                self.status = format!("导入短语失败：{error}");
                return;
            }
        };
        self.merge_imported(incoming);
    }

    /// 把读出来的短语合并进当前列表：同 `(输入码, 短语内容)` 视为重复跳过。
    fn merge_imported(&mut self, incoming: Vec<CustomPhrase>) {
        let mut merged = self.phrases.clone();
        let mut seen: HashSet<(String, String)> = merged
            .iter()
            .map(|phrase| (phrase.code.clone(), phrase.text.clone()))
            .collect();
        let mut added = 0usize;
        let mut skipped = 0usize;
        for phrase in incoming {
            if seen.insert((phrase.code.clone(), phrase.text.clone())) {
                merged.push(phrase);
                added += 1;
            } else {
                skipped += 1;
            }
        }
        if added == 0 {
            self.status = if skipped > 0 {
                format!("没有导入新短语：{skipped} 条都已存在。")
            } else {
                "导入短语：文件里没有短语。".to_owned()
            };
            return;
        }
        match self.store.save_user(&merged) {
            Ok(()) => {
                self.phrases = merged;
                self.rebuild_visible();
                self.page = self.page.min(self.page_count() - 1);
                self.status = if skipped > 0 {
                    format!("已导入 {added} 条短语，跳过 {skipped} 条重复。")
                } else {
                    format!("已导入 {added} 条短语。")
                };
            }
            Err(error) => self.status = format!("导入短语失败：{error}"),
        }
    }

    /// 导出对话框：把当前全部用户短语写进一份结构相同的 `.db`。
    pub(crate) fn export(&mut self, owner: HWND) {
        if self.phrases.is_empty() {
            self.status = "没有可导出的短语。".to_owned();
            return;
        }
        let path = match SaveFile::new("导出短语")
            .filter("短语库文件（.db）", &["db"])
            .default_name("Phrase.db")
            .default_extension("db")
            .show(owner)
        {
            Outcome::Selected(paths) if !paths.is_empty() => paths[0].clone(),
            Outcome::Selected(_) => return,
            Outcome::Cancelled => {
                self.status = "导出短语：已取消。".to_owned();
                return;
            }
            Outcome::Failed(error) => {
                self.status = format!("导出短语：{error}");
                return;
            }
        };
        match PhraseStore::export_user(&path, &self.phrases) {
            Ok(()) => {
                self.status = format!(
                    "已导出 {} 条短语到 {}。",
                    self.phrases.len(),
                    path.display()
                );
            }
            Err(error) => self.status = format!("导出短语失败：{error}"),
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

    fn form(text: &str, title: &str, code: &str) -> PhraseForm {
        PhraseForm {
            text: text.to_owned(),
            title: title.to_owned(),
            code: code.to_owned(),
            position: "2".to_owned(),
        }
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

    #[test]
    fn search_filters_phrase_content_and_candidate_title() {
        let (root, mut page) = temp_page("search");
        page.save_form(form("你好世界", "问候语", "aa"), None);
        page.save_form(form("Hello", "", "bb"), None);
        page.save_form(form("其他内容", "Hello 候选", "cc"), None);

        page.query = "世界".to_owned();
        page.search();
        assert_eq!(page.rows().len(), 1);
        assert_eq!(page.rows()[0].content, "你好世界");
        assert_eq!(page.visible.len(), 1);

        page.query = "问候".to_owned();
        page.search();
        assert_eq!(page.rows().len(), 1);
        assert_eq!(page.rows()[0].content, "你好世界");

        page.query = "hello".to_owned();
        page.search();
        let rows = page.rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].content, "Hello");
        assert_eq!(rows[1].content, "其他内容");

        page.query = "不存在".to_owned();
        page.search();
        assert!(page.rows().is_empty());
        assert_eq!(
            page.page_label(),
            "第 1 / 1 页 · 共 0 条（筛选自 3 条） · 每页最多 50 条"
        );

        page.reset_search();
        assert!(page.query.is_empty());
        assert_eq!(page.rows().len(), 3);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn filtered_rows_keep_their_original_indices() {
        let (root, mut page) = temp_page("filter-index");
        page.save_form(form("甲", "第一", "aa"), None);
        page.save_form(form("乙", "第二", "bb"), None);
        page.save_form(form("丙", "第三", "cc"), None);

        page.query = "第二".to_owned();
        page.search();
        assert_eq!(page.rows().len(), 1);
        assert_eq!(page.absolute_index(0), Some(1));
        page.remove(page.absolute_index(0).unwrap());
        assert!(page.rows().is_empty());
        assert_eq!(page.draft_form(Some(0)).text, "甲");
        assert_eq!(page.draft_form(Some(1)).text, "丙");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn importing_merges_and_skips_duplicates() {
        let (root, mut page) = temp_page("import");
        page.save_form(form("已有", "", "aa"), None);

        page.merge_imported(vec![
            CustomPhrase {
                code: "aa".to_owned(),
                text: "已有".to_owned(),
                title: None,
                position: 2,
            },
            CustomPhrase {
                code: "bb".to_owned(),
                text: "导入".to_owned(),
                title: Some("候选".to_owned()),
                position: 1,
            },
        ]);
        assert!(page.status.contains("已导入 1 条"), "{}", page.status);
        assert!(page.status.contains("跳过 1 条"), "{}", page.status);
        assert_eq!(page.rows().len(), 2);
        assert_eq!(page.rows()[1].title, "候选");

        page.merge_imported(vec![CustomPhrase {
            code: "bb".to_owned(),
            text: "导入".to_owned(),
            title: None,
            position: 1,
        }]);
        assert!(page.status.contains("没有导入新短语"), "{}", page.status);
        assert_eq!(page.rows().len(), 2);
        let _ = std::fs::remove_dir_all(root);
    }
}
