//! 云朵渲染器在 Windows 壳里的落地：字体库 + 渲染器一份，候选窗口与状态条共用（字形缓存共享）。
//! 字体库加载失败时没有它（`None`），两个窗口不绘制也不显示，并记日志。

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use cloud_ui_render::{
    CandidateView, Color, Document, Element, FontLibrary, FontSlot, FontSpec, Layout, Palette,
    Preedit, Rendered, RenderedStatus, Renderer, Row, Shadow, StatusCell, Theme, UiFont,
    system_fonts,
};
use cloud_ui_types::LayoutMode;

use cloud_ui_core::{
    Align, Axis, Constraints, Edges, Justify, LayoutSpec, Node, NodeKind, NoopMeasure, PageTree,
    SizeSpec, layout,
};

use crate::RenderSettings;

/// 按字族名加载字体时的 locale（中日同形字选哪家的字形）。
pub const LOCALE: &str = "zh-CN";

/// 每建一次 [`Painter`] 就 +1：窗口模板靠它判断「渲染器（主题 / 字体）换了，得重画」。
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// UI 线程上共享的渲染器；`None` = 字体库加载失败，渲染不出来。
pub type SharedPainter = Rc<RefCell<Option<Painter>>>;

pub struct Painter {
    /// 渲染器（字体库随它）。
    renderer: Renderer,

    /// 这一份是第几次建的（见 `NEXT_GENERATION`）。
    generation: u64,

    /// 主题：三项字体与竖排最小宽度按配置改过，颜色按当前主题文件改过，其余用缺省。
    theme: Theme,

    /// 候选窗口 / 悬浮工具栏 / 状态切换提示各自的阴影（颜色来自主题）。
    candidate_shadow: Shadow,
    bar_shadow: Shadow,
    tip_shadow: Shadow,

    /// 建它时用的渲染设置，没变就不重建。
    settings: RenderSettings,

    /// 已经尝试加载过的字族；`font_family` 不会每帧重复走 DirectWrite。
    attempted_families: HashSet<String>,
}

/// 状态条 / 状态切换提示用哪一套主题色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    /// 悬浮工具栏。
    Bar,

    /// 状态切换提示。
    Tip,
}

impl Painter {
    /// 按配置里的字族建字体库（同名字族只加载一次，第一个非空的当界面字体）；
    /// 符号 / 日文补充字体只加载、不参与界面字体选择。字体库加载失败返回 `None`，两个窗口不绘制。
    fn new(settings: &RenderSettings) -> Option<Self> {
        let started = std::time::Instant::now();
        let mut fonts: Vec<UiFont> = Vec::new();
        for family in [
            &settings.candidate_font.0,
            &settings.pinyin_font.0,
            &settings.item_number_font.0,
            &settings.translate_font.0,
        ] {
            push_font(&mut fonts, family);
        }
        let mut extras: Vec<UiFont> = Vec::new();
        for family in [&settings.symbol_font, &settings.japanese_font] {
            let family = family.trim();
            if fonts
                .iter()
                .chain(extras.iter())
                .any(|font| font.family.eq_ignore_ascii_case(family))
            {
                continue;
            }
            push_font(&mut extras, family);
        }
        // 五笔字根字体：按文件私有加载（不装系统字体），只给 PUA 字根用。
        let root_family = settings.root_font.as_ref().and_then(|(family, path)| {
            if path.is_file() {
                extras.push(UiFont {
                    family: family.clone(),
                    files: vec![path.clone()],
                });
                Some(family.clone())
            } else {
                None
            }
        });
        let library = if fonts.is_empty() && extras.is_empty() {
            FontLibrary::system(LOCALE)
        } else {
            FontLibrary::with_fonts_and_extras(LOCALE, &fonts, &extras)
        };
        let library = match library {
            Ok(library) => library,
            Err(error) => {
                tracing::warn!(%error, "渲染器字体库加载失败，候选窗口与状态条将不显示");
                return None;
            }
        };
        // 字体文件在、但 fontdb 没读到这个字族（解析失败 / 名字对不上）时不要用它，字根继续走普通汉字。
        let root_family = root_family.filter(|family| {
            library
                .families()
                .iter()
                .any(|name| name.eq_ignore_ascii_case(family))
        });
        tracing::info!(
            elapsed = ?started.elapsed(),
            font = library.ui_family(),
            "候选窗口与状态条使用云朵渲染器"
        );
        let mut theme = Theme::new();
        theme.set_fonts(
            (
                usable_family(&library, &settings.pinyin_font.0),
                settings.pinyin_font.1,
            ),
            (
                usable_family(&library, &settings.candidate_font.0),
                settings.candidate_font.1,
            ),
            (
                usable_family(&library, &settings.item_number_font.0),
                settings.item_number_font.1,
            ),
            (
                usable_family(&library, &settings.translate_font.0),
                settings.translate_font.1,
            ),
        );
        theme.min_width_pixels = settings.min_width_pixels;
        theme.max_cell_width = settings.max_cell_width;
        theme.root_family = root_family;
        apply_theme_colors(&mut theme, &settings.theme);
        let panel = Shadow::panel();
        Some(Self {
            renderer: Renderer::new(library),
            generation: NEXT_GENERATION.fetch_add(1, Ordering::Relaxed),
            candidate_shadow: Shadow {
                color: theme.colors.shadow,
                ..panel
            },
            bar_shadow: Shadow {
                color: theme.colors.bar_shadow,
                ..panel
            },
            tip_shadow: Shadow {
                color: theme.colors.tip_shadow,
                ..panel
            },
            theme,
            settings: settings.clone(),
            attempted_families: HashSet::new(),
        })
    }

