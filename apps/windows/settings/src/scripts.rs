//! 脚本页：`Scripts\<id>\` 下的用户脚本（启用 / 禁用 / 编辑 / 删除）与在线脚本入口。
//!
//! 本地改动写 `[script] disabled`；Server 只在启动时读一次脚本与名单，所以删改后要重启输入法服务。
//! 在线列表与安装在「在线脚本」辅助窗口里做（见 `scripts_online.rs`），结果回来自动刷新本页。

use std::path::{Path, PathBuf};

use cloud_ui::MessageDialog;

use crate::config;
use crate::log;

/// 脚本目录名（与 Server 读的、安装包装的同一处）。
const DIRECTORY: &str = "Scripts";

/// 当前脚本表格每页最多多少条。
pub(crate) const PAGE_SIZE: usize = 10;

/// 列表里的一项。
pub(crate) struct ScriptRow {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) enabled: bool,
}

pub(crate) struct ScriptsPage {
    /// 全部脚本；表格只显示当前页。
    pub(crate) rows: Vec<ScriptRow>,
    pub(crate) page: usize,
    pub(crate) global_hotkeys: bool,
    pub(crate) status: String,
}

impl ScriptsPage {
    pub(crate) fn load() -> Self {
        let config = config::load();
        Self {
            rows: list(&config.script.disabled),
            page: 0,
            global_hotkeys: config.script.global_hotkeys,
            status: String::new(),
        }
    }

    pub(crate) fn directory(&self) -> PathBuf {
        scripts_dir()
    }

    pub(crate) fn refresh(&mut self) {
        self.rows = list(&config::load().script.disabled);
        self.page = self.page.min(self.page_count() - 1);
    }

    /// 总页数（至少 1，空列表也有一页）。
    pub(crate) fn page_count(&self) -> usize {
        self.rows.len().div_ceil(PAGE_SIZE).max(1)
    }

    pub(crate) fn page_label(&self) -> String {
        format!(
            "第 {} / {} 页 · 共 {} 条 · 每页最多 {PAGE_SIZE} 条",
            self.current_page() + 1,
            self.page_count(),
            self.rows.len()
        )
    }

    /// 当前页（0 基），越界时夹到最后一页。
    pub(crate) fn current_page(&self) -> usize {
        self.page.min(self.page_count() - 1)
    }

    /// 当前页的脚本（行内按钮的局部下标要再加上 `current_page * PAGE_SIZE`）。
    pub(crate) fn page_rows(&self) -> &[ScriptRow] {
        let start = self.current_page() * PAGE_SIZE;
        let end = (start + PAGE_SIZE).min(self.rows.len());
        &self.rows[start..end]
    }

    /// 跳到第 `page` 页（0 基）；越界时夹到有效范围。
    pub(crate) fn set_page(&mut self, page: usize) {
        self.page = page.min(self.page_count() - 1);
    }

    pub(crate) fn prev(&mut self) {
        self.page = self.current_page().saturating_sub(1);
    }

    pub(crate) fn next(&mut self) {
        self.page = (self.current_page() + 1).min(self.page_count() - 1);
    }

    pub(crate) fn open_dir(&mut self) {
        let dir = self.directory();
        if let Err(error) = std::fs::create_dir_all(&dir) {
            self.status = format!("建脚本目录失败：{error}");
            return;
        }
        crate::shell::open_with_explorer(&dir.to_string_lossy());
        self.status.clear();
    }

    pub(crate) fn restart(&mut self) {
        match crate::server::restart() {
            Ok(()) => self.status = "已请输入法服务重启：几秒后生效。".to_owned(),
            Err(message) => self.status = format!("重启输入法服务失败：{message}"),
        }
    }

    pub(crate) fn set_global_hotkeys(&mut self, value: bool) {
        match config::set_value("script", "global_hotkeys", value) {
            Ok(()) => {
                self.global_hotkeys = value;
                self.status = "已保存，重启输入法服务后生效。".to_owned();
            }
            Err(error) => self.status = error,
        }
    }

