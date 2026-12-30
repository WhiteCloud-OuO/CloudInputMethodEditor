//! 候选窗口：不抢焦点、置顶的分层窗口，跟随光标，画拼音行与候选列表，四周柔和阴影。
//! 由云朵渲染器出位图再贴（[`cloud_ui::painter`]）；绘制内容在 [`RenderData`]，一行的展示形态在 [`row`]。
//!
//! 方向键只移动高亮时，高亮条从一个格子滑到另一个（见 [`HIGHLIGHT_SLIDE_MS`]）：
//! 窗口过程收 `WM_TIMER` 按经过时间算进度、原地重贴；纯展示，不改窗口位置大小。

mod render_data;
pub(crate) mod row;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, HTCLIENT, HTTRANSPARENT, IDC_ARROW, IsWindowVisible, KillTimer, LoadCursorW,
    MA_NOACTIVATE, SPI_SETWORKAREA, SW_HIDE, SW_SHOWNA, SetTimer, ShowWindow, WM_CONTEXTMENU,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETTINGCHANGE,
    WM_TIMER,
};
use windows::core::{PCWSTR, Result, w};

use cloud_ui_render::{HighlightAnimation, HighlightRect, Pixmap, Region, overlay_pixmap};
use cloudime_platform::ItemNumberStyle;
use cloudime_platform::LayoutMode;
use cloudime_platform::input_schemes::{KeyMapLayout, KeyMapReference};
use cloudime_platform::protocol::Frame;

pub(crate) use self::render_data::RenderData;
use super::key_map::KeyMapWindow;
use super::v_mode::VModeHelpWindow;
use super::{CandidateEvents, Viewport};
use crate::dispatch::{CandidateEvent, RenderSettings, UModeHelp, VModeScheme};
use cloud_ui::auxiliary::{Bridge, DesignatedAssetToGetFocus, Host};
use cloud_ui::independent_window_template::IndependentWindowTemplate;
use cloud_ui::layered;
use cloud_ui::monitor;
use cloud_ui::painter::SharedPainter;
use cloud_ui::window_class::WindowClass;

const CLASS_NAME: PCWSTR = w!("CloudIMECandidateWindow");
static CLASS: WindowClass = WindowClass::new();

/// 光标行与候选窗之间的间隙（逻辑点；按候选窗当前 DPI / 缩放折成物理像素）。
const CARET_GAP: i32 = 2;

/// 高亮条从旧格子滑到新格子的时长（毫秒）。
const HIGHLIGHT_SLIDE_MS: u64 = 150;

/// 滑动期间的重画间隔（毫秒），约 60fps。
const SLIDE_FRAME_MS: u32 = 16;

/// 候选窗上高亮滑动动画的定时器编号（定时器按窗口区分）。
const SLIDE_TIMER_ID: usize = 1;

/// Ctrl + 滚轮一格：候选窗（含文字、留白、阴影）缩放的比例。
const ZOOM_STEP_RATIO: f32 = 1.2;

/// 缩放的级数范围：`1.2^-3` ≈ 58%，`1.2^6` ≈ 299%。
const ZOOM_MIN_STEP: i32 = -3;
const ZOOM_MAX_STEP: i32 = 6;

/// 缩放级数 → 倍数。按 1.2 的整数次幂算（不是反复乘浮点），所以放大再缩回来能精确回到 100%。
fn zoom_factor(step: i32) -> f32 {
    ZOOM_STEP_RATIO.powi(step)
}

/// 滚一格之后的缩放级数（夹在上下限里）。
fn next_zoom_step(current: i32, delta: i16) -> i32 {
    (current + if delta > 0 { 1 } else { -1 }).clamp(ZOOM_MIN_STEP, ZOOM_MAX_STEP)
}

/// 光标与候选窗的间隙折成物理像素：跟随显示 DPI 与 `Ctrl + 滚轮` / 脚本缩放。
fn caret_gap(dpi: u32) -> i32 {
    (CARET_GAP as f32 * dpi.max(96) as f32 / 96.0)
        .round()
        .max(1.0) as i32
}

/// 候选窗模式过渡时长（毫秒）。
const TRANSITION_MS: u64 = 320;

/// 过渡到 `progress`（0..=1）时窗口该多大。
///
/// 尺寸在「切换前的大小 → 切换后的大小」之间插值，位图本身不缩放——贴的时候只贴出这么大一块，
/// 看上去就是框在长、内容逐步露出来。
fn transition_size(from: (u32, u32), to: (u32, u32), progress: f32) -> (u32, u32) {
    let lerp = |a: u32, b: u32| {
        (a as f32 + (b as f32 - a as f32) * progress)
            .round()
            .max(1.0) as u32
    };
    (lerp(from.0, to.0), lerp(from.1, to.1))
}

/// 候选窗过渡的触发类型（所有方向现在共用同一套面板 / 内容动画，这里主要用于日志分类）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TransitionKind {
    /// `columns` 0 → 非 0：展开更多候选项。
    Expand,
    /// `columns` 非 0 → 0：收起更多候选项。
    Collapse,
    /// 其他展示模式切换：多释义选择、以词定字、高级计算面板等。
    Switch,
    /// 同一模式下候选项内容 / 数量变化导致窗口尺寸变化。
    Resize,
}

/// 本次内容变化要不要起过渡；要的话给出方向与起点尺寸（上一帧真正贴出去的大小）。
///
/// 触发条件是 [`RenderData::mode`] 变化：展开 / 收起更多候选项、进入 / 退出多释义翻译选择、
/// 以词定字模式、V 模式高级计算面板，以及 `hide_page` 等会改变窗口结构的模式开关。
/// 同一模式内部换内容（翻页、高亮移动、编辑拼音、译文学没学会）不起过渡。
/// 与 [`plan_slide`] 各走各的：模式切换时 `plan_slide` 通常判 `Clear`（内容换了不续滑）。
fn transition_plan(
    previous: &RenderData,
    next: &RenderData,
    shown: bool,
    last_content: (u32, u32),
) -> Option<(TransitionKind, (u32, u32))> {
    if !shown || last_content.0 == 0 || last_content.1 == 0 || previous.mode == next.mode {
        return None;
    }
    let kind = match (previous.columns == 0, next.columns == 0) {
        (true, false) => TransitionKind::Expand,
        (false, true) => TransitionKind::Collapse,
        _ => TransitionKind::Switch,
    };
    Some((kind, last_content))
}

/// 同一模式内候选项内容 / 数量变化时，要不要按新的渲染尺寸起一段过渡。
///
/// 只在「上一帧已显示 + DPI / 缩放未变 + 新内容尺寸确实变了」时起；
/// 窗口首次出现、隐藏后重开、DPI / 缩放变化、只挪窗口或尺寸没变都不走。
/// 不要求视图变了：横排等整句模型时窗口尺寸被按在旧尺寸，结果回来后即使视图内容相同（只是等待标记清掉）
/// 也要从旧尺寸过渡到最终尺寸。
fn content_resize_transition(
    had_previous_frame: bool,
    same_dpi: bool,
    previous_content: (u32, u32),
    content: (u32, u32),
    waiting_sentence: bool,
) -> Option<(u32, u32)> {
    (!waiting_sentence
        && had_previous_frame
        && same_dpi
        && previous_content.0 > 0
        && previous_content.1 > 0
        && content != previous_content)
        .then_some(previous_content)
}

thread_local! {
    /// 本线程活着的候选窗口：HWND → 窗口。窗口过程按 HWND 查，查不到就忽略。
    static WINDOWS: RefCell<HashMap<isize, Rc<CandidateWindow>>> = RefCell::new(HashMap::new());
}

/// 候选窗口中正在跑的高亮滑动。
#[derive(Clone, Copy)]
struct Slide {
    /// 起点矩形（内容区坐标），由「上一帧的视觉位置」算得。
    from: HighlightRect,

    /// 起始时刻，用来算进度。
    started: Instant,
}

/// 本次 `set_content` 该怎么处理正在跑的高亮滑动。
enum SlidePlan {
    /// 保持现状：高亮没变，正在跑的动画继续朝同一目标走。
    Keep,

    /// 清掉动画：没有可动的高亮（单行 / 无高亮），或内容换了不续滑。
    Clear,

    /// 起一段新滑动，从当前视觉位置续滑。
    Start(Slide),
}

/// 模式过渡的**首帧渲染结果**：先预渲染切换后的完整内容位图（不含阴影、就是内容区本身），
/// 动画期间每帧按当前窗口尺寸画一块带阴影的空面板，再把这张内容位图叠在左上角，
/// 窗口变大 / 变小时内容逐步露出 / 保持不改，不再重新排版内容。
struct CachedTransition {
    content: Pixmap,

    /// 切换后最终内容区左上角的屏幕坐标（不随动画中间尺寸跳动）。
    origin: (i32, i32),
}

/// 候选窗模式过渡：框在切换前后的尺寸之间插值。
struct Transition {
    /// 方向（只用于日志分类；缓存与动画逻辑一致）。
    kind: TransitionKind,

    /// 切换前贴出去的内容尺寸（物理像素）。
    from: (u32, u32),

    /// 切换后的最终内容尺寸（物理像素）；首帧渲染出新内容后才知道。
    to: Option<(u32, u32)>,

    /// 首帧渲染完成后才开始计时；`None` 表示还在等首帧。
    started: Option<Instant>,

    /// 首帧渲染完成后的缓存；`None` 表示还在等首帧。
    cached: Option<CachedTransition>,
}

/// 候选窗口。内容经 `UpdateLayeredWindow` 一次贴上（**渲染**，不做直接绘制 —— 见
/// `docs/design/windows.md` §6），窗口过程只额外处理滑动定时器。
///
/// 它是一块**独立窗口**（见 [`cloud_ui::independent_window_template`]）：自己那块窗与**名下的资产**
/// （辅助窗口，眼下是键位映射参考）都交给 [`IndependentWindowTemplate`] 管。
pub(crate) struct CandidateWindow {
    /// 独立窗口模板：自己那块分层窗 + 名下资产（销毁时先放资产、再销毁窗）。
    template: IndependentWindowTemplate,

    /// 绘制内容。
    data: RefCell<RenderData>,

    /// 正在跑的高亮滑动；`None` 没有动画。
    slide: RefCell<Option<Slide>>,

    /// 上一次重画时每一行 / 每一格的高亮矩形（内容区坐标）；连按时算当前视觉位置用。
    last_rects: RefCell<Vec<HighlightRect>>,

    /// 候选行命中区域（内容区点坐标，名字 `candidate_<index>`）；鼠标优先走它。
    last_regions: RefCell<Vec<Region>>,

    /// 上次 `show` 的定位 anchor；滑动期间按它原地重画，不跟着光标跳。
    anchor: Cell<Option<RECT>>,

    /// 窗口现在是不是已经可见：可见时每帧不再调 `ShowWindow`（`SW_SHOWNA` 偶尔要几毫秒）。
    visible: Cell<bool>,

    /// 上次用的 DPI（光标所在显示器）。
    dpi: Cell<u32>,

    /// 上次记进日志的缩放值（窗口 DPI、光标所在显示器 DPI）：变了才再记一条（#146）。
    logged_dpi: Cell<Option<(u32, Option<u32>)>>,

    /// 云朵渲染器；`None` 不绘制（字体库加载失败）。
    painter: SharedPainter,

    /// 序号写法（配置变了重设）。
    index_style: Cell<ItemNumberStyle>,

    /// 在候选项显示辅助码（`use_input_scheme.cfg` 的 `candidate_auxiliary`，配置变了重设）。
    candidate_auxiliary: Cell<bool>,

    /// 竖排时在光标上方自动反向排列（配置变了重设）。
    auto_reverse_candidate_order: Cell<bool>,

    /// 横排时使用更紧凑的两行布局（配置变了重设）。
    compact_candidate_window: Cell<bool>,