    /// 渲染设置变了就重建渲染器。
    pub fn configure(shared: &SharedPainter, settings: &RenderSettings) {
        let mut painter = shared.borrow_mut();
        if painter
            .as_ref()
            .is_some_and(|painter| painter.settings == *settings)
        {
            return;
        }
        *painter = Self::new(settings);
    }

    /// 画一帧候选窗口的新路径：`CandidateView` → 页面树 → Document；`dpi` 96 为 100%。
    pub fn render_candidate(
        &mut self,
        view: &CandidateView,
        layout: LayoutMode,
        dpi: u32,
    ) -> Option<Rendered> {
        self.render_candidate_with_shadow(view, layout, dpi, Some(self.candidate_shadow))
    }

    /// 只画候选窗口的**内容**（不画阴影，位图就是内容区本身）：收起过渡缓存收起态内容用。
    pub fn render_candidate_content(
        &mut self,
        view: &CandidateView,
        layout: LayoutMode,
        dpi: u32,
    ) -> Option<Rendered> {
        self.render_candidate_with_shadow(view, layout, dpi, None)
    }

    /// 画一块候选窗口尺寸的**空面板**（背景 + 圆角 + 正常阴影）：收起过渡按动画尺寸生成背景用。
    pub fn render_candidate_panel(
        &mut self,
        width: f32,
        height: f32,
        dpi: u32,
    ) -> Option<Rendered> {
        self.renderer
            .render_panel(
                width,
                height,
                &self.theme,
                scale(dpi),
                Some(&self.candidate_shadow),
            )
            .inspect_err(|error| tracing::warn!(%error, "候选窗过渡面板渲染失败"))
            .ok()
    }

    fn render_candidate_with_shadow(
        &mut self,
        view: &CandidateView,
        layout: LayoutMode,
        dpi: u32,
        shadow: Option<Shadow>,
    ) -> Option<Rendered> {
        let layout = match layout {
            LayoutMode::Vertical => Layout::Vertical,
            LayoutMode::Horizontal => Layout::Horizontal,
        };
        let started = std::time::Instant::now();
        let rendered = self
            .renderer
            .render_candidate_view(view, layout, &self.theme, scale(dpi), shadow.as_ref())
            .inspect_err(|error| tracing::warn!(%error, "候选窗页面树渲染失败"))
            .ok()?;
        tracing::debug!(
            elapsed = ?started.elapsed(),
            width = rendered.content_width,
            height = rendered.content_height,
            "候选窗页面树位图已画"
        );
        Some(rendered)
    }

