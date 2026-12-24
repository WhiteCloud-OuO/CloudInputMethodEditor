//! 主题页：选 / 新建 / 编辑 `Themes\*.json`（三个窗口的 21 个颜色），顶部三块真渲染预览。
//!
//! 改动先进草稿：「确认保存」只写到用户主题目录；「应用主题」把 `[theme] curr_theme` 写进配置
//! 并重启输入法服务（脚本临时换过的主题只活在该进程里，重启才会按配置来）。

mod preview;

use std::path::PathBuf;
use std::sync::Arc;

use cloud_ui::Rgba;
use cloudime_platform::{
    DEFAULT_THEME_FILE, THEMES_DIR, ThemeColor, ThemeEntry, ThemeFile, find_theme, list_themes,
};

use crate::config;
use crate::file_dialog::{OpenFile, Outcome, SaveFile};
use crate::server;

pub(crate) use preview::Previews;

/// 主题文件里的 21 个颜色槽。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    CandidateBackground,
    CandidateHighlight,
    CandidateShadow,
    CandidatePinyin,
    CandidatePinyinCaret,
    CandidateHighlightText,
    CandidateText,
    CandidateHighlightIndex,
    CandidateIndex,
    CandidatePageNumber,
    CandidateBadge,
    CandidateTranslateMeta,
    CandidateTranslateLearned,
    CandidateTranslateFresh,
    CandidateExtra,
    BarBackground,
    BarIcon,
    BarShadow,
    TipBackground,
    TipIcon,
    TipShadow,
}

impl Slot {
    /// 全部槽，页里按这个顺序列。
    pub(crate) const ALL: [Self; 21] = [
        Self::CandidateBackground,
        Self::CandidateHighlight,
        Self::CandidateShadow,
        Self::CandidatePinyin,
        Self::CandidatePinyinCaret,
        Self::CandidateHighlightText,
        Self::CandidateText,
        Self::CandidateHighlightIndex,
        Self::CandidateIndex,
        Self::CandidatePageNumber,
        Self::CandidateBadge,
        Self::CandidateTranslateMeta,
        Self::CandidateTranslateLearned,
        Self::CandidateTranslateFresh,
        Self::CandidateExtra,
        Self::BarBackground,
        Self::BarIcon,
        Self::BarShadow,
        Self::TipBackground,
        Self::TipIcon,
        Self::TipShadow,
    ];

