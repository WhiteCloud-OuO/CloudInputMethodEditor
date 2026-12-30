//! 候选窗口一次绘制要用的全部内容，由协议帧换算而来；页面树路径直接用 [`RenderData::candidate_view`]。

use cloud_ui_render::{
    HighlightAnimation, Preedit, PreeditSegment, PreeditStyle, Row, TipSegment, Tone,
};
use cloudime_platform::ItemNumberStyle;
use cloudime_platform::LayoutMode;
use cloudime_platform::protocol::{Frame, OnlineState, PreeditKind};
use cloudime_translate::Sense;

use super::row;

/// 候选窗口当前的展示模式：这些模式切换时窗口结构 / 尺寸会明显变化，走同一套过渡动画。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct RenderMode {
    /// 展开「更多候选项」（`columns > 0`）。
    pub(super) expanded: bool,

    /// 多释义选择（`Ctrl + 反引号` 进入的翻译选择屏）。
    pub(super) choices: bool,

    /// 顶部/底部带模式标签（以词定字模式的 `tip_label`）。
    pub(super) mode_label: bool,

    /// 隐藏候选项序号（高级数学计算面板）。
    pub(super) hide_index: bool,

    /// 隐藏页码（额外内容区整块使用）。
    pub(super) hide_page: bool,
}

/// 一次绘制要用的全部内容。
#[derive(Clone, PartialEq)]
pub(crate) struct RenderData {
    /// 当前展示模式；用于判断这次画面变化要不要起过渡动画。
    pub(super) mode: RenderMode,

    /// 顶部拼音行的各段。
    pub(super) preedit: Vec<(String, PreeditKind)>,

    /// 光标在拼音行里的字符位置。
    pub(super) cursor: usize,

    /// 候选行。
    pub(super) rows: Vec<Row>,

    /// 高亮行下标（页内）。
    pub(super) highlight: usize,

    /// 页码，只有多页时有。
    pub(super) footer: Option<String>,

    /// 屏幕提示（当前没有来源写入），画在拼音行下方。
    pub(super) notice: Option<String>,

    /// 候选排布。
    pub(super) layout: LayoutMode,

    /// 展开「更多候选项」时一行几格（矩阵）；`0` = 没展开。
    pub(super) columns: usize,

    /// 序号的写法。
    pub(super) index_style: ItemNumberStyle,

    /// 底部那一行左侧的翻译 Tip（词性斜体、释义常规），没有译文时为空。
    pub(super) tip: Vec<TipSegment>,

    /// 底部 Tip 下面**单独一行**的在线翻译（`Ctrl+T`），没按过 / 已收起时为空。
    pub(super) online: Vec<TipSegment>,

    /// 「额外内容」区的通用按键提示：每句一行，逐行画在 Tip / 在线翻译下面。
    pub(super) extra: Vec<TipSegment>,
}

impl RenderData {
    pub(super) fn empty() -> Self {
        Self {
            mode: RenderMode::default(),
            preedit: Vec::new(),
            cursor: 0,
            rows: Vec::new(),
            highlight: usize::MAX,
            footer: None,
            notice: None,
            layout: LayoutMode::default(),
            columns: 0,
            index_style: ItemNumberStyle::default(),
            tip: Vec::new(),
            online: Vec::new(),
            extra: Vec::new(),
        }
    }

