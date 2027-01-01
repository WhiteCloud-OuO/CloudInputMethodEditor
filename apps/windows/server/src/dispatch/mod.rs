//! 协议分派：把 DLL 发来的 [`ClientMessage`] 交给 Engine，产出回给 DLL 的 [`ServerMessage`]。
//! 消息分派在 [`message`]，会话在 [`session`]，组句展示状态在 [`composed`]，按键在 [`key`]，
//! 候选窗口输出在 [`candidates`]，状态条在 [`status`]，配置热加载在 [`reload`]，本地整句模型在 [`rescore`]。

mod candidates;
mod clipboard;
mod composed;
mod config;
mod document;
mod foreground;
mod i_mode;
mod key;
pub(crate) mod keyboard;
mod menu_shortcut;
mod message;
mod reload;
mod rescore;
mod script;
mod script_auto;
mod script_host;
mod script_pool;
mod script_worker;
mod session;
mod status;
mod system_hotkey;
mod translate;
mod u_mode;
mod word_locate;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloudime_core::{ChoiceTier, Engine};
use cloudime_platform::input_schemes::KeyMapReference;
use cloudime_platform::protocol::{
    ClientMessage, Frame, IndicatorState, InputMode, InputSettings, ScreenRect, ServerMessage,
    SessionId,
};
use cloudime_platform::{LocalModelMode, SwitchKeys};

use crate::ui::MeasureService;
use document::Document;
use key::smart_symbol::Pending as SmartSpacePending;

pub use self::candidates::{
    CandidateEvent, CandidateSink, NoopSink, RenderSettings, UModeHelp, VModeScheme,
};
use self::composed::Composed;
pub use self::config::RouterConfig;
use self::reload::ConfigReload;
pub use self::reload::DataDirs;
use self::rescore::{ModelLoader, RescoreState};
pub use self::rescore::{find_model, find_zhiyi};
pub use self::script::{NoopScriptWindowSink, ScriptWindowSink};
use self::script_auto::AutoScriptManager;
use self::script_host::MainScriptHost;
use self::script_pool::ScriptPool;
use self::script_worker::{
    ScriptCandidatesSnapshot, ScriptRuntimeShared, ScriptWorkerOutput, ScriptWorkerPool,
};
use self::session::SessionInfo;
pub use self::status::{NoopStatusSink, StatusEvent, StatusItems, StatusSink, StatusView};
pub use self::system_hotkey::{NoopSystemHotkeySink, SystemHotkeySink};
use self::translate::Translate;
use self::u_mode::UMode;
use self::word_locate::WordLocate;

/// 学习数据落盘间隔；Server 没有定时器，借消息节拍看时间。
const LEARNING_FLUSH_INTERVAL: Duration = Duration::from_secs(60);

/// 同一时刻只有一个应用有键盘焦点，所以一个 Engine 持当前组句；焦点切到别的会话时先清掉上一个的残留。
pub struct Router {
    /// 输入内核，进程内唯一。
    engine: Engine,

    /// 每页候选数 / 排布 / 外观 / 翻页键等。
    config: RouterConfig,

    /// 活跃会话及各自的宿主应用。
    sessions: HashMap<SessionId, SessionInfo>,

    /// 当前持有组句的会话。
    focused: Option<SessionId>,

    /// 当前组句的展示状态；没在组句时为 `None`。
    composed: Option<Composed>,

    /// u 模式状态；`Some` 时候选窗口固定显示六类符号，旁边挂符号输入窗口。
    u_mode: Option<UMode>,

    /// 以词定字模式（Ctrl + 主键盘 `/`）：`Some` 时候选窗口显示拆出来的单字，
    /// 原拼音组句保留在 Engine 里，直到退出模式或 Esc。
    word_locate: Option<WordLocate>,

    /// 键位映射参考当前是不是被 u / i / v 面板临时收起（退出面板后恢复用户配置）。
    key_map_suppressed: bool,

    /// i 模式状态：缓冲区以 `i` 开头时，候选窗口列脚本 / 只匹配英文单词。
    i_mode: bool,

    /// 屏幕提示（脚本可以写；双键拼音辅助码筛空候选时 Server 也写一行），随下一帧下发、下一次按键清。
    notice: Option<String>,

