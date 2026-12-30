//! 交给 UI 线程执行的命令。

use cloudime_platform::protocol::{Frame, ScreenRect};

use std::time::Instant;

use crate::dispatch::{RenderSettings, StatusItems, StatusView, UModeHelp, VModeScheme};

/// 一次候选窗重绘请求：帧、角标、组句矩形、整句模型等待标记与投递时间。
pub(super) struct ShowRequest {
    pub(super) frame: Frame,
    pub(super) badges: Vec<Option<char>>,
    pub(super) rect: ScreenRect,
    /// 整句模型 / 异步重排还在等待：横排尺寸过渡暂缓。
    pub(super) sentence_pending: bool,
    /// 工人线程投递的时间，只用于 `CLOUDIME_TIMING` 打点。
    pub(super) posted: Instant,
}

/// 交给 UI 线程执行的命令。`Frame` 较大，装箱免得枚举过胖。
pub(super) enum UiCommand {
    /// 把候选窗口摆到组句矩形下方并按帧重绘。
    Show(Box<ShowRequest>),

    /// 收起候选窗口。
    Hide,

    /// V 模式说明窗口开关（拼音串只有一个 `v`）；`scheme` 决定文案用哪种输入方案。
    VModeHelp { on: bool, scheme: VModeScheme },

    /// u 模式辅助说明窗口当前显示哪一页提示（与 V 模式共用辅助窗口）。
    UModeHelp(Option<UModeHelp>),

    /// 高级数学计算界面的说明窗口开关。
    CalculatorHelp(bool),

    /// 焦点会话是不是由 DLL 在宿主进程内自绘候选窗（特殊候选窗口）：说明类资产让位。
    InProcess(bool),

    /// 候选窗显示时 Caps Lock 是否临时当退格（`[input] caps_lock_as_backspace`）。
    CapsLockBackspace(bool),

    /// 显示 / 更新悬浮状态条。
    StatusShow(Box<StatusView>),

    /// 收起悬浮状态条。
    StatusHide,

    /// 在光标矩形附近弹一个 1 秒的状态切换提示（纯展示）。
    /// 载荷：要显示的状态、Caps Lock 亮灭、光标矩形、要显示哪几项（`仅切换项` 只亮变的那几项）。
    StatusTip(Box<(StatusView, bool, ScreenRect, StatusItems)>),

    /// 换渲染器（字体 / 主题变了才重建）。
    Configure(Box<RenderSettings>),

    /// 开关「辅助窗口」（`auxiliary_window`，眼下是键位映射参考）：挂在配置的组合键上。
    AuxiliaryToggle,

    /// 换「辅助窗口」的显示方式（`use_input_scheme.cfg` 的 `key_map_reference`）。
    AuxiliaryMode(cloudime_platform::input_schemes::KeyMapReference),

    /// 换「辅助窗口」显示的内容（键位映射参考的键盘版面）。
    AuxiliaryKeyMap(cloudime_platform::input_schemes::KeyMapLayout),

    /// u 模式符号窗口：`Some` 显示并换内容，`None` 收起并恢复键位映射参考。
    SymbolAux(Option<cloudime_platform::input_schemes::KeyMapLayout>),

    /// 打开特殊字符输入器（u 模式里按 Tab）。
    OpenSpecialSymbols,

    /// 用这份列表替换注册的系统级热键（脚本清单 `system_hotkey = true`）。
    SyncSystemHotkeys(Vec<(u8, u32)>),

    /// 脚本没吃掉系统热键：临时注销后把组合键重放回前台应用。
    ReplaySystemHotkey { modifiers: u8, virtual_key: u32 },
}