    /// 上次绘制时内容区左上角在位图里的位置（阴影留白）：客户区坐标换内容区坐标用。
    margin: Cell<(i32, i32)>,

    /// 鼠标当前停在哪一格上：同一格不重复上报给 Router。
    hover: Cell<Option<usize>>,

    /// 上次**收起态**画出来的候选高亮条有多宽：展开成网格时它当每格的最小宽度
    /// （见 [`cloud_ui_render::CandidateView::min_cell_width`]），免得单字候选挤成一小团。
    collapsed_width: Cell<f32>,

    /// 上一次真正贴出去的内容尺寸（物理像素）。展开 / 收起过渡的起点按它算，
    /// 所以连按 Tab 也是从眼前这一帧接着长 / 缩，不会跳。
    last_content: Cell<(u32, u32)>,

    /// 正在跑的**展开**过渡；`None` 没有过渡。
    transition: RefCell<Option<Transition>>,

    /// 这次过渡已经画了几帧（首帧与每个定时帧各 +1）：只用来在结束那行日志里
    /// 说明「中间帧到底画出来了没有」——帧数≈时长 / 16 ms 才算正常。
    transition_frames: Cell<u32>,

    /// 上一次成功渲染所用的视图：收起过渡时数据已经变成收起态，动画还要用上一帧的展开内容。
    last_view: RefCell<Option<cloud_ui_render::CandidateView>>,

    /// 上一次成功渲染用的有效 DPI（含缩放）；过渡中重送同一帧时用来区分「只是重送」和 DPI / 缩放变了。
    last_render_dpi: Cell<u32>,

    /// 整句模型 / 异步重排是否还在等待：横排时先不触发内容尺寸变化过渡，等整句结果上屏后再说。
    sentence_pending: Cell<bool>,

    /// 是否启用「候选项内容 / 数量变化导致窗口尺寸变化」的过渡动画（缺省关）；
    /// 模式切换的过渡不受这个开关影响。
    size_transition: Cell<bool>,

    /// 过渡刚结束、还需要再重绘一次最终帧（下一次定时器 tick 清掉）。
    final_repaint: Cell<bool>,

    /// 候选窗上的鼠标操作（悬停 / 单击）回给 Router。
    events: CandidateEvents,

    /// 滚轮缩放的第几级（Ctrl + 滚轮）：倍数 = `1.2^zoom_step`，只活在内存里（重启回 100%）。
    zoom_step: Cell<i32>,

    /// 脚本要的缩放倍数（`cloudime.candidate.set_scale`，本组句内有效）：`None` = 按 `zoom_step`。
    /// 用户滚一下滚轮就清掉它（由滚轮接管）；Server 那边配置再变时会重新送过来。
    script_scale: Cell<Option<f32>>,

    /// 最近画出来的内容区尺寸（点）对外公布的地方：脚本的 `cloudime.candidate.width()` 读它。
    viewport: Arc<Viewport>,

    /// 当前这一帧是不是反向竖排（工人线程处理方向键时读）。
    reversed: Arc<AtomicBool>,

    /// V 模式说明窗口是否该显示（拼音串只有一个 `v` 时）。
    v_mode_help: Rc<Cell<bool>>,

    /// V 模式说明窗口按哪种输入方案写文案（拼音 / 双拼 / 形码）。
    v_mode_scheme: Rc<Cell<VModeScheme>>,

    /// u 模式辅助说明窗口当前显示哪一页提示（与 V 模式共用辅助窗口）。
    u_mode_help: Rc<Cell<Option<UModeHelp>>>,

    /// 高级数学计算界面的说明窗口是否该显示。
    calculator_help: Rc<Cell<bool>>,

    /// 上次贴出去的**内容区**屏幕矩形（物理像素）；没显示时为 `None`。
    /// 辅助窗口模板按它（宿主内容区矩形）把自己摆在候选窗旁边。
    content_rect: Cell<Option<RECT>>,

    /// 全屏独占等场景下的临时压制：窗口和资产都藏起来，但内容、锚点、开关全部保留，
    /// 退出全屏后可以原样恢复（与 [`Self::hide`] 的“这次组句结束”不同）。
    suppressed: Cell<bool>,

    /// 名下资产（辅助窗口）的开关：组句里按配置的组合键切，候选窗一收就归零。
    assets_on: Cell<bool>,

    /// 名下资产的显示方式（`use_input_scheme.cfg` 的 `key_map_reference`）：
    /// 「始终跟随候选窗口」时每次 `show` 都把开关打开（不用按键）。
    assets_mode: Cell<KeyMapReference>,

    /// u 模式符号窗口的临时开关与内容：与配置的「键位映射参考」互不影响。
    symbol_assets_on: Cell<bool>,

    /// 配置那份键位映射参考版面（已适配成渲染器版面）；u 模式退出后恢复它。
    normal_key_map: RefCell<Option<cloud_ui_render::KeyMapLayout>>,

    /// 焦点会话是不是由 DLL 在宿主进程内自绘候选窗（特殊候选窗口）：
    /// 说明类资产（V 模式介绍）这时已经并进主窗口，要及时收起。
    in_process: Cell<bool>,
}

impl CandidateWindow {
    /// 建一个隐藏的候选窗口。
    pub(crate) fn new(
        painter: SharedPainter,
        events: CandidateEvents,
        viewport: Arc<Viewport>,
        reversed: Arc<AtomicBool>,
    ) -> Result<Self> {
        // 独立窗口模板：注册窗口类 + 建一块分层、置顶、不抢焦点的弹出窗（要接鼠标，给个箭头）
        let mut template = IndependentWindowTemplate::new(
            &CLASS,
            CLASS_NAME,
            w!("云朵候选"),
            wndproc,
            false,
            Some(unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default()),
        )?;
        template.set_top_most(true);
        let dpi = unsafe { GetDpiForSystem() }.max(96);
        let data = RefCell::new(RenderData::empty());
        // 资产的寿命在宿主这块窗建好**之后**开始：先有自己，再建名下资产（见 `cloud_ui::auxiliary`）
        match KeyMapWindow::new(painter.clone(), template.hwnd()) {
            Ok(asset) => template.assets_mut().add(Box::new(asset)),
            Err(error) => tracing::error!(%error, "建键位映射参考窗口失败，将不显示它"),
        }
        let v_mode_help = Rc::new(Cell::new(false));
        let v_mode_scheme = Rc::new(Cell::new(VModeScheme::Pinyin));
        let u_mode_help = Rc::new(Cell::new(None));
        let calculator_help = Rc::new(Cell::new(false));
        match VModeHelpWindow::new(
            painter.clone(),
            template.hwnd(),
            v_mode_help.clone(),
            v_mode_scheme.clone(),
            u_mode_help.clone(),
            calculator_help.clone(),
        ) {
            Ok(asset) => template.assets_mut().add(Box::new(asset)),
            Err(error) => tracing::error!(%error, "建 V 模式说明窗口失败，将不显示它"),
        }
        Ok(Self {
            template,
            data,
            slide: RefCell::new(None),
            last_rects: RefCell::new(Vec::new()),
            last_regions: RefCell::new(Vec::new()),
            anchor: Cell::new(None),
            visible: Cell::new(false),
            dpi: Cell::new(dpi),
            logged_dpi: Cell::new(None),
            painter,
            index_style: Cell::new(ItemNumberStyle::default()),
            candidate_auxiliary: Cell::new(false),
            auto_reverse_candidate_order: Cell::new(false),
            compact_candidate_window: Cell::new(false),
            margin: Cell::new((0, 0)),
            hover: Cell::new(None),
            collapsed_width: Cell::new(0.0),
            last_content: Cell::new((0, 0)),
            transition: RefCell::new(None),
            transition_frames: Cell::new(0),
            last_view: RefCell::new(None),
            last_render_dpi: Cell::new(0),
            sentence_pending: Cell::new(false),
            size_transition: Cell::new(false),
            final_repaint: Cell::new(false),
            events,
            zoom_step: Cell::new(0),
            script_scale: Cell::new(None),
            viewport,
            reversed,
            v_mode_help,
            v_mode_scheme,
            u_mode_help,
            calculator_help,
            content_rect: Cell::new(None),
            suppressed: Cell::new(false),
            assets_on: Cell::new(false),
            assets_mode: Cell::new(KeyMapReference::Off),
            symbol_assets_on: Cell::new(false),
            normal_key_map: RefCell::new(None),
            in_process: Cell::new(false),
        })
    }

    /// 把窗口登记进本线程的表，窗口过程按 HWND 找回它。
    pub(crate) fn attach(self: &Rc<Self>) {
        WINDOWS.with(|map| {
            map.borrow_mut()
                .insert(self.template.hwnd().0 as isize, self.clone())
        });
    }

    /// 刷新内容（不定位、不显示）；`badges` 是每个候选的来源角标。
    ///
    /// - 高亮移动：起一段滑动动画；若上一段还在跑，从它插出来的当前视觉矩形续滑。
    /// - 高亮没变（行内容 / 拼音行可能变了，例如重排、只挪了窗口）：不打断正在跑的动画，
    ///   渲染器每帧按新内容重算目标矩形即可。
    /// - 翻页 / 新查询 / 重新弹出：内容换了不续滑，直接画新高亮。
    pub(crate) fn set_content(
        &self,
        frame: &Frame,
        badges: &[Option<char>],
        sentence_pending: bool,
    ) {
        self.sentence_pending.set(sentence_pending);
        let mut next = self.data.borrow().clone();
        next.set(
            frame,
            badges,
            self.index_style.get(),
            self.candidate_auxiliary.get(),
        );
        let (from, to) = (self.data.borrow().highlight, next.highlight);
        let (plan, next_transition, content_changed, rect_count, row_count, had_transition) = {
            let previous = self.data.borrow();
            let running = *self.slide.borrow();
            let rects = self.last_rects.borrow();
            let shown = self.anchor.get().is_some();
            let plan = plan_slide(
                &previous,
                &next,
                shown,
                running.as_ref(),
                &rects,
                Instant::now(),
            );
            let next_transition = transition_plan(&previous, &next, shown, self.last_content.get());
            let content_changed = *previous != next;
            let had_transition = self.transition.borrow().is_some();
            (
                plan,
                next_transition,
                content_changed,
                rects.len(),
                next.rows.len(),
                had_transition,
            )
        };
        *self.data.borrow_mut() = next;
        // 内容换了：鼠标停在哪一格要重新算
        self.hover.set(None);
        // 过渡途中来了**新内容**（打字、翻页、收起等）：取消旧过渡，按最终态重画，避免动画继续显示旧内容。
        // 只是重送同一帧（例如光标矩形变了）时不能取消，否则动画会被打断在半路。
        if next_transition.is_none() && had_transition && content_changed {
            self.transition.replace(None);
            self.final_repaint.set(false);
            tracing::debug!("展开 / 收起过渡：新内容到达，取消");
        }
        let anchor_present = self.anchor.get().is_some();
        match plan {
            // 高亮没变却送来新帧（重排、只挪了窗口）：不打断正在跑的滑动。
            SlidePlan::Keep => tracing::debug!(from, to, "高亮未变，保持高亮滑动"),
            // **只停滑动**：Tab 换内容时也会走到这里（`plan_slide` 判「内容换了不续滑」），
            // 顺手清掉过渡就正好把下面那条也一起清了——那正是「Tab 没有动画」的原因。
            SlidePlan::Clear => {
                // 高亮没动时的普通帧也走这里，`debug` 下才看得见。
                tracing::debug!(
                    prev = from,
                    next = to,
                    rows = row_count,
                    rects = rect_count,
                    anchor = anchor_present,
                    "高亮滑动计划：Clear"
                );
                self.stop_slide();
            }
            SlidePlan::Start(slide) => {
                tracing::debug!(
                    prev = from,
                    next = to,
                    rects = rect_count,
                    from = ?slide.from,
                    "高亮滑动计划：Start"
                );
                self.slide.replace(Some(slide));
            }
        }
        // 展开 / 收起（Tab）：等下一帧 `redraw` 先渲染好首帧并缓存，渲染完成后才开始计时。
        // 与 `plan_slide` 无关，各走各的。日志用 `info`：按 Tab 是用户动作，留个可查的痕迹。
        if let Some((kind, from)) = next_transition {
            self.transition_frames.set(0);
            self.slide.replace(None);
            self.transition.replace(Some(Transition {
                kind,
                from,
                to: None,
                started: None,
                cached: None,
            }));
            tracing::info!(?kind, ?from, "展开 / 收起过渡：等待首帧");
        }
    }