    /// 聚焦会话最近送来的光标前文（应用里已经输入、不在候选窗口里的那段文本）；组句结束就清。
    /// 给脚本看：`cloudime.context`；主运行时和后台 worker 共用同一份。
    surrounding: Arc<Mutex<String>>,

    /// 当前聚焦输入框的 TSF 上下文标识（`ClientMessage::Surrounding.context`）：变了就清本输入框历史。
    input_box: Option<u64>,

    /// 候选文本 → Core 的排名权重（`Query::weights`）：给脚本看 Core 的排序依据（`candidates` 载荷里的
    /// `weight`）。按文本存，所以脚本重排 / 改显示都不影响它。
    candidate_weights: HashMap<String, f64>,

    /// 当前高亮候选在布局里的下标（跨页）。
    highlight: usize,

    /// 展开「更多候选项」没有（组句里的 Tab 切）。只活在一次组句里：组句一结束就回 `false`。
    show_more: bool,

    /// 鼠标正指着哪一格候选（帧里的页内下标）。它指着的那一格又正好是高亮时，
    /// 再编辑拼音不把高亮拉回页首（理由见 [`Router::recompose`]）。鼠标移出候选窗就清掉。
    hover_cell: Option<usize>,

    /// 这轮查询里动过高亮：动过就不再拿重排结果换掉候选。
    navigated: bool,

    /// 上次把学习数据落盘的时间。
    last_flush: Instant,

    /// 配置热加载状态；`None` 表示不热加载。
    reload: Option<ConfigReload>,

    /// 候选窗口输出端；Windows 上由 [`crate::ui`] 注入。
    candidates: Box<dyn CandidateSink>,

    /// 悬浮状态条输出端；Windows 上由 [`crate::ui`] 注入。
    status: Box<dyn StatusSink>,

    /// 系统级热键输出端（脚本清单 `system_hotkey = true`）；Windows 上由 [`crate::ui`] 注入。
    system_hotkeys: Box<dyn SystemHotkeySink>,

    /// 上一次发给 UI 线程的系统级热键列表（没变就不重复发）。
    sent_system_hotkeys: Option<Vec<(u8, u32)>>,

    /// 脚本窗口输出端（`cloudime.window.*`）；Windows 上由 [`crate::ui`] 注入，测试里是空实现。
    /// 后台 worker 的同步对话框也共用这一份（跨线程，所以是 `Arc<Mutex<…>>`）。
    script_windows: Arc<Mutex<Box<dyn ScriptWindowSink>>>,

    /// 脚本窗口输出端装好了没有：`startup` 早于 `set_script_window_sink`，那会儿产出的窗口操作
    /// 先攒在 [`Self::pending_script_windows`] 里，装好再补发。
    script_windows_ready: bool,

    /// 输出端装好之前攒下的窗口操作。
    pending_script_windows: Vec<cloudime_script::WindowRequest>,

    /// 输出端装好之前发生的脚本运行期异常（`startup` 早于 `set_script_window_sink`）。
    pending_script_failures: Vec<cloudime_script::ScriptFailure>,

    /// 现在拿着**键盘焦点**的脚本窗口（`id` + 名字）：`key` 载荷据此带上 `window` / `window_id`。
    /// 由 UI 线程的 `focus` / `blur` 事件维护（点窗口、`win:focus()`、收起 / 关掉）。
    focused_script_window: Option<(cloudime_script::WindowId, String)>,

    /// 主脚本线程异步回传的光标位置请求：等下一次按键带 `want_caret`。
    main_caret_wanted: bool,

    /// 后台 worker 调过 `cloudime.caret()`：等下一次按键的 `KeyResult` 请 DLL 量一次光标位置。
    background_caret_wanted: bool,

    /// 等这次 `caret` 回信的后台实例（只派给请求过位置的实例）。
    background_caret_waiters: std::collections::HashSet<cloudime_script::ScriptInstanceId>,

    /// 主脚本线程 / 后台副本窗口聚焦时同步等按键回信的超时（测试里会缩短）。
    script_sync_timeout: Duration,