    pub(super) fn set(
        &mut self,
        frame: &Frame,
        badges: &[Option<char>],
        index_style: ItemNumberStyle,
        candidate_auxiliary: bool,
    ) {
        self.layout = frame.layout;
        self.columns = frame.columns;
        self.mode = RenderMode {
            expanded: self.columns > 0,
            choices: frame.tip_choices.is_some(),
            mode_label: frame
                .tip_label
                .as_deref()
                .is_some_and(|label| !label.is_empty()),
            hide_index: frame.hide_index,
            hide_page: frame.hide_page,
        };
        self.index_style = index_style;
        self.tip = tip_segments(frame);
        self.online = online_segments(frame);
        self.extra = hint_segments(frame);
        // 多释义选择（Ctrl + 反引号之后）：顶部那一行换成被翻译的词条、候选行换成各条释义
        match &frame.tip_choices {
            Some(choices) => {
                self.preedit = vec![(choices.word.clone(), PreeditKind::Typed)];
                self.cursor = choices.word.chars().count();
                self.rows = choices
                    .senses
                    .iter()
                    .enumerate()
                    .map(|(index, sense)| chooser_row(index, sense, index_style))
                    .collect();
                // 高亮第几条释义：鼠标悬停挪它，圆角矩形跟着滑（动画走的是候选窗那一套）
                self.highlight = frame.highlight;
            }
            None => {
                self.preedit = window_preedit(frame);
                self.cursor = frame.cursor;
                self.rows = frame
                    .candidates
                    .items
                    .iter()
                    .enumerate()
                    .map(|(i, candidate)| {
                        row::from_candidate(
                            i,
                            candidate,
                            badges.get(i).copied().flatten(),
                            index_style,
                            candidate_auxiliary,
                        )
                    })
                    .collect();
                self.highlight = frame.highlight;
            }
        }
        // 展开「更多候选项」时不画序号：候选密排成格子，序号既挤又用不上
        // （数字键那时是跳页，不再选词）。表达式计算面板同理（只有一条「结果」）。
        if self.columns > 0 || frame.hide_index {
            for row in &mut self.rows {
                row.index.clear();
            }
        }
        // 页码一直显示（只有一页也显示 `1/1`）：底部那一行（翻译 Tip 在左）的位置总在。
        // 释义选择那一屏不是候选页，没有页码（也就没有底部那一行）；通用额外提示需要时也可以用
        // `hide_page` 把页码藏掉，免得和「额外内容」挤在一起。
        self.footer = (frame.tip_choices.is_none() && !frame.hide_page)
            .then(|| format!("{}/{}", frame.page + 1, frame.page_count));
        self.notice = frame.notice.clone();
    }

    /// 拼音串只有一个 `v`、还没有候选时，V 模式说明窗口该弹出来。
    /// 候选页面树 + Document 路径要的视图。提示（删了什么词）画在拼音行右侧；
    /// `highlight_animation` 是纯展示的高亮条滑动信息；`min_cell_width` 是展开成网格时每格的最小宽度。
    pub(super) fn candidate_view(
        &self,
        highlight_animation: Option<HighlightAnimation>,
        min_cell_width: f32,
    ) -> cloud_ui_render::CandidateView {
        let preedit = (!self.preedit.is_empty()).then(|| Preedit {
            segments: self
                .preedit
                .iter()
                .map(|(text, kind)| PreeditSegment {
                    text: text.clone(),
                    style: match kind {
                        PreeditKind::Typed => PreeditStyle::Typed,
                        PreeditKind::Rest => PreeditStyle::Rest,
                        PreeditKind::Corrected => PreeditStyle::Struck,
                    },
                })
                .collect(),
            cursor: self.cursor,
        });
        cloud_ui_render::CandidateView {
            preedit,
            rows: self.rows.clone(),
            // 协议里 usize::MAX 表示不高亮。
            highlighted: (self.highlight != usize::MAX).then_some(self.highlight),
            highlight_animation,
            columns: self.columns,
            min_cell_width,
            footer: self.footer.clone(),
            tip: (!self.tip.is_empty()).then(|| self.tip.clone()),
            online: (!self.online.is_empty()).then(|| self.online.clone()),
            extra: (!self.extra.is_empty()).then(|| self.extra.clone()),
            status: self.notice.clone(),
            reverse_vertical: false,
            compact_horizontal: false,
        }
    }
}

/// 多释义选择里的一行：序号 + 译文 + `(词性)` 注解（没有词性就只有译文）。
fn chooser_row(index: usize, sense: &Sense, style: ItemNumberStyle) -> Row {
    Row {
        index: style.format(index + 1),
        text: sense.text.clone(),
        inline: None,
        annotation: sense
            .pos
            .as_ref()
            .map(|pos| vec![(format!("({pos})"), Tone::Faint)])
            .unwrap_or_default(),
        badge: None,
        auxiliary: None,
    }
}