    pub(crate) fn toggle(&mut self, index: usize, enabled: bool) {
        let Some(row) = self.rows.get(index) else {
            return;
        };
        let mut disabled = config::load().script.disabled;
        disabled.retain(|name| !same_script(name, &row.id));
        if !enabled {
            disabled.push(row.id.clone());
        }
        match config::set_array("script", "disabled", &disabled) {
            Ok(()) => {
                self.rows[index].enabled = enabled;
                self.status = "已在配置里记下，重启输入法服务后生效。".to_owned();
            }
            Err(error) => self.status = error,
        }
    }

    pub(crate) fn edit(&mut self, index: usize) {
        let Some(row) = self.rows.get(index) else {
            return;
        };
        let folder = self.directory().join(&row.id);
        match entry_file(&folder) {
            Ok(path) => {
                if let Err(error) = std::process::Command::new("notepad.exe")
                    .arg(path.as_path())
                    .spawn()
                {
                    self.status = format!("用记事本打开 {} 失败：{error}", path.display());
                } else {
                    self.status.clear();
                }
            }
            Err(problem) => self.status = format!("{}：{problem}", row.id),
        }
    }

    pub(crate) fn remove(&mut self, index: usize) {
        let Some(row) = self.rows.get(index) else {
            return;
        };
        let id = row.id.clone();
        let mut dialog = MessageDialog::new(
            "删除脚本",
            format!(
                "确定删除脚本文件夹 {id} 吗？里面的脚本、布局与 saved 数据都会删掉，找不回来。"
            ),
            "query",
            &["取消", "删除"],
        );
        crate::ui_theme::style_dialog(&mut dialog.style);
        dialog.style.button_background = Some(crate::ui_theme::BUTTON_BACKGROUND_COLOR);
        dialog.style.button_border = Some(crate::ui_theme::BUTTON_BORDER);
        dialog.style.button_text_color = Some(crate::ui_theme::BUTTON_TEXT_COLOR);
        dialog.style.button_background_hovered = Some(crate::ui_theme::ACCENT);
        dialog.style.button_text_color_hovered = Some(crate::ui_theme::BUTTON_TEXT_COLOR_HOVERED);
        dialog.style.button_border_hovered = Some(crate::ui_theme::BUTTON_BORDER);
        let answer = dialog.show();
        if answer != 1 {
            return;
        }
        let path = self.directory().join(&id);
        if let Err(error) = std::fs::remove_dir_all(&path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            self.status = format!("删除 {id} 失败：{error}");
            return;
        }
        let mut disabled = config::load().script.disabled;
        let before = disabled.len();
        disabled.retain(|name| !same_script(name, &id));
        if disabled.len() != before
            && let Err(error) = config::set_array("script", "disabled", &disabled)
        {
            log::warn(format!("清理脚本禁用名单失败：{error}"));
        }
        self.refresh();
        self.status = format!("已删除 {id}，重启输入法服务后生效。");
    }
}