    /// 这一份渲染器是第几次建的（见 `NEXT_GENERATION`）。
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// `text_edit` 宿主的底色 / 文字色：跟随候选窗主题，免得白底黑字压在深色面板上。
    pub fn text_edit_colors(&self) -> (Color, Color) {
        (self.theme.colors.background, self.theme.colors.text)
    }

    /// 面板圆角（逻辑点）；脚本窗口的蒙版要跟窗口背景用同一套几何。
    pub fn corner_radius(&self) -> f32 {
        self.theme.corner_radius
    }

    /// 当前主题的配色（消息对话框等内置面板用）。
    pub fn palette(&self) -> Palette {
        self.theme.colors
    }

    /// `text_edit` 选中文字的背景 / 文字色：跟随候选窗高亮色。
    pub fn text_edit_selection_colors(&self) -> (Color, Color) {
        (
            self.theme.colors.highlight,
            self.theme.colors.highlight_text,
        )
    }

    /// 某个字体槽位的字族与字号（点）：`text_edit` 的字体用。
    pub fn text_font(&self, slot: FontSlot) -> (Option<String>, f32) {
        let (family, size) = match slot {
            FontSlot::Candidate => (self.theme.text_family.clone(), self.theme.text_font.size),
            FontSlot::Pinyin => (
                self.theme.pinyin_family.clone(),
                self.theme.pinyin_font.size,
            ),
            FontSlot::ItemNumber => (self.theme.index_family.clone(), self.theme.index_font.size),
            FontSlot::Translate => (
                self.theme.translate_family.clone(),
                self.theme.translate_font.size,
            ),
        };
        // 没有显式配置字族时，view 文字走默认界面字体（更纱黑体 UI SC → 微软雅黑）；
        // RichEdit 宿主也要用同一个名字，否则 Windows 会回退到宋体。
        (family.or_else(|| Some(self.renderer.ui_family())), size)
    }

    /// 量一段文字（点）：给独立应用 / view 布局用。
    pub fn measure_text(&mut self, text: &str, slot: FontSlot, size: f32) -> (f32, f32) {
        self.measure_text_family(text, slot, size, None, true)
    }

    /// 带字族覆盖 / 连字开关的测量；`family = None` 时用槽位默认字族。
    pub fn measure_text_family(
        &mut self,
        text: &str,
        slot: FontSlot,
        size: f32,
        family: Option<&str>,
        ligatures: bool,
    ) -> (f32, f32) {
        let (slot_family, _) = self.text_font(slot);
        let family = family.map(str::to_owned).or(slot_family);
        self.ensure_family(family.as_deref());
        let font = FontSpec::with_size(size);
        self.renderer
            .measure_font_with_ligatures(text, &font, family.as_ref(), ligatures)
    }

    /// 整形一段文字（可多行），返回每行的字形簇；宽 / 换行 / 行距与 `layout` 一致。
    pub fn shape_text(
        &mut self,
        text: &str,
        slot: FontSlot,
        size: f32,
        family: Option<&str>,
        ligatures: bool,
        layout: &cloud_ui_text::LayoutStyle,
    ) -> cloud_ui_text::ShapedText {
        let (slot_family, _) = self.text_font(slot);
        let family = family.map(str::to_owned).or(slot_family);
        self.ensure_family(family.as_deref());
        let font = FontSpec::new(size, layout.line_height);
        self.renderer.shape_text(
            text,
            &font,
            family.as_ref(),
            ligatures,
            Some(layout.width),
            layout.wrap,
            layout.line_gap,
        )
    }

    /// 按字族名加载系统字体（例如字体预览）；已加载或不可用时返回 `false`。
    pub fn load_font_family(&mut self, family: &str) -> bool {
        let family = family.trim();
        if family.is_empty() {
            return false;
        }
        self.attempted_families.insert(family.to_owned());
        self.renderer.load_font_family(family)
    }