    /// 配置变了：换序号写法、辅助码显示开关与脚本要的缩放（三项字体与最小宽度在 painter 那边）。
    pub(crate) fn configure(&self, settings: &RenderSettings) {
        self.index_style.set(settings.item_number_style);
        self.candidate_auxiliary.set(settings.candidate_auxiliary);
        self.auto_reverse_candidate_order
            .set(settings.auto_reverse_candidate_order);
        self.compact_candidate_window
            .set(settings.compact_candidate_window);
        self.size_transition.set(settings.candidate_size_transition);
        // 脚本要的缩放（`cloudime.candidate.set_scale`）：配置一变就跟着刷新
        self.script_scale.set(settings.scale);
    }

    /// 当前排布方向：窗口模板按它决定贴候选窗右侧（竖排）还是下方（横排）。
    pub(crate) fn layout(&self) -> LayoutMode {
        self.data.borrow().layout
    }

    /// 是不是展开着（Tab 的「更多候选项」）：展开时名下的资产要让位（见 [`cloud_ui::auxiliary::Asset`]）。
    pub(crate) fn expanded(&self) -> bool {
        self.data.borrow().columns > 0
    }

    /// 这一组的焦点在不在**自己**身上（缺省在；被指定给名下资产时不在，见 [`cloud_ui::auxiliary::Focus`]）。
    /// 不在时窗口过程让位：整块窗鼠标穿透，点不着、滚轮也不是它的；名下有模态资产时也一样。
    pub(crate) fn focused(&self) -> bool {
        self.template.accepts_input()
    }

    /// 把名下资产驱动一遍（贴出一帧、或开关变了之后调）。
    ///
    /// 桥接：把自己（所有者）借给它们用一下 —— 资产要什么经 [`Bridge`] 回来要，够不着别的窗口。
    fn sync_assets(&self) {
        // 进程内自绘（特殊候选窗口）时说明类资产已经并进主窗口，统一收起，避免画两遍。
        if self.suppressed.get() || self.in_process.get() {
            self.template.hide_assets();
            return;
        }
        self.template.assets().sync(self);
    }

    /// 组句里按配置的组合键：开关名下的资产（眼下是键位映射参考），返回新的开关状态。
    pub(crate) fn toggle_assets(&self) -> bool {
        let on = !self.assets_on.get();
        self.assets_on.set(on);
        self.sync_assets();
        on
    }

    /// 换显示方式（`use_input_scheme.cfg` 的 `key_map_reference`）。
    /// 「始终跟随候选窗口」时立刻把开关打开并摆一遍（设置页改完不用等下一次组句）；
    /// 换成别的两种时把开关归零（下一次组句按新的方式走）。
    pub(crate) fn set_asset_mode(&self, mode: KeyMapReference) {
        self.assets_mode.set(mode);
        self.assets_on.set(mode == KeyMapReference::Always);
        self.sync_assets();
    }

    /// 换名下资产的内容（键位映射参考的键盘版面；方案换了就重送一份）。
    pub(crate) fn set_asset_key_map(&self, layout: KeyMapLayout) {
        let render = super::key_map::to_render_layout(&layout);
        *self.normal_key_map.borrow_mut() = Some(render.clone());
        if !self.symbol_assets_on.get() {
            self.template.assets().set_key_map(render);
        }
    }

    /// u 模式符号窗口：`Some` 时显示并换内容，`None` 时收掉并恢复配置那份键位映射。
    pub(crate) fn set_symbol_key_map(&self, layout: Option<KeyMapLayout>) {
        match layout {
            Some(layout) => {
                self.symbol_assets_on.set(true);
                self.template
                    .assets()
                    .set_symbol_key_map(super::key_map::to_render_layout(&layout));
            }
            None => {
                self.symbol_assets_on.set(false);
                // 先把那份布局取出来，drop 掉 `RefCell` 的借用再写回去；否则 if-let 的临时借用
                // 会活到分支末尾，第二次 `borrow_mut` 直接 panic，UI 线程就停在这里。
                let normal = self.normal_key_map.borrow_mut().take();
                if let Some(layout) = normal {
                    self.template.assets().set_key_map(layout.clone());
                    *self.normal_key_map.borrow_mut() = Some(layout);
                } else {
                    self.template
                        .assets()
                        .set_key_map(cloud_ui_render::KeyMapLayout::default());
                }
            }
        }
        self.sync_assets();
    }

    /// V 模式说明窗口：拼音串只有一个 `v` 时打开，其他时候收起；`scheme` 决定文案按哪种方案写。
    pub(crate) fn set_v_mode_help(&self, on: bool, scheme: VModeScheme) {
        self.v_mode_help.set(on);
        self.v_mode_scheme.set(scheme);
        self.sync_assets();
    }

    /// u 模式提示：`Some` 时在辅助说明窗口（和 V 模式共用）显示对应页，`None` 收起。
    pub(crate) fn set_u_mode_help(&self, mode: Option<UModeHelp>) {
        self.u_mode_help.set(mode);
        self.sync_assets();
    }

    /// 高级数学计算界面的说明窗口：计算面板开着时显示。
    pub(crate) fn set_calculator_help(&self, on: bool) {
        self.calculator_help.set(on);
        self.sync_assets();
    }

    /// 按光标矩形定位并显示：贴光标下方（放不下放上方），四周留出阴影。
    pub(crate) fn show(&self, anchor: RECT) {
        self.suppressed.set(false);
        self.prepare(anchor);
        self.redraw();
        // 每来一帧都把候选窗重新压回 topmost 最上层：微信 / QQ 这类置顶窗口被激活、
        // 或 Windows 11 上前台窗口把已置顶窗口盖住时，仅靠第一次 `set_top_most` 不够；
        // 已经可见的帧不会走 `redraw` 里「从隐藏转显示」那一支，必须在这里补一次。
        self.keep_top_most();
        self.sync_timer();
        // 宿主换了一帧：名下资产按新形状摆一遍（关着时 sync 会自己收起它们）
        self.sync_assets();
    }

