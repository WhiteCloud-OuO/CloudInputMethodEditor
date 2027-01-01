//! Server ↔ DLL 的 IPC 协议类型。
//!
//! Windows 的 TSF DLL 会被加载进每一个应用进程，所以 [`cloudime_core::Engine`] 不能待在 DLL 里，
//! 得跑在独立的 Server 进程；DLL 只做 IPC，把系统按键翻译成 [`ClientMessage`] 发给 Server，
//! 把 Server 回的 [`ServerMessage`] 画到候选窗口。结构与 Weasel（WeaselServer）/ 水杉（Server 进程）一致。
//!
//! 这里的类型两端共用，必须可序列化（serde）。协议只描述「按键进、要画什么出」这一层，
//! 不复制 Core 的排序 / 词库逻辑：候选直接用 [`cloudime_core::CandidateList`]，preedit 分段用
//! [`PreeditSegment`]（Core 内部的 `MarkedSegment` 的可序列化镜像，避免协议耦合 Core 的内部枚举）。

mod client;
mod codec;
mod indicator;
mod mode;
mod screen_rect;
mod server;
mod session;

/// 协议版本，DLL 开会话时带上。加消息 / 改字段语义时 +1，一个版本周期只升一次（本周期已升过就不再升）；
/// Server 只对不上时记警告（老 DLL 在没重启的
/// 应用里还会活很久，serde 的缺省字段 / 忽略未知字段让两边仍能对话）。
///
/// **加枚举变体不在「仍能对话」之列**：`cloudime_core::Candidate` 是线上格式的一部分（见本模块文档），
/// 给它加一个 `kind` 变体，老 DLL 解不出来会整条帧失败、按键直接放行——测试时看到的「输入法突然只出英文」
/// 就是这么来的（`unknown variant `Code``）。加变体必须同时 +1 并重装 DLL，否则连警告都不会有。
///
/// 同理，**删字段也不同样能对话**：老 DLL 的 `Frame` 缺字段会整条解析失败（v8 去掉 `theme` 就是这么升的）。
/// **删枚举变体同理**：v9 删掉了 `CandidateKind::Emoji`（emoji 候选整体下线），还没重启的应用里那份旧 Server
/// 仍会发它，新 DLL 解不出来就是整条帧失败、按键直接放行，所以一并 +1 并重装 DLL。
///
/// **加字段本身能对话，但要新 DLL 才有行为**：v10 给 [`InputSettings`] 加了 `full_width_chars`（状态条的
/// 「全角 / 半角」开关）。老 DLL 会忽略这个字段、表现得像没开——静默少一个功能，只能靠版本号认出来，所以同样 +1。
///
/// v11 给 [`ServerMessage::KeyResult`] 加了 `caret_shift`（成对补全把光标停到括号中间）与 `delete_before`
/// （符号映射的两键规则把上一个键的输出换掉）：老 DLL 会忽略它们，表现成「括号补上了但光标在末尾」「`~=` 出成
/// `～≈`」，同样是静默少了半个功能。
///
/// v12 给 [`InputSettings`] 加了 `raw_input`（「在下列程序中不显示候选框」名单里的程序完全不接管）：老 DLL 会当它
/// 不存在，照旧吃键出候选——这个程序里用户想用应用自己的补全列表就用不成。
///
/// v13 去掉 [`cloudime_core::CandidateKind::Custom`] 的载荷（短语不再占固定候选格，改成按权重整体排在最前）：
/// 变体形状变了，老 DLL 解不出来会整条帧失败、按键直接放行，必须 +1 并重装 DLL。
///
/// v14 把中英的布尔换成三态 [`InputMode`]（中文 / 英文 / 禁用）：`ModeChanged` 与 `ModeSync` 的字段变了，
/// 另外 [`IndicatorCommand`] 加了「全角 / 半角」与「简 / 繁」两项（`Shift + Space`、`Ctrl + Alt + .` 两个内置热键）。
///
/// v15 给 [`IndicatorCommand`] 加了 [`IndicatorCommand::RestartServer`]（任务栏右键菜单的「重启输入法服务」）：
/// 加枚举变体老 DLL / 老 Server 解不出来，整条帧失败、按键直接放行，必须 +1 并重装 DLL。老 Server 下点了
/// 这一项没反应（它不认识这个变体，整帧解析失败）。
///
/// v15 之后给 [`cloudime_core::Candidate`] 加了 `display`（候选里显示的内容，上屏仍用 `text`）：给结构体加
/// **带 `serde(default)` 的字段**两边仍能对话，且老 DLL 只读候选条数、不读这条内容（候选窗由 Server 自绘），
/// 行为完全不变，所以不 +1。
///
/// v16 给 [`ServerMessage::Update`] 加了 `commit`（鼠标点候选窗上屏）：候选窗是 Server 自绘的、收不到按键，
/// 只能等 DLL 那一拍 `Poll` 时把要上屏的文本带回去。老 DLL 会忽略它，表现成「点了候选窗没反应、组句还
/// 悄悄清掉了」——静默少了半个功能，必须 +1 并重装 DLL。同一版里给 [`Frame`] 加了 `columns`
/// （展开「更多候选项」的网格列数）：它只影响 Server 自绘，加字段本身不改老 DLL 的行为，跟着这次一起走。
///
/// v17 给 [`ClientMessage::SyncMode`] 加了 `in_text_input` 与 `caps`（「状态切换提示」判断在不在输入状态、
/// Caps Lock 亮不亮用）：老 DLL 不带这两个字段，读成 `false`，表现成「在那台机器上提示条从来不弹」——
/// 同样是静默少一个功能，所以 +1 并重装 DLL。
///
/// v18 给 [`InputSettings`] 加了 `script_key_modifiers`（组合键脚本声明的那几套修饰键的并集，
/// 见清单的 `combination_modifiers`）：老 DLL 不带这个字段、读成 `0`，表现成「组合键脚本不生效」——
/// 静默少一个功能，+1 并重装 DLL。
///
/// v19 给 [`InputSettings`] 加了 `key_map_modifiers` 与 `key_map_key`（双键拼音「键位映射参考」那套组合键，
/// 由 DLL 在**组句里**专程送来 —— `Ctrl+Alt` / `Alt+Shift` 那两套平时它不会往上送）：
/// 老 DLL 不带这两个字段、读成 `0`，表现成「设成组合键那种方式时按不出来」——静默少一个功能，+1 并重装 DLL。
/// 同一版里给 [`cloudime_core::Candidate`] 加了 `auxiliary`（候选右侧要显示的辅助码）：与 `display` 同理，
/// 带 `serde(default)` 两边仍能对话、老 DLL 不读候选内容，不单独影响版本。
///
/// v20 给 [`ServerMessage::KeyResult`] 加了 `want_caret`（脚本 `cloudime.caret()` 要光标位置），
/// 并新增 [`ClientMessage::Caret`]（DLL 量到的插入点屏幕矩形）。老 DLL 读不到 `want_caret`、老 Server
/// 也不认 `Caret` —— 脚本的「按键后取光标」会拿不到位置，+1 并重装 DLL。
///
/// v22 给 [`InputSettings`] 加了 `smart_symbols`（智能符号，DLL 据此在每个按键前现读光标前文）：
/// 老 DLL 不带这个字段、读成 `false`，表现成「中文模式下空格不会按前一个字换成标点」——
/// 静默少一个功能，+1 并重装 DLL。
///
/// v23 给 [`ClientMessage::Surrounding`] 加了 `context`（DLL 侧 TSF 文本上下文标识）：
/// Server 据此在换输入框时丢掉上下文历史；老 DLL 不带、读成 `0`，只会少这个重置，不坏已有输入。
///
/// v24 新增 [`ClientMessage::UiElementState`]（宿主 UI-less / 自绘 / 读走过候选串的状态）与
/// [`ClientMessage::UiElementAction`]（宿主的选词 / 定稿 / 放弃），并给 [`InputSettings`] 加了
/// `host_reads_opt_in`：老 DLL 不认识这两条消息、也不会创建 UIElement，表现成「UI-less 游戏里还是弹
/// 我们自己的候选窗」；必须 +1 并重装 DLL。
///
/// v26 给 [`InputSettings`] 加了 `in_process_candidates` / `in_process_for_app` 与 `candidate_style`
/// （DLL 在 z-band 宿主 / 名单内程序里自己画候选窗用的开关与样式）：老 DLL 不认识它们，照旧把位置报给
/// Server、由 Server 的 uiAccess 窗画——在开始菜单 / 搜索这类宿主里就是「窗口被盖住、看不见候选」，
/// 静默少一个功能，+1 并重装 DLL。
///
/// v27 给 [`CandidateAction`] 加了 `Page`（特殊候选窗口滚轮翻页），并给 [`ClientMessage::UiElementState`]
/// 加了 `reversed`（特殊窗口当前是否竖排反向，Server 据此翻转上下键）；同一版 `CandidateStyle` 加了
/// 最小宽度 / 紧凑 / 反向 / 鼠标选词与拼音、Tip 等样式字段。老 DLL 不认识 `Page`、也不报 `reversed`，
/// 滚轮翻不了页、反向时上下键方向相反，所以 +1 并重装 DLL。
/// v28 给 [`ClientMessage`] 加了 `UserWord`（设置页直接改自造词权重 / 删除）与对应的
/// [`ServerMessage::UserWord`]。这条只有设置页发、DLL 不发；协议枚举变了，按规矩 +1 并同源重装。
/// v29 给 [`Candidate`] 加了 `syllable_correction`（中文音节纠错的字内标注）；DLL 不认识会静默丢掉
/// 整条候选帧，所以后端与 DLL 必须同源重装。
/// v30 新增 [`ClientMessage::CaretChanged`]：TSF 在没被输入法吃掉的编辑 / 导航 / 直通字符按键前通知
/// Server 清掉本地维护的光标前文（清空文本后不能沿用上一段输入的末尾判断）。老 DLL 不会发这条消息，
/// 只少一次前文清理；老 Server 解不了新枚举变体，必须同源重装。
/// 后续给 `CaretChanged` 加了 `virtual_key`（带 `serde(default)`，老端读到 `0` 按清空数字上下文处理，不另升版本）。
///
/// v31 给 [`Frame`] 加了 `tip_label`（以词定字模式在翻译 Tip 位置显示的纯文本标签），并让 TSF 把
/// 「组句里 `preedit` 为空、只剩候选」认成以词定字模式，空格按未组句处理以转发松开那一拍（智能符号生效）；
/// 老 DLL 少一行标签、且智能符号在模式里不生效，+1 并重装 DLL。
/// v32 给 [`ClientMessage`] 加了 `ResetLearning`（设置页「重置学习数据」）与对应的
/// [`ServerMessage::LearningReset`]；枚举变了，按规矩 +1 并同源重装。
/// 同一周期后续给 [`InputSettings`] 加了可选字段 `switch_shift_side`（带 `serde(default)`，缺省 `both`）：
/// 老 DLL 忽略该字段、仍按两侧 Shift 切换；新 DLL 读不到也回退两侧，两边仍能对话，不另升版本。
/// v33 给 [`KeyModifiers`] 加了 `menu`（候选窗口显示期间的 Menu 键 `VK_APPS` 辅助修饰键）：
/// 老 DLL 不带这个字段、读成 `false`，快速定位与快速以词定字在新 DLL / 老 Server 或不匹配时静默失效；
/// 新 DLL 还会在组句里吞掉 `VK_APPS`，老 Server 不认识它带来的按键语义，必须 +1 并同源重装 DLL。
pub const PROTOCOL_VERSION: u32 = 33;