    /// 上一次给 `focus_app` 脚本派发时的前台程序：只有应用真的变了才派 `focus`（同一程序里换输入框不算）。
    last_script_focus_app: Option<String>,

    /// 全局输入法状态（中文 / 英文 / 禁用），所有应用共用。DLL 切了报来，激活 / 获焦 / 轮询时取走。
    mode: InputMode,

    /// 当前输入法是不是云朵输入法：有 DLL 来取模式就是，切成别的输入法时收起。状态条只在这时显示；
    /// 应用退出不影响它，状态条是桌面常驻的。
    ime_active: bool,

    /// 前台会话最近报来的「焦点在可输入文本区域里」（DLL 每拍 `SyncMode` 带上）：状态切换提示据此决定弹不弹。
    in_text_input: bool,

    /// 前台会话最近报来的 Caps Lock 亮灭（Caps 的按键不经过 Server，只能由 DLL 带上来）。
    caps: bool,

    /// 上次观察到的状态切换提示状态：任一状态（中 / 英、Caps、全 / 半角、简 / 繁、中 / 西文标点）变了才弹。
    /// `None` 表示还没观察过（Server 刚起来不该冒一个提示）。
    last_tip: Option<self::status::TipState>,

    /// 最近一次拿到的光标矩形；组句结束后仍留着，状态切换提示贴它附近。
    last_caret: Option<ScreenRect>,

    /// 聚焦会话最近报来的光标矩形；云联想异步到达时按它原地重摆候选窗口。
    last_rect: Option<ScreenRect>,

    /// 上次真正显示的帧、位置与「整句模型等待中」标记：都没变就不重画（组字期间的空转 Poll 很多）。
    last_shown: Option<(Frame, Vec<Option<char>>, ScreenRect, bool)>,

    /// 上一键之后 DLL 有没有补报过插入点（`PositionCandidates`）。每键都报的宿主，
    /// 候选窗等那一拍再画即可，不必先用上一键的矩形画一遍（多一次整窗重绘、窗口还会先错位再跳回来）。
    caret_reported: bool,

    /// 基本本地模型（`.qjm` 或三件套目录）；没有模型文件为 `None`。
    model_path: Option<PathBuf>,

    /// 知意模型目录与 ONNX Runtime；没有为 `None`。
    zhiyi_model: Option<(PathBuf, PathBuf)>,

    /// 知意模型的 ONNX Runtime 线程数（`[candidate] zhiyi_threads`）。
    zhiyi_threads: usize,

    /// 进行中的模型加载；加载完接到 Engine 上就清掉。
    model_loader: Option<ModelLoader>,

    /// `[candidate] local_model`；变了才重载 / 卸载。
    applied_model: LocalModelMode,

    /// 当前应用的知意档位：换档只改 Core 的参数，不重载模型。
    applied_tier: ChoiceTier,

    /// 实际生效的档位：请求的档位缺模型 / 加载失败时可能降到更低一档。
    effective_model: LocalModelMode,

    /// 混合档的含章模型：先不加载，等输入变长再在后台装（省内存）。
    lazy_sentence: Option<PathBuf>,

    /// 含章 / 知意是否已经接上 Engine。
    sentence_ready: bool,
    choice_ready: bool,

    /// 重排的防抖 / 轮询进行态。
    rescore: RescoreState,

    /// 整句候选在等停键（`sentence_delay_ms`）：记下最后一次缓冲变化的时间。
    sentence_since: Option<Instant>,

    /// 本次按键要不要额外挪光标（成对补全把光标停到括号中间 / 跳过右半边），随 `KeyResult` 下发。
    caret_shift: i16,

    /// 本次按键上屏前要先删掉光标前几个字符（符号映射的两键规则），随 `KeyResult` 下发。
    delete_before: u16,

    /// 本键处理完要删掉光标后的字符数（U 模式 Delete）。
    delete_after: u16,

    /// 上一键成对补全补上的右半边（用户敲的那个键）；紧接着又敲它一下就是「跳过」。
    pending_close: Option<char>,

    /// 光标前一个字符（智能符号用）：DLL 送来的前文，或本进程刚上屏的文本。
    smart_before: Option<char>,