    /// 把候选窗口重新压回 topmost 最上层（对已经置顶的窗口同样有效：`SetWindowPos(HWND_TOPMOST)`
    /// 会把 z-order 提到同带最前）。窗口被系统 / 别的程序收起时顺手重新显示；没在显示或正被全屏压制时跳过。
    pub(crate) fn keep_top_most(&self) {
        if self.suppressed.get() || self.anchor.get().is_none() {
            return;
        }
        let hwnd = self.template.hwnd();
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            let _ = unsafe { ShowWindow(hwnd, SW_SHOWNA) };
            self.visible.set(true);
            self.viewport.set_showing(true);
        }
        self.template.set_top_most(true);
    }

    /// 记下锚点与 DPI，但不真正显示。全屏独占下先准备内容，退出全屏再 [`Self::restore`]。
    pub(crate) fn prepare(&self, anchor: RECT) {
        self.anchor.set(Some(anchor));
        self.sync_dpi(anchor);
        // 「始终跟随候选窗口」：候选窗一出现就把资产带上（不用按键；收起时照旧归零）
        if self.assets_mode.get() == KeyMapReference::Always {
            self.assets_on.set(true);
        }
    }

    /// 全屏独占等场景：只把窗口和资产藏起来，保留内容 / 锚点 / 开关，退出全屏可原样恢复。
    pub(crate) fn suppress(&self) {
        if self.suppressed.replace(true) {
            return;
        }
        self.template.hide_assets();
        self.stop_animation();
        self.visible.set(false);
        self.viewport.set_showing(false);
        let _ = unsafe { ShowWindow(self.template.hwnd(), SW_HIDE) };
    }

    /// 退出全屏后恢复：有锚点才重画、重新显示；没有就保持隐藏。返回是否真的恢复了。
    pub(crate) fn restore(&self) -> bool {
        if !self.suppressed.replace(false) || self.anchor.get().is_none() {
            return false;
        }
        self.redraw();
        self.sync_timer();
        self.sync_assets();
        true
    }

    pub(crate) fn hide(&self) {
        self.suppressed.set(false);
        self.reversed.store(false, Ordering::Relaxed);
        self.v_mode_help.set(false);
        self.u_mode_help.set(None);
        self.calculator_help.set(false);
        // 忘掉 anchor 与上一帧的位置：下次重新弹出时即使内容碰巧一样，也不该跟上次的高亮位置做滑动。
        self.anchor.set(None);
        self.content_rect.set(None);
        // 这一轮组句结束：名下的资产一起收起（带焦点的那件会先把焦点**自动归还**给候选窗），
        // 开关也回到「关」（下次弹出要看得再按一次 `Ctrl+F1`）
        self.assets_on.set(false);
        self.symbol_assets_on.set(false);
        self.template.hide_assets();
        self.last_rects.borrow_mut().clear();
        self.last_regions.borrow_mut().clear();
        self.last_view.borrow_mut().take();
        self.last_render_dpi.set(0);
        // 收起态的宽度也跟着作废：换了个应用（窗口宽度不同）不该拿上一段组句的宽度当最小宽度。
        self.collapsed_width.set(0.0);
        // 滚轮缩放是临时的：窗口一关就回到 100%，下次弹出是正常大小。
        self.zoom_step.set(0);
        self.hover.set(None);
        // 窗口不在了：脚本问宽度就该得到「没有」。
        self.viewport.clear();
        self.stop_animation();
        self.visible.set(false);
        self.viewport.set_showing(false);
        let _ = unsafe { ShowWindow(self.template.hwnd(), SW_HIDE) };
    }

    /// 鼠标点在内容区（文字与内容留白）还是四周阴影：阴影不接鼠标，让点击穿透到下面的窗口。
    /// 窗口还没画出内容时按整窗接收，避免刚弹出那一瞬鼠标乱穿。
    fn hits_content(&self, client: (i32, i32)) -> bool {
        content_hit(self.margin.get(), self.last_content.get(), client)
    }

    /// 窗口换了显示器 / 缩放变了：按新 DPI 重画，位置仍按锚点重算（`WM_DPICHANGED` 不给系统
    /// 默认处理，否则它会按建议矩形把分层窗挪走）。
    fn on_dpi_changed(&self, dpi: u32) {
        if dpi == 0 {
            return;
        }
        let dpi = dpi.max(96);
        if self.dpi.get() == dpi {
            return;
        }
        self.dpi.set(dpi);
        self.redraw_if_shown();
    }

    /// 显示器 / 工作区变了：重新取光标所在显示器与 DPI，再摆一遍（任务栏移动、换屏、缩放）。
    fn on_display_change(&self) {
        let Some(anchor) = self.anchor.get() else {
            return;
        };
        self.sync_dpi(anchor);
        self.redraw_if_shown();
    }

    /// 显示中才重画；隐藏时只更新状态，下次 `show` 会按最新 DPI 渲染。
    fn redraw_if_shown(&self) {
        if self.anchor.get().is_none() || self.suppressed.get() {
            return;
        }
        self.redraw();
        self.sync_assets();
    }

    /// 定时器到点：推进展开 / 收起过渡（复用缓存首帧）或重画一帧高亮滑动，并决定还继不继续。
    fn on_slide_timer(&self) {
        if self.anchor.get().is_none() {
            self.stop_animation();
            return;
        }
        // 过渡结束后固定再重绘一次最终帧：防止最后一帧因为分层窗口缩小 / 系统合成时机而被漏掉。
        if self.final_repaint.replace(false) && self.transition.borrow().is_none() {
            self.redraw();
            self.sync_timer();
            return;
        }
        let transition_running =
            self.transition.borrow().as_ref().is_some_and(|transition| {
                transition.started.is_some() && transition.cached.is_some()
            });
        if transition_running {
            self.advance_transition();
        } else {
            self.redraw();
        }
        self.sync_timer();
    }

    /// 贴图之后统一的可见性处理：成功就确保窗口可见并置顶，失败就藏起来。
    fn after_present(&self, updated: Result<()>) {
        if updated.is_ok() {
            // 已经可见就不再 `ShowWindow`：这一下偶尔要几毫秒，而每帧都调没有意义。
            // 但缓存只是我们这边的记账：宿主重启 / 新的置顶前台窗口出现后，系统可能把窗口
            // 藏起来或压到后面。每次从隐藏转到显示、以及发现系统里其实不可见时，重新显示
            // 并把 topmost 再压一遍，别让一次外部收起（例如切应用瞬间）把候选窗永久弄丢。
            let was_visible = self.visible.replace(true);
            let hwnd = self.template.hwnd();
            let shown = unsafe { IsWindowVisible(hwnd) }.as_bool();
            if !was_visible || !shown {
                let _ = unsafe { ShowWindow(hwnd, SW_SHOWNA) };
                self.template.set_top_most(true);
            }
            self.viewport.set_showing(true);
        } else {
            self.hide();
        }
    }

    /// 根据当前要贴出的内容尺寸 `shown` 生成这一帧的位图与整窗屏幕位置。
    ///
    /// 展开与收起走同一套逻辑：按 `shown` 画一块带正常阴影的空面板，把预渲染的内容位图叠在
    /// 左上角（内容不缩放、保持最终字号；展开时面板逐步露出更多内容，收起时面板收缩露出完整内容）。
    fn transition_bitmap(
        &self,
        cached: &CachedTransition,
        shown: (u32, u32),
    ) -> Option<(Pixmap, (i32, i32))> {
        let dpi = self.last_render_dpi.get().max(1);
        let panel = self.painter.borrow_mut().as_mut()?.render_candidate_panel(
            shown.0 as f32,
            shown.1 as f32,
            dpi,
        )?;
        let pad = (panel.content_x, panel.content_y);
        self.margin.set((pad.0 as i32, pad.1 as i32));
        let mut pixmap = panel.pixmap;
        overlay_pixmap(&mut pixmap, pad.0 as i32, pad.1 as i32, &cached.content);
        let window_pos = (
            cached.origin.0 - pad.0 as i32,
            cached.origin.1 - pad.1 as i32,
        );
        Some((pixmap, window_pos))
    }

    /// 用缓存的展开 / 收起首帧位图贴出指定内容尺寸的一帧（带阴影、不改透明度）。
    fn present_transition_frame(&self, shown: (u32, u32)) -> Option<Result<()>> {
        let transition = self.transition.borrow();
        let cached = transition.as_ref()?.cached.as_ref()?;
        let (pixmap, window_pos) = self.transition_bitmap(cached, shown)?;
        let updated = layered::present(self.template.hwnd(), &pixmap, window_pos, 255);
        self.last_content.set(shown);
        Some(updated)
    }

    /// 展开 / 收起过渡的定时帧：复用首帧缓存位图，只改窗口尺寸；结束后用正常阴影重画最终帧。
    fn advance_transition(&self) {
        enum Advance {
            Failed,
            Frame(Result<()>),
            Finished {
                from: (u32, u32),
                to: (u32, u32),
                elapsed_ms: u64,
                frames: u32,
            },
        }

        let mut clear_transition = false;
        let advance = {
            let mut slot = self.transition.borrow_mut();
            let Some(transition) = slot.as_mut() else {
                return;
            };
            let Some(to) = transition.to else {
                return;
            };
            let Some(started) = transition.started else {
                return;
            };
            let Some(cached) = transition.cached.as_ref() else {
                return;
            };
            match eased_transition_progress(started.elapsed(), transition.kind) {
                None => {
                    clear_transition = true;
                    Advance::Finished {
                        from: transition.from,
                        to,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        frames: self.transition_frames.get(),
                    }
                }
                Some(progress) => {
                    let shown = transition_size(transition.from, to, progress);
                    match self.transition_bitmap(cached, shown) {
                        Some((pixmap, window_pos)) => {
                            let updated =
                                layered::present(self.template.hwnd(), &pixmap, window_pos, 255);
                            self.last_content.set(shown);
                            self.transition_frames.set(self.transition_frames.get() + 1);
                            tracing::debug!(?shown, progress, "展开 / 收起过渡：这一帧");
                            Advance::Frame(updated)
                        }
                        None => {
                            clear_transition = true;
                            Advance::Failed
                        }
                    }
                }
            }
        };
        if clear_transition {
            self.transition.replace(None);
        }
        match advance {
            Advance::Failed => self.hide(),
            Advance::Frame(updated) => self.after_present(updated),
            Advance::Finished {
                from,
                to,
                elapsed_ms,
                frames,
            } => {
                tracing::info!(?from, ?to, elapsed_ms, frames, "展开 / 收起过渡：结束");
                self.redraw();
                // 下一个定时器 tick 固定再重绘一次最终帧（与 `sync_timer` 配合）。
                self.final_repaint.set(true);
            }
        }
    }

    /// 按当前内容与 `anchor`（上次记住的）重画并贴图；渲染不出来就隐藏。
    fn redraw(&self) {
        let Some(anchor) = self.anchor.get() else {
            return;
        };
        let dpi = self.effective_dpi();
        let (mut view, layout) = {
            let animation = self.current_animation();
            let data = self.data.borrow();
            (
                data.candidate_view(animation, self.collapsed_width.get()),
                data.layout,
            )
        };
        view.compact_horizontal = self.compact_candidate_window.get()
            && layout == cloudime_platform::LayoutMode::Horizontal
            && view.columns == 0;
        // 过渡途中重送了同一帧（例如光标矩形变了）：不能打断正在跑的过渡，保持缓存继续动画。
        // 比较时忽略 `reverse_vertical`：它在渲染时才按上下位置定下来，重送帧这里拿到的还是缺省值。
        let active_unchanged = {
            let transition = self.transition.borrow();
            transition.as_ref().is_some_and(|t| {
                t.started.is_some()
                    && t.cached.is_some()
                    && self.last_render_dpi.get() == dpi
                    && self.last_view.borrow().as_ref().is_some_and(|previous| {
                        let mut previous = previous.clone();
                        let mut current = view.clone();
                        previous.reverse_vertical = false;
                        current.reverse_vertical = false;
                        previous == current
                    })
            })
        };
        if active_unchanged {
            let mut transition = self.transition.borrow_mut();
            if let Some(t) = transition.as_mut()
                && let Some(to) = t.to
            {
                let (x, y) = place(anchor, (to.0 as i32, to.1 as i32), dpi);
                if let Some(cached) = t.cached.as_mut() {
                    cached.origin = (x, y);
                }
                self.content_rect.set(Some(RECT {
                    left: x,
                    top: y,
                    right: x + to.0 as i32,
                    bottom: y + to.1 as i32,
                }));
            }
            return;
        }
        // 过渡等待首帧。已有缓存的过渡被非定时重画打断（DPI / 缩放 / 手动重画）
        // 时直接按最终态重画，不让旧缓存继续贴着。
        let pending = {
            let mut transition = self.transition.borrow_mut();
            match transition.as_ref() {
                Some(t) if t.started.is_none() && t.cached.is_none() && t.to.is_none() => {
                    Some((t.kind, t.from))
                }
                Some(_) => {
                    *transition = None;
                    tracing::info!("展开 / 收起过渡：被重画打断");
                    None
                }
                None => None,
            }
        };
        // 过渡首帧都只预渲染**切换后的内容**（不画阴影、不画留白边）；带阴影的面板在动画每帧按
        // 当前尺寸现画（`transition_bitmap`），展开与收起用同一套逻辑。
        let render_content_only = pending.is_some();
        let render = |view: &cloud_ui_render::CandidateView| {
            self.painter.borrow_mut().as_mut().and_then(|painter| {
                if render_content_only {
                    painter.render_candidate_content(view, layout, dpi)
                } else {
                    painter.render_candidate(view, layout, dpi)
                }
            })
        };
        let raster_started = Instant::now();
        let mut rendered = render(&view);
        // 竖排 + 自动反向：先按正常顺序量出高度，确认窗口会摆在光标上方后再重画一帧。
        // 正反两种排法高度相同，重画不会改变上下判断。
        if let Some(first) = &rendered
            && self.auto_reverse_candidate_order.get()
            && layout == cloudime_platform::LayoutMode::Vertical
        {
            let (_, side) = place_with_side(
                anchor,
                (first.content_width as i32, first.content_height as i32),
                dpi,
            );
            if side == Placement::Above {
                view.reverse_vertical = true;
                rendered = render(&view).or(rendered);
            }
        }
        let raster_us = raster_started.elapsed().as_micros();
        let Some(rendered) = rendered else {
            // 字体库加载失败或渲染出错（已记日志）：不贴图、不显示。
            self.hide();
            return;
        };
        let had_previous_frame = self.last_view.borrow().is_some();
        let previous_dpi_same = self.last_render_dpi.get() == dpi;
        let previous_content = self.last_content.get();
        *self.last_view.borrow_mut() = Some(view.clone());
        self.last_render_dpi.set(dpi);
        self.reversed
            .store(view.reverse_vertical, Ordering::Relaxed);
        *self.last_rects.borrow_mut() = rendered.highlight_rects.clone();
        *self.last_regions.borrow_mut() = rendered.regions.clone();
        // 收起态：把高亮那条的宽度记下来，展开成网格时当每格的最小宽度。
        {
            let data = self.data.borrow();
            if data.columns == 0
                && let Some(rect) = rendered
                    .highlight_rects
                    .get(data.highlight)
                    .or_else(|| rendered.highlight_rects.first())
            {
                self.collapsed_width.set(rect.width());
            }
        }
        self.margin
            .set((rendered.content_x as i32, rendered.content_y as i32));
        let content = (rendered.content_width, rendered.content_height);
        if content.0 == 0 || content.1 == 0 {
            self.hide();
            return;
        }
        // 把窗口现在的内容区尺寸（点）公布出去：脚本的 `cloudime.candidate.width()` 按它折行。
        // 渲染器只认「点 → 像素」一个倍数（`dpi / 96`），这里换算回来。
        let to_points = 96.0 / dpi.max(1) as f32;
        self.viewport
            .set(content.0 as f32 * to_points, content.1 as f32 * to_points);
        let (content_x, content_y) = place(anchor, (content.0 as i32, content.1 as i32), dpi);
        // 给窗口模板摆位用：把这次贴出去的**内容区**屏幕矩形记下来
        self.content_rect.set(Some(RECT {
            left: content_x,
            top: content_y,
            right: content_x + content.0 as i32,
            bottom: content_y + content.1 as i32,
        }));
        if let Some((kind, from)) = pending {
            // 展开 / 收起过渡：先预渲染切换后的完整内容并缓存，首帧贴出切换前的大小；
            // 计时从首帧渲染完成后开始，之后每帧随动画更新面板尺寸并叠上缓存内容，不再重新排版内容。
            let cached = CachedTransition {
                content: rendered.pixmap,
                origin: (content_x, content_y),
            };
            if let Some(transition) = self.transition.borrow_mut().as_mut() {
                transition.to = Some(content);
                transition.started = Some(Instant::now());
                transition.cached = Some(cached);
            }
            self.transition_frames.set(1);
            tracing::info!(?kind, ?from, to = ?content, "展开 / 收起过渡：首帧就绪");
            match self.present_transition_frame(from) {
                Some(updated) => self.after_present(updated),
                None => self.hide(),
            }
            let present_us = raster_started.elapsed().as_micros();
            tracing::debug!(
                target: "cloudime_timing",
                raster_us = raster_us as u64,
                present_us = (present_us - raster_us) as u64,
                show_us = (raster_started.elapsed().as_micros() - present_us) as u64,
                reversed = view.reverse_vertical,
                "候选窗重画（展开 / 收起首帧）"
            );
            return;
        }
        // 横排在等整句模型 / 异步重排结果时：先保持原来的窗口尺寸（新内容贴进原尺寸面板，不触发动画），
        // 等结果上屏后再按最终尺寸走一次过渡——避免候选窗先变窄、整句结果回来又突然变宽。
        // 只在开了「候选窗口尺寸变化过渡动画」时生效；关着时内容尺寸变化立即生效。
        let size_transition = self.size_transition.get();
        let waiting_sentence = size_transition
            && layout == cloudime_platform::LayoutMode::Horizontal
            && self.sentence_pending.get();
        if waiting_sentence
            && had_previous_frame
            && previous_dpi_same
            && previous_content.0 > 0
            && previous_content.1 > 0
            && content != previous_content
        {
            let content_rendered = self
                .painter
                .borrow_mut()
                .as_mut()
                .and_then(|painter| painter.render_candidate_content(&view, layout, dpi));
            if let Some(content_rendered) = content_rendered {
                let cached = CachedTransition {
                    content: content_rendered.pixmap,
                    origin: (content_x, content_y),
                };
                if let Some((pixmap, window_pos)) =
                    self.transition_bitmap(&cached, previous_content)
                {
                    let updated = layered::present(self.template.hwnd(), &pixmap, window_pos, 255);
                    self.after_present(updated);
                    // 窗口实际尺寸保持不变，`last_content` 继续记原来的大小，等整句结果回来再起动画。
                    tracing::debug!(
                        ?previous_content,
                        ?content,
                        "候选窗等待整句模型：保持原尺寸"
                    );
                    return;
                }
            }
        }
        // 同一模式下候选项内容 / 数量变化导致窗口尺寸变了：同样用这套过渡动画。
        // 注意先把内容位图渲染出来、释放 painter 的 RefMut，再进分支贴首帧；
        // 否则分支里的 `transition_bitmap` 还会再 `painter.borrow_mut()`，直接 RefCell panic 把 UI 线程打没。
        let resize_from = if size_transition {
            content_resize_transition(
                had_previous_frame,
                previous_dpi_same,
                previous_content,
                content,
                waiting_sentence,
            )
        } else {
            None
        };
        let content_rendered = if resize_from.is_some() {
            self.painter
                .borrow_mut()
                .as_mut()
                .and_then(|painter| painter.render_candidate_content(&view, layout, dpi))
        } else {
            None
        };
        if let (Some(from), Some(content_rendered)) = (resize_from, content_rendered) {
            let cached = CachedTransition {
                content: content_rendered.pixmap,
                origin: (content_x, content_y),
            };
            self.transition_frames.set(1);
            self.slide.replace(None);
            self.transition.replace(Some(Transition {
                kind: TransitionKind::Resize,
                from,
                to: Some(content),
                started: Some(Instant::now()),
                cached: Some(cached),
            }));
            tracing::info!(?from, to = ?content, "候选窗过渡：内容尺寸变化，起动画");
            match self.present_transition_frame(from) {
                Some(updated) => self.after_present(updated),
                None => self.hide(),
            }
            let present_us = raster_started.elapsed().as_micros();
            tracing::debug!(
                target: "cloudime_timing",
                raster_us = raster_us as u64,
                present_us = (present_us - raster_us) as u64,
                show_us = (raster_started.elapsed().as_micros() - present_us) as u64,
                reversed = view.reverse_vertical,
                "候选窗重画（内容尺寸变化首帧）"
            );
            return;
        }
        self.last_content.set(content);
        let updated = layered::present(
            self.template.hwnd(),
            &rendered.pixmap,
            (
                content_x - rendered.content_x as i32,
                content_y - rendered.content_y as i32,
            ),
            255,
        );
        let present_us = raster_started.elapsed().as_micros();
        self.after_present(updated);
        tracing::debug!(
            target: "cloudime_timing",
            raster_us = raster_us as u64,
            present_us = (present_us - raster_us) as u64,
            show_us = (raster_started.elapsed().as_micros() - present_us) as u64,
            reversed = view.reverse_vertical,
            "候选窗重画"
        );
    }

    /// 当前该用的高亮动画：已缓动的进度；没有动画或已走完为 `None`。
    fn current_animation(&self) -> Option<HighlightAnimation> {
        let slide = (*self.slide.borrow())?;
        let progress = eased_progress(slide.started.elapsed(), HIGHLIGHT_SLIDE_MS)?;
        Some(HighlightAnimation {
            from: slide.from,
            progress,
        })
    }

    /// 有动画（高亮滑动 / 展开收起过渡）没走完就保证定时器在跑，都走完就杀掉并清掉状态。
    fn sync_timer(&self) {
        let sliding = self.slide.borrow().is_some_and(|slide| {
            slide.started.elapsed() < Duration::from_millis(HIGHLIGHT_SLIDE_MS)
        });
        // 过渡已经开始（有缓存和起点）就一直保留定时器，直到 `advance_transition` 播完并清掉；
        // 不能在这里按 `elapsed < TRANSITION_MS` 判——重送帧触发的 `sync_timer` 一旦刚好超过时长，
        // 会把还没走收尾重绘的过渡直接杀掉（收起卡在半路的根因）。
        let transitioning =
            self.transition.borrow().as_ref().is_some_and(|transition| {
                transition.cached.is_some() && transition.started.is_some()
            });
        if sliding || transitioning || self.final_repaint.get() {
            let _ = unsafe {
                SetTimer(
                    Some(self.template.hwnd()),
                    SLIDE_TIMER_ID,
                    SLIDE_FRAME_MS,
                    None,
                )
            };
        } else {
            self.stop_animation();
        }
    }

    /// 停掉高亮滑动（不动展开 / 收起过渡与最终帧补画）。
    fn stop_slide(&self) {
        self.slide.replace(None);
        if self.transition.borrow().is_none() && !self.final_repaint.get() {
            let _ = unsafe { KillTimer(Some(self.template.hwnd()), SLIDE_TIMER_ID) };
        }
    }

    /// 停掉高亮滑动与展开 / 收起过渡，并杀掉共用那一个定时器。
    fn stop_animation(&self) {
        self.slide.replace(None);
        self.transition.replace(None);
        self.final_repaint.set(false);
        let _ = unsafe { KillTimer(Some(self.template.hwnd()), SLIDE_TIMER_ID) };
    }

    /// 客户区坐标落在第几格候选上。收起态也有各行的矩形（竖排一行一个、横排一个一行），
    /// 所以单击在两种状态下都认；悬停另有一道闸（见 [`Self::on_mouse_move`]）。
    fn cell_at(&self, client: (i32, i32)) -> Option<usize> {
        let (margin_x, margin_y) = self.margin.get();
        let scale = self.effective_dpi() as f32 / 96.0;
        let x = (client.0 - margin_x) as f32 / scale.max(f32::EPSILON);
        let y = (client.1 - margin_y) as f32 / scale.max(f32::EPSILON);
        if let Some(index) = region_index(&self.last_regions.borrow(), x, y) {
            return Some(index);
        }
        // 兼容旧帧 / 渲染失败前留下的几何：区域为空时仍按高亮矩形找。
        let x = (client.0 - margin_x) as f32;
        let y = (client.1 - margin_y) as f32;
        self.last_rects
            .borrow()
            .iter()
            .position(|rect| x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom)
    }

    /// 鼠标移过一格：让 Router 把高亮挪过去（同一格只报一次，鼠标划过去不然会刷屏）。
    /// 收起态与展开态一样跟手。
    fn on_mouse_move(&self, client: (i32, i32)) {
        let Some(index) = self.cell_at(client) else {
            return;
        };
        if self.hover.replace(Some(index)) == Some(index) {
            return;
        }
        (self.events)(CandidateEvent::Hover(index));
    }

    /// 单击一格：上屏（Server 侧把文本交给 DLL，见 `Router::handle_candidate_event`）。
    fn on_mouse_down(&self, client: (i32, i32)) {
        if let Some(index) = self.cell_at(client) {
            (self.events)(CandidateEvent::Commit(index));
        }
    }

    /// 鼠标移出候选窗：不再指着任何一格（Router 那边据此不再把高亮钉在鼠标上）。
    fn on_mouse_leave(&self) {
        if self.hover.replace(None).is_some() {
            (self.events)(CandidateEvent::HoverLeft);
        }
    }

    /// 右键单击一格：不在释义选择界面时等于按 `Ctrl + 反引号`（上屏这一格的译文 / 进多释义选择），
    /// 在释义选择界面里等于 `Esc`。「启用翻译 Tip」关着时 Router 那边什么也不做。
    /// 点没点在格子上都上报（`None` 表示空白处），由 Router 按当前状态决定。
    fn on_mouse_right_down(&self, client: (i32, i32)) {
        (self.events)(CandidateEvent::Translate(self.cell_at(client)));
    }

    /// 中键单击候选窗：等于按 `Shift + 反引号`（念高亮候选的译文）。点在哪一格都一样，
    /// 念的是高亮那个；在释义选择界面里念高亮那条释义。
    fn on_mouse_middle_down(&self) {
        (self.events)(CandidateEvent::Speak);
    }

    /// 滚轮：不带修饰键翻页（下滚下一页），按着 Ctrl 缩放整个候选窗。
    fn on_mouse_wheel(&self, delta: i16) {
        // 修饰键看实时状态：滚轮消息常常是「非活动窗口的悬停滚动」发来的，wParam 低位不保证准
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        if ctrl {
            self.zoom(delta);
            return;
        }
        // 滚轮往前推（delta > 0）是上一页，往后拉是下一页
        (self.events)(CandidateEvent::Page(if delta > 0 { -1 } else { 1 }));
    }

    /// Ctrl + 滚轮一格：整个候选窗（含文字、留白、阴影）按 1.2 的**整数次幂**缩放，下滚放大。
    /// 倍数按级数算，所以放大再缩回来能精确回到 100%；只在内存里，Server 重启就回 100%。
    fn zoom(&self, delta: i16) {
        let current = self.zoom_step.get();
        let step = next_zoom_step(current, delta);
        if step == current {
            return;
        }
        // 收起态记下的那条宽度是**旧倍数**下的像素：先换算过来，展开成的网格才不会按旧宽度算格子
        let ratio = zoom_factor(step) / zoom_factor(current);
        self.collapsed_width.set(self.collapsed_width.get() * ratio);
        self.zoom_step.set(step);
        // 用户一滚就由滚轮接管：脚本设的缩放让位（脚本那边下次再设又会盖回来）
        self.script_scale.set(None);
        self.redraw();
    }

    /// 实际用来画的 DPI：显示器 DPI × 缩放倍数（渲染器只认「点 → 像素」一个倍数）。
    /// 脚本设过缩放（`cloudime.candidate.set_scale`）就按脚本的，否则按用户 `Ctrl + 滚轮` 的级数。
    fn effective_dpi(&self) -> u32 {
        let dpi = self.dpi.get().max(96) as f32;
        let factor = self
            .script_scale
            .get()
            .unwrap_or_else(|| zoom_factor(self.zoom_step.get()));
        (dpi * factor).round().max(1.0) as u32
    }

    /// 让窗口在鼠标移出时收到一条 `WM_MOUSELEAVE`（系统只报一次，每次 `WM_MOUSEMOVE` 都要重新登记）。
    fn track_mouse_leave(&self) {
        let mut track = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: self.template.hwnd(),
            dwHoverTime: 0,
        };
        let _ = unsafe { TrackMouseEvent(&mut track) };
    }

    /// 刷新光标所在显示器的 DPI；每次 `show` 前调。
    ///
    /// DPI 取光标所在显示器的：窗口藏着时改了缩放（或睡眠唤醒后多显示器重排），
    /// `GetDpiForWindow` 会停在旧值，候选字就大小不对（#146）。
    fn sync_dpi(&self, anchor: RECT) {
        let caret = POINT {
            x: anchor.left,
            y: anchor.top,
        };
        let monitor_dpi = monitor::dpi_near_rect(anchor);
        let window_dpi = unsafe { GetDpiForWindow(self.template.hwnd()) };
        let dpi = match (monitor_dpi, window_dpi) {
            (Some(dpi), _) => dpi,
            (None, 0) => self.dpi.get(),
            (None, dpi) => dpi,
        };
        self.log_dpi(caret, window_dpi, monitor_dpi, dpi);
        self.dpi.set(dpi);
    }

    /// 缩放值变了就记一条，多显示器 / 睡眠唤醒的问题从日志里能看出取到的是哪个值（#146）。
    fn log_dpi(&self, caret: POINT, window_dpi: u32, monitor_dpi: Option<u32>, used: u32) {
        if self.logged_dpi.replace(Some((window_dpi, monitor_dpi)))
            == Some((window_dpi, monitor_dpi))
        {
            return;
        }
        tracing::info!(
            window_dpi,
            ?monitor_dpi,
            used,
            system_dpi = unsafe { GetDpiForSystem() },
            caret_x = caret.x,
            caret_y = caret.y,
            "候选窗口缩放值"
        );
    }

    /// 焦点会话是不是由 DLL 在宿主进程内自绘候选窗（特殊候选窗口）：说明类资产要跟着收起。
    pub(crate) fn set_in_process(&self, in_process: bool) {
        if self.in_process.replace(in_process) == in_process {
            return;
        }
        self.sync_assets();
    }
}