    /// 页面标签写在 JSON 里；这里保留同一份文案给测试与对照。
    #[allow(dead_code)]
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::CandidateBackground => "候选窗口背景颜色",
            Self::CandidateHighlight => "候选窗口高亮条颜色",
            Self::CandidateShadow => "候选窗口阴影颜色",
            Self::CandidatePinyin => "候选窗口输入字母串颜色",
            Self::CandidatePinyinCaret => "候选窗口输入字母串光标颜色",
            Self::CandidateHighlightText => "候选窗口高亮候选项颜色",
            Self::CandidateText => "候选窗口普通候选项颜色",
            Self::CandidateHighlightIndex => "候选窗口高亮候选项序号颜色",
            Self::CandidateIndex => "候选窗口普通候选项序号颜色",
            Self::CandidatePageNumber => "候选窗口页码颜色",
            Self::CandidateBadge => "候选窗口候选项角标颜色",
            Self::CandidateTranslateMeta => "候选窗口候选项翻译Tip词性和分号颜色",
            Self::CandidateTranslateLearned => "候选窗口候选项翻译Tip已学习释义颜色",
            Self::CandidateTranslateFresh => "候选窗口候选项翻译Tip未学习释义颜色",
            Self::CandidateExtra => "候选窗口候选项额外内容颜色",
            Self::BarBackground => "悬浮工具栏背景颜色",
            Self::BarIcon => "悬浮工具栏图标颜色",
            Self::BarShadow => "悬浮工具栏阴影颜色",
            Self::TipBackground => "状态切换提示背景颜色",
            Self::TipIcon => "状态切换提示图标颜色",
            Self::TipShadow => "状态切换提示阴影颜色",
        }
    }

    fn get(self, theme: &ThemeFile) -> ThemeColor {
        let candidate = theme.candidate;
        match self {
            Self::CandidateBackground => candidate.background,
            Self::CandidateHighlight => candidate.highlight,
            Self::CandidateShadow => candidate.shadow,
            Self::CandidatePinyin => candidate.pinyin,
            Self::CandidatePinyinCaret => candidate.pinyin_caret,
            Self::CandidateHighlightText => candidate.highlight_text,
            Self::CandidateText => candidate.text,
            Self::CandidateHighlightIndex => candidate.highlight_index,
            Self::CandidateIndex => candidate.index,
            Self::CandidatePageNumber => candidate.page_number,
            Self::CandidateBadge => candidate.badge,
            Self::CandidateTranslateMeta => candidate.translate_meta,
            Self::CandidateTranslateLearned => candidate.translate_learned,
            Self::CandidateTranslateFresh => candidate.translate_fresh,
            Self::CandidateExtra => candidate.extra,
            Self::BarBackground => theme.bar.background,
            Self::BarIcon => theme.bar.icon,
            Self::BarShadow => theme.bar.shadow,
            Self::TipBackground => theme.tip.background,
            Self::TipIcon => theme.tip.icon,
            Self::TipShadow => theme.tip.shadow,
        }
    }

    fn set(self, theme: &mut ThemeFile, color: ThemeColor) {
        match self {
            Self::CandidateBackground => theme.candidate.background = color,
            Self::CandidateHighlight => theme.candidate.highlight = color,
            Self::CandidateShadow => theme.candidate.shadow = color,
            Self::CandidatePinyin => theme.candidate.pinyin = color,
            Self::CandidatePinyinCaret => theme.candidate.pinyin_caret = color,
            Self::CandidateHighlightText => theme.candidate.highlight_text = color,
            Self::CandidateText => theme.candidate.text = color,
            Self::CandidateHighlightIndex => theme.candidate.highlight_index = color,
            Self::CandidateIndex => theme.candidate.index = color,
            Self::CandidatePageNumber => theme.candidate.page_number = color,
            Self::CandidateBadge => theme.candidate.badge = color,
            Self::CandidateTranslateMeta => theme.candidate.translate_meta = color,
            Self::CandidateTranslateLearned => theme.candidate.translate_learned = color,
            Self::CandidateTranslateFresh => theme.candidate.translate_fresh = color,
            Self::CandidateExtra => theme.candidate.extra = color,
            Self::BarBackground => theme.bar.background = color,
            Self::BarIcon => theme.bar.icon = color,
            Self::BarShadow => theme.bar.shadow = color,
            Self::TipBackground => theme.tip.background = color,
            Self::TipIcon => theme.tip.icon = color,
            Self::TipShadow => theme.tip.shadow = color,
        }
    }
}

pub(crate) struct ThemePage {
    pub(crate) names: Vec<String>,
    pub(crate) selected: Option<usize>,
    pub(crate) draft: ThemeFile,
    pub(crate) new_name: String,
    pub(crate) status: String,
    /// 21 个槽的 `#AARRGGBB`，给 `color_box` 绑定。
    pub(crate) colors: Vec<String>,
    previews: Option<Previews>,
    previewer: preview::Previewer,
}

impl ThemePage {
    pub(crate) fn load() -> Self {
        let config = config::load();
        let names = list_names();
        let current = config
            .theme
            .curr_theme
            .trim()
            .trim_end_matches(".json")
            .to_owned();
        let selected = names
            .iter()
            .position(|name| name.eq_ignore_ascii_case(&current));
        let draft = selected
            .and_then(|index| load_named(&names[index]))
            .unwrap_or_else(default_draft);
        let colors = colors_of(&draft);
        Self {
            names,
            selected,
            draft,
            new_name: String::new(),
            status: String::new(),
            colors,
            previews: None,
            previewer: preview::Previewer::new(),
        }
    }

    pub(crate) fn selected_name(&self) -> Option<&str> {
        self.selected
            .and_then(|index| self.names.get(index))
            .map(String::as_str)
    }