    /// 光标前的本地前文（智能符号按**整句**匹配用户规则用）：DLL 送来的前文 + 本进程刚上屏的文本，
    /// 只留最后 [`key::smart_symbol::SMART_TEXT_CHARS`] 个字。
    smart_text: String,

    /// 智能符号的用户规则（`intelligent-symbol.json`）：双击空格时先按它匹配整句。
    smart_symbols: key::smart_symbol::Rules,

    /// 刚上屏文本对应的「光标前一个字符」：DLL 前文若对不上，说明它是上屏**之前**读的，先忽略一次。
    smart_guard: Option<char>,

    /// 上一次空格是智能符号的第一击；紧接着再按空格就换成双击规则。
    smart_space: Option<SmartSpacePending>,

    /// 这一次空格按下的时间：松开时按按住时长决定出符号还是出空格本身。
    smart_space_down: Option<Instant>,

    /// 任务栏菜单点了「重启输入法服务」：`serve_pipe` 回完这条消息就退出，让新起的实例接管。
    restart_pending: bool,

    /// 鼠标点了候选窗、这个会话的 DLL 还没取走的要上屏文本；下一次 `Poll` 用
    /// `ServerMessage::Update::commit` 带回去（见 [`candidates::CandidateEvent`]）。
    pending_commit: Option<String>,

    /// 本地词典与翻译 Tip（候选窗底部那一行左侧）。
    translate: Translate,

    /// 用户脚本主运行时：Lua `Runtime` 在独立脚本线程上，这里只持有事件通道与静态元数据。
    scripts: MainScriptHost,

    /// 自动触发脚本的常驻后台实例（时间段 / 候选拼音 / 焦点程序 / 单键）：各自独立 Lua 状态，
    /// 跑在后台脚本池的常驻线程上，主运行时不再加载它们。
    auto_scripts: AutoScriptManager,

    /// i 模式 Shift+数字起的后台脚本 worker 把结果送回工人线程。
    background_sender: Sender<ScriptWorkerOutput>,
    background_scripts: Receiver<ScriptWorkerOutput>,

    /// 脚本 `cloudime.get_curr_config()` 读的那份配置快照：建 Router 时与每次热加载后刷新
    /// （[`Router::set_script_config`]）。主运行时和后台 worker 共用同一份。
    script_config: Arc<Mutex<cloudime_platform::Config>>,

    /// 当前生效的主题名（`script_theme` 优先，否则 `curr_theme`）：`cloudime.get_theme()` 现读用。
    script_theme_name: Arc<Mutex<String>>,

    /// 脚本 `cloudime.foreground_app()` 读的「当前前台应用」快照：焦点一变就 [`Router::sync_focused_app`] 刷新。
    focused_app_snapshot: Arc<Mutex<Option<String>>>,

    /// 候选窗最近画出来的尺寸快照（点）：后台 worker 的 `cloudime.candidate.width()` 读它。
    script_viewport_snapshot: Arc<Mutex<Option<(f32, f32)>>>,

    /// 候选窗当前是否实际可见的快照：`cloudime.candidate.is_showing()` 读它。
    script_candidate_showing_snapshot: Arc<AtomicBool>,

    /// 当前这一屏候选的快照：主脚本线程 / 后台 worker 的异步回调第二参数读它。
    script_candidates_snapshot: Arc<Mutex<ScriptCandidatesSnapshot>>,

    /// 当前候选快照是否脏了（`composed` 布局 / 权重 / 组句状态变过）：只有脏了才重新复制一屏，
    /// 避免每次 tick 与事件派发都克隆一遍候选。
    script_candidates_dirty: bool,

    /// 当前渲染设置快照：后台 worker 自己的量尺据此建字体。
    script_render_settings: Arc<Mutex<RenderSettings>>,

    /// 在线翻译（`Ctrl+T`）：候选窗底部单独一行的译文 / 等待 / 失败。
    online: translate::online::Online,

    /// 脚本写的候选窗「额外内容」区（云输入候选等）：每次重算候选先清，脚本在
    /// `candidates` 事件或异步回调里重写；组句结束也清。
    extra: Vec<script::ExtraLine>,