    /// 编辑框 / 自定义字族第一次出现时自动加载，之后不再重复查系统字体。
    fn ensure_family(&mut self, family: Option<&str>) {
        let Some(family) = family else {
            return;
        };
        let family = family.trim();
        if family.is_empty() || !self.attempted_families.insert(family.to_owned()) {
            return;
        }
        self.renderer.load_font_family(family);
    }

    /// 改窗口 / 面板的圆角半径（点）；无边框窗口用。
    pub fn set_corner_radius(&mut self, radius: f32) {
        self.theme.corner_radius = radius.max(0.0);
    }

    /// 画一块空面板（内容区尺寸给死）：给「窗口模板」用（版面还没生成时）。
    pub fn render_panel(&mut self, content: (i32, i32), dpi: u32) -> Option<Rendered> {
        self.renderer
            .render_panel(
                content.0 as f32,
                content.1 as f32,
                &self.theme,
                scale(dpi),
                Some(&self.candidate_shadow),
            )
            .inspect_err(|error| tracing::warn!(%error, "窗口模板渲染失败"))
            .ok()
    }

    /// 画一块「键位映射参考」面板（版面给进来，内容区尺寸由版面自己定）：给「窗口模板」用。
    pub fn render_key_map(
        &mut self,
        layout: &cloud_ui_render::KeyMapLayout,
        cell: f32,
        dpi: u32,
    ) -> Option<Rendered> {
        self.renderer
            .render_key_map(
                layout,
                cell,
                &self.theme,
                scale(dpi),
                Some(&self.candidate_shadow),
            )
            .inspect_err(|error| tracing::warn!(%error, "辅助窗口渲染失败"))
            .ok()
    }

    /// 画一份**脚本内容**（面板 + 元素表）；`shadow` = 要不要与候选窗同源的那层阴影。
    /// 给「辅助窗口模板」与脚本独立窗口用。
    pub fn render_document(
        &mut self,
        document: &cloud_ui_render::Document,
        dpi: u32,
        shadow: bool,
        background: bool,
    ) -> Option<cloud_ui_render::RenderedDocument> {
        let shadow = shadow.then_some(self.candidate_shadow);
        self.render_document_with(document, dpi, shadow.as_ref(), background)
    }

    /// 同 [`Self::render_document`]，但可以指定阴影本身：窗口动画期间传
    /// [`cloud_ui_render::Shadow::invisible`] —— 留白（窗口几何）不变，只是不画阴影。
    pub fn render_document_with(
        &mut self,
        document: &cloud_ui_render::Document,
        dpi: u32,
        shadow: Option<&cloud_ui_render::Shadow>,
        background: bool,
    ) -> Option<cloud_ui_render::RenderedDocument> {
        self.renderer
            .render_document(document, &self.theme, scale(dpi), shadow, background)
            .inspect_err(|error| tracing::warn!(%error, "脚本窗口渲染失败"))
            .ok()
    }

    /// 「候选窗口装 9 个候选项」那个内容高度（**点**）：键位映射参考的缺省目标高度
    /// （竖排 / 横排都用它当底，见窗口模板的 `key_map_height`）。
    pub fn key_map_height_nine(&mut self, dpi: u32) -> f32 {
        const ROWS: usize = 9;
        let (_, height) = self.candidate_size(Layout::Vertical, ROWS, dpi);
        height as f32 / scale(dpi)
    }

    /// 按「候选窗口装 `rows` 个候选、每个两个字」的形状量内容区尺寸（像素，不含阴影边）。
    ///
    /// 给「窗口模板」算默认大小用：竖排量 9 个候选的高度、横排量 6 个两字候选的宽度。
    pub fn candidate_size(&mut self, layout: Layout, rows: usize, dpi: u32) -> (i32, i32) {
        let view = CandidateView {
            preedit: Some(Preedit::plain("shu'ru'fa", 0)),
            rows: (0..rows).map(|index| Row::plain(index, "国国")).collect(),
            footer: Some("1/1".to_owned()),
            ..CandidateView::default()
        };
        self.renderer
            .render_candidate_view(
                &view,
                layout,
                &self.theme,
                scale(dpi),
                Some(&self.candidate_shadow),
            )
            .map_or((0, 0), |rendered| {
                (
                    rendered.content_width as i32,
                    rendered.content_height as i32,
                )
            })
    }