    /// 当前选中的是用户自己创建、且不是 Default / Panic 的主题：可以删除。
    pub(crate) fn can_delete(&self) -> bool {
        self.selected_name().is_some_and(|name| {
            !is_reserved_theme_name(name) && find_named(name).is_some_and(|entry| entry.user)
        })
    }

    /// 删除当前选中的用户主题；如果它是正在应用的主题，切回 Default。
    pub(crate) fn delete_selected(&mut self) -> Result<String, String> {
        let name = self
            .selected_name()
            .map(str::to_owned)
            .ok_or_else(|| "先选一份主题再删除。".to_owned())?;
        if is_reserved_theme_name(&name) {
            return Err("「Default」「Panic」是随包内置主题，不能删除。".to_owned());
        }
        let entry = find_named(&name).ok_or_else(|| format!("找不到主题「{name}」。"))?;
        if !entry.user {
            return Err(format!("「{name}」是随包主题，不能删除。"));
        }
        std::fs::remove_file(&entry.path)
            .map_err(|error| format!("删除 {} 失败：{error}", entry.path.display()))?;

        let applied = config::load()
            .theme
            .curr_theme
            .trim()
            .trim_end_matches(".json")
            .to_owned();
        let switched = applied.eq_ignore_ascii_case(&name);
        let mut warning = None;
        if switched && let Err(error) = config::set_value("theme", "curr_theme", DEFAULT_THEME_FILE)
        {
            warning = Some(format!("但切回 Default 失败：{error}"));
        }

        self.names = list_names();
        self.selected = self
            .names
            .iter()
            .position(|item| item.eq_ignore_ascii_case(DEFAULT_THEME_FILE))
            .or_else(|| (!self.names.is_empty()).then_some(0));
        self.draft = self
            .selected_name()
            .and_then(load_named)
            .unwrap_or_else(default_draft);
        self.colors = colors_of(&self.draft);
        self.previews = None;
        self.new_name.clear();
        let mut message = format!("已删除主题「{name}」");
        if switched {
            message.push_str("，已切回 Default");
        }
        if let Some(warning) = warning {
            message.push('；');
            message.push_str(&warning);
        }
        Ok(message)
    }

    /// 页面可见时才渲染预览，避免启动时为一个可能不打开的页面加载字体库。
    pub(crate) fn ensure_previews(&mut self) {
        if self.previews.is_none() {
            self.previews = self.previewer.render(&self.draft);
        }
    }

    pub(crate) fn previews(&self) -> Option<&Previews> {
        self.previews.as_ref()
    }

    pub(crate) fn select(&mut self, index: usize) {
        let Some(name) = self.names.get(index).cloned() else {
            return;
        };
        self.selected = Some(index);
        self.new_name.clear();
        match find_named(&name) {
            Some(entry) => match ThemeFile::load(&entry.path) {
                Ok(theme) => {
                    self.draft = theme;
                    self.colors = colors_of(&self.draft);
                    self.previews = None;
                    self.status = format!("已载入 {}", entry.path.display());
                }
                Err(error) => {
                    self.status = format!("读 {} 失败：{error}", entry.path.display());
                }
            },
            None => self.status = format!("找不到主题「{name}」。"),
        }
    }

    pub(crate) fn refresh(&mut self) {
        let current = self.selected_name().map(str::to_owned);
        self.names = list_names();
        self.selected = current.and_then(|name| {
            self.names
                .iter()
                .position(|item| item.eq_ignore_ascii_case(&name))
        });
        self.status = "已重新扫描主题目录。".to_owned();
    }

    /// 新建主题：用默认配色立即保存为 `name.json`，并选中它。
    pub(crate) fn create(&mut self, name: String) {
        self.draft = default_draft();
        self.selected = None;
        self.colors = colors_of(&self.draft);
        self.previews = None;
        self.new_name = name;
        self.save();
        self.new_name.clear();
    }