    /// 脚本在**候选窗开着时**要换的主题（`apply_theme` / 动作表 `theme`）：先挂起，等候选窗关掉
    /// 再补上（`script::flush_pending_theme`）—— 免得正在看候选的人被整屏重画打断。
    pending_theme: Option<script::ThemeCommand>,

    /// 本进程启动时配置里的主题（`[theme] curr_theme`）：脚本 `apply_theme(false)` 回退到它。
    theme_at_startup: String,

    /// 主运行时与后台 worker 共享的量尺服务（`cloudime.ui.measure`）：唯一的字体 / 渲染器
    /// 放在服务线程上懒加载，字体设置变了自动重建。
    measure: MeasureService,

    /// 输入框文本快照（脚本的 `cloudime.text.*`）：DLL 每段组句起始送一份，见 [`document`](self)。
    document: Document,

    /// 主运行时与后台 worker 共享的 MCP 代理服务；没配置 `mcp.toml` 时是 `None`。
    mcp: Option<crate::mcp::McpService>,

    /// 工人线程上的脚本运行实例登记表（主运行时 / 后台实例 / 窗口归属）。
    script_pool: ScriptPool,

    /// 后台 / 手动实例的固定 worker 线程池（懒启动，忙时排队）。
    /// 声明在 `script_pool` 之后：Router 析构时先由登记表给实例发 `Shutdown`，再等线程池收线程。
    script_workers: ScriptWorkerPool,
}

