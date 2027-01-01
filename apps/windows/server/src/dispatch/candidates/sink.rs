//! 候选窗口的输出端。

use cloudime_platform::input_schemes::{KeyMapLayout, KeyMapReference};
use cloudime_platform::protocol::{Frame, ScreenRect};

pub use cloud_ui::RenderSettings;

/// V 模式说明窗口按哪种输入方案写文案。
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum VModeScheme {
    #[default]
    Pinyin,
    DoublePinyin,
    Shape,
}

/// u 模式辅助说明窗口当前显示哪一页提示（和 V 模式说明共用同一扇辅助窗口）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UModeHelp {
    /// 裸 `u`：字母输入。
    Letter,
    /// `u@` 拆字。
    Chaizi,
    /// `u#` Unicode 码点（十进制或 `0x` 十六进制）。
    Unicode,
}

/// Router 只产出帧，画交给它；Windows 上由 UI 线程实现。
pub trait CandidateSink: Send {
    /// 把候选窗口摆到 `rect`（组句范围的屏幕矩形）下方并按 `frame` 重绘。
    /// `badges` 与 `frame.candidates.items` 一一对应，是每个候选右侧的来源角标（没有为 `None`）。
    /// `sentence_pending` 表示整句模型 / 异步重排还在路上（停键延时、防抖或后台打分中），
    /// 横排内容尺寸变化时先不触发过渡动画。
    fn show(
        &self,
        frame: Frame,
        badges: Vec<Option<char>>,
        rect: ScreenRect,
        sentence_pending: bool,
    );

    fn hide(&self);

    /// 换字体（重建渲染器）：装上时与配置热加载后调，只在设置变了时调。
    fn configure(&self, settings: RenderSettings);

    /// 候选窗最近一次画出来的**内容区尺寸**（点）；没画过 / 已经收起就是 `None`。
    /// 脚本的 `cloudime.candidate.width()` 读它 —— 折行时按窗口现在的宽度来，不用猜。
    /// 不画的实现（[`NoopSink`]）用不上，默认 `None`。
    fn viewport(&self) -> Option<(f32, f32)> {
        None
    }

    /// 候选窗当前是否实际可见（脚本的 `cloudime.candidate.is_showing()` 读它）。
    /// 不画的实现默认 `false`。
    fn is_showing(&self) -> bool {
        false
    }

    /// 候选窗当前是否按**反向竖排**显示（竖排 + 窗口在光标上方 + 用户开了自动反向）。
    /// 方向键据此把上下反一下；不画的实现默认 `false`。
    fn reversed_vertical(&self) -> bool {
        false
    }

    /// V 模式说明窗口的开关（拼音串只有一个 `v` 时为真）；`scheme` 决定文案按哪种输入方案写。
    /// 不画的实现默认什么都不做。
    fn set_v_mode_help(&self, _on: bool, _scheme: VModeScheme) {}

    /// u 模式提示：`Some` 时在辅助说明窗口（与 V 模式说明共用）显示对应页，`None` 收起。
    /// 不画的实现默认什么都不做。
    fn set_u_mode_help(&self, _mode: Option<UModeHelp>) {}

    /// 打开特殊字符输入器（u 模式里按 Tab）。不画的实现默认什么都不做。
    fn open_special_symbols(&self) {}

    /// 高级数学计算界面的说明窗口开关。不画的实现默认什么都不做。
    fn set_calculator_help(&self, _on: bool) {}

    /// 候选窗显示时把 Caps Lock 临时当退格（`[input] caps_lock_as_backspace`）。
    /// 不画的实现默认什么都不做。
    fn set_caps_lock_backspace(&self, _on: bool) {}

    /// 开关「辅助窗口」（`auxiliary_window`，眼下是键位映射参考）：挂在配置的组合键上。
    /// 不画的实现（[`NoopSink`]）默认什么都不做。
    fn auxiliary_toggle(&self) {}

    /// 换「辅助窗口」的显示方式（`use_input_scheme.cfg` 的 `key_map_reference`）：
    /// 「始终跟随候选窗口」那种方式下，候选窗一显示就把资产带上。
    /// 不画的实现（[`NoopSink`]）默认什么都不做。
    fn set_auxiliary_mode(&self, _mode: KeyMapReference) {}

    /// 换「辅助窗口」显示的内容（键位映射参考的键盘版面，按当前方案准备好）；方案变了重送一次。
    /// 不画的实现（[`NoopSink`]）默认什么都不做。
    fn set_auxiliary(&self, _layout: KeyMapLayout) {}

    /// u 模式符号窗口：`Some` 显示并换内容，`None` 收起。与配置的键位映射参考互不影响。
    /// 不画的实现（[`NoopSink`]）默认什么都不做。
    fn set_symbol_aux(&self, _layout: Option<KeyMapLayout>) {}

    /// 焦点会话是不是由 DLL 在宿主进程内自绘候选窗（特殊候选窗口）：说明类资产让位。
    /// 不画的实现（[`NoopSink`]）默认什么都不做。
    fn set_in_process(&self, _in_process: bool) {}
}

/// 不画候选窗口的空实现。
pub struct NoopSink;

impl CandidateSink for NoopSink {
    fn show(
        &self,
        _frame: Frame,
        _badges: Vec<Option<char>>,
        _rect: ScreenRect,
        _sentence_pending: bool,
    ) {
    }

    fn hide(&self) {}

    fn configure(&self, _settings: RenderSettings) {}
}
