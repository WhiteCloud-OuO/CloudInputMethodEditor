//! 特殊字符输入器主窗口：7 个标签页、符号网格、英文花体转换。
//!
//! 窗口默认置顶且不抢焦点（`WindowOptions.no_activate`）：点符号时焦点还在目标程序里，
//! 左键用 `SendInput` 把字符敲进去、右键复制；第 7 页要输入英文，切过去时临时允许激活。
//! 界面结构全部在 `app.json`，这里只维护状态、数据和事件路由。

use cloud_ui::{AppEvent, AppLayout, Application, Context, LayoutEvent, MouseButton, Theme, View};
use cloud_ui_render::{Document, FontSlot};

use crate::data::{self, GridBox, Page};
use crate::fancy;
use crate::inject;
use crate::kana::{self, Variant};

/// 窗口内边距。
const MARGIN: f32 = 16.0;
/// 顶部「页面标签」按钮滑轨的控件名。
const TAB_RAIL: &str = "tabs";
/// 符号方格控件名。
const TILE_GRID: &str = "glyphs";
/// 英文花体输入框控件名。
const INPUT: &str = "ssi.input";
/// 第 7 页（英文花体）的页号。
const FANCY: usize = 6;
/// 第 5 页（日文假名）的页号。
const KANA_PAGE: usize = 4;
/// 第 6 页（制表符 / 箭头）的页号。
const BOX_PAGE: usize = 5;

const KANA_POSITION_PAIRS: &[(&str, &str)] = &[
    ("し", "う"),
    ("え", "て"),
    ("お", "る"),
    ("シ", "ウ"),
    ("エ", "テ"),
    ("オ", "ル"),
];

/// 方格里的一个可点击项对应什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemAction {
    /// 当前页里的符号下标。
    Glyph(usize),
    /// 日文页右侧的变体开关。
    Kana(Variant),
}

pub struct SsiApp {
    layout: AppLayout,
    pages: Vec<Page>,
    styles: Vec<Vec<char>>,
    grid: GridBox,
    theme: Theme,
    page: usize,
    style: usize,
    input: String,
    result: String,
    /// 日文假名页的变体模式（无 / 浊゛ / 半゜）。
    kana: Variant,
    /// 状态行里的提示 / 错误；`None` 时按悬停显示码位。
    message: Option<String>,
    pointer: Option<(f32, f32)>,
    /// 当前悬停的方格项下标；映射回 `item_actions`。
    hovered: Option<usize>,
    /// 上一帧方格里各项对应的符号 / 变体开关，事件回路由它翻译。
    item_actions: Vec<ItemAction>,
    /// 切到第 7 页后要等窗口去掉 `WS_EX_NOACTIVATE`，下一帧再激活并聚焦。
    pending_activate: bool,
    focus_input: bool,
    /// 本窗口句柄（`isize`），用于判断前台是不是自己。
    own: Option<isize>,
    /// 上一个目标窗口（`SendInput` 往哪儿送）。
    target: Option<isize>,
    kana_reordered: bool,
    middle_sequence: u8,
}

impl SsiApp {
    pub fn new(layout: AppLayout, mut theme: Theme, target: Option<isize>) -> Self {
        let pages = data::load();
        let grid = data::grid_box(&pages);
        let styles = data::load_styles();
        crate::theme::apply_settings_controls(&mut theme);
        Self {
            layout,
            pages,
            styles,
            grid,
            theme,
            page: 0,
            style: 0,
            input: String::new(),
            result: String::new(),
            kana: Variant::Plain,
            message: None,
            pointer: None,
            hovered: None,
            item_actions: Vec::new(),
            pending_activate: false,
            focus_input: false,
            own: None,
            target,
            kana_reordered: false,
            middle_sequence: 0,
        }
    }