/// 从自绘面板的候选行区域里找下标；名字约定为 `candidate_<index>`，坐标是内容区点。
fn region_index(regions: &[Region], x: f32, y: f32) -> Option<usize> {
    regions.iter().find_map(|region| {
        let index = region.name.strip_prefix("candidate_")?.parse().ok()?;
        region.shape.contains(x, y).then_some(index)
    })
}

/// 鼠标点是不是落在窗口的内容区（文字 + 内容留白）。四周阴影是透明的，不接鼠标。
/// 还不知道内容尺寸时按整窗接收，免得刚弹出那一瞬鼠标穿到下面。
fn content_hit(margin: (i32, i32), content: (u32, u32), client: (i32, i32)) -> bool {
    if content.0 == 0 || content.1 == 0 {
        return true;
    }
    let x = client.0 - margin.0;
    let y = client.1 - margin.1;
    x >= 0 && y >= 0 && x < content.0 as i32 && y < content.1 as i32
}

/// 候选窗口是名下资产（辅助窗口）的**所有者**：资产要什么只能经这条**桥接**路跟它要
/// （见 [`cloud_ui::auxiliary`]）—— 它们够不着别的辅助窗口，也够不着别的独立窗口。
impl Bridge for CandidateWindow {
    /// 辅助窗口模板的桥：宿主内容区 / 排布 / 是否展开 / 是否进程内自绘。
    fn host(&self) -> Host {
        Host {
            rect: self.content_rect.get(),
            layout: self.layout(),
            expanded: self.expanded(),
        }
    }

