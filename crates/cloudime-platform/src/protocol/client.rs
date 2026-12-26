use serde::{Deserialize, Serialize};

use super::indicator::IndicatorCommand;
use super::key::KeyEvent;
use super::mode::InputMode;
use super::screen_rect::ScreenRect;
use super::session::SessionId;

/// 输入框里的文本快照：以光标为中心的一段（DLL 侧有硬上限），以及光标在 `text` 里的**字符**下标。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentText {
    /// 文本本身（上限内、以光标为中心的一段；截过的话只有中间那一段）。
    pub text: String,

    /// 光标在 `text` 里的字符下标（不是字节、也不是 UTF-16 单元）—— `cloudime.text.before` 按它切。
    pub caret: usize,
}

/// 宿主对候选元素的动作（UI-less / 自绘宿主调用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CandidateAction {
    /// 选中当页第几个候选（页内下标，从 0 起）。
    Select(usize),

    /// 定稿：把当前高亮的候选上屏。
    Finalize,

    /// 放弃这次组句。
    Abort,
}

/// DLL（客户端，每个应用进程里一个）发给 Server 的消息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientMessage {
    /// 进入一个 TSF 文档，开一个会话。
    OpenSession {
        /// 会话标识。
        session: SessionId,

        /// 宿主应用的 exe 文件名（`Code.exe`），DLL 加载在应用进程里直接取；取不到为 `None`。
        /// Server 每会话记下来，写进输入日志（`app` 字段）便于回放时区分来源。
        #[serde(default)]
        app: Option<String>,

        /// DLL 编译时的 [`super::PROTOCOL_VERSION`]。升级安装后旧 DLL 仍留在没重启的应用里，
        /// Server 对不上只记警告照常服务；老 DLL 不带此字段，读成 0。
        #[serde(default)]
        protocol: u32,
    },

    /// 一次按键，等 Server 回 [`super::ServerMessage::KeyResult`]。
    Key {
        /// 会话标识。
        session: SessionId,

        /// 按键内容。
        event: KeyEvent,
    },

    /// 焦点离开 / 文档要求结束组句：Server 把缓冲区里的内容原样交出并清空，回 [`super::ServerMessage::Committed`]。
    Commit {
        /// 会话标识。
        session: SessionId,
    },

    /// 组句期间 DLL 定期轮询：取最新组句状态（本地整句重排到达后可能换了候选顺序）。Server 回
    /// [`super::ServerMessage::Update`]；传输仍是一问一答，结果靠 DLL 侧定时器拉取，不需要 Server 主动推。
    Poll {
        /// 会话标识。
        session: SessionId,
    },

    /// 没被输入法吃掉的按键（退格 / 删除 / 方向键 / 英文直通等）改动了文档或光标：
    /// Server 清掉本地维护的光标前文（`smart_text` / `smart_before`），下一段输入不沿用旧前文。
    CaretChanged {
        /// 会话标识。
        session: SessionId,

        /// 发生修改的输入框上下文标识（DLL 的 `ITfContext` 指针）；`0` = 不校验。
        #[serde(default)]
        context: u64,

        /// 触发这次文档 / 光标变化的虚拟键码（`0` = 旧 DLL 没带）：退格只退数字计数，其余移动清空。
        #[serde(default)]
        virtual_key: u32,
    },

    /// 组句起始时 DLL 主动送来的应用光标前文，给本地整句模型当前文。
    /// 在起组句的那次编辑会话里顺手读，不另开会话、不回话；密码框 / 读不到时不发，Server 退回本会话历史。
    Surrounding {
        /// 会话标识。
        session: SessionId,

        /// 光标前最多 64 字。
        text: String,

        /// 整篇文档快照（脚本的 `cloudime.text.*` 用）：Server 在 [`super::ServerMessage::ModeSync`]
        /// 里请过一次才带（`want_document`）。`None` = 这次没请求 / 读不到 / 私密输入框。
        #[serde(default)]
        document: Option<DocumentText>,

        /// 聚焦文本上下文的标识（DLL 侧 `ITfContext` 指针）：变了就是换了输入框，
        /// Server 丢掉本输入框的上下文历史。`0` = 旧 DLL 没带，不据此判断。
        #[serde(default)]
        context: u64,
    },

    /// 输入框私密与否变了（DLL 起组句时按输入范围判：`IS_PRIVATE` / 密码 / PIN 类算私密，浏览器无痕窗口就是它）。
    /// Server 让 Engine 进 / 出私密：不学习、不记输入日志；前文 DLL 侧就不读。只在与上次报的不同时发，不回话。
    /// 真正的密码框（`KEYBOARD_DISABLED` compartment）DLL 直接放行所有键、不组句，到不了这里。
    Privacy {
        /// 会话标识。
        session: SessionId,

        /// 现在是私密输入。
        private: bool,
    },

    /// 宿主的 UIElement 状态（v24）：声明 UI-less、自己画候选、或读走过候选串。
    /// 只在任一标志变化时发，不等回话；Server 按 `focused` 会话决定要不要收自己的候选窗。
    UiElementState {
        /// 会话标识。
        session: SessionId,

        /// 宿主在 `BeginUIElement` 回了 `pbShow=FALSE`（或之后 `Show(FALSE)`）：它自己画。
        #[serde(default)]
        host_draws: bool,

        /// 宿主线程以 `TF_TMAE_UIELEMENTENABLEDONLY` 激活：从第一个组合起就不该弹我们的窗。
        #[serde(default)]
        ui_less: bool,

        /// 宿主调用过 `GetString` 把候选串读走（推断，不等于会画；只有名单里的程序才据此收窗）。
        #[serde(default)]
        host_reads: bool,

        /// 特殊候选窗口当前是不是竖排反向排列（窗口在光标上方 + 自动反向）：Server 据此翻转上下键方向。
        #[serde(default)]
        reversed: bool,

        /// 特殊候选窗口正由 DLL 在宿主进程内绘制：Server 据此不再摆自己的辅助窗口
        /// （u 模式符号窗口的键位映射已经并进特殊候选窗口）。
        #[serde(default)]
        in_process: bool,
    },

    /// 宿主对候选元素的操作（v24）：选页内第几个、定稿、放弃。
    /// 同步请求，Server 处理完回 [`super::ServerMessage::Update`]。
    UiElementAction {
        /// 会话标识。
        session: SessionId,

        /// 宿主点 / 选的动作。
        action: CandidateAction,
    },

    /// 组句更新后，DLL 在编辑会话里量到组句范围的屏幕矩形，发来让 Server 把候选窗口摆到光标下方。
    /// 不等回话：候选窗口由 Server 进程自绘（搬出应用进程，才能盖过微软商店 / 任务栏搜索这些高 z-band 宿主）。
    /// 组句结束 / 失焦时 Server 按空帧与 [`Commit`](Self::Commit) 自行收窗口，不必 DLL 再发。
    PositionCandidates {
        /// 会话标识。
        session: SessionId,

        /// 组句范围的屏幕矩形（拿不到时是鼠标处的一个近似矩形）。
        rect: ScreenRect,
    },

    /// 脚本要光标位置（`cloudime.caret()`）：DLL 在只读编辑会话里量到的**插入点**屏幕矩形。
    /// 不等回话：Server 以 `caret` 事件派给脚本。
    Caret {
        /// 会话标识。
        session: SessionId,

        /// 插入点的屏幕矩形（像素）；拿不到时是鼠标处一个零宽的近似矩形。
        rect: ScreenRect,
    },

    /// 组句在 DLL 侧结束、而 Server 无从知晓时（应用强行终止组句 `OnCompositionTerminated`、断连兜底），
    /// 让 Server 收起候选窗口。Server 按空帧 / [`Commit`](Self::Commit) 能自行收窗口的场合不需要这条。
    /// 不等回话。
    HideCandidates {
        /// 会话标识。
        session: SessionId,
    },

    /// 用户在这个应用里切了模式（中 / 英或禁用）：DLL 报给 Server，成为全局状态（其余应用下次取模式时跟上，
    /// 悬浮状态条同步）。不等回话。
    ModeChanged {
        /// 会话标识。
        session: SessionId,

        /// 新的全局状态。
        mode: InputMode,
    },

    /// 取全局中英模式：激活、得到焦点时各一次，前台、没在组句时再定时问（别的应用或悬浮状态条可能切过）。
    /// 回 [`super::ServerMessage::ModeSync`]；有 DLL 来取也说明云朵输入法是当前输入法。
    ///
    /// 顺路带上本线程此刻的焦点状态：Server 侧的状态切换提示要靠它判断「在不在输入状态」，
    /// 以及 Caps Lock 是否亮着（Caps 的按键根本不经过 Server）。
    SyncMode {
        /// 会话标识。
        session: SessionId,

        /// 焦点在不在一个可输入文本区域里（`ITfThreadMgr::GetFocus` 拿不到文档、或上下文被标成
        /// `EMPTYCONTEXT` / `KEYBOARD_DISABLED` 都算不在）。老 DLL 不带此字段，读成 `false`。
        #[serde(default)]
        in_text_input: bool,

        /// Caps Lock 亮着没有。老 DLL 读成 `false`。
        #[serde(default)]
        caps: bool,
    },

    /// 宿主线程把输入法切成了别的（微软拼音等）：Server 收起悬浮状态条。应用退出时不发（那时状态条该留着），
    /// 所以状态条的显隐不跟会话开关走。DLL 在被停用后才收到这个通知，用一条临时连接发；不等回话。
    ImeSwitched {
        /// 会话标识。
        session: SessionId,
    },

    /// 任务栏「中 / 英」图标右键菜单里点了一项（v7 起）。不等回话。
    Indicator {
        /// 会话标识。
        session: SessionId,

        /// 点的是哪一项。
        command: IndicatorCommand,
    },

    /// 关闭会话，释放 Server 侧状态。
    CloseSession {
        /// 会话标识。
        session: SessionId,
    },

    /// 设置页管理用户自造词（改权重 / 删除）：Server 直接改内存里的自造词库并落盘，
    /// 不走「改文件 + 重启」——重启时 Server 会把内存词库刷盘，覆盖设置页的修改。
    /// 服务没在跑时设置页自己改文件，所以这条只在连得上 Server 时发。
    UserWord {
        /// 会话标识（设置页没有会话，固定 0，只用于日志）。
        session: SessionId,

        /// 词条文本（自造词库的主键；英文词按存的那一份原样匹配）。
        text: String,

        /// `Some(weight)` 把当前权重设成这个绝对值（整数）；`None` 删除这条。
        weight: Option<u64>,
    },

    /// 设置页「重置学习数据」：Server 清掉内存与磁盘上的个人学习数据并立即落盘。
    ResetLearning {
        /// 会话标识（设置页没有会话，固定 0，只用于日志）。
        session: SessionId,
    },
}