    fn swap_kana_positions(&mut self) {
        let Some(page) = self.pages.get_mut(KANA_PAGE) else {
            return;
        };
        for (first, second) in KANA_POSITION_PAIRS {
            let Some(first_index) = page.glyphs.iter().position(|glyph| glyph.text == *first)
            else {
                continue;
            };
            let Some(second_index) = page.glyphs.iter().position(|glyph| glyph.text == *second)
            else {
                continue;
            };
            let (x, y) = (page.glyphs[first_index].x, page.glyphs[first_index].y);
            page.glyphs[first_index].x = page.glyphs[second_index].x;
            page.glyphs[first_index].y = page.glyphs[second_index].y;
            page.glyphs[second_index].x = x;
            page.glyphs[second_index].y = y;
        }
    }

    fn restore_kana_positions(&mut self) {
        if self.kana_reordered {
            self.swap_kana_positions();
            self.kana_reordered = false;
        }
    }

    fn is_middle_target(&self) -> bool {
        if self.page != 0 {
            return false;
        }
        let Some(index) = self.hovered else {
            return false;
        };
        let Some(ItemAction::Glyph(glyph_index)) = self.item_actions.get(index).copied() else {
            return false;
        };
        self.pages
            .get(self.page)
            .and_then(|page| page.glyphs.get(glyph_index))
            .is_some_and(|glyph| glyph.text == "♥")
    }

    fn handle_middle_press(&mut self, ctrl: bool) {
        if !ctrl || !self.is_middle_target() {
            self.middle_sequence = 0;
            return;
        }
        if self.kana_reordered {
            return;
        }
        self.middle_sequence = self.middle_sequence.saturating_add(1);
        if self.middle_sequence >= 3 {
            self.middle_sequence = 0;
            self.swap_kana_positions();
            self.kana_reordered = true;
        }
    }

    fn page_count(&self) -> usize {
        self.pages.len() + 1
    }

    fn tab_title(&self, index: usize) -> &str {
        if index == FANCY {
            "英文花体"
        } else {
            self.pages.get(index).map_or("", |page| page.title.as_str())
        }
    }

    /// 切页：进第 7 页允许激活并聚焦输入框，离开时恢复「不抢焦点」。
    fn set_page(&mut self, page: usize, ctx: &Context) {
        if page == self.page || page >= self.page_count() {
            return;
        }
        let leaving_fancy = self.page == FANCY;
        self.page = page;
        self.message = None;
        self.hovered = None;
        self.middle_sequence = 0;
        self.item_actions.clear();
        if page == FANCY {
            ctx.set_no_activate(false);
            // 去掉 NOACTIVATE 的窗口命令在这一帧画完才执行，激活推迟到下一帧。
            self.pending_activate = true;
            self.focus_input = false;
            ctx.request_redraw();
        } else if leaving_fancy {
            ctx.set_no_activate(true);
            self.pending_activate = false;
            self.focus_input = false;
            self.layout.blur();
            ctx.request_redraw();
        }
    }

    /// 把字符送进目标程序：先把前台还回去（需要时），再 `SendInput`。
    fn insert(&mut self, text: &str) {
        let own = self.own;
        if let Some(foreground) = inject::foreground_window()
            && Some(foreground) != own
        {
            self.target = Some(foreground);
        }
        if let Some(target) = self.target
            && Some(target) != own
            && inject::foreground_window() == own
        {
            inject::activate(target);
        }
        self.message = Some(match inject::inject(text) {
            Ok(()) => format!("已输入：{text}"),
            Err(error) => error,
        });
    }

    fn copy(&mut self, text: &str) {
        self.message = Some(match inject::copy(text) {
            Ok(()) => format!("已复制：{text}"),
            Err(error) => error,
        });
    }

    fn refresh_result(&mut self) {
        self.result = self
            .styles
            .get(self.style)
            .map_or_else(String::new, |style| fancy::convert(&self.input, style));
    }

    fn glyph_text(&self, glyph_index: usize) -> Option<String> {
        let glyph = self.pages.get(self.page)?.glyphs.get(glyph_index)?;
        Some(self.output_text(&glyph.text))
    }

