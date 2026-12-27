//! 云朵输入法 Windows 设置界面入口：CloudUI 自绘窗口 + JSON 页面。
//!
//! 窗口、导航和页面结构在 `app.json` / `pages/*.json`；Rust 只负责启动、单实例、
//! 窗口几何记忆与事件路由。非 Windows 编成空壳，让工作区能整体编译。

#![cfg_attr(windows, windows_subsystem = "windows")]
// 设置页的 data 是一棵很大的 json! 对象，默认递归上限不够。
#![recursion_limit = "512"]

#[cfg(windows)]
mod app;
/// 词库页的数据来源：列表、移除与导入。
#[cfg(windows)]
mod bank;
/// 候选页：排布、字体、序号样式、程序名单与本地模型。
#[cfg(windows)]
mod candidate;
/// 配置读写：统一 `config.toml` 路径与失败日志。
#[cfg(windows)]
mod config;
/// 调试页：输入统计、开关与日志 / 数据目录入口。
#[cfg(windows)]
mod debug;
#[cfg(windows)]
mod file_dialog;
#[cfg(windows)]
mod geometry;
/// 「下载其他词典」辅助窗口。
#[cfg(windows)]
mod glossary_download;
/// 设置页的 SVG 图标按钮（翻页、短语编辑的取消 / 确定）。
#[cfg(windows)]
mod icons;
/// 输入页：输入方案、模糊音 / 符号映射与双键 / 形码方案。
#[cfg(windows)]
mod input;
#[cfg(windows)]
mod log;
/// 调试页的「管理在线配置」辅助窗口：WebDAV 上的配置备份 zip 列表与同步。
#[cfg(windows)]
mod online_config;
/// 短语页：短语库 CRUD 与分页。
#[cfg(windows)]
mod phrase;
/// 短语编辑辅助窗口（新增 / 编辑一条短语）。
#[cfg(windows)]
mod phrase_editor;
/// 脚本页：本地脚本列表、分页与目录 / 重启操作。
#[cfg(windows)]
mod scripts;
/// 「在线脚本」辅助窗口：拉取官方脚本列表并逐条安装。
#[cfg(windows)]
mod scripts_online;
/// 脚本页迁移后才会调「重启输入法服务」。
#[cfg(windows)]
#[allow(dead_code)]
mod server;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod single_instance;
/// 翻译页的数据来源：`[translate]` 配置与本地词典清单。
#[cfg(windows)]
mod theme;
#[cfg(windows)]
mod translate;
/// 设置程序自己的界面主题：只覆盖字号，颜色沿用 CloudUI 默认浅色主题。
#[cfg(windows)]
mod ui_theme;

/// 8 个子页面（相对 `app.json`）；内嵌进 exe，不依赖运行目录。
#[cfg(windows)]
const PAGES: &[(&str, &str)] = &[
    ("pages/input.json", include_str!("pages/input.json")),
    (
        "pages/candidates.json",
        include_str!("pages/candidates.json"),
    ),
    (
        "pages/dictionary.json",
        include_str!("pages/dictionary.json"),
    ),
    ("pages/phrases.json", include_str!("pages/phrases.json")),
    ("pages/translate.json", include_str!("pages/translate.json")),
    ("pages/theme.json", include_str!("pages/theme.json")),
    ("pages/scripts.json", include_str!("pages/scripts.json")),
    ("pages/debug.json", include_str!("pages/debug.json")),
];

#[cfg(windows)]
fn main() {
    if !single_instance::acquire() {
        return;
    }
    if let Err(error) = run() {
        // GUI 子系统没有控制台：记文件日志，再弹个框让用户知道发生了什么（最常见是文件缺失）。
        log::error(format!("设置界面启动失败: {error:?}"));
        show_error(&format!(
            "设置界面启动失败，请重新安装云朵输入法；仍不行请把日志目录发给作者。\n\n{error}"
        ));
    }
}

#[cfg(windows)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let layout = cloud_ui::AppLayout::parse_with_sources(include_str!("app.json"), PAGES)?;
    let mut options = layout.window();
    options.icon = Some(cloud_ui::WindowIcon::Resource(1));
    if let Some(geometry) = geometry::Geometry::load() {
        options.size = (geometry.width, geometry.height);
    }
    options.position = geometry::restore_position();
    cloud_ui::run_native(options, app::SettingsApp::new(layout))?;
    Ok(())
}

/// 启动失败提示走系统消息框；rfd 已随旧 UI 一起移除。
#[cfg(windows)]
fn show_error(message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::HSTRING;

    let text = HSTRING::from(message);
    let title = HSTRING::from("云朵输入法 设置");
    unsafe {
        MessageBoxW(None, &text, &title, MB_OK | MB_ICONERROR);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("cloudime-settings 只在 Windows 上提供界面。");
}

#[cfg(all(test, windows))]
mod tests {
    use cloud_ui::AppLayout;

    /// JSON 能加载、data 覆盖全部绑定；改页面时这条先炸，比开窗口才发现快。
    #[test]
    fn layout_and_data_validate() {
        let layout = AppLayout::parse_with_sources(include_str!("app.json"), super::PAGES)
            .expect("设置页布局应能加载");
        let app = super::app::SettingsApp::new(layout);
        let data = app.data_for_test(600.0);
        app.layout_for_test()
            .validate_data(&data)
            .unwrap_or_else(|errors| panic!("{errors:#?}"));
    }
}