    /// 画状态条或状态切换提示：`kind` 决定用哪一套背景 / 图标 / 阴影色。
    ///
    /// 几何先走 `cloud-ui-core` 页面树（固定 20×20 按钮 + 6 点间距 + 6 点内边距），
    /// 再展开成 `Document` 走 `render_document`；这样状态条和脚本窗口共用同一套页面树 /
    /// 文档渲染链，不再由渲染器里的 `render_status` 单独算坐标。
    pub fn render_status(
        &mut self,
        cells: &[StatusCell],
        dpi: u32,
        kind: StatusKind,
    ) -> Option<RenderedStatus> {
        if cells.is_empty() {
            return None;
        }
        const BUTTON: f32 = 20.0;
        const GAP: f32 = 6.0;
        let (background, icon, shadow) = match kind {
            StatusKind::Bar => (
                self.theme.colors.bar_background,
                self.theme.colors.bar_icon,
                &self.bar_shadow,
            ),
            StatusKind::Tip => (
                self.theme.colors.tip_background,
                self.theme.colors.tip_icon,
                &self.tip_shadow,
            ),
        };
        let buttons = cells.len() as f32;
        let between = cells.len().saturating_sub(1) as f32;
        let content_width = buttons * BUTTON + (between + 2.0) * GAP;
        let content_height = BUTTON + GAP * 2.0;

        let mut page = Node::new(NodeKind::Page);
        page.width = SizeSpec::Fixed(content_width);
        page.height = SizeSpec::Fixed(content_height);
        page.padding = Edges::all(GAP);
        page.layout = LayoutSpec::Flex {
            direction: Axis::Row,
            wrap: false,
            justify: Justify::Start,
            align: Align::Start,
            gap: GAP,
        };
        let mut tree = PageTree::new(page);
        let ids: Vec<_> = cells
            .iter()
            .map(|_| {
                let mut button = Node::new(NodeKind::Control);
                button.width = SizeSpec::Fixed(BUTTON);
                button.height = SizeSpec::Fixed(BUTTON);
                tree.push(button)
            })
            .collect();
        tree.nodes[0].children = ids.clone();
        let result = layout(
            &tree,
            Constraints {
                min_width: content_width,
                max_width: content_width,
                min_height: content_height,
                max_height: content_height,
            },
            &mut NoopMeasure,
        );
        let mut elements = Vec::with_capacity(cells.len());
        let mut cell_edges = Vec::with_capacity(cells.len());
        for (cell, id) in cells.iter().zip(ids) {
            let Some(rect) = result.rects.get(id).copied().flatten() else {
                continue;
            };
            elements.push(Element::Svg {
                x: rect.x,
                y: rect.y,
                size: rect.width,
                source: cell.svg().to_owned(),
                tint: Some(icon),
            });
            cell_edges.push((rect.x + rect.width) * scale(dpi));
        }
        let document = Document {
            width: content_width,
            height: content_height,
            elements,
            regions: Vec::new(),
            control_names: Vec::new(),
            instances: Default::default(),
            scroll_targets: Vec::new(),
            animating: false,
        };
        let mut theme = self.theme.clone();
        theme.colors.background = background;
        self.renderer
            .render_document(&document, &theme, scale(dpi), Some(shadow), true)
            .inspect_err(|error| tracing::warn!(%error, "状态条渲染失败"))
            .ok()
            .map(|rendered| RenderedStatus {
                rendered: rendered.rendered,
                cell_edges,
            })
    }
}