    /// 左键点击方格：符号上屏，日文页右侧控制格切换变体。
    fn activate_item(&mut self, index: usize) {
        self.middle_sequence = 0;
        match self.item_actions.get(index).copied() {
            Some(ItemAction::Glyph(glyph_index)) => {
                if let Some(text) = self.glyph_text(glyph_index) {
                    self.message = None;
                    self.insert(&text);
                }
            }
            Some(ItemAction::Kana(variant)) => {
                self.kana = variant;
                self.message = None;
                self.hovered = None;
            }
            None => {}
        }
    }

    /// 右键方格：复制对应符号。
    fn secondary_item(&mut self, index: usize) {
        self.middle_sequence = 0;
        if let Some(ItemAction::Glyph(glyph_index)) = self.item_actions.get(index).copied()
            && let Some(text) = self.glyph_text(glyph_index)
        {
            self.copy(&text);
        }
    }

    /// 按钮点击：花体样式 / 复制结果；标题栏关闭由窗口壳自动处理。
    fn click_button(&mut self, name: &str) {
        if let Some(index) = name.strip_prefix("style-") {
            if let Ok(index) = index.parse::<usize>() {
                self.style = index.min(self.styles.len().saturating_sub(1));
                self.refresh_result();
            }
            return;
        }
        if name == "copy" {
            let result = self.result.clone();
            if result.is_empty() {
                self.message = Some("还没有可复制的结果".to_owned());
            } else {
                self.copy(&result);
            }
        }
    }

    /// 真正要输入 / 复制的文本：日文页按当前变体模式转换，其余页原样。
    fn output_text(&self, text: &str) -> String {
        if self.page == KANA_PAGE {
            kana::apply(text, self.kana)
        } else {
            text.to_owned()
        }
    }

    /// 按钮上要显示的文本：假名页的浊音 / 半浊音模式换成对应写法；
    /// 没有变体的假名返回 `None`（隐藏，和旧版一致）。
    fn display_text(&self, text: &str) -> Option<String> {
        if self.page != KANA_PAGE {
            return Some(text.to_owned());
        }
        match self.kana {
            Variant::Plain => Some(text.to_owned()),
            mode => text
                .chars()
                .next()
                .and_then(|character| mode.map(character))
                .map(String::from),
        }
    }

    /// 顶部标签栏字号：等宽项目，按最长标题缩到放得下为止。
    fn tab_text_size(
        &self,
        width: f32,
        measure: &mut dyn FnMut(&str, FontSlot, f32) -> (f32, f32),
    ) -> f32 {
        let tab_width = (width - MARGIN * 2.0).max(1.0);
        let count = self.page_count().max(1) as f32;
        let style = self.theme.button_slide_rail();
        // 与 app.json 保持一致：不覆盖 padding / gap，沿用主题缺省值。
        let inset = style.border_width.max(0.0) + style.padding.max(0.0);
        let gap = style.gap.max(0.0);
        let item_width = ((tab_width - inset * 2.0 - gap * (count - 1.0)) / count).max(1.0);
        let mut text_size = 9.0;
        for candidate in [13.0, 12.0, 11.0, 10.0, 9.0] {
            let widest = (0..self.page_count())
                .map(|index| measure(self.tab_title(index), FontSlot::Candidate, candidate).0)
                .fold(0.0f32, f32::max);
            if widest <= (item_width - 6.0).max(1.0) {
                text_size = candidate;
                break;
            }
        }
        text_size
    }