/// 从哪个协议版本起 DLL 会在 `OpenSession` 后阻塞读一条 [`ServerMessage::SessionOpened`]。
/// 门槛是固定值而不是当前版本：以后版本再升，没重启的应用里那些旧 DLL 仍在等这条回包，
/// 不回它们会卡在 `open()` 里（宿主 UI 线程）。
pub const SESSION_OPENED_SINCE: u32 = 6;

/// 从哪个协议版本起 DLL 认 [`ServerMessage::Update`] 里的 `commit`（鼠标点候选窗上屏）。
/// 老 DLL 收不到这段文本却又会跟着把组句清掉，所以 Server 宁可整条鼠标上屏都拦下来（见 `supports_candidate_click`）。
pub const CANDIDATE_CLICK_SINCE: u32 = 16;

pub mod frame;
pub mod key;

pub use client::{CandidateAction, ClientMessage, DocumentText};
pub use codec::{CodecError, DEFAULT_PIPE_NAME, read_message, write_message};
pub use frame::{Frame, OnlineLine, OnlineState, PreeditKind, PreeditSegment, TipChoices, VHelp};
pub use indicator::{IndicatorCommand, IndicatorState};
pub use key::{KeyEvent, KeyModifiers, KeyOutcome};
pub use mode::InputMode;
pub use screen_rect::ScreenRect;
pub use server::{CandidateStyle, InputSettings, MAX_SCRIPT_HOTKEYS, ScriptHotkey, ServerMessage};
pub use session::SessionId;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_element_messages_round_trip() {
        let state = ClientMessage::UiElementState {
            session: SessionId(7),
            host_draws: true,
            ui_less: false,
            host_reads: true,
            reversed: true,
            in_process: true,
        };
        let encoded = serde_json::to_vec(&state).expect("encode");
        assert_eq!(
            serde_json::from_slice::<ClientMessage>(&encoded).expect("decode"),
            state
        );

        for action in [
            CandidateAction::Select(3),
            CandidateAction::Finalize,
            CandidateAction::Abort,
        ] {
            let message = ClientMessage::UiElementAction {
                session: SessionId(9),
                action,
            };
            let encoded = serde_json::to_vec(&message).expect("encode");
            assert_eq!(
                serde_json::from_slice::<ClientMessage>(&encoded).expect("decode"),
                message
            );
        }
    }

    #[test]
    fn reset_learning_messages_round_trip() {
        let request = ClientMessage::ResetLearning {
            session: SessionId(0),
        };
        let encoded = serde_json::to_vec(&request).expect("encode");
        assert_eq!(
            serde_json::from_slice::<ClientMessage>(&encoded).expect("decode"),
            request
        );
        let reply = ServerMessage::LearningReset {
            ok: true,
            error: None,
        };
        let encoded = serde_json::to_vec(&reply).expect("encode");
        assert_eq!(
            serde_json::from_slice::<ServerMessage>(&encoded).expect("decode"),
            reply
        );
    }

    #[test]
    fn input_settings_host_reads_opt_in_defaults_to_false() {
        assert!(!InputSettings::default().host_reads_opt_in);
        assert!(!InputSettings::default().in_process_excluded);
    }

    #[test]
    fn input_settings_shift_side_defaults_to_both_and_ignores_missing_field() {
        assert_eq!(
            InputSettings::default().switch_shift_side,
            crate::SwitchShiftSide::Both
        );
        let mut value = serde_json::to_value(InputSettings::default()).expect("encode");
        let object = value.as_object_mut().expect("object");
        assert!(object.remove("switch_shift_side").is_some());
        let decoded: InputSettings = serde_json::from_value(value).expect("decode old payload");
        assert_eq!(decoded.switch_shift_side, crate::SwitchShiftSide::Both);
        let mut value = serde_json::to_value(InputSettings::default()).expect("encode");
        value["switch_shift_side"] = serde_json::json!("left");
        let decoded: InputSettings = serde_json::from_value(value).expect("decode left");
        assert_eq!(decoded.switch_shift_side, crate::SwitchShiftSide::Left);
    }
}