/// 底部那一行左侧的翻译 Tip 的段落：词性斜体、释义常规（颜色按词条学没学会）、词性与分隔符最浅。
/// 有 `tip_label`（以词定字模式）时优先显示标签，用候选项文本色。
fn tip_segments(frame: &Frame) -> Vec<TipSegment> {
    if let Some(label) = frame.tip_label.as_deref().filter(|label| !label.is_empty()) {
        return vec![TipSegment::new(label, Tone::CandidateText, false)];
    }
    let Some(tip) = frame.tip.as_ref() else {
        return Vec::new();
    };
    let tone = if tip.learned {
        Tone::TranslateLearned
    } else {
        Tone::TranslateFresh
    };
    let mut segments = Vec::new();
    for (index, sense) in tip.senses.iter().enumerate() {
        if index > 0 {
            segments.push(TipSegment::new("; ", Tone::TranslateMeta, false));
        }
        if let Some(pos) = &sense.pos {
            segments.push(TipSegment::new(
                format!("{pos} "),
                Tone::TranslateMeta,
                true,
            ));
        }
        segments.push(TipSegment::new(sense.text.clone(), tone, false));
        if let Some(reading) = &sense.reading {
            segments.push(TipSegment::new(
                format!("({reading})"),
                Tone::TranslateMeta,
                false,
            ));
        }
    }
    segments
}

/// 底部 Tip 下面那一行的在线翻译（`Ctrl+T`）：先一个小字前缀，再按这一行的状态给正文上色。
fn online_segments(frame: &Frame) -> Vec<TipSegment> {
    let Some(line) = frame.online.as_ref() else {
        return Vec::new();
    };
    let (prefix, tone) = match line.state {
        OnlineState::Waiting => ("在线 ", Tone::TranslateMeta),
        OnlineState::Done => ("在线 ", Tone::Online),
        OnlineState::Failed => ("在线翻译失败：", Tone::TranslateMeta),
    };
    vec![
        TipSegment::new(prefix, Tone::TranslateMeta, false),
        TipSegment::new(line.text.clone(), tone, false),
    ]
}

/// 「额外内容」区的通用提示：逐行左对齐，每行后面可跟一个来源角标（云输入候选的「云」等）。
fn hint_segments(frame: &Frame) -> Vec<TipSegment> {
    if frame.hints.is_empty() {
        return Vec::new();
    }
    // 和在线翻译那一行同一个颜色（候选窗主题的 `extra`），不用 Tip 的浅色。
    let mut segments = Vec::new();
    for (index, hint) in frame.hints.iter().enumerate() {
        if index > 0 {
            segments.push(TipSegment::new("\n", Tone::Online, false));
        }
        segments.push(TipSegment::new(hint.clone(), Tone::Online, false));
        if let Some(badge) = frame
            .hint_badges
            .get(index)
            .and_then(Option::as_deref)
            .filter(|badge| !badge.is_empty())
        {
            segments.push(TipSegment::badge(badge));
        }
    }
    segments
}

/// 窗口顶部要画的拼音行：`[general] preedit` 配成「只在行内」时为空（拼音已经在应用里）；
/// 整句补全仍画在这一行上，所以空行时窗口仍可能留出这条线。
fn window_preedit(frame: &Frame) -> Vec<(String, PreeditKind)> {
    if !frame.preedit_mode.in_window() {
        return Vec::new();
    }
    frame
        .preedit
        .iter()
        .map(|segment| (segment.text.clone(), segment.kind))
        .collect()
}

#[cfg(test)]
mod tests {
    use cloudime_platform::PreeditMode;
    use cloudime_platform::protocol::{Frame, PreeditKind, PreeditSegment};

    use super::{RenderData, window_preedit};

    fn frame(mode: PreeditMode) -> Frame {
        Frame {
            preedit: vec![PreeditSegment {
                text: "ni'hao".to_owned(),
                kind: PreeditKind::Typed,
            }],
            preedit_mode: mode,
            ..Frame::default()
        }
    }