    /// 生成这一帧的 `app.json` 数据；同时记录方格里每一项对应的动作。
    fn data(
        &mut self,
        width: f32,
        measure: &mut dyn FnMut(&str, FontSlot, f32) -> (f32, f32),
    ) -> serde_json::Value {
        let mut glyphs = Vec::new();
        let mut item_actions = Vec::new();
        if self.page != FANCY
            && let Some(page) = self.pages.get(self.page)
        {
            for (glyph_index, glyph) in page.glyphs.iter().enumerate() {
                let x = glyph.x - self.grid.min_x;
                let y = glyph.y - self.grid.min_y;
                // 日文页右侧三个「无 / 浊゛ / 半゜」是变体开关，不注入。
                if self.page == KANA_PAGE
                    && let Some(variant) = kana_variant(&glyph.text)
                {
                    glyphs.push(serde_json::json!({
                        "text": glyph.text,
                        "x": x,
                        "y": y,
                        "kind": "control",
                        "selected": self.kana == variant,
                    }));
                    item_actions.push(ItemAction::Kana(variant));
                    continue;
                }
                let Some(shown) = self.display_text(&glyph.text) else {
                    continue;
                };
                let slot = if self.page == BOX_PAGE && is_box_drawing(&glyph.text) {
                    "item_number"
                } else {
                    "candidate"
                };
                glyphs.push(serde_json::json!({
                    "text": shown,
                    "x": x,
                    "y": y,
                    "slot": slot,
                }));
                item_actions.push(ItemAction::Glyph(glyph_index));
            }
        }
        self.item_actions = item_actions;

        let style_labels: Vec<String> = self
            .styles
            .iter()
            .map(|style| fancy::label(style))
            .collect();
        let style_selected: Vec<bool> = (0..self.styles.len())
            .map(|index| index == self.style)
            .collect();
        let status = self.status_text();
        let status_color = if self
            .message
            .as_deref()
            .is_some_and(|text| text.starts_with("已"))
        {
            "accent"
        } else {
            "muted"
        };
        serde_json::json!({
            "tab_text_size": self.tab_text_size(width, measure),
            "show_symbols": self.page != FANCY,
            "show_fancy": self.page == FANCY,
            "glyphs": glyphs,
            "grid_width": self.grid.width,
            "grid_height": self.grid.height,
            "input": self.input,
            "result": self.result,
            "style_labels": style_labels,
            "style_selected": style_selected,
            "status": status,
            "status_color": status_color,
        })
    }

    fn status_text(&self) -> String {
        if let Some(message) = &self.message {
            return message.clone();
        }
        if self.page == FANCY {
            return "输入英文文本，选一种样式，再点「复制结果」".to_owned();
        }
        if let Some(item_index) = self.hovered
            && let Some(ItemAction::Glyph(glyph_index)) = self.item_actions.get(item_index).copied()
            && let Some(glyph) = self
                .pages
                .get(self.page)
                .and_then(|page| page.glyphs.get(glyph_index))
        {
            let display = self.output_text(&glyph.text);
            let character = display.chars().next().unwrap_or(' ');
            return format!(
                "{display} · U+{:04X}    左键输入 · 右键复制",
                character as u32
            );
        }
        if self.page == KANA_PAGE {
            let mode = match self.kana {
                Variant::Plain => "无",
                Variant::Voiced => "浊゛",
                Variant::SemiVoiced => "半゜",
            };
            return format!("假名变体：{mode}    点右侧 无 / 浊゛ / 半゜ 切换");
        }
        "左键输入 · 右键复制".to_owned()
    }
}

