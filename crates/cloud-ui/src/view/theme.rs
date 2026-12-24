//! `View` 的主题：一组颜色、圆角与字号，外加从它派生的控件样式。
//!
//! 主题只影响 `View` 生成的控件；候选窗 / 状态条主题仍是
//! `cloud_ui_types` 的 `ThemeFile`，两者互不替换。

use cloud_ui_render::{CONTROL_RADIUS, Color, FontSlot, ROW_RADIUS};
use cloud_ui_text::TextType;

use super::{
    ButtonSlideRailStyle, ButtonStyle, CheckBoxStyle, DropDownButtonStyle, IconButtonStyle,
    LabelStyle, ListBoxStyle, NumericSlideRailStyle, PanelStyle, RadioButtonStyle,
    ScrollablePageStyle, SwitchStyle, TextAccessibility, TextEditStyle, TileGridStyle,
    TitleBarStyle,
};

/// 独立应用的颜色与尺寸。
///
/// 目前只有一套浅色主题；用 [`Theme::default`] 取一份变量，不提供常量主题。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    /// 整窗背景。
    pub background: Color,

    /// 面板 / 列表盒底色。
    pub surface: Color,

    /// 次要底色（分隔、条纹）。
    pub surface_alt: Color,

    /// 边框。
    pub border: Color,

    /// 正文。
    pub text: Color,

    /// 次要文字。
    pub muted: Color,

    /// 强调色（按钮、选中行）。
    pub accent: Color,

    /// 强调色上的文字。
    pub accent_text: Color,

    /// 文本按钮填充色。
    pub button_background_color: Color,

    /// 文本按钮边框色；`a == 0` 时不画边框。
    pub button_border: Color,

    /// 文本按钮悬停时的边框色。
    pub button_border_hovered: Color,

    /// 文本按钮文字色。
    pub button_text_color: Color,

    /// 文本按钮悬停时的文字色。
    pub button_text_color_hovered: Color,

    /// 文本按钮悬停时的填充色。
    pub button_background_color_hovered: Color,

    /// 错误 / 危险色。
    pub danger: Color,

    /// 警告色。
    pub warning: Color,

    /// 卡片底色。
    pub card: Color,

    /// 分隔线颜色。
    pub divider: Color,

    /// 控件通用圆角。
    pub radius: f32,

    /// 正文 / 标签字号。
    pub font_size: f32,

    /// 标题字号。
    pub title_size: f32,

    /// 次要文字字号。
    pub muted_size: f32,

    /// 按钮高度。
    pub button_height: f32,

    /// 下拉式按钮 / ComboBox 的主按钮高度。
    pub drop_down_height: f32,

    /// 单行编辑框的固定高度；`None` = 按字体行高自动算。
    pub input_height: Option<f32>,

    /// 列表行高。
    pub row_height: f32,
}

/// 默认（也是唯一）浅色主题；按值返回，调用方可以自由修改变量。
impl Default for Theme {
    fn default() -> Self {
        Self {
            background: Color::rgb(245, 245, 247),
            surface: Color::rgb(255, 255, 255),
            surface_alt: Color::rgb(236, 236, 240),
            border: Color::rgb(208, 208, 213),
            text: Color::rgb(28, 28, 30),
            muted: Color::rgb(110, 110, 118),
            accent: Color::rgb(10, 102, 216),
            accent_text: Color::rgb(255, 255, 255),
            button_background_color: Color::rgb(10, 102, 216),
            button_border: Color::rgba(0, 0, 0, 0),
            button_border_hovered: Color::rgba(0, 0, 0, 0),
            button_text_color: Color::rgb(255, 255, 255),
            button_text_color_hovered: Color::rgb(255, 255, 255),
            button_background_color_hovered: Color::rgb(10, 102, 216),
            danger: Color::rgb(198, 40, 40),
            warning: Color::rgb(178, 106, 0),
            card: Color::rgb(250, 250, 252),
            divider: Color::rgb(224, 224, 229),
            radius: 12.0,
            font_size: 16.0,
            title_size: 26.0,
            muted_size: 13.0,
            button_height: 34.0,
            drop_down_height: 32.0,
            input_height: None,
            row_height: 30.0,
        }
    }
}