impl Router {
    pub fn new(engine: Engine, config: RouterConfig) -> Self {
        let mut engine = engine;
        let script_config = Arc::new(Mutex::new(cloudime_platform::Config::default()));
        let measure = MeasureService::default();
        let script_render_settings = Arc::new(Mutex::new(config.render_settings()));
        let document = Document::default();
        let surrounding = Arc::new(Mutex::new(String::new()));
        let focused_app_snapshot = Arc::new(Mutex::new(None));
        let script_viewport_snapshot = Arc::new(Mutex::new(None));
        let script_candidate_showing_snapshot = Arc::new(AtomicBool::new(false));
        let script_candidates_snapshot = Arc::new(Mutex::new(ScriptCandidatesSnapshot::default()));
        let script_windows: Arc<Mutex<Box<dyn ScriptWindowSink>>> =
            Arc::new(Mutex::new(Box::new(NoopScriptWindowSink)));
        // `cloudime.mcp.*`：有 mcp.toml 才接 sidecar 代理；没有就保持不可用。
        // 主运行时与后台 worker 共用同一个代理服务（只有一份 sidecar 连接 / 子进程）。
        let mcp = crate::mcp::service();
        let theme_at_startup = config.curr_theme.clone();
        let script_theme_name = Arc::new(Mutex::new(
            config
                .script_theme
                .clone()
                .unwrap_or_else(|| config.curr_theme.clone()),
        ));
        let script_worker_threads = config.script_worker_threads;
        let shared = ScriptRuntimeShared {
            config: script_config.clone(),
            render_settings: script_render_settings.clone(),
            measure: measure.clone(),
            theme_name: script_theme_name.clone(),
            focused_app: focused_app_snapshot.clone(),
            surrounding: surrounding.clone(),
            viewport: script_viewport_snapshot.clone(),
            candidate_showing: script_candidate_showing_snapshot.clone(),
            candidates: script_candidates_snapshot.clone(),
            document: document.clone(),
            script_windows: script_windows.clone(),
            mcp: mcp.clone(),
        };
        let (scripts, auto_entries) = MainScriptHost::spawn(
            config.scripts_dir.clone(),
            config.script_disabled.clone(),
            cloudime_platform::resources::bundled_root(),
            shared.clone(),
        );
        let script_workers = ScriptWorkerPool::new(script_worker_threads);
        let (background_sender, background_scripts) = mpsc::channel();
        let mut script_pool = ScriptPool::new();
        script_pool.register_main(scripts.script_infos());
        let auto_scripts = AutoScriptManager::start(
            &auto_entries,
            &shared,
            &mut script_pool,
            &script_workers,
            background_sender.clone(),
        );
        // 脚本加载期登记的 V 模式候选：脚本线程只给纯数据，这里装进 Core 的注册表。
        let mut v_mode = scripts.v_mode().to_vec();
        v_mode.extend_from_slice(auto_scripts.v_mode());
        engine.set_script_v_mode(v_mode);
        // 中文模式的符号映射缺省表在配置里（Core 自己缺省是空表），在这里接上，测试与正式跑的是同一条路
        engine.set_punctuation_mapping(config.punctuation_mapping.clone());
        // 输入框文本（`cloudime.text.*`）：快照由 DLL 送（`Surrounding.document`）、按显示宽度切片
        // 都在 `Document` 里；主脚本线程通过共享 `Document` 读取。
        let mut router = Self {
            engine,
            config: RouterConfig {
                page_size: config.page_size.max(1),
                ..config
            },
            sessions: HashMap::new(),
            focused: None,
            composed: None,
            u_mode: None,
            word_locate: None,
            key_map_suppressed: false,
            i_mode: false,
            notice: None,
            surrounding,
            input_box: None,
            candidate_weights: HashMap::new(),
            highlight: 0,
            show_more: false,
            hover_cell: None,
            navigated: false,
            last_flush: Instant::now(),
            reload: None,
            candidates: Box::new(NoopSink),
            status: Box::new(NoopStatusSink),
            system_hotkeys: Box::new(NoopSystemHotkeySink),
            sent_system_hotkeys: None,
            script_windows,
            script_windows_ready: false,
            pending_script_windows: Vec::new(),
            pending_script_failures: Vec::new(),
            focused_script_window: None,
            main_caret_wanted: false,
            background_caret_wanted: false,
            background_caret_waiters: std::collections::HashSet::new(),
            script_sync_timeout: Duration::from_secs(2),
            last_script_focus_app: None,
            mode: InputMode::default(),
            ime_active: false,
            in_text_input: false,
            caps: false,
            last_tip: None,
            last_caret: None,
            last_rect: None,
            last_shown: None,
            caret_reported: false,
            model_path: None,
            zhiyi_model: None,
            zhiyi_threads: cloudime_platform::DEFAULT_ZHIYI_THREADS,
            model_loader: None,
            applied_model: LocalModelMode::Off,
            applied_tier: ChoiceTier::Balanced,
            effective_model: LocalModelMode::Off,
            lazy_sentence: None,
            sentence_ready: false,
            choice_ready: false,
            rescore: RescoreState::default(),
            sentence_since: None,
            caret_shift: 0,
            delete_before: 0,
            delete_after: 0,
            pending_close: None,
            smart_before: None,
            smart_text: String::new(),
            smart_symbols: key::smart_symbol::Rules::default(),
            smart_guard: None,
            smart_space: None,
            smart_space_down: None,
            restart_pending: false,
            pending_commit: None,
            // 测试里不碰用户目录里的 `translate.db`：学习库不开，Tip 一律按「没学会」上色
            translate: if cfg!(test) {
                Translate::without_learning()
            } else {
                Translate::new()
            },
            online: translate::online::Online::default(),
            extra: Vec::new(),
            pending_theme: None,
            theme_at_startup,
            measure,
            document,
            mcp,
            script_pool,
            script_workers,
            scripts,
            auto_scripts,
            background_sender,
            background_scripts,
            script_config,
            script_theme_name,
            focused_app_snapshot,
            script_viewport_snapshot,
            script_candidate_showing_snapshot,
            script_candidates_snapshot,
            script_candidates_dirty: true,
            script_render_settings,
        };
        // 把当前状态先记成基线：之后第一次真的变了才弹提示（否则第一次切换总被当成基线吞掉）。
        router.last_tip = Some(router.tip_state());
        // 启动时也要走一遍本地词典（`apply_config` 那条路只在配置**变了**时才走：
        // 少了这一句，Server 起来后要等到用户动一次设置才会加载词典）
        router.translate.configure(
            &router.config.translate_dictionary,
            router.config.translate_reset_counter,
        );
        // 自动触发脚本的 startup 已在各自后台 worker 里跑完：把窗口 / 光标请求并回主状态。
        router.apply_auto_startup();
        // 脚本都加载完了，通知一声：脚本里可以做准备了。
        router.dispatch_startup_to_scripts();
        router
    }