    /// 颜色框回调。
    pub(crate) fn set_color(&mut self, index: usize, color: Rgba) {
        let Some(slot) = Slot::ALL.get(index) else {
            return;
        };
        slot.set(
            &mut self.draft,
            ThemeColor::argb(color.a, color.r, color.g, color.b),
        );
        self.colors[index] = slot.get(&self.draft).hex();
        self.previews = None;
        // 「确认保存」按钮已移除：选中的主题直接写回文件，避免调完颜色丢失。
        if let Some(stem) = self.selected_name().map(str::to_owned) {
            self.new_name = stem;
            self.save();
        } else {
            self.status = "颜色已改动。".to_owned();
        }
    }

    /// 「确认保存」：草稿写到用户目录 `%APPDATA%\CloudIME\Themes\<名字>.json`，只存不换。
    pub(crate) fn save(&mut self) {
        let stem = match theme_stem(&self.new_name, self.selected_name()) {
            Ok(stem) => stem,
            Err(reason) => {
                self.status = reason;
                return;
            }
        };
        let Some(dir) = theme_dir() else {
            self.status = "找不到用户目录（%APPDATA%），主题存不了。".to_owned();
            return;
        };
        let path = dir.join(format!("{stem}.json"));
        if let Err(error) = self.draft.save(&path) {
            self.status = format!("写主题文件失败：{error}");
            return;
        }
        self.new_name.clear();
        self.names = list_names();
        self.selected = self
            .names
            .iter()
            .position(|name| name.eq_ignore_ascii_case(&stem));
        self.status = format!(
            "已保存到 {}；点「应用主题」让三个窗口换上。",
            path.display()
        );
    }

    /// 「应用主题」：写 `[theme] curr_theme` 并立刻重启输入法服务。
    pub(crate) fn apply(&mut self) {
        let Some(name) = self.selected_name().map(str::to_owned) else {
            self.status = "先在「选择主题」里选一份，或保存一份新的，再点「应用主题」。".to_owned();
            return;
        };
        let value = format!("{name}.json");
        if let Err(error) = config::set_value("theme", "curr_theme", value) {
            self.status = error;
            return;
        }
        self.status = match server::restart() {
            Ok(()) => format!("已应用「{name}」并重启输入法服务：几秒后三个窗口换上它。"),
            Err(message) => format!("已写入配置，但重启输入法服务失败：{message}"),
        };
    }

    pub(crate) fn import(&mut self, owner: windows::Win32::Foundation::HWND) {
        let path = match OpenFile::new("导入主题")
            .filter("主题文件（.json）", &["json"])
            .show(owner)
        {
            Outcome::Selected(paths) if !paths.is_empty() => paths[0].clone(),
            Outcome::Selected(_) => {
                self.status = "导入主题：没有选择文件。".to_owned();
                return;
            }
            Outcome::Cancelled => {
                self.status = "导入主题：已取消。".to_owned();
                return;
            }
            Outcome::Failed(error) => {
                self.status = format!("导入主题：{error}");
                return;
            }
        };
        let theme = match ThemeFile::load(&path) {
            Ok(theme) => theme,
            Err(error) => {
                self.status = format!("「{}」不是主题文件：{error}", path.display());
                return;
            }
        };
        let raw = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        let stem = match theme_stem(raw, None) {
            Ok(stem) => stem,
            Err(reason) => {
                self.status = format!("导入失败：{reason}");
                return;
            }
        };
        let Some(dir) = theme_dir() else {
            self.status = "找不到用户目录（%APPDATA%），导入不了。".to_owned();
            return;
        };
        let target = dir.join(format!("{stem}.json"));
        if let Err(error) = theme.save(&target) {
            self.status = format!("导入失败：{error}");
            return;
        }
        self.names = list_names();
        self.selected = self.names.iter().position(|name| *name == stem);
        if let Some(entry) = find_named(&stem)
            && let Ok(theme) = ThemeFile::load(&entry.path)
        {
            self.draft = theme;
            self.colors = colors_of(&self.draft);
            self.previews = None;
        }
        self.status = format!("已导入「{stem}」；点「应用主题」让三个窗口换上。");
    }