    fn asset_on(&self) -> bool {
        self.assets_on.get() || self.symbol_assets_on.get()
    }

    /// 资产经桥请所有者**把焦点交给别件资产**（同一所有者的辅助窗口之间转移焦点走这条，§4 规则 2）。
    fn designate_focus(&self, name: &str) -> bool {
        self.template.designate_focus(name)
    }

    /// 资产经桥请所有者**把焦点收回来**（收起与生命周期末那两条由资产表自动走，这条是资产自己要求的）。
    fn return_focus_to_owner(&self) {
        self.template.return_focus_to_owner();
    }
}

/// 本线程该 HWND 的候选窗口（窗口过程用）。
fn window_of(hwnd: HWND) -> Option<Rc<CandidateWindow>> {
    WINDOWS.with(|map| map.borrow().get(&(hwnd.0 as isize)).cloned())
}

/// cubic ease-out：起步快、收尾慢（高亮滑动与其余模式切换用）。
fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// 时间指数曲线（归一化 `(e^t - 1) / (e - 1)`）：起步慢、收尾快（展开用）。
fn ease_in_exponential(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    (t.exp() - 1.0) / (std::f32::consts::E - 1.0)
}

/// 时间对数曲线（归一化 `ln(1 + (e - 1) t)`）：起步快、收尾慢（收起用，正好是时间指数的反函数）。
fn ease_out_logarithmic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    (1.0 + (std::f32::consts::E - 1.0) * t).ln()
}

/// 候选窗过渡的缓动进度：展开按时间指数从慢到快，收起按时间对数从快到慢，
/// 其他模式切换沿用 cubic ease-out。`None` 表示过渡已走完（≥ [`TRANSITION_MS`]）。
fn eased_transition_progress(elapsed: Duration, kind: TransitionKind) -> Option<f32> {
    let total = Duration::from_millis(TRANSITION_MS);
    if elapsed >= total {
        return None;
    }
    let linear = elapsed.as_secs_f32() / total.as_secs_f32();
    Some(match kind {
        TransitionKind::Expand => ease_in_exponential(linear),
        TransitionKind::Collapse => ease_out_logarithmic(linear),
        TransitionKind::Switch | TransitionKind::Resize => ease_out_cubic(linear),
    })
}

/// 已缓动的进度：`None` 表示动画已走完（≥ `total_ms`）。
fn eased_progress(elapsed: Duration, total_ms: u64) -> Option<f32> {
    let total = Duration::from_millis(total_ms);
    if elapsed >= total {
        return None;
    }
    let linear = elapsed.as_secs_f32() / total.as_secs_f32();
    Some(ease_out_cubic(linear))
}

/// 某一时刻的视觉矩形：按已缓动进度在起点与目标之间插值；动画已走完就是目标矩形。
fn visual_rect(slide: &Slide, target: HighlightRect, now: Instant) -> HighlightRect {
    match eased_progress(
        now.saturating_duration_since(slide.started),
        HIGHLIGHT_SLIDE_MS,
    ) {
        Some(progress) => HighlightRect::lerp(slide.from, target, progress),
        None => target,
    }
}

/// 本次内容变化该怎么处理正在跑的高亮滑动。纯判定，便于单测。
///
/// - 窗口没显示、没有高亮行、只有一行：清掉动画。
/// - 高亮没变：正在跑的动画保持（行内容变了也让渲染器每帧重算目标矩形）。
/// - 高亮变了且内容（行 / 拼音行 / 页码等）没变：起新滑动；上一段还在跑就从它插出来的当前视觉
///   矩形续滑，否则从上一高亮行的矩形起。
/// - 高亮变了但内容换了（翻页 / 新查询 / 重新弹出）：不续滑，直接画。
fn plan_slide(
    previous: &RenderData,
    next: &RenderData,
    anchor_present: bool,
    running: Option<&Slide>,
    last_rects: &[HighlightRect],
    now: Instant,
) -> SlidePlan {
    if !anchor_present || next.highlight == usize::MAX || next.rows.len() <= 1 {
        return SlidePlan::Clear;
    }
    let content_same = previous.rows == next.rows
        && previous.preedit == next.preedit
        && previous.cursor == next.cursor
        && previous.footer == next.footer
        && previous.notice == next.notice
        && previous.layout == next.layout
        && previous.columns == next.columns;
    // 注意**不比 `tip`**：翻译 Tip 显示的就是高亮候选的译文（壳每帧跟着高亮重算），拿它判断
    // 「内容换了没」会让「挪到有译文的候选」统统被当成内容变化、滑动动画被清掉
    // （真机表现：横排 / 竖排里一部分候选之间有动画、一部分没有）。
    if next.highlight == previous.highlight {
        return if running.is_some() {
            SlidePlan::Keep
        } else {
            SlidePlan::Clear
        };
    }
    if !content_same || previous.highlight == usize::MAX {
        return SlidePlan::Clear;
    }
    let Some(target) = last_rects.get(previous.highlight).copied() else {
        return SlidePlan::Clear;
    };
    let from = match running {
        Some(slide) => visual_rect(slide, target, now),
        None => target,
    };
    SlidePlan::Start(Slide { from, started: now })
}

/// 候选窗相对光标的位置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placement {
    /// 光标下方。
    Below,
    /// 光标上方（竖排自动反向只认这一种）。
    Above,
    /// 上下都放不下，摆在光标左右侧。
    Side,
}

/// 内容左上角：优先贴在光标下方；下方放不下放上方；两边都放不下时先摆到光标左右侧，
/// 最后夹进光标所在显示器的工作区。`gap` 是光标行与候选窗之间的物理像素。
fn place(anchor: RECT, content: (i32, i32), dpi: u32) -> (i32, i32) {
    place_with_side(anchor, content, dpi).0
}

/// 同 [`place`]，并告诉调用方最后落在光标上方、下方还是侧面。
fn place_with_side(anchor: RECT, content: (i32, i32), dpi: u32) -> ((i32, i32), Placement) {
    let work = monitor::work_area_near_rect(anchor);
    place_in_with_side(work, anchor, content, caret_gap(dpi))
}

/// [`place`] 的纯函数部分（工作区给死，便于单测）。
#[cfg(test)]
fn place_in(work: RECT, anchor: RECT, content: (i32, i32), gap: i32) -> (i32, i32) {
    place_in_with_side(work, anchor, content, gap).0
}

fn place_in_with_side(
    work: RECT,
    anchor: RECT,
    content: (i32, i32),
    gap: i32,
) -> ((i32, i32), Placement) {
    let clamp_x = |x: i32| x.clamp(work.left, (work.right - content.0).max(work.left));
    let clamp_y = |y: i32| y.clamp(work.top, (work.bottom - content.1).max(work.top));
    let below = anchor.bottom + gap;
    let above = anchor.top - gap - content.1;
    let below_room = work.bottom - below;
    let above_room = anchor.top - gap - work.top;
    // 下方优先；下方不够再看上方。
    if content.1 <= below_room {
        return ((clamp_x(anchor.left), below), Placement::Below);
    }
    if content.1 <= above_room {
        return ((clamp_x(anchor.left), above), Placement::Above);
    }
    // 上下都放不下：先看能不能摆在光标左右侧 —— 宁可盖住旁边，也别盖住正在输入的那一行。
    let right = anchor.right + gap;
    let left = anchor.left - gap - content.0;
    let centered_y = clamp_y((anchor.top + anchor.bottom - content.1) / 2);
    if right >= work.left && right + content.0 <= work.right {
        return ((right, centered_y), Placement::Side);
    }
    if left >= work.left && left + content.0 <= work.right {
        return ((left, centered_y), Placement::Side);
    }
    // 左右也放不下（窗口比屏幕还大）：选垂直空间更大的一侧，卡片贴着光标放，
    // 另一头允许出屏（被屏幕裁掉），至少不压住正在输入的编辑框。
    let (y, side) = if above_room >= below_room {
        (above, Placement::Above)
    } else {
        (below, Placement::Below)
    };
    ((clamp_x(anchor.left), y), side)
}