    /// 下发给 DLL 的按键行为设置：`OpenSession` 的回包带一次，之后每拍 `SyncMode` 也跟着走，
    /// 所以 DLL 不用自己读配置文件，配置改了也不用重开会话。
    ///
    /// 切换键与英文模式两项已不再由配置决定（设置页里没有对应选项了），这里恒发缺省值：
    /// 单击 Shift 切中英、内置英文模式开着，英文模式只由切换键与语言栏 / 状态条按钮进。
    /// `raw_input` 看这个会话的程序在不在「不显示候选框」名单里（`[candidate] program_list_of_hiding_candidate`）。
    pub(super) fn input_settings(&self, session: SessionId) -> InputSettings {
        let app = self
            .sessions
            .get(&session)
            .and_then(|info| info.app.as_deref());
        let raw_input = app.is_some_and(|app| self.config.hides_candidate_for(app));
        let host_reads_opt_in = app.is_some_and(|app| self.config.host_draws_candidates_for(app));
        let in_process_for_app = app.is_some_and(|app| self.config.in_process_candidates_for(app));
        let in_process_excluded = app.is_some_and(|app| self.config.in_process_excluded_for(app));
        tracing::debug!(
            ?session,
            ?app,
            in_process_for_app,
            in_process_excluded,
            global = self.config.in_process_candidates,
            programs = ?self.config.in_process_programs,
            "输入设置：进程内候选窗"
        );
        InputSettings {
            switch_mode: SwitchKeys::default(),
            switch_shift_side: self.config.switch_shift_side,
            english_mode: true,
            shift_letter_compose: true,
            full_width_chars: self.config.full_width_chars,
            smart_symbols: self.config.smart_symbols,
            raw_input,
            host_reads_opt_in,
            auto_disable_without_text_input: self.config.auto_disable_without_text_input,
            // 组合键脚本在清单里声明的那几套修饰键（`combination_modifiers`）的并集：DLL 据此把命中的
            // 组合键（组句与否都算）送来问一趟；一个这类脚本都没有时是 0，按键路径与以前逐字节一致。
            script_key_modifiers: self.script_combination_masks(),
            script_global_hotkeys: self.config.script_global_hotkeys,
            script_hotkeys: config::script_hotkeys(&self.script_combination_hotkeys()),
            // `key` 触发脚本声明的具体按键（`keys`）：位图，DLL 据此在没组句时也送这些键。
            script_keys: config::script_key_bits(&self.script_wanted_keys()),
            // 有 `key` 触发脚本时让 DLL 每个按键前现读一份光标前文送上来（`cloudime.text.*`）。
            script_wants_text: self.script_wants_surrounding_text(),
            // `cloud_input` 脚本声明的上屏快捷键（组句里精确匹配着送来 Server）。
            cloud_hotkeys: config::script_hotkeys(&self.cloud_input_hotkeys()),
            // 键位映射参考那套组合键（只有「按下组合键时」那种方式要）：DLL 据此在组句里专程送这一个键，
            // 别的组合键（`Ctrl+Alt` 之类）在按键路径上与以前逐字节一致。
            key_map_modifiers: if self.config.key_map_reference == KeyMapReference::Hotkey {
                self.config.key_map_hotkey.modifiers.mask()
            } else {
                0
            },
            key_map_key: if self.config.key_map_reference == KeyMapReference::Hotkey {
                self.config.key_map_hotkey.key.virtual_key()
            } else {
                0
            },
            in_process_candidates: self.config.in_process_candidates,
            in_process_for_app,
            in_process_excluded,
            candidate_style: self.config.candidate_style(),
        }
    }

    /// 任务栏图标右键菜单打勾用的开关状态，随 `ModeSync` 每一拍下发。
    pub(super) fn indicator_state(&self) -> IndicatorState {
        IndicatorState {
            full_width_punctuation: self.config.full_width_punctuation,
            english_full_width_punctuation: self.config.english_full_width_punctuation,
            update_available: self.update_available(),
        }
    }

    /// 焦点变了：把「当前前台应用」记进脚本那个只读快照（`cloudime.foreground_app()`）。
    fn sync_focused_app(&self) {
        *self
            .focused_app_snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = self.focused_app().map(str::to_owned);
    }