impl Application for SsiApp {
    fn update(&mut self, ctx: &mut Context) {
        self.own = Some(ctx.hwnd().0 as isize);
        if self.pending_activate && self.page == FANCY {
            self.pending_activate = false;
            if let Some(own) = self.own {
                inject::activate(own);
            }
            self.focus_input = true;
        }
        let events = ctx.events().to_vec();
        for event in &events {
            match event {
                AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                AppEvent::MouseLeft => self.pointer = None,
                _ => {}
            }
        }
        let ctrl = ctx.ctrl_down();
        let layout_events = self.layout.update(ctx);
        for event in layout_events {
            match event {
                LayoutEvent::ButtonSlideRailSelectedIndexChanged {
                    name,
                    selected_index,
                } if name.as_str() == TAB_RAIL => {
                    self.set_page(usize::from(selected_index), ctx);
                }
                LayoutEvent::TileGridClicked { name, index } if name.as_str() == TILE_GRID => {
                    self.activate_item(index);
                }
                LayoutEvent::TileGridSecondaryClicked { name, index }
                    if name.as_str() == TILE_GRID =>
                {
                    self.secondary_item(index);
                }
                LayoutEvent::TileGridHovered { name, index } if name.as_str() == TILE_GRID => {
                    self.hovered = index.filter(|index| {
                        matches!(self.item_actions.get(*index), Some(ItemAction::Glyph(_)))
                    });
                }
                LayoutEvent::ButtonClicked { name } => self.click_button(&name),
                LayoutEvent::TextChanged { name, text } if name.as_str() == INPUT => {
                    self.input = text;
                    self.refresh_result();
                }
                _ => {}
            }
        }
        for event in &events {
            if let AppEvent::MouseButton {
                button,
                pressed: true,
                ..
            } = event
            {
                match button {
                    MouseButton::Middle => self.handle_middle_press(ctrl),
                    MouseButton::Left | MouseButton::Right => self.middle_sequence = 0,
                }
            }
        }
        if self.focus_input && self.page == FANCY {
            if self.layout.focus(INPUT) {
                self.focus_input = false;
            }
            // 焦点在 layout.update 之后才写上，再补一帧让 IME 文本存储与光标状态同步。
            ctx.request_redraw();
        }
    }

    fn view(&mut self, ctx: &Context) -> Document {
        let (width, height) = ctx.size();
        let theme = self.theme;
        let mut measure =
            |text: &str, slot: FontSlot, size: f32| ctx.measure_text(text, slot, size);
        let data = self.data(width, &mut measure);
        let mut view = View::new(width, height);
        view.set_dpi(ctx.dpi());
        if let Some((x, y)) = self.pointer {
            view.pointer(x, y);
        }
        self.layout
            .build(&mut view, &theme, &data, ctx.is_maximized());
        view.build_with_shaper(ctx)
    }
}

impl Drop for SsiApp {
    fn drop(&mut self) {
        self.restore_kana_positions();
    }
}

/// 日文页右侧的三个变体开关。
fn kana_variant(text: &str) -> Option<Variant> {
    match text {
        "无" => Some(Variant::Plain),
        "浊゛" => Some(Variant::Voiced),
        "半゜" => Some(Variant::SemiVoiced),
        _ => None,
    }
}

