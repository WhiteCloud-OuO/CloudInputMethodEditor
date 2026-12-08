//! Windows 的字体文件清单：默认界面字体（更纱黑体 UI SC → 微软雅黑）、Segoe UI、
//! Yu Gothic、Segoe UI Emoji（COLRv0）。

use std::path::PathBuf;

use super::{UiFont, directwrite};

fn fonts_dir() -> PathBuf {
    std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("Fonts")
}

/// 默认界面字体：更纱黑体 UI SC，其次微软雅黑；系统里都没有时返回 `None`。
pub(super) fn default_ui_font() -> Option<UiFont> {
    ["Sarasa UI SC", "Microsoft YaHei", "Microsoft YaHei UI"]
        .into_iter()
        .find_map(|family| {
            let files = directwrite::family_files(family);
            (!files.is_empty()).then(|| UiFont {
                family: family.to_owned(),
                files,
            })
        })
}

pub(super) fn ui_fonts() -> Vec<PathBuf> {
    vec![
        fonts_dir().join("segoeui.ttf"),
        // 词性（`n.` `adj.`…）要真斜体：Segoe UI 的斜体面得单独加载，光请求 Italic 会回落到正体
        fonts_dir().join("segoeuii.ttf"),
        fonts_dir().join("arial.ttf"),
        fonts_dir().join("ariali.ttf"),
    ]
}

pub(super) fn script_fonts(locale: &str) -> Vec<PathBuf> {
    let dir = fonts_dir();
    let mut fonts = Vec::new();
    if locale.starts_with("zh-TW") || locale.starts_with("zh-HK") {
        fonts.push(dir.join("msjh.ttc"));
    } else if !locale.starts_with("ja") {
        fonts.push(dir.join("msyh.ttc"));
    }
    fonts.push(dir.join("YuGothR.ttc"));
    fonts.push(dir.join("yugothm.ttc"));
    fonts
}

pub(super) fn emoji_fonts() -> Vec<PathBuf> {
    vec![fonts_dir().join("seguiemj.ttf")]
}