impl Theme {
    /// 标题标签。
    pub fn title(&self) -> LabelStyle {
        LabelStyle {
            size: self.title_size,
            slot: FontSlot::Candidate,
            color: self.text,
            ..LabelStyle::default()
        }
    }

    /// 正文标签。
    pub fn label(&self) -> LabelStyle {
        LabelStyle {
            size: self.font_size,
            slot: FontSlot::Candidate,
            color: self.text,
            ..LabelStyle::default()
        }
    }

    /// 次要说明。
    pub fn muted(&self) -> LabelStyle {
        LabelStyle {
            size: self.muted_size,
            slot: FontSlot::Candidate,
            color: self.muted,
            ..LabelStyle::default()
        }
    }

    /// 强调按钮。
    pub fn button(&self) -> ButtonStyle {
        ButtonStyle {
            size: 14.0,
            slot: FontSlot::Candidate,
            color: self.button_text_color,
            hover_color: self.button_text_color_hovered,
            background: self.button_background_color,
            hover_background: self.button_background_color_hovered,
            border_color: self.button_border,
            hover_border_color: self.button_border_hovered,
            radius: CONTROL_RADIUS,
            padding_x: 16.0,
            height: self.button_height,
            enabled: true,
        }
    }

    /// 单选按钮（group / value 由调用方填）。
    pub fn radio_button(&self) -> RadioButtonStyle {
        RadioButtonStyle {
            group: String::new(),
            index: 0,
            value: false,
            enabled: true,
            fore_color: self.accent,
            back_color: self.surface_alt,
            diameter: 18.0,
        }
    }

    /// 复选框（value 由调用方填）。
    pub fn check_box(&self) -> CheckBoxStyle {
        CheckBoxStyle {
            value: false,
            enabled: true,
            fore_color: self.accent,
            back_color: self.surface_alt,
            line_color: self.accent_text,
            check_thickness: 1.0,
            size: 18.0,
            radius: 8.0,
        }
    }

    /// 开关（value 由调用方填）。
    pub fn switch(&self) -> SwitchStyle {
        SwitchStyle::new(self.accent, self.surface_alt)
    }

    /// 数值滑轨（value 由调用方填）。
    pub fn numeric_slide_rail(&self) -> NumericSlideRailStyle {
        NumericSlideRailStyle {
            value: 0,
            minimum: 0,
            maximum: 100,
            enabled: true,
            width: 120.0,
            sliding_slot_color: self.border,
            slider_color: self.accent,
        }
    }

    /// 按钮滑轨：主题只给颜色 / 字号 / 圆角，项目列表和选中项由页面填。
    pub fn button_slide_rail(&self) -> ButtonSlideRailStyle {
        ButtonSlideRailStyle {
            list: Vec::new(),
            selected: 0,
            width: 220.0,
            height: 40.0,
            padding: 4.0,
            gap: 2.0,
            radius: self.radius.min(14.0),
            border_color: self.border,
            border_width: 1.0,
            back_color: self.surface,
            slider_color: self.border,
            thumb_inset: 3.0,
            text_size: self.font_size,
            normal_item_color: self.muted,
            selected_item_color: self.text,
            enabled: true,
        }
    }

    /// 方格控件的缺省配色。
    pub fn tile_grid(&self) -> TileGridStyle {
        TileGridStyle::from_theme(self)
    }

    /// 下拉式按钮（text / editable / expanded 由调用方填）。
    pub fn drop_down_button(&self) -> DropDownButtonStyle {
        DropDownButtonStyle {
            text: String::new(),
            editable: false,
            enabled: true,
            expanded: false,
            width: 220.0,
            height: self.drop_down_height,
            radius: CONTROL_RADIUS,
            background: self.surface_alt,
            text_color: self.text,
            chevron_color: self.muted,
            size: self.font_size,
        }
    }

    /// 面板。
    pub fn panel(&self) -> PanelStyle {
        PanelStyle {
            background: self.surface,
            radius: CONTROL_RADIUS,
            padding: cloud_ui_core::Edges::all(16.0),
            border_width: 0.0,
            border_color: self.border,
        }
    }

