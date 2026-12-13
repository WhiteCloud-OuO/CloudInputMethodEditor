//! 交给 UI 线程执行的命令。

use cloudime_platform::protocol::{Frame, ScreenRect};

use std::time::Instant;

use crate::dispatch::{RenderSettings, StatusItems, StatusView, VModeScheme};

/// 交给 UI 线程执行的命令。`Frame` 较大，装箱免得枚举过胖。
pub(super) enum UiCommand {
    /// 把候选窗口摆到组句矩形下方并按帧重绘；`badges` 是每个候选的来源角标。
    /// `Instant` 是工人线程投递的时间，只用于 `CLOUDIME_TIMING` 打点。
    Show(Box<(Frame, Vec<Option<char>>, ScreenRect, Instant)>),

    /// 收起候选窗口。
    Hide,

    /// V 模式说明窗口开关（拼音串只有一个 `v`）；`scheme` 决定文案用哪种输入方案。
    VModeHelp { on: bool, scheme: VModeScheme },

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

    /// 脚本窗口的一次操作（`cloudime.window.*`）：建 / 换内容 / 显示 / 收起 / 关。
    ScriptWindow(Box<cloudime_script::WindowRequest>),

    /// 脚本同步消息对话框：请求 + UI 线程回填结果的通道。
    MessageDialog(
        Box<(
            cloudime_script::MessageDialogRequest,
            std::sync::mpsc::Sender<u8>,
        )>,
    ),

    /// 脚本同步文本输入对话框：请求 + UI 线程回填文本的通道。
    TextInputDialog(
        Box<(
            cloudime_script::TextInputDialogRequest,
            std::sync::mpsc::Sender<String>,
        )>,
    ),
}
