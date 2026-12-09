//! 设置页外壳：顶部导航、页面切换、窗口几何记忆，以及阶段 1 的文件对话框入口。
//!
//! 页面本体在 `app.json` + `pages/*.json`；这里只维护当前页、演示状态与事件路由。
//! 逐页迁移会把 `pages/` 里的占位页换成真实表单，Rust 侧再接配置读写。

use cloud_ui::{AppEvent, AppLayout, Application, Context, LayoutEvent, Theme, View};
use cloud_ui_render::Document;

use crate::file_dialog::{OpenFile, Outcome, SaveFile};
use crate::geometry::Geometry;

/// 与 `app.json` 的 8 个可滚动页面、按钮滑轨项目数一致。
const PAGE_COUNT: usize = 8;

/// 页面布局的固定占高（点）：与 `app.json` 里的 page padding / 导航高度 / 列间距保持一致。
const PAGE_PADDING: f32 = 16.0;
const RAIL_HEIGHT: f32 = 40.0;
const COLUMN_GAP: f32 = 12.0;

pub(crate) struct SettingsApp {
    layout: AppLayout,
    page: usize,
    pointer: Option<(f32, f32)>,
    /// 词库页的演示开关；真实配置读写随该页迁移接入。
    rare_items: bool,
    /// 最近一次操作的结果，显示在词库页底部。
    status: String,
    /// 最近一帧的正常窗口几何；关闭时写盘（最大化 / 最小化期间不更新）。
    last_geometry: Option<Geometry>,
}

impl SettingsApp {
    pub(crate) fn new(layout: AppLayout) -> Self {
        Self {
            layout,
            page: 0,
            pointer: None,
            rare_items: true,
            status: String::new(),
            last_geometry: None,
        }
    }

    /// 布局校验测试用。
    #[cfg(test)]
    pub(crate) fn layout_for_test(&self) -> &AppLayout {
        &self.layout
    }

    /// 布局校验测试用。
    #[cfg(test)]
    pub(crate) fn data_for_test(&self, page_height: f32) -> serde_json::Value {
        self.data(page_height)
    }

    fn data(&self, page_height: f32) -> serde_json::Value {
        let mut visible = [false; PAGE_COUNT];
        visible[self.page.min(PAGE_COUNT - 1)] = true;
        serde_json::json!({
            "page_visible": visible,
            "page_height": page_height,
            "rare_items": self.rare_items,
            "dictionary_status": self.status,
        })
    }

    fn handle(&mut self, event: LayoutEvent, ctx: &Context) {
        match event {
            LayoutEvent::ButtonSlideRailSelectedIndexChanged {
                name,
                selected_index,
            } if name == "settings-nav" => {
                self.page = usize::from(selected_index).min(PAGE_COUNT - 1);
            }
            LayoutEvent::SwitchChanged { name, value } if name == "rare-items" => {
                self.rare_items = value;
            }
            LayoutEvent::ButtonClicked { name } => match name.as_str() {
                "import-dictionary" => {
                    self.status = describe(
                        "导入词库",
                        OpenFile::new("导入词库")
                            .filter("词库文件（.db）", &["db"])
                            .multiple()
                            .show(ctx.hwnd()),
                    );
                }
                "export-dictionary" => {
                    self.status = describe(
                        "导出词库列表",
                        SaveFile::new("导出词库列表")
                            .filter("文本文件（.txt）", &["txt"])
                            .default_name("词库列表.txt")
                            .default_extension("txt")
                            .show(ctx.hwnd()),
                    );
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// 记住正常状态下的客户区几何；最大化 / 最小化时不覆盖上次的正常值。
    fn remember(&mut self, ctx: &Context) {
        if ctx.is_maximized() {
            return;
        }
        let (width, height) = ctx.size();
        if width < 240.0 || height < 180.0 {
            return;
        }
        let Some((x, y)) = ctx.position() else {
            return;
        };
        self.last_geometry = Some(Geometry {
            x,
            y,
            width,
            height,
        });
    }
}

impl Drop for SettingsApp {
    fn drop(&mut self) {
        if let Some(geometry) = self.last_geometry {
            geometry.save();
        }
    }
}

/// 把对话框结果变成一行给用户看的话。
fn describe(prefix: &str, outcome: Outcome) -> String {
    match outcome {
        Outcome::Selected(paths) if paths.is_empty() => format!("{prefix}：没有选择文件。"),
        Outcome::Selected(paths) => {
            let names: Vec<String> = paths
                .iter()
                .map(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string())
                })
                .collect();
            format!(
                "{prefix}：已选择 {} 个文件（{}）。",
                paths.len(),
                names.join("、")
            )
        }
        Outcome::Cancelled => format!("{prefix}：已取消。"),
        Outcome::Failed(error) => format!("{prefix}：{error}"),
    }
}

impl Application for SettingsApp {
    fn update(&mut self, ctx: &mut Context) {
        for event in ctx.events() {
            match event {
                AppEvent::Key { vk, pressed: true } if *vk == 0x1B => {
                    if self.layout.popup_open() {
                        self.layout.close_popups();
                        return;
                    }
                    ctx.close();
                    return;
                }
                AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                AppEvent::MouseLeft => self.pointer = None,
                _ => {}
            }
        }
        for event in self.layout.update(ctx) {
            self.handle(event, ctx);
        }
    }

    fn view(&mut self, ctx: &Context) -> Document {
        let theme = Theme::default();
        let (width, height) = ctx.size();
        // 页面高度 = 客户区 − 标题栏 − 页面上下 padding − 导航高度 − 导航与页面的间距。
        let page_height =
            (height - theme.title_bar().height - PAGE_PADDING * 2.0 - RAIL_HEIGHT - COLUMN_GAP)
                .max(120.0);
        let data = self.data(page_height);
        let mut view = View::new(width, height);
        view.set_dpi(ctx.dpi());
        if let Some((x, y)) = self.pointer {
            view.pointer(x, y);
        }
        self.layout
            .build(&mut view, &theme, &data, ctx.is_maximized());
        let document = view.build_with_shaper(ctx);
        self.remember(ctx);
        document
    }
}