/// 随包根；开发环境没有随包资源时退回 `%APPDATA%\CloudIME`。
fn root() -> PathBuf {
    cloudime_platform::resources::bundled_root()
        .or_else(|| config::path().parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 安装目录下的 `Scripts\`（设置页与「在线脚本」辅助窗口共用的安装位置）。
pub(crate) fn scripts_dir() -> PathBuf {
    root().join(DIRECTORY)
}

/// 列脚本：只认 `Scripts\` 下的一级文件夹，按文件夹名排序。
fn list(disabled: &[String]) -> Vec<ScriptRow> {
    let dir = scripts_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut scripts: Vec<ScriptRow> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(id) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(entry) = entry_file(&path) else {
            continue;
        };
        let source = std::fs::read_to_string(&entry).ok();
        let name = source
            .as_deref()
            .and_then(|text| field_in(text, "name"))
            .unwrap_or_else(|| id.to_owned());
        let description = source
            .as_deref()
            .and_then(|text| field_in(text, "description"))
            .unwrap_or_else(|| name.clone());
        scripts.push(ScriptRow {
            id: id.to_owned(),
            name,
            description,
            enabled: !disabled.iter().any(|name| same_script(name, id)),
        });
    }
    scripts.sort_by(|left, right| left.id.cmp(&right.id));
    scripts
}

/// 一个脚本文件夹里的入口：根部必须**正好有一个** `.lua`。
fn entry_file(folder: &Path) -> Result<PathBuf, String> {
    let entries = std::fs::read_dir(folder).map_err(|_| "文件夹读不出来".to_owned())?;
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("lua"))
        })
        .collect();
    files.sort();
    match files.len() {
        1 => Ok(files.remove(0)),
        0 => Err("文件夹里没有 .lua".to_owned()),
        count => Err(format!("文件夹根部有 {count} 个 .lua，只能有一个入口")),
    }
}

/// 从脚本正文里取清单字段（`name = "…"` / `description = '…'`）；注释行跳过。
fn field_in(text: &str, field: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim_start();
        if line.starts_with("--") {
            continue;
        }
        let Some(rest) = line.strip_prefix(field) else {
            continue;
        };
        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let value = value.trim();
        let Some(quote @ ('"' | '\'')) = value.chars().next() else {
            continue;
        };
        if let Some(end) = value[1..].find(quote) {
            let value = value[1..1 + end].trim();
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

/// 两个名字是不是同一个脚本：新写法是文件夹名，旧配置里可能还带着 `.lua`。
fn same_script(entry: &str, id: &str) -> bool {
    let entry = entry.trim();
    if entry.eq_ignore_ascii_case(id) {
        return true;
    }
    entry.rsplit_once('.').is_some_and(|(stem, extension)| {
        extension.eq_ignore_ascii_case("lua") && stem.eq_ignore_ascii_case(id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(count: usize) -> Vec<ScriptRow> {
        (0..count)
            .map(|index| ScriptRow {
                id: format!("script-{index:02}"),
                name: format!("脚本 {index}"),
                description: String::new(),
                enabled: true,
            })
            .collect()
    }

    #[test]
    fn the_manifest_name_is_read() {
        let text = "cloudime.script{\n    name = '小牛整句翻译（独立窗口）',\n    description = '说明',\n}\n";
        assert_eq!(
            field_in(text, "name").as_deref(),
            Some("小牛整句翻译（独立窗口）")
        );
        assert_eq!(field_in(text, "description").as_deref(), Some("说明"));
    }

    #[test]
    fn manifest_fields_take_both_quotes() {
        let text = "-- description = '注释里的不算'\ncloudime.script{\n    description = '单引号也行',\n}\n";
        assert_eq!(field_in(text, "description").as_deref(), Some("单引号也行"));
        assert_eq!(
            field_in("cloudime.script{\n    name = 'x',\n}\n", "name").as_deref(),
            Some("x")
        );
        assert_eq!(
            field_in("cloudime.script{\n    name = 'x',\n}\n", "description"),
            None
        );
    }

    #[test]
    fn entry_file_requires_exactly_one_lua() {
        let dir = std::env::temp_dir().join("cloudime-settings-script-entry");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("layouts")).unwrap();
        assert!(entry_file(&dir).is_err());

        std::fs::write(dir.join("main.lua"), "").unwrap();
        assert_eq!(entry_file(&dir).unwrap().file_name().unwrap(), "main.lua");

        std::fs::write(dir.join("other.lua"), "").unwrap();
        assert!(entry_file(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_lua_suffix_still_matches() {
        assert!(same_script("demo.lua", "demo"));
        assert!(same_script("DEMO", "demo"));
        assert!(!same_script("other", "demo"));
    }

    #[test]
    fn the_list_shows_ten_rows_per_page() {
        let mut page = ScriptsPage {
            rows: rows(23),
            page: 0,
            global_hotkeys: false,
            status: String::new(),
        };
        assert_eq!(PAGE_SIZE, 10);
        assert_eq!(page.page_count(), 3);
        assert_eq!(page.page_rows().len(), 10);
        assert_eq!(page.page_rows()[0].id, "script-00");

        page.set_page(2);
        assert_eq!(page.page_rows().len(), 3);
        assert_eq!(page.page_rows()[0].id, "script-20");

        page.next();
        assert_eq!(page.current_page(), 2, "最后一页再往后仍停在最后一页");
        page.prev();
        assert_eq!(page.current_page(), 1);
        assert!(page.page_label().contains("第 2 / 3 页"));
        assert!(page.page_label().contains("共 23 条"));
    }
}
