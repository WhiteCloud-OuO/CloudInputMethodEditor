//! 特殊字符输入器：置顶、默认不抢焦点的特殊符号面板。
//!
//! 由悬浮状态条的「特殊字符」按钮启动（Server 按 exe 旁的固定名
//! `SpecialSymbolsInserter.exe` 起它）；不经过 Server / TSF / 协议。
//! 界面在 `app.json`，由 Cloud UI 的 `AppLayout` 展开。

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod data;
mod fancy;
mod fonts;
mod inject;
mod kana;
mod theme;

use cloud_ui::{AppLayout, RenderSettings, run_native};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("warn"))
        .try_init();

    // 先记下启动时的前台窗口：默认不抢焦点，这个就是 SendInput 的第一目标。
    let target = inject::foreground_window();
    let mut theme = theme::load();
    theme.input_height = Some(34.0);
    // 制表符页（┌ ┏ ╔ 三块）优先用旧版就指定的「宋体-PUA」；没装就退回雅黑。
    let box_family = fonts::installed_family(&["宋体-PUA", "SimSun-PUA"])
        .unwrap_or_else(|| "Microsoft YaHei UI".to_owned());
    let render_settings = RenderSettings {
        // 符号优先用 Segoe UI Symbol：多数符号在它是单色字形，
        // 落到 Segoe UI Emoji 会变成彩色（☑ 变蓝框），与原版不一致；缺字再回退中文 / 假名字体。
        candidate_font: ("Segoe UI Symbol".to_owned(), 14.0),
        pinyin_font: ("Microsoft YaHei UI".to_owned(), 11.0),
        // 组字工具之外没有「序号」，这一槽借给制表符页的框线字符。
        item_number_font: (box_family, 12.0),
        // 符号页里 ⑫ ♥ ✓ 🅐 这类字符靠补充字体兜底（cosmic-text 按字回退）。
        symbol_font: "Segoe UI Symbol".to_owned(),
        japanese_font: "MS Gothic".to_owned(),
        ..RenderSettings::default()
    };
    let layout = AppLayout::parse(include_str!("app.json"))?;
    let mut options = layout.window();
    options.top_most = true;
    options.no_activate = true;
    options.shadow = true;
    options.render_settings = render_settings;
    run_native(options, app::SsiApp::new(layout, theme, target))?;
    Ok(())
}