/// 制表符页的框线字符（U+2500..U+257F）。
fn is_box_drawing(text: &str) -> bool {
    let mut chars = text.chars();
    matches!(
        (chars.next(), chars.next()),
        (Some(character), None) if ('\u{2500}'..='\u{257F}').contains(&character)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> SsiApp {
        let layout = AppLayout::parse(include_str!("../app.json")).expect("app.json");
        SsiApp::new(layout, crate::theme::dark(), None)
    }

    fn test_data(app: &mut SsiApp) -> serde_json::Value {
        app.data(620.0, &mut |text, _slot, size| {
            (text.chars().count() as f32 * size * 0.6, size * 1.25)
        })
    }

    #[test]
    fn kana_variants_are_recognized() {
        assert_eq!(kana_variant("无"), Some(Variant::Plain));
        assert_eq!(kana_variant("浊゛"), Some(Variant::Voiced));
        assert_eq!(kana_variant("半゜"), Some(Variant::SemiVoiced));
        assert_eq!(kana_variant("あ"), None);
    }

    #[test]
    fn box_drawing_characters_are_recognized() {
        assert!(is_box_drawing("┌"));
        assert!(is_box_drawing("╔"));
        assert!(is_box_drawing("┉"));
        assert!(!is_box_drawing("→"));
        assert!(!is_box_drawing("あ"));
        assert!(!is_box_drawing(""));
    }

    #[test]
    fn output_text_applies_the_kana_variant() {
        let mut app = test_app();
        app.page = KANA_PAGE;
        assert_eq!(app.output_text("か"), "か");
        app.kana = Variant::Voiced;
        assert_eq!(app.output_text("か"), "が");
        app.kana = Variant::SemiVoiced;
        assert_eq!(app.output_text("は"), "ぱ");
    }

    #[test]
    fn display_text_shows_variants_and_hides_the_rest() {
        let mut app = test_app();
        app.page = KANA_PAGE;
        assert_eq!(app.display_text("か").as_deref(), Some("か"));
        app.kana = Variant::Voiced;
        assert_eq!(app.display_text("か").as_deref(), Some("が"));
        assert_eq!(app.display_text("ん"), None);
        assert_eq!(app.display_text("ア"), None);
        app.kana = Variant::SemiVoiced;
        assert_eq!(app.display_text("は").as_deref(), Some("ぱ"));
        assert_eq!(app.display_text("か"), None);
    }

    #[test]
    fn app_layout_data_validates_for_every_page_and_kana_mode() {
        let mut app = test_app();
        for page in 0..app.page_count() {
            app.page = page;
            if page == KANA_PAGE {
                for variant in [Variant::Plain, Variant::Voiced, Variant::SemiVoiced] {
                    app.kana = variant;
                    let data = test_data(&mut app);
                    app.layout
                        .validate_data(&data)
                        .unwrap_or_else(|errors| panic!("page {page} / {variant:?}: {errors:#?}"));
                }
            } else {
                let data = test_data(&mut app);
                app.layout
                    .validate_data(&data)
                    .unwrap_or_else(|errors| panic!("page {page}: {errors:#?}"));
            }
        }
    }

    #[test]
    fn kana_page_marks_variant_controls_and_hides_mismatched_kanas() {
        let mut app = test_app();
        app.page = KANA_PAGE;
        app.kana = Variant::Voiced;
        let data = test_data(&mut app);
        let glyphs = data["glyphs"].as_array().expect("glyphs");
        let controls: Vec<&serde_json::Value> = glyphs
            .iter()
            .filter(|item| item["kind"] == "control")
            .collect();
        assert_eq!(controls.len(), 3);
        assert_eq!(controls[1]["text"], "浊゛");
        assert_eq!(controls[1]["selected"], true);
        assert_eq!(controls[0]["selected"], false);
        let glyph_count = glyphs.len() - controls.len();
        // 旧版 KVd 对照表共 42 项。
        assert_eq!(glyph_count, 42, "浊音模式下应只显示有变体的假名");
        assert!(glyphs.iter().any(|item| item["text"] == "が"));
    }

    #[test]
    fn box_page_uses_item_number_slot_for_box_drawing() {
        let mut app = test_app();
        app.page = BOX_PAGE;
        let data = test_data(&mut app);
        let glyphs = data["glyphs"].as_array().expect("glyphs");
        assert!(glyphs.iter().any(|item| item["slot"] == "item_number"));
        assert!(glyphs.iter().any(|item| item["slot"] == "candidate"));
    }

    #[test]
    fn app_layout_builds_symbol_and_fancy_pages() {
        let mut app = test_app();
        let data = test_data(&mut app);
        let mut view = View::new(620.0, 700.0);
        app.layout.build(&mut view, &app.theme, &data, false);
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        let tile_regions: Vec<_> = document
            .regions
            .iter()
            .filter(|region| region.name.starts_with("glyphs.tile_grid."))
            .collect();
        assert_eq!(tile_regions.len(), 56, "常用符号页 56 个格子");
        match &tile_regions[0].shape {
            cloud_ui_render::HitShape::RoundRect { width, height, .. } => {
                assert!(*width > 20.0 && *height > 20.0, "格子尺寸 {width}x{height}");
            }
            other => panic!("格子区域应为圆角矩形，实际 {other:?}"),
        }
        assert!(
            document.elements.iter().any(|element| matches!(
                element,
                cloud_ui_render::Element::Text { text, .. } if text == "✿"
            )),
            "常用符号页应显示 ✿"
        );
        assert!(
            document
                .regions
                .iter()
                .any(|region| region.name == "tabs.button_slide_rail.6")
        );

        app.page = FANCY;
        app.style = 3;
        app.input = "Hello".to_owned();
        app.refresh_result();
        let data = test_data(&mut app);
        let mut view = View::new(620.0, 700.0);
        app.layout.build(&mut view, &app.theme, &data, false);
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        for name in [
            "ssi.input",
            "copy",
            "style-0",
            "style-12",
            "tabs.button_slide_rail.6",
        ] {
            assert!(
                document.regions.iter().any(|region| region.name == name),
                "花体页缺区域 {name}"
            );
        }
        assert!(
            document
                .regions
                .iter()
                .all(|region| !region.name.starts_with("glyphs.tile_grid.")),
            "花体页不应显示符号格子"
        );
    }

    fn glyph_position(app: &SsiApp, text: &str) -> (f32, f32) {
        let glyph = app.pages[KANA_PAGE]
            .glyphs
            .iter()
            .find(|glyph| glyph.text == text)
            .expect("glyph");
        (glyph.x, glyph.y)
    }

    #[test]
    fn middle_presses_reorder_kana_positions_and_restore() {
        let mut app = test_app();
        let _ = test_data(&mut app);
        let heart_index = app
            .item_actions
            .iter()
            .position(|action| match action {
                ItemAction::Glyph(glyph_index) => app.pages[0].glyphs[*glyph_index].text == "♥",
                ItemAction::Kana(_) => false,
            })
            .expect("heart tile");
        app.hovered = Some(heart_index);
        let original = app.pages[KANA_PAGE].glyphs.clone();
        app.handle_middle_press(false);
        app.handle_middle_press(true);
        app.handle_middle_press(true);
        app.handle_middle_press(false);
        app.handle_middle_press(true);
        assert!(!app.kana_reordered);
        app.handle_middle_press(true);
        app.handle_middle_press(true);
        assert!(app.kana_reordered);
        for (first, second) in KANA_POSITION_PAIRS {
            let (first_x, first_y) = glyph_position(&app, first);
            let (second_x, second_y) = glyph_position(&app, second);
            assert_eq!(
                (first_x, first_y),
                glyph_position_original(&original, second)
            );
            assert_eq!(
                (second_x, second_y),
                glyph_position_original(&original, first)
            );
        }
        app.restore_kana_positions();
        assert_eq!(app.pages[KANA_PAGE].glyphs, original);
    }

    fn glyph_position_original(glyphs: &[crate::data::Glyph], text: &str) -> (f32, f32) {
        let glyph = glyphs
            .iter()
            .find(|glyph| glyph.text == text)
            .expect("glyph");
        (glyph.x, glyph.y)
    }

    #[test]
    fn data_maps_tile_actions_back_to_glyphs() {
        let mut app = test_app();
        let data = test_data(&mut app);
        let glyphs = data["glyphs"].as_array().expect("glyphs");
        assert!(!glyphs.is_empty());
        assert!(matches!(app.item_actions[0], ItemAction::Glyph(0)));

        app.page = KANA_PAGE;
        app.kana = Variant::Plain;
        let data = test_data(&mut app);
        let glyphs = data["glyphs"].as_array().expect("glyphs");
        let control_index = glyphs
            .iter()
            .position(|item| item["text"] == "浊゛")
            .expect("变体开关");
        assert_eq!(
            app.item_actions[control_index],
            ItemAction::Kana(Variant::Voiced)
        );
        assert_eq!(glyphs[control_index]["kind"], "control");
    }
}
