//! 状态条图标的悬停提示：自绘辅助窗口 + 一个 `TextBlock` 控件。
//!
//! 样式与 `cloud-ui` 的 `hint_box` 辅助窗口一致：圆角面板、阴影、10 点内边距、13 点正文、
//! 最大宽度 360、行距 2；挂到状态条上，优先放图标下方，放不下翻到上方，再夹进工作区。
//! 淡入 / 淡出也照 `hint_box`：220ms 线性，从当前不透明度过渡，淡出到 0 后销毁窗口。

use std::cell::{Cell, RefCell};
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, HTTRANSPARENT, HWND_TOPMOST, KillTimer, MA_NOACTIVATE, SW_SHOWNA,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetTimer, SetWindowPos, ShowWindow, WM_MOUSEACTIVATE,
    WM_NCHITTEST,
};
use windows::core::{PCWSTR, w};

use cloud_ui::independent_window_template::IndependentWindowTemplate;
use cloud_ui::layered;
use cloud_ui::monitor;
use cloud_ui::painter::SharedPainter;
use cloud_ui::window_class::WindowClass;
use cloud_ui_render::{Document, Element, FontSlot, Palette, Pixmap, TextBlock};

const CLASS_NAME: PCWSTR = w!("CloudIMEStatusTooltip");
static CLASS: WindowClass = WindowClass::new();

/// 状态条提示窗的定时器编号（状态条自己的全屏 / Caps 定时器用了 1 / 2）。
pub(super) const TIMER_ID: usize = 3;

/// 淡入 / 淡出重绘间隔（毫秒）与总时长（毫秒），照 `hint_box` 的 220ms 线性淡变。
const FRAME_MS: u32 = 16;
const FADE_DURATION_MS: f32 = 220.0;

/// 与 `hint_box` 辅助窗口一致的几何与字体（点 / 物理像素）。
const POPUP_GAP: i32 = 6;
const POPUP_MAX_WIDTH: f32 = 360.0;
const POPUP_PADDING: f32 = 10.0;
const POPUP_TEXT_SIZE: f32 = 13.0;
const POPUP_LINE_SPACING: f32 = 2.0;

/// 状态条上一次画出的格子：内容区物理像素横坐标 + 该格提示文字。
struct TipCell {
    left: i32,
    right: i32,
    text: String,
}

/// 正在显示的一个提示窗（每个图标各自一份；切换时旧的继续淡出、新的淡入）。
struct Popup {
    _template: IndependentWindowTemplate,

    /// 属于哪个图标（下标 + 文字）。
    key: (usize, String),

    /// 预渲染好的内容位图（含阴影留白）；淡变时只换整窗不透明度，不重画。
    pixmap: Pixmap,

    /// 位图左上角的屏幕坐标。
    window_pos: (i32, i32),

    /// 当前不透明度（0.0..=1.0）。
    opacity: f32,

    /// 正在跑的淡入 / 淡出。
    fade: Option<Fade>,
}

#[derive(Clone, Copy)]
struct Fade {
    started: Instant,
    from: f32,
    to: f32,
}

impl Popup {
    fn target(&self) -> f32 {
        self.fade.map_or(self.opacity, |fade| fade.to)
    }

    fn fade_to(&mut self, to: f32) {
        if self.fade.is_some() && self.target() == to {
            return;
        }
        if self.fade.is_none() && self.opacity == to {
            return;
        }
        self.fade = Some(Fade {
            started: Instant::now(),
            from: self.opacity,
            to,
        });
    }

    fn advance(&mut self, now: Instant) {
        let Some(fade) = self.fade else {
            return;
        };
        let elapsed = now.saturating_duration_since(fade.started).as_secs_f32();
        let t = (elapsed / (FADE_DURATION_MS / 1000.0)).min(1.0);
        self.opacity = fade.from + (fade.to - fade.from) * t;
        let alpha = (self.opacity * 255.0).round().clamp(0.0, 255.0) as u8;
        let _ = layered::present(self._template.hwnd(), &self.pixmap, self.window_pos, alpha);
        if t >= 1.0 {
            self.fade = None;
        }
    }

    fn finished(&self) -> bool {
        self.fade.is_none() && self.opacity <= 0.0
    }
}