    /// 清掉各形码方案的用户词文件（重置学习数据时用）：当前方案的由 learner 清空并落盘，
    /// 其它方案的旧文件这里一并删掉，免得切方案后旧词又回来。
    pub(super) fn clear_shape_word_files(&self) {
        let Some(root) = self.reload.as_ref().and_then(|reload| reload.root()) else {
            return;
        };
        let dir = root.join("WordBank").join("ShapeCode");
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path().join("user-words.tsv");
            if path.is_file() {
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    /// 把当前配置给一份给脚本（`cloudime.get_curr_config`）：`main.rs` 建好 Router 时调一次，
    /// 之后每次配置热加载（`apply_config`）再刷新一次。
    pub fn set_script_config(&mut self, config: &cloudime_platform::Config) {
        *self
            .script_config
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = config.clone();
    }

    /// 测试里替换主脚本目录：走与热重载同一条装载路径。
    #[cfg(test)]
    pub(super) fn set_scripts_for_tests(&mut self, dir: &std::path::Path, disabled: &[String]) {
        self.config.scripts_dir = Some(dir.to_path_buf());
        self.config.script_disabled = disabled.to_vec();
        self.install_scripts(Some(dir.to_path_buf()), disabled);
    }

    #[cfg(test)]
    pub(super) fn main_script_global_i64(&self, name: &str) -> i64 {
        self.scripts.read_global_i64(name)
    }

    pub fn set_candidate_sink(&mut self, sink: Box<dyn CandidateSink>) {
        sink.configure(self.config.render_settings());
        // 「辅助窗口」的内容与显示方式（键位映射参考）：先送一份，方案换了在热加载里再送
        sink.set_auxiliary(cloudime_platform::input_schemes::key_map_layout_for(
            self.config.input_scheme,
        ));
        sink.set_auxiliary_mode(self.config.key_map_reference);
        sink.set_caps_lock_backspace(self.config.caps_lock_as_backspace);
        self.candidates = sink;
    }

    /// 直接碰 Engine：测试里改模式键这类启动时才设的开关。
    pub fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }

    pub fn set_status_sink(&mut self, sink: Box<dyn StatusSink>) {
        self.status = sink;
    }

    /// 装上系统级热键的输出端（Windows 上由 [`crate::ui`] 注入）：装好时把当前脚本要的组合键同步过去。
    pub fn set_system_hotkey_sink(&mut self, sink: Box<dyn SystemHotkeySink>) {
        self.system_hotkeys = sink;
        self.sent_system_hotkeys = None;
        self.sync_system_hotkeys();
    }

    /// 装上脚本窗口的输出端（`cloudime.window.*`）：Windows 上由 `ui::UiHandle` 注入，
    /// 测试 / 非 Windows 下不装（请求丢掉，输入照常）。装好时补发 `startup` 那一拍攒下的操作。
    pub fn set_script_window_sink(&mut self, sink: Box<dyn ScriptWindowSink>) {
        // 主脚本线程 / 后台 worker 都共用同一份 Arc；原地替换里面的 sink，不能换外层 Arc。
        *self
            .script_windows
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = sink;
        self.script_windows_ready = true;
        for request in std::mem::take(&mut self.pending_script_windows) {
            self.script_windows
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .script_window(request);
        }
        for failure in std::mem::take(&mut self.pending_script_failures) {
            self.script_windows
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .script_failed(&failure);
        }
    }

    /// 处理一条消息；`None` 表示不用回话。到点顺带把学习数据落盘。
    pub fn handle(&mut self, message: ClientMessage) -> Option<ServerMessage> {
        let response = self.dispatch(message);
        if self.last_flush.elapsed() >= LEARNING_FLUSH_INTERVAL {
            self.flush_learning();
        }
        response
    }

    pub fn flush_learning(&mut self) {
        self.engine.flush_learning();
        self.last_flush = Instant::now();
    }

    /// 取走「待重启」标志：任务栏菜单点了「重启输入法服务」，`serve_pipe` 回完这条消息就退出，
    /// 进程正常返回（日志刷盘），比在处理器里直接 `process::exit` 干净。
    pub fn take_restart_pending(&mut self) -> bool {
        std::mem::take(&mut self.restart_pending)
    }
}