    /// 「导出当前主题」：把草稿另存到用户挑的位置。
    pub(crate) fn export(&mut self, owner: windows::Win32::Foundation::HWND) {
        let name = self.selected_name().unwrap_or("theme").to_owned();
        let path = match SaveFile::new("导出当前主题")
            .filter("主题文件（.json）", &["json"])
            .default_name(format!("{name}.json"))
            .default_extension("json")
            .show(owner)
        {
            Outcome::Selected(paths) if !paths.is_empty() => paths[0].clone(),
            Outcome::Selected(_) => return,
            Outcome::Cancelled => {
                self.status = "导出主题：已取消。".to_owned();
                return;
            }
            Outcome::Failed(error) => {
                self.status = format!("导出主题：{error}");
                return;
            }
        };
        match self.draft.save(&path) {
            Ok(()) => self.status = format!("已导出到 {}。", path.display()),
            Err(error) => self.status = format!("导出失败：{error}"),
        }
    }
}

/// 由「新建名字框 + 当前选中的主题」定出要写的主题名（去 `.json`）。
fn theme_stem(typed: &str, selected: Option<&str>) -> Result<String, String> {
    let raw = if typed.trim().is_empty() {
        selected.unwrap_or_default()
    } else {
        typed
    };
    let stem = raw.trim().trim_end_matches(".json").trim();
    if stem.is_empty() {
        return Err("先给主题起个名字。".to_owned());
    }
    if is_reserved_theme_name(stem) {
        return Err("「Default」「Panic」是随包内置主题的名字，换一个。".to_owned());
    }
    Ok(stem.to_owned())
}

fn is_reserved_theme_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("default") || name.eq_ignore_ascii_case("panic")
}

fn root() -> Option<PathBuf> {
    cloudime_platform::resources::bundled_root()
}

fn list_names() -> Vec<String> {
    list_themes(root().as_deref())
        .into_iter()
        .map(|entry| entry.name)
        .collect()
}

fn find_named(name: &str) -> Option<ThemeEntry> {
    find_theme(root().as_deref(), name)
}

fn load_named(name: &str) -> Option<ThemeFile> {
    find_named(name).and_then(|entry| ThemeFile::load(&entry.path).ok())
}

fn default_draft() -> ThemeFile {
    find_named(DEFAULT_THEME_FILE)
        .and_then(|entry| ThemeFile::load(&entry.path).ok())
        .unwrap_or_default()
}

fn theme_dir() -> Option<PathBuf> {
    cloudime_platform::dirs::user_dir().map(|dir| dir.join(THEMES_DIR))
}

fn colors_of(theme: &ThemeFile) -> Vec<String> {
    Slot::ALL.iter().map(|slot| slot.get(theme).hex()).collect()
}

/// 预览三块图；页面每次渲染时注册给 `image` 节点。
pub(crate) fn preview_images(
    previews: &Previews,
) -> [(&'static str, Arc<cloud_ui_render::Pixmap>); 3] {
    [
        ("theme-preview-candidate", Arc::clone(&previews.candidate)),
        ("theme-preview-bar", Arc::clone(&previews.bar)),
        ("theme-preview-tip", Arc::clone(&previews.tip)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_typed_name_wins_and_drops_the_json_suffix() {
        assert_eq!(
            theme_stem("my-theme.json", Some("default")),
            Ok("my-theme".to_owned())
        );
    }

    #[test]
    fn an_empty_name_falls_back_to_the_selected_theme() {
        assert_eq!(theme_stem("  ", Some("custom")), Ok("custom".to_owned()));
        assert_eq!(theme_stem("", None), Err("先给主题起个名字。".to_owned()));
    }

    #[test]
    fn the_reserved_names_are_rejected() {
        for name in ["default", "default.json", "Default", "panic", "PANIC.json"] {
            assert!(theme_stem(name, None).is_err(), "{name} 应该被拒");
            assert!(is_reserved_theme_name(name.trim_end_matches(".json")));
        }
    }

    #[test]
    fn colors_cover_all_slots() {
        let colors = colors_of(&ThemeFile::default());
        assert_eq!(colors.len(), Slot::ALL.len());
        assert!(colors.iter().all(|color| color.starts_with('#')));
        assert!(Slot::ALL.iter().all(|slot| !slot.label().is_empty()));
    }
}