/// 状态条图标的悬停提示管理器；窗口按需创建，淡出结束后销毁。
pub(super) struct Tooltip {
    /// 状态条窗口：定时器挂在它上面，窗口过程按 `TIMER_ID` 推进淡变。
    owner: HWND,
    painter: SharedPainter,
    cells: RefCell<Vec<TipCell>>,
    content_height: Cell<i32>,
    /// 当前指着哪颗图标（下标 + 文字）；同一图标移动不重开。
    hovered: RefCell<Option<(usize, String)>>,
    popups: RefCell<Vec<Popup>>,
    timer_running: Cell<bool>,
}

impl Tooltip {
    pub(super) fn new(owner: HWND, painter: SharedPainter) -> Self {
        Self {
            owner,
            painter,
            cells: RefCell::new(Vec::new()),
            content_height: Cell::new(0),
            hovered: RefCell::new(None),
            popups: RefCell::new(Vec::new()),
            timer_running: Cell::new(false),
        }
    }

    /// 状态条重画后同步格子（内容区物理像素横坐标 + 提示文字）与内容高度。
    pub(super) fn sync(&self, tips: Vec<(i32, i32, String)>, content_height: i32) {
        *self.cells.borrow_mut() = tips
            .into_iter()
            .map(|(left, right, text)| TipCell { left, right, text })
            .collect();
        self.content_height.set(content_height);
        if self.cells.borrow().is_empty() {
            self.close();
        }
    }

    /// 鼠标在状态条内容区内的位置：落在哪颗图标上就显示 / 续显它的提示，否则淡出。
    /// `origin` 是内容区左上角的屏幕坐标（物理像素）。
    pub(super) fn pointer_at(&self, content_x: i32, content_y: i32, origin: (i32, i32)) {
        let height = self.content_height.get();
        if height <= 0 || content_y < 0 || content_y >= height {
            self.set_hovered(None);
            return;
        }
        let next = {
            let cells = self.cells.borrow();
            cells
                .iter()
                .enumerate()
                .find(|(_, cell)| content_x >= cell.left && content_x < cell.right)
                .map(|(index, cell)| {
                    let icon = RECT {
                        left: origin.0 + cell.left,
                        top: origin.1,
                        right: origin.0 + cell.right,
                        bottom: origin.1 + height,
                    };
                    (index, icon, cell.text.clone())
                })
        };
        self.set_hovered(next);
    }

    /// 鼠标移出状态条：当前提示淡出。
    pub(super) fn pointer_left(&self) {
        self.set_hovered(None);
    }

    /// 立刻收起全部提示（状态条收起 / 拖拽 / 打开菜单时用）。
    pub(super) fn close(&self) {
        *self.hovered.borrow_mut() = None;
        self.popups.borrow_mut().clear();
        if self.timer_running.replace(false) {
            let _ = unsafe { KillTimer(Some(self.owner), TIMER_ID) };
        }
    }

    /// 定时器到点：推进所有正在淡变的提示窗，淡出结束后销毁。
    pub(super) fn advance(&self) {
        let now = Instant::now();
        {
            let mut popups = self.popups.borrow_mut();
            for popup in popups.iter_mut() {
                popup.advance(now);
            }
            popups.retain(|popup| !popup.finished());
        }
        self.update_timer();
    }

    fn set_hovered(&self, next: Option<(usize, RECT, String)>) {
        let next_key = next.as_ref().map(|(index, _, text)| (*index, text.clone()));
        if *self.hovered.borrow() == next_key {
            return;
        }
        *self.hovered.borrow_mut() = next_key.clone();
        {
            let mut popups = self.popups.borrow_mut();
            for popup in popups.iter_mut() {
                if Some(&popup.key) != next_key.as_ref() {
                    popup.fade_to(0.0);
                }
            }
        }
        let Some((index, icon, text)) = next else {
            self.update_timer();
            return;
        };
        let existing = self
            .popups
            .borrow()
            .iter()
            .position(|popup| popup.key == (index, text.clone()));
        if let Some(position) = existing {
            self.popups.borrow_mut()[position].fade_to(1.0);
        } else if let Some(popup) = self.open_popup(index, icon, &text) {
            self.popups.borrow_mut().push(popup);
        } else {
            // 渲染不出来（字体库没起来等）：别每动一下都重试。
            *self.hovered.borrow_mut() = None;
        }
        self.update_timer();
    }