    /// 只有「只在行内」不给窗口拼音行；另两档窗口都得画。
    #[test]
    fn window_keeps_the_pinyin_row_unless_inline_only() {
        assert_eq!(window_preedit(&frame(PreeditMode::Both)).len(), 1);
        assert_eq!(window_preedit(&frame(PreeditMode::Window)).len(), 1);
        assert!(window_preedit(&frame(PreeditMode::Inline)).is_empty());
    }

    /// 通用额外按键提示：藏页码，两句话进「额外内容」。
    #[test]
    fn hints_hide_the_page_and_fill_the_extra_area() {
        let frame = Frame {
            page_count: 2,
            hide_page: true,
            hints: vec![
                "按空格进入快速符号输入".to_owned(),
                "按Tab打开特殊字符输入器".to_owned(),
            ],
            ..Frame::default()
        };
        let mut data = RenderData::empty();
        data.set(
            &frame,
            &[],
            cloudime_platform::ItemNumberStyle::default(),
            false,
        );
        assert!(data.footer.is_none(), "提示期间不画页码");
        let view = data.candidate_view(None, 0.0);
        let extra = view.extra.expect("额外内容");
        let text: String = extra.iter().map(|segment| segment.text.as_str()).collect();
        assert_eq!(text, "按空格进入快速符号输入\n按Tab打开特殊字符输入器");
        assert!(
            extra
                .iter()
                .all(|segment| segment.tone == cloud_ui_render::Tone::Online),
            "提示用额外内容的颜色"
        );
        assert!(
            extra.iter().all(|segment| !segment.badge),
            "没有角标时不画角标样式"
        );
    }

    /// 额外内容每行可带角标：正文后面紧跟一个角标段（云输入候选的「云」/「☁️」）。
    #[test]
    fn hint_badges_follow_their_extra_line() {
        let frame = Frame {
            hints: vec!["云候选一".to_owned(), "云候选二".to_owned()],
            hint_badges: vec![Some("云".to_owned()), Some("☁️".to_owned())],
            ..Frame::default()
        };
        let mut data = RenderData::empty();
        data.set(
            &frame,
            &[],
            cloudime_platform::ItemNumberStyle::default(),
            false,
        );
        let view = data.candidate_view(None, 0.0);
        let extra = view.extra.expect("额外内容");
        let text: String = extra
            .iter()
            .filter(|segment| !segment.badge)
            .map(|segment| segment.text.as_str())
            .collect();
        assert_eq!(text, "云候选一\n云候选二");
        let badges: Vec<&str> = extra
            .iter()
            .filter(|segment| segment.badge)
            .map(|segment| segment.text.as_str())
            .collect();
        assert_eq!(badges, ["云", "☁️"]);
    }

    /// 以词定字模式：`tip_label` 顶替翻译 Tip，用候选项文本色；两行提示进额外内容。
    #[test]
    fn tip_label_prefers_the_mode_label_with_candidate_text_color() {
        let frame = Frame {
            tip_label: Some("以词定字模式".to_owned()),
            hints: vec![
                "按Ctrl+主键盘/关闭".to_owned(),
                "按Escape退出输入".to_owned(),
            ],
            ..Frame::default()
        };
        let mut data = RenderData::empty();
        data.set(
            &frame,
            &[],
            cloudime_platform::ItemNumberStyle::default(),
            false,
        );
        let view = data.candidate_view(None, 0.0);
        let tip = view.tip.expect("模式标签");
        assert_eq!(tip.len(), 1);
        assert_eq!(tip[0].text, "以词定字模式");
        assert_eq!(tip[0].tone, cloud_ui_render::Tone::CandidateText);
        let extra = view.extra.expect("额外内容");
        let text: String = extra.iter().map(|segment| segment.text.as_str()).collect();
        assert_eq!(text, "按Ctrl+主键盘/关闭\n按Escape退出输入");
        assert!(
            extra
                .iter()
                .all(|segment| segment.tone == cloud_ui_render::Tone::Online)
        );
    }
}