/// 分层窗口无需 `WM_PAINT`；滑动动画的重画在 `WM_TIMER` 里做。
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // 焦点被**指定**给名下资产时，自己这块窗整块让开：鼠标穿透到下面的窗口（点选、滚轮都不再是它的）。
    // 焦点在自己身上（缺省，独立窗口创建并显示后总是如此）就照常接鼠标，但四周的阴影留白仍然穿透：
    // 那块像素是透明的，挡住下面应用的点击只会让人觉得「候选窗把那一圈吃了」。
    if msg == WM_NCHITTEST {
        let Some(window) = window_of(hwnd) else {
            return LRESULT(HTCLIENT as isize);
        };
        if !window.focused() {
            return LRESULT(HTTRANSPARENT as isize);
        }
        // lparam 是屏幕坐标（低 16 位 x、高 16 位 y，各有符号）。
        let mut point = POINT {
            x: (lparam.0 & 0xFFFF) as i16 as i32,
            y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
        };
        let _ = unsafe { ScreenToClient(hwnd, &mut point) };
        return LRESULT(if window.hits_content((point.x, point.y)) {
            HTCLIENT as isize
        } else {
            HTTRANSPARENT as isize
        });
    }
    // 窗口换到另一块缩放不同的显示器：按新 DPI 重画，自己管位置（不让系统按建议矩形挪窗）。
    if msg == WM_DPICHANGED {
        if let Some(window) = window_of(hwnd) {
            window.on_dpi_changed((wparam.0 & 0xFFFF) as u32);
        }
        return LRESULT(0);
    }
    // 换屏 / 改分辨率 / 任务栏挪了：重取光标所在显示器与 DPI 再摆一遍。
    if msg == WM_DISPLAYCHANGE || (msg == WM_SETTINGCHANGE && wparam.0 as u32 == SPI_SETWORKAREA.0)
    {
        if let Some(window) = window_of(hwnd) {
            window.on_display_change();
        }
        return LRESULT(0);
    }
    if msg == WM_TIMER && wparam.0 == SLIDE_TIMER_ID {
        if let Some(window) = window_of(hwnd) {
            window.on_slide_timer();
        }
        return LRESULT(0);
    }
    // 滚轮：不带修饰键翻页、按着 Ctrl 缩放（见 `on_mouse_wheel`）。位置用不上，只取方向。
    if msg == WM_MOUSEWHEEL {
        if let Some(window) = window_of(hwnd) {
            window.on_mouse_wheel((wparam.0 >> 16) as i16);
        }
        return LRESULT(0);
    }
    // 点候选窗不抢应用焦点（与状态条一样）：焦点留在应用里，鼠标点选才能接着往那儿上屏。
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    // 右键：按下那一下做翻译动作（等于 `Ctrl + 反引号`）；抬起与随之而来的 `WM_CONTEXTMENU` 一并吃掉，
    // 不弹任何菜单。中键：按下那一下发音（等于 `Shift + 反引号`）。左键、移动、移出照旧。
    if msg == WM_MOUSEMOVE
        || msg == WM_LBUTTONDOWN
        || msg == WM_RBUTTONDOWN
        || msg == WM_MBUTTONDOWN
        || msg == WM_RBUTTONUP
        || msg == WM_CONTEXTMENU
        || msg == WM_MOUSELEAVE
    {
        if let Some(window) = window_of(hwnd) {
            // lparam 低 16 位是 x、高 16 位是 y（客户区坐标，各有符号）
            let client = (
                (lparam.0 & 0xFFFF) as i16 as i32,
                ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            );
            if msg == WM_MOUSEMOVE {
                window.track_mouse_leave();
                window.on_mouse_move(client);
            } else if msg == WM_LBUTTONDOWN {
                window.on_mouse_down(client);
            } else if msg == WM_RBUTTONDOWN {
                window.on_mouse_right_down(client);
            } else if msg == WM_MBUTTONDOWN {
                window.on_mouse_middle_down();
            } else if msg == WM_MOUSELEAVE {
                window.on_mouse_leave();
            }
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use cloud_ui_render::{HighlightRect, HitRect, HitShape, Region, Row, TipSegment, Tone};
    use cloudime_platform::LayoutMode;
    use windows::Win32::Foundation::RECT;

    use super::{
        CARET_GAP, HIGHLIGHT_SLIDE_MS, Placement, RenderData, Slide, SlidePlan, TRANSITION_MS,
        TransitionKind, ZOOM_MAX_STEP, ZOOM_MIN_STEP, caret_gap, content_hit,
        content_resize_transition, ease_in_exponential, ease_out_cubic, ease_out_logarithmic,
        eased_progress, eased_transition_progress, next_zoom_step, place_in, place_in_with_side,
        plan_slide, region_index, transition_plan, transition_size, visual_rect, zoom_factor,
    };

    fn rect(top: f32) -> HighlightRect {
        HighlightRect::new(0.0, top, 100.0, top + 20.0)
    }

    /// 三行候选、高亮在第 `highlight` 行的内容。
    fn data(highlight: usize) -> RenderData {
        let mut data = RenderData::empty();
        data.rows = vec![
            Row::plain(0, "甲"),
            Row::plain(1, "乙"),
            Row::plain(2, "丙"),
        ];
        data.highlight = highlight;
        data.layout = LayoutMode::Vertical;
        data
    }

    fn slide(from: HighlightRect, started: Instant) -> Slide {
        Slide { from, started }
    }

    #[test]
    fn candidate_regions_map_back_to_row_indexes() {
        let regions = vec![
            Region::new(
                "candidate_0".to_owned(),
                HitShape::Rect(HitRect::new(0.0, 0.0, 100.0, 20.0)),
                false,
            ),
            Region::new(
                "candidate_1".to_owned(),
                HitShape::Rect(HitRect::new(0.0, 20.0, 100.0, 20.0)),
                false,
            ),
            Region::new(
                "not-a-candidate".to_owned(),
                HitShape::Rect(HitRect::new(0.0, 40.0, 100.0, 20.0)),
                false,
            ),
        ];
        assert_eq!(region_index(&regions, 50.0, 10.0), Some(0));
        assert_eq!(region_index(&regions, 50.0, 30.0), Some(1));
        assert_eq!(region_index(&regions, 50.0, 50.0), None);
        assert_eq!(region_index(&regions, 150.0, 10.0), None);
    }

    /// 高亮没变的新帧（重排、只挪窗口）不能打断正在跑的动画。
    #[test]
    fn highlight_unchanged_keeps_a_running_slide() {
        let prev = data(1);
        let mut next = data(1);
        next.rows = vec![
            Row::plain(0, "乙"),
            Row::plain(1, "甲"),
            Row::plain(2, "丙"),
        ];
        let running = slide(rect(0.0), Instant::now());
        let rects = [rect(0.0), rect(20.0), rect(40.0)];
        let plan = plan_slide(&prev, &next, true, Some(&running), &rects, Instant::now());
        assert!(matches!(plan, SlidePlan::Keep));
    }

    /// 只移动高亮、且没有在跑的动画：从上一高亮行的矩形起滑。
    #[test]
    fn moving_highlight_starts_from_the_previous_row_rect() {
        let prev = data(0);
        let next = data(1);
        let rects = [rect(0.0), rect(20.0), rect(40.0)];
        let now = Instant::now();
        match plan_slide(&prev, &next, true, None, &rects, now) {
            SlidePlan::Start(start) => {
                assert_eq!(start.from, rects[0]);
                assert_eq!(start.started, now);
            }
            _ => panic!("应起新滑动"),
        }
    }

    /// 连按：上一段 0 → 1 才跑一半，改按到 2 时起点应是当前视觉矩形，而不是第 0 行。
    #[test]
    fn continues_from_the_current_visual_position() {
        let prev = data(1);
        let next = data(2);
        let rects = [rect(0.0), rect(20.0), rect(40.0)];
        let now = Instant::now();
        let running = slide(
            rect(0.0),
            now - Duration::from_millis(HIGHLIGHT_SLIDE_MS / 2),
        );
        let SlidePlan::Start(start) = plan_slide(&prev, &next, true, Some(&running), &rects, now)
        else {
            panic!("应起新滑动");
        };
        assert!(start.from.top > rects[0].top && start.from.top < rects[1].top);
    }

    /// 翻页 / 新查询：内容换了，即使高亮也变了也不续滑。
    #[test]
    fn content_change_does_not_continue_the_slide() {
        let prev = data(0);
        let mut next = data(1);
        next.footer = Some("1/2".to_owned());
        let rects = [rect(0.0), rect(20.0), rect(40.0)];
        let plan = plan_slide(&prev, &next, true, None, &rects, Instant::now());
        assert!(matches!(plan, SlidePlan::Clear));
    }

    /// **Tip 不算内容变化**：翻译 Tip 跟着高亮走（壳每帧按高亮候选重算），拿它判断「内容换了没」
    /// 会让「挪到有译文的候选」统统丢掉滑动动画——真机就是「一部分候选之间有动画、一部分没有」。
    #[test]
    fn a_tip_that_follows_the_highlight_does_not_clear_the_slide() {
        let mut prev = data(0);
        prev.tip = vec![TipSegment::new("n. hello", Tone::TranslateFresh, false)];
        let next = data(1); // 高亮挪到第二行，Tip 没了
        let rects = [rect(0.0), rect(20.0), rect(40.0)];
        let plan = plan_slide(&prev, &next, true, None, &rects, Instant::now());
        assert!(matches!(plan, SlidePlan::Start(_)), "Tip 变了不该清掉滑动");
    }

    /// 窗口没显示、或只有一行候选：清掉动画。
    #[test]
    fn hidden_or_single_row_clears() {
        let prev = data(0);
        let next = data(1);
        let rects = [rect(0.0), rect(20.0)];
        assert!(matches!(
            plan_slide(&prev, &next, false, None, &rects, Instant::now()),
            SlidePlan::Clear
        ));
        let mut single = data(0);
        single.rows = vec![Row::plain(0, "甲")];
        assert!(matches!(
            plan_slide(&prev, &single, true, None, &rects, Instant::now()),
            SlidePlan::Clear
        ));
    }

    #[test]
    fn progress_is_zero_at_start_and_finishes_on_time() {
        assert_eq!(
            eased_progress(Duration::ZERO, HIGHLIGHT_SLIDE_MS),
            Some(0.0)
        );
        assert_eq!(
            eased_progress(
                Duration::from_millis(HIGHLIGHT_SLIDE_MS),
                HIGHLIGHT_SLIDE_MS
            ),
            None
        );
    }

    /// 展开 / 收起两个方向都起过渡，起点取上一帧真正贴出去的尺寸；起手还要求窗口已显示。
    /// 它和 `SlidePlan` 各走各的——Tab 那一下 `plan_slide` 判的是 `Clear`（内容换了不续滑）。
    #[test]
    fn both_directions_start_a_transition() {
        let mut collapsed = data(0);
        collapsed.columns = 0;
        let mut expanded = data(0);
        expanded.columns = 5;
        expanded.mode.expanded = true;
        let rects = [rect(0.0), rect(20.0), rect(40.0)];
        let now = Instant::now();

        // 收起 → 展开：滑动清掉，但过渡要从上一帧的尺寸起（曾经因为在 `Clear` 里顺手清掉过渡而完全没动画）
        assert!(matches!(
            plan_slide(&collapsed, &expanded, true, None, &rects, now),
            SlidePlan::Clear
        ));
        assert_eq!(
            transition_plan(&collapsed, &expanded, true, (320, 240)),
            Some((TransitionKind::Expand, (320, 240)))
        );
        // 展开 → 收起：同样起过渡，起点是展开态那一帧的尺寸
        assert_eq!(
            transition_plan(&expanded, &collapsed, true, (980, 260)),
            Some((TransitionKind::Collapse, (980, 260)))
        );
        // 没在显示、或还不知道上一帧尺寸：不起过渡
        assert_eq!(
            transition_plan(&collapsed, &expanded, false, (320, 240)),
            None
        );
        assert_eq!(transition_plan(&collapsed, &expanded, true, (0, 0)), None);
        // `columns` 没变（翻页、高亮移动、编辑拼音）：不起过渡
        assert_eq!(
            transition_plan(&collapsed, &collapsed, true, (320, 240)),
            None
        );
        assert_eq!(
            transition_plan(&expanded, &expanded, true, (980, 260)),
            None
        );
    }

    /// 其他展示模式切换（多释义翻译选择 / 以词定字 / 高级计算 / 藏页码）也走同一套过渡。
    #[test]
    fn mode_switches_start_the_same_transition() {
        let base = data(0);
        for (name, edit) in [
            (
                "多释义选择",
                (|d: &mut RenderData| d.mode.choices = true) as fn(&mut RenderData),
            ),
            ("以词定字", |d: &mut RenderData| {
                d.mode.mode_label = true
            }),
            ("高级计算", |d: &mut RenderData| {
                d.mode.hide_index = true
            }),
            ("隐藏页码", |d: &mut RenderData| d.mode.hide_page = true),
        ] {
            let mut next = data(0);
            edit(&mut next);
            assert_eq!(
                transition_plan(&base, &next, true, (320, 240)),
                Some((TransitionKind::Switch, (320, 240))),
                "{name} 应起模式过渡"
            );
            assert_eq!(
                transition_plan(&next, &base, true, (320, 240)).map(|p| p.0),
                Some(TransitionKind::Switch)
            );
        }
        // 同一模式内部换内容（翻页、高亮移动、编辑拼音）：不起过渡
        let mut changed = data(0);
        changed.footer = Some("1/2".to_owned());
        assert_eq!(transition_plan(&base, &changed, true, (320, 240)), None);
    }

    /// 同一模式内候选项内容 / 数量变化引起尺寸变化时也走过渡；同尺寸、首帧、DPI 变化不走；
    /// 横排等整句模型结果时暂缓。
    #[test]
    fn content_size_changes_start_a_resize_transition() {
        assert_eq!(
            content_resize_transition(true, true, (320, 240), (380, 300), false),
            Some((320, 240))
        );
        assert_eq!(
            content_resize_transition(true, true, (380, 300), (320, 240), false),
            Some((380, 300))
        );
        // 横排等整句模型 / 异步重排时：先不触发
        assert_eq!(
            content_resize_transition(true, true, (320, 240), (380, 300), true),
            None
        );
        // 尺寸没变：只是内容换了，不起过渡
        assert_eq!(
            content_resize_transition(true, true, (320, 240), (320, 240), false),
            None
        );
        // 没有上一帧、DPI / 缩放变了：不起过渡
        assert_eq!(
            content_resize_transition(false, true, (320, 240), (380, 300), false),
            None
        );
        assert_eq!(
            content_resize_transition(true, false, (320, 240), (380, 300), false),
            None
        );
        assert_eq!(
            content_resize_transition(true, true, (0, 0), (380, 300), false),
            None
        );
    }

    /// 模式过渡只插值窗口尺寸（不改透明度）；进度到 1 就是终点。
    #[test]
    fn transition_frames_grow_the_box_without_fading() {
        let (from, to) = ((300, 100), (900, 200));
        assert_eq!(transition_size(from, to, 0.0), (300, 100));
        assert_eq!(transition_size(from, to, 0.5), (600, 150));
        assert_eq!(transition_size(from, to, 1.0), (900, 200));
        assert_eq!(transition_size(to, from, 0.5), (600, 150));
        // 过渡时长与高亮滑动分开
        assert_eq!(TRANSITION_MS, 320);
    }

    /// 展开按时间指数（慢→快），收起按时间对数（快→慢，且与展开互为反函数）；
    /// 其他模式切换沿用 cubic ease-out。
    #[test]
    fn expand_and_collapse_use_opposite_easing() {
        assert_eq!(ease_in_exponential(0.0), 0.0);
        assert_eq!(ease_in_exponential(1.0), 1.0);
        assert_eq!(ease_out_logarithmic(0.0), 0.0);
        assert_eq!(ease_out_logarithmic(1.0), 1.0);
        assert!(ease_in_exponential(0.5) < 0.5);
        assert!(ease_out_logarithmic(0.5) > 0.5);
        assert!((ease_out_logarithmic(ease_in_exponential(0.37)) - 0.37).abs() < 1e-6);
        let half = Duration::from_millis(TRANSITION_MS / 2);
        assert_eq!(
            eased_transition_progress(half, TransitionKind::Expand),
            Some(ease_in_exponential(0.5))
        );
        assert_eq!(
            eased_transition_progress(half, TransitionKind::Collapse),
            Some(ease_out_logarithmic(0.5))
        );
        assert_eq!(
            eased_transition_progress(half, TransitionKind::Switch),
            Some(ease_out_cubic(0.5))
        );
        assert_eq!(
            eased_transition_progress(Duration::from_millis(320), TransitionKind::Expand),
            None
        );
    }

    #[test]
    fn visual_rect_is_the_target_once_finished() {
        let target = rect(40.0);
        let running = slide(
            rect(0.0),
            Instant::now() - Duration::from_millis(HIGHLIGHT_SLIDE_MS + 1),
        );
        assert_eq!(visual_rect(&running, target, Instant::now()), target);
    }

    /// Ctrl + 滚轮的缩放：级数按 1.2 的整数次幂算，所以上去再下来能精确回到 100%，到头就停。
    #[test]
    fn zoom_steps_are_powers_of_the_ratio_and_stop_at_the_limits() {
        assert_eq!(zoom_factor(0), 1.0);
        assert!((zoom_factor(1) - 1.2).abs() < 1e-6);
        assert!((zoom_factor(2) - 1.44).abs() < 1e-6);
        assert!((zoom_factor(-1) - 1.0 / 1.2).abs() < 1e-6);
        assert!(zoom_factor(ZOOM_MAX_STEP) > 2.9);
        assert!(zoom_factor(ZOOM_MIN_STEP) < 0.59);
        // 上下限之外再滚也不动
        assert_eq!(next_zoom_step(ZOOM_MAX_STEP, 120), ZOOM_MAX_STEP);
        assert_eq!(next_zoom_step(ZOOM_MIN_STEP, -120), ZOOM_MIN_STEP);
        // 放大再缩回来：级数回到恰好 0 = 100%
        assert_eq!(next_zoom_step(next_zoom_step(0, 120), -120), 0);
        assert_eq!(
            zoom_factor(next_zoom_step(next_zoom_step(0, 120), -120)),
            1.0
        );
    }

    fn screen_area(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    fn caret_box(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        screen_area(left, top, right, bottom)
    }

    /// 下方放得下就贴在下方，左边缘跟光标左边缘对齐。
    #[test]
    fn places_below_the_caret_when_it_fits() {
        let work = screen_area(0, 0, 1920, 1040);
        let anchor = caret_box(300, 400, 302, 420);
        assert_eq!(place_in(work, anchor, (600, 300), 2), (300, 422));
        assert_eq!(
            place_in_with_side(work, anchor, (600, 300), 2).1,
            Placement::Below
        );
    }

    /// 下方放不下就翻到上方，底部与光标行留出间隙。
    #[test]
    fn flips_above_when_below_does_not_fit() {
        let work = screen_area(0, 0, 1920, 1040);
        let anchor = caret_box(300, 800, 302, 820);
        assert_eq!(place_in(work, anchor, (600, 300), 2), (300, 498));
        assert_eq!(
            place_in_with_side(work, anchor, (600, 300), 2).1,
            Placement::Above
        );
    }

    /// 上下都放不下（候选窗比光标两侧的空间都高）：先摆到光标右侧，避开正在输入的那一行。
    #[test]
    fn both_sides_too_small_places_beside_the_caret() {
        let work = screen_area(0, 0, 1920, 1040);
        // 右边放得下：左边缘贴光标右侧，垂直居中
        let anchor = caret_box(300, 400, 302, 420);
        assert_eq!(place_in(work, anchor, (600, 700), 2), (304, 60));
        // 靠右边缘：右边放不下，改摆左侧
        let anchor = caret_box(1800, 400, 1802, 420);
        assert_eq!(place_in(work, anchor, (600, 700), 2), (1198, 60));
    }

    /// 左右也放不下（窗口比工作区还宽）：选垂直空间更大的一侧，并允许出屏。
    #[test]
    fn no_room_on_any_side_uses_the_larger_vertical_side() {
        let work = screen_area(0, 0, 300, 200);
        let anchor = caret_box(100, 100, 102, 120);
        // 上方空间更大：底边贴住光标上方，顶部出屏；x 仍夹在工作区内。
        assert_eq!(place_in(work, anchor, (600, 400), 2), (0, -302));
    }

    /// 候选窗比"光标上方"还高、左右也放不下时，底边仍贴住光标上方，顶部出屏也不压编辑框。
    #[test]
    fn tall_candidate_keeps_the_caret_line_visible() {
        let work = screen_area(0, 0, 1920, 1440);
        let anchor = caret_box(10, 1200, 12, 1220);
        let (x, y) = place_in(work, anchor, (1910, 1300), 2);
        assert_eq!(x, 10);
        assert_eq!(y + 1300, 1198, "底边在光标上方 2px");
        assert!(y < work.top, "顶部出屏");
    }

    /// 右侧放不下时向左夹，但不越过工作区左边界；负坐标的显示器同样成立。
    #[test]
    fn clamps_inside_the_work_area_including_negative_origins() {
        let work = screen_area(0, 0, 1920, 1040);
        assert_eq!(
            place_in(work, caret_box(1800, 100, 1802, 120), (400, 100), 2).0,
            1520
        );

        let left_monitor = screen_area(-1920, 0, 0, 1040);
        assert_eq!(
            place_in(left_monitor, caret_box(-50, 100, -48, 120), (400, 100), 2).0,
            -400
        );
        assert_eq!(
            place_in(
                left_monitor,
                caret_box(-1900, 100, -1898, 120),
                (400, 100),
                2
            )
            .0,
            -1900
        );
    }

    /// 窗口比工作区还宽 / 高时，底边贴住光标上方，顶部出屏，不盖住编辑框。
    #[test]
    fn oversized_content_keeps_the_caret_line_visible() {
        let work = screen_area(0, 0, 300, 200);
        assert_eq!(
            place_in(work, caret_box(100, 100, 102, 120), (600, 400), 2),
            (0, -302)
        );
    }

    /// 间隙按 DPI 折成物理像素；100% 时仍是 2 像素。
    #[test]
    fn caret_gap_follows_the_render_scale() {
        assert_eq!(CARET_GAP, 2);
        assert_eq!(caret_gap(96), 2);
        assert_eq!(caret_gap(120), 3);
        assert_eq!(caret_gap(192), 4);
        assert_eq!(caret_gap(288), 6);
    }

    /// 四周阴影不接鼠标（点击穿透），内容区与「还没画出内容」照常接。
    #[test]
    fn the_shadow_margin_is_click_through() {
        let margin = (12, 10);
        let content = (200, 100);
        assert!(content_hit(margin, content, (12, 10)), "内容左上角");
        assert!(content_hit(margin, content, (211, 109)), "内容右下角内侧");
        assert!(!content_hit(margin, content, (11, 60)), "左阴影");
        assert!(!content_hit(margin, content, (100, 9)), "上阴影");
        assert!(!content_hit(margin, content, (212, 60)), "右阴影");
        assert!(!content_hit(margin, content, (100, 110)), "下阴影");
        // 还没画出内容：整窗接收，避免刚弹出时鼠标穿透
        assert!(content_hit(margin, (0, 0), (0, 0)));
    }
}