    /// 列表盒（固定视口高度）。
    pub fn list_box(&self, height: f32) -> ListBoxStyle {
        ListBoxStyle {
            height,
            max_visible_items: 0,
            row_height: self.row_height,
            gap: 2.0,
            auto_item_gap_averaging: true,
            radius: CONTROL_RADIUS,
            background: self.surface,
            border: self.border,
            border_width: 1.0,
            content_gap: 4.0,
            padding_x: 10.0,
            row_radius: ROW_RADIUS,
            checkbox_size: 16.0,
            checkbox_left: 4.0,
            checkbox_gap: 8.0,
            size: 14.0,
            muted_size: 12.0,
            font: FontSlot::Candidate,
            text: self.text,
            muted: self.muted,
            selection: self.accent,
            selection_text: self.accent_text,
            hover: self.surface_alt,
        }
    }

    /// 文本列表（高度按行数自动算）。
    pub fn text_list(&self) -> cloud_ui_render::TextListStyle {
        cloud_ui_render::TextListStyle {
            width: None,
            height: None,
            auto_height: true,
            max_visible_items: 0,
            row_height: self.row_height,
            gap: 2.0,
            content_gap: 4.0,
            radius: CONTROL_RADIUS,
            fill: Some(self.surface),
            edge_color: self.border,
            edge_width: 1.0,
            show_border: true,
            padding_x: 10.0,
            row_radius: ROW_RADIUS,
            size: 14.0,
            font: FontSlot::Candidate,
            text: self.text,
            selection: self.accent,
            selection_text: self.accent_text,
            hover: self.surface_alt,
            allow_text_wrapping: true,
        }
    }

    /// 单行文本编辑框。
    pub fn text_edit(&self) -> TextEditStyle {
        TextEditStyle {
            height: 34.0,
            radius: CONTROL_RADIUS,
            fill: Some(self.surface),
            border: Some(self.border),
            border_width: 1.0,
            text_color: Some(self.text),
            selection_background: Some(self.accent),
            selection_color: Some(self.accent_text),
            caret_color: Some(self.text),
            size: 14.0,
            font: FontSlot::Candidate,
            family: None,
            ligature: false,
            accessibility: TextAccessibility::Full,
            placeholder: String::new(),
            max_length: None,
            text_type: TextType::PureText,
            integer_range: None,
            auto_line_wrap: true,
            line_spacing: 6,
            keep_selection_on_blur: false,
            opacity: 255,
            single_line_height: self.input_height,
        }
    }

    /// 多行文本编辑框（固定高度）；产品语义是富文本，接受 emoji。
    pub fn text_box(&self, height: f32) -> TextEditStyle {
        TextEditStyle {
            height,
            text_type: TextType::RichText,
            ..self.text_edit()
        }
    }

    /// 可滚动页面（控件容器）的样式（固定视口高度）。
    pub fn scrollable_page(&self, height: f32) -> ScrollablePageStyle {
        ScrollablePageStyle {
            height,
            background: Some(self.surface),
            radius: CONTROL_RADIUS,
            gap: 8.0,
            ..ScrollablePageStyle::with_height(height)
        }
    }

    /// 自绘标题栏（36 点高，按钮用内嵌 SVG）。
    pub fn title_bar(&self) -> TitleBarStyle {
        TitleBarStyle {
            height: 36.0,
            background: None,
            title_size: 13.0,
            title_color: self.muted,
            gap: 4.0,
            icon: IconButtonStyle {
                width: 38.0,
                height: 28.0,
                radius: CONTROL_RADIUS,
                icon_size: 12.0,
                icon: self.text,
                background: Color::rgba(0, 0, 0, 0),
                hover_background: self.surface_alt,
                border: Color::rgba(0, 0, 0, 0),
                hover_border: Color::rgba(0, 0, 0, 0),
                hover_icon: self.text,
                anti_alias: true,
                enabled: true,
            },
            close_hover_background: Color::rgb(196, 43, 28),
            close_hover_icon: Color::rgb(255, 255, 255),
            minimize_hover_background: self.surface_alt,
            minimize_hover_icon: self.text,
            maximize_hover_background: self.surface_alt,
            maximize_hover_icon: self.text,
            ..TitleBarStyle::default()
        }
    }
}