    fn open_popup(&self, index: usize, icon: RECT, text: &str) -> Option<Popup> {
        let point = POINT {
            x: icon.left,
            y: icon.top,
        };
        let dpi = monitor::dpi_near(point)
            .or_else(|| {
                let dpi = unsafe { GetDpiForWindow(self.owner) };
                (dpi >= 96).then_some(dpi)
            })
            .unwrap_or(96)
            .max(1);
        let (pixmap, content, margin) = {
            let mut guard = self.painter.borrow_mut();
            let painter = guard.as_mut()?;
            let (width, height) = popup_size(painter, text);
            let palette = painter.palette();
            let document = build_document(text, width, height, palette);
            let rendered = painter
                .render_document(&document, dpi, true, true)?
                .rendered;
            (
                rendered.pixmap,
                (
                    rendered.content_width as i32,
                    rendered.content_height as i32,
                ),
                (rendered.content_x as i32, rendered.content_y as i32),
            )
        };
        let work = monitor::work_area_near(point);
        let icon_rect = (
            icon.left,
            icon.top,
            icon.right - icon.left,
            icon.bottom - icon.top,
        );
        let (x, y) = clamp_popup(
            icon_rect,
            content,
            POPUP_GAP,
            (work.left, work.top, work.right, work.bottom),
        );
        let template = IndependentWindowTemplate::new(
            &CLASS,
            CLASS_NAME,
            w!("悬浮工具栏提示"),
            tooltip_wndproc,
            true,
            None,
        )
        .ok()?;
        template.set_top_most(true);
        let hwnd = template.hwnd();
        let window_pos = (x - margin.0, y - margin.1);
        if layered::present(hwnd, &pixmap, window_pos, 0).is_err() {
            return None;
        }
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNA) };
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
        Some(Popup {
            _template: template,
            key: (index, text.to_owned()),
            pixmap,
            window_pos,
            opacity: 0.0,
            fade: Some(Fade {
                started: Instant::now(),
                from: 0.0,
                to: 1.0,
            }),
        })
    }

    fn update_timer(&self) {
        let animating = self
            .popups
            .borrow()
            .iter()
            .any(|popup| popup.fade.is_some());
        if animating {
            if !self.timer_running.replace(true) {
                unsafe {
                    SetTimer(Some(self.owner), TIMER_ID, FRAME_MS, None);
                }
            }
        } else if self.timer_running.replace(false) {
            let _ = unsafe { KillTimer(Some(self.owner), TIMER_ID) };
        }
    }
}

impl Drop for Tooltip {
    fn drop(&mut self) {
        if self.timer_running.get() {
            let _ = unsafe { KillTimer(Some(self.owner), TIMER_ID) };
        }
    }
}

/// 按提示文本与字体估算辅助窗口尺寸（点）：与 `hint_box` 同一条换行 / 夹宽规则。
fn popup_size(painter: &mut cloud_ui::painter::Painter, text: &str) -> (f32, f32) {
    let font = FontSlot::Candidate;
    let (_, line_height) = painter.measure_text_family("国", font, POPUP_TEXT_SIZE, None, true);
    let mut measure = |value: &str| {
        painter
            .measure_text_family(value, font, POPUP_TEXT_SIZE, None, true)
            .0
    };
    popup_size_with(text, line_height, &mut measure)
}

fn popup_size_with(
    text: &str,
    line_height: f32,
    measure: &mut impl FnMut(&str) -> f32,
) -> (f32, f32) {
    let max_content = POPUP_MAX_WIDTH - POPUP_PADDING * 2.0;
    let mut lines = 0usize;
    let mut widest = 0.0_f32;
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut line_width = 0.0_f32;
        for token in wrap_tokens(paragraph) {
            let token_width = measure(&token);
            if !line.is_empty() && line_width + token_width > max_content {
                widest = widest.max(line_width);
                lines += 1;
                line.clear();
                line_width = 0.0;
            }
            if token_width > max_content && line.is_empty() {
                // 超长单词按字符拆开。
                for ch in token.chars() {
                    let mut buffer = [0u8; 4];
                    let char_width = measure(ch.encode_utf8(&mut buffer));
                    if !line.is_empty() && line_width + char_width > max_content {
                        widest = widest.max(line_width);
                        lines += 1;
                        line.clear();
                        line_width = 0.0;
                    }
                    line.push(ch);
                    line_width += char_width;
                }
            } else {
                line.push_str(&token);
                line_width += token_width;
            }
        }
        widest = widest.max(line_width);
        lines += 1;
    }
    lines = lines.max(1);
    let width = (widest + POPUP_PADDING * 2.0).ceil().min(POPUP_MAX_WIDTH);
    let height = (lines as f32 * line_height
        + lines.saturating_sub(1) as f32 * POPUP_LINE_SPACING
        + POPUP_PADDING * 2.0)
        .ceil();
    (width, height)
}