/// 把主题文件里的 21 个颜色套到渲染主题上（其余注解色保持缺省）。
fn apply_theme_colors(theme: &mut Theme, file: &cloud_ui_types::ThemeFile) {
    fn color(value: cloud_ui_types::ThemeColor) -> Color {
        Color::rgba(value.r, value.g, value.b, value.a)
    }
    let candidate = file.candidate;
    theme.colors.background = color(candidate.background);
    theme.colors.highlight = color(candidate.highlight);
    theme.colors.shadow = color(candidate.shadow);
    theme.colors.pinyin = color(candidate.pinyin);
    theme.colors.pinyin_caret = color(candidate.pinyin_caret);
    theme.colors.highlight_text = color(candidate.highlight_text);
    theme.colors.text = color(candidate.text);
    theme.colors.index = color(candidate.index);
    theme.colors.highlight_index = color(candidate.highlight_index);
    theme.colors.footer = color(candidate.page_number);
    theme.colors.badge = color(candidate.badge);
    theme.colors.translate_meta = color(candidate.translate_meta);
    theme.colors.translate_learned = color(candidate.translate_learned);
    theme.colors.translate_fresh = color(candidate.translate_fresh);
    theme.colors.extra = color(candidate.extra);
    theme.colors.bar_background = color(file.bar.background);
    theme.colors.bar_icon = color(file.bar.icon);
    theme.colors.bar_shadow = color(file.bar.shadow);
    theme.colors.tip_background = color(file.tip.background);
    theme.colors.tip_icon = color(file.tip.icon);
    theme.colors.tip_shadow = color(file.tip.shadow);
}

/// 往字体清单里加一个字族（空名跳过，同名不重复）。
fn push_font(fonts: &mut Vec<UiFont>, family: &str) {
    let family = family.trim();
    if family.is_empty()
        || fonts
            .iter()
            .any(|font| font.family.eq_ignore_ascii_case(family))
    {
        return;
    }
    fonts.push(UiFont {
        family: family.to_owned(),
        files: system_fonts::family_files(family),
    });
}

/// 配置里的字族名 → 渲染器要的「有就用、空就没有」；加载不到的字族退回字体库的默认界面字体链（更纱黑体 → 微软雅黑）。
fn usable_family(library: &FontLibrary, name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty() && library.has_family(name)).then(|| name.to_owned())
}

/// 点 → 像素的倍数。候选窗把滚轮缩放也折进这个 DPI 里，所以这里不能再拿 96 当下限
/// （缩小时倍数会小于 1），只挡住 0。
fn scale(dpi: u32) -> f32 {
    dpi.max(1) as f32 / 96.0
}

#[cfg(test)]
mod tests {
    use super::{Painter, StatusKind};
    use cloud_ui_render::StatusCell;
    use cloud_ui_types::ItemNumberStyle;

    fn settings() -> crate::RenderSettings {
        crate::RenderSettings {
            pinyin_font: (String::new(), 11.0),
            candidate_font: (String::new(), 13.0),
            item_number_font: (String::new(), 11.0),
            translate_font: (String::new(), 11.0),
            symbol_font: String::new(),
            japanese_font: String::new(),
            root_font: None,
            min_width_pixels: 0.0,
            item_number_style: ItemNumberStyle::default(),
            scale: None,
            max_cell_width: 0.0,
            candidate_auxiliary: false,
            auto_reverse_candidate_order: false,
            compact_candidate_window: false,
            candidate_size_transition: false,
            theme: Default::default(),
        }
    }

    #[test]
    fn status_layout_comes_from_the_page_tree() {
        let Some(mut painter) = Painter::new(&settings()) else {
            return;
        };
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><rect x="4" y="4" width="12" height="12"/></svg>"#;
        let cells = [StatusCell::icon(svg), StatusCell::icon(svg)];
        let rendered = painter
            .render_status(&cells, 96, StatusKind::Bar)
            .expect("状态条该能出图");
        assert_eq!(
            (
                rendered.rendered.content_width,
                rendered.rendered.content_height
            ),
            (58, 32)
        );
        assert_eq!(rendered.cell_edges, vec![26.0, 52.0]);
    }
}