/// 按 CJK / 空白逐字、拉丁单词整体切分，用于估算换行。
fn wrap_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch.is_ascii_punctuation() {
            word.push(ch);
        } else {
            if !word.is_empty() {
                tokens.push(std::mem::take(&mut word));
            }
            tokens.push(ch.to_string());
        }
    }
    if !word.is_empty() {
        tokens.push(word);
    }
    tokens
}

/// 辅助窗口内容：一块 `TextBlock`（自动换行、不截断），其余背景 / 圆角 / 阴影由渲染器面板给。
fn build_document(text: &str, width: f32, height: f32, palette: Palette) -> Document {
    Document {
        width,
        height,
        elements: vec![Element::TextBlock(TextBlock {
            x: POPUP_PADDING,
            y: POPUP_PADDING,
            size: POPUP_TEXT_SIZE,
            slot: FontSlot::Candidate,
            family: None,
            weight: 400,
            italic: false,
            line_spacing: POPUP_LINE_SPACING,
            color: palette.text,
            text: text.to_owned(),
            width: width - POPUP_PADDING * 2.0,
            auto_text_wrapping: true,
            max_lines: 0,
            ellipsis: false,
        })],
        regions: Vec::new(),
        control_names: Vec::new(),
        instances: Default::default(),
        scroll_targets: Vec::new(),
        animating: false,
    }
}

/// 计算辅助窗口内容左上角：优先放图标下方，放不下翻到上方，再夹进工作区。
fn clamp_popup(
    icon: (i32, i32, i32, i32),
    popup: (i32, i32),
    gap: i32,
    work: (i32, i32, i32, i32),
) -> (i32, i32) {
    let (left, top, _width, height) = icon;
    let (popup_width, popup_height) = popup;
    let (work_left, work_top, work_right, work_bottom) = work;
    let max_x = (work_right - popup_width).max(work_left);
    let max_y = (work_bottom - popup_height).max(work_top);
    let x = left.clamp(work_left, max_x);
    let below = top + height + gap;
    let mut y = below;
    if below + popup_height > work_bottom {
        let above = top - gap - popup_height;
        y = if above >= work_top { above } else { max_y };
    }
    (x, y.clamp(work_top, max_y))
}

unsafe extern "system" fn tooltip_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::{POPUP_PADDING, clamp_popup, popup_size_with};

    const WORK: (i32, i32, i32, i32) = (0, 0, 1920, 1080);

    #[test]
    fn popup_stays_below_when_there_is_room() {
        assert_eq!(
            clamp_popup((100, 50, 17, 17), (300, 96), 6, WORK),
            (100, 73)
        );
    }

    #[test]
    fn popup_flips_above_near_the_edges_and_clamps_inside_the_work_area() {
        assert_eq!(
            clamp_popup((100, 1000, 17, 17), (300, 96), 6, WORK),
            (100, 898)
        );
        assert_eq!(
            clamp_popup((1900, 50, 17, 17), (300, 96), 6, WORK),
            (1620, 73)
        );
    }

    #[test]
    fn popup_size_tracks_content_width_and_counts_wrapped_lines() {
        let mut measure = |text: &str| text.chars().count() as f32 * 10.0;
        let (width, height) = popup_size_with("短", 16.0, &mut measure);
        assert_eq!(width, 10.0 + POPUP_PADDING * 2.0, "宽度按内容自适应");
        assert_eq!(height, 16.0 + POPUP_PADDING * 2.0);

        // 显式两行：短句 + 显式换行，宽度取最长那一行。
        let mut measure = |text: &str| text.chars().count() as f32 * 10.0;
        let (width, height) = popup_size_with("中 / 英切换\nShift", 16.0, &mut measure);
        assert_eq!(width, 70.0 + POPUP_PADDING * 2.0);
        assert_eq!(height, 16.0 * 2.0 + 2.0 + POPUP_PADDING * 2.0);

        // 超长文本仍夹在最大宽度里并折行。
        let mut measure = |text: &str| text.chars().count() as f32 * 10.0;
        let (width, height) = popup_size_with(&"字".repeat(80), 16.0, &mut measure);
        assert_eq!(width, 360.0);
        assert!(height > 16.0 + POPUP_PADDING * 2.0);
    }
}
