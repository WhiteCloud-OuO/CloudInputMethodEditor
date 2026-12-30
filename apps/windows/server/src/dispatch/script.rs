//! 脚本与输入法的接口：把 Server 这边的事件派给用户脚本（[`cloudime_script::Runtime`]），
//! 再把脚本返回的表读成「这一拍要改什么」。
//!
//! 脚本跑在 Server 进程里（**不在** TSF DLL 里）：DLL 被加载进每个应用，逻辑只留一份在这儿。
//! Server 正对着协议两头 —— DLL 送来的（按键、前景、光标矩形、光标前文）与 DLL 要照做的（上屏、
//! 帧、状态条）都经过 Router，所以「脚本操作输入法」在 Server 侧就能做到，不必给 DLL 也塞一份 Lua。
//!
//! 事件（`cloudime.on(名字, function(载荷) …)`）：
//!
//! - `startup`：全部脚本加载完，可以开始收事件了。载荷是空表。
//! - `key`：一次按键，脚本看到的是**这一键处理之前**的状态。载荷：`app`（宿主 exe 名，用来按应用分支）、
//!   `vk`（虚拟键码）、`char`（这一键产生的字符，没有则 `nil`）、`ctrl` / `alt` / `shift` / `caps` /
//!   `english_mode`（修饰键）、`composing`（是不是在组句）、`mode`（`"chinese"` / `"english"` /
//!   `"disabled"`）。
//! - `candidates`：**引擎排完之后**这一屏候选。载荷是 1 起的数组（另有 `app` 字段），每项
//!   `{ text = 上屏文本, display = 显示的文本, pinyin = 词库读音, weight = Core 的排名权重,
//!   kind = "chinese" / "english" / "shortcut" / "custom" / "sentence" }`（快捷候选没有 `weight`）。
//! - `caret`：脚本用 `cloudime.caret()` 请过一次光标位置，DLL 量到之后送来。载荷是插入点的屏幕矩形
//!   （屏幕坐标 / **点**）：`{ left, top, right, bottom, work_left, work_top, work_right,
//!   work_bottom, scale }`，`work_*` 是它所在显示器的工作区。
//!
//! 处理函数**返回一张表**就是「要改的东西」；多个脚本按登记顺序合并，后面的盖前面的（表里缺的项不动）。
//! 现在认这几项：
//!
//! | 键 | 类型 | 意思 |
//! |---|---|---|
//! | `passthrough` | `true` | 这一键不吃、原样交给应用（游戏里抢键就靠它） |
//! | `commit` | 字符串 | 吃掉这一键、直接上屏这段文本（当前组句作废） |
//! | `commit_with_selected` | 字符串 | 吃掉这一键、把组句里已选文本接在前面一起上屏 |
//! | `notice` | 字符串 | 候选窗里显示一行提示（随这一帧下发，下一次按键清） |
//! | `extra` | 字符串 / 表 / `false` | 候选窗「额外内容」区：写 / 清（每行可带角标） |
//! | `order` | `{2, 1}` | 候选排序：1 起的下标按这个顺序排到前面，没列到的按原顺序接在后面 |
//! | `display` | `{[1] = "译①"}` | 候选显示：原下标（1 起）→ 显示的文本（上屏的仍是 `text`） |
//! | `adjust` | `{["云朵"] = 2.0}` | 加权 / 降权：词文本 → 系数 |
//! | `online` | 字符串 / 表 / `false` | 候选窗底部那一行（在线翻译）：写 / 清 |
//! | `theme` | 字符串 / `false` | 换主题：写进配置 `[theme] curr_theme` 并重启输入法服务（`false` 回本进程启动时那份） |
//!
//! `order` / `display` **不绕开引擎**：改的是 `composed` 里那份候选布局本身，之后的方向键、数字键、
//! 鼠标点选都按新顺序走，选中第几个仍然由 Engine 去上屏 / 并进组句；高亮跟着原来那个候选走。
//!
//! 脚本还能读到 `cloudime.context`：光标前文 —— 应用里已经输入、不在候选窗口里的那段文本
//! （DLL 在组句起始时送来，每次派发前刷新）。
//!
//! 还没接的（清单见 `docs/notes/crate-notes.md`）：改「已选文本 / 组句里已经选中的那一段」（要 Engine
//! 侧的接口）、翻译 Tip、词库与短语的权重、启动可执行文件（用标准库的
//! `os.execute` / `io.popen` 已经能做）。

use cloudime_core::{Candidate, CandidateKind, CandidateLayout};
use cloudime_platform::Config;
use cloudime_platform::protocol::{
    InputMode, KeyEvent, KeyModifiers, OnlineLine, OnlineState, ScreenRect,
};
use cloudime_script::ScriptFailure;
use cloudime_script::ScriptInstanceId;
use cloudime_script::SizeRequest;
use cloudime_script::TriggerCondition;
use cloudime_script::mlua;
use windows::Win32::Foundation::POINT;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc;

use super::Router;
use super::composed::Composed;
use super::script_auto::AutoScriptManager;
use super::script_host::{MainScriptEvent, MainScriptHost};
use super::script_worker::{
    RuntimeMetadata, ScriptCandidatesSnapshot, ScriptRuntimeShared, ScriptWorkerCommand,
    ScriptWorkerOutput, WorkerReply, WorkerStart, WorkerTrigger,
};

/// 脚本窗口的输出端（UI 线程）：Router 把 `cloudime.window.*` 产出的请求交出去，窗口在那边建。
///
/// 没有 UI 的测试 / UI 没起来时用 [`NoopScriptWindowSink`]：请求直接丢掉，输入照常。
pub trait ScriptWindowSink: Send {
    /// 执行一次脚本窗口操作（按脚本产出的顺序）。
    fn script_window(&self, request: cloudime_script::WindowRequest);

    /// 同步显示脚本消息对话框，返回按钮下标。没有 UI 后端时返回 0。
    fn message_dialog(&self, _request: &cloudime_script::MessageDialogRequest) -> u8 {
        0
    }

    /// 同步显示脚本文本输入对话框，返回确认内容 / 取消时的缺省文本。没有 UI 后端时返回空串。
    fn text_input_dialog(&self, _request: &cloudime_script::TextInputDialogRequest) -> String {
        String::new()
    }

    /// 同步显示系统「另存为」文件对话框：返回选中的路径 / `Ok(None)`（取消）/ 失败原因。
    fn save_file_dialog(
        &self,
        _request: &cloudime_script::SaveFileDialogRequest,
    ) -> Result<Option<String>, String> {
        Err("没有 UI 线程，打不开另存为对话框".to_owned())
    }

    /// 同步执行脚本窗口里的篮子操作；没有 UI 后端时返回错误。
    fn basket(
        &self,
        _request: &cloudime_script::BasketRequest,
    ) -> Result<cloudime_script::BasketResult, String> {
        Err("脚本窗口宿主未就绪".to_owned())
    }

    /// 异步提示一次脚本运行期异常（不阻塞工人线程；脚本本身已经销毁）。
    fn script_failed(&self, _failure: &cloudime_script::ScriptFailure) {}
}

/// 什么都不做的窗口输出端（测试 / UI 没起来）。
pub struct NoopScriptWindowSink;

impl ScriptWindowSink for NoopScriptWindowSink {
    fn script_window(&self, _request: cloudime_script::WindowRequest) {}
}

/// 脚本对**这一拍**的要求：几张开给的表合并出来的结果。
#[derive(Debug, Default)]
pub(super) struct ScriptActions {
    /// 这一键不吃，原样交给应用。
    pub passthrough: bool,

    /// 吃掉这一键、上屏文本（是否带上已选文本由 [`CommitCommand`] 决定）。
    pub commit: Option<CommitCommand>,

    /// 候选窗里显示的一行提示。
    pub notice: Option<String>,

    /// 候选窗「额外内容」区：脚本直接写 / 清（`extra = …`）。
    pub extra: Option<ExtraCommand>,

    /// 候选重排：1 起的下标，按这个顺序排到前面。
    pub order: Vec<u32>,

    /// 候选显示改写：原下标（1 起）→ 显示文本。
    pub display: Vec<(u32, String)>,

    /// 脚本给的加权 / 降权（词文本 → 系数）；`None` = 不动，空的就是全清。
    pub adjust: Option<Vec<(String, f64)>>,

    /// 候选窗底部那一行在线翻译：脚本直接写 / 清（`online = …`）。
    pub online: Option<OnlineCommand>,

    /// 换主题（`theme = "Panic"`；`theme = false` 回本进程启动时配置里那份）。
    pub theme: Option<ThemeCommand>,

    /// 脚本调过 `cloudime.caret()`：下一拍请 DLL 量一次光标位置。
    pub caret: bool,

    /// 脚本调过 `cloudime.candidate.redraw()`：按最新状态重算这一屏。
    pub redraw: bool,

    /// 脚本调过 `cloudime.candidate.set_*`：本组句内改候选窗尺寸。
    pub size: SizeRequest,

    /// 脚本调过 `cloudime.candidate.highlight.set_text`：改当前高亮候选的显示文本
    /// （`None` = 没提，`Some(None)` = 恢复默认显示，`Some(Some(text))` = 改成 `text`）。
    pub highlight_text: Option<Option<String>>,

    /// 脚本调过 `cloudime.candidate.cancel(keep_input)`：
    /// `None` = 没提，`Some(false)` = 取消并关闭候选窗，`Some(true)` = 上屏已选文本并关闭。
    pub cancel: Option<bool>,
}

/// 脚本要上屏的文本：直接替换整个组句，或带上组句里已经选中的文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CommitCommand {
    /// `commit = "文本"`：当前组句作废，只上屏给的那段文本。
    Replace(String),

    /// `commit_with_selected = "文本"`：组句里已选文本 + 给的文本一起上屏。
    WithSelected(String),
}

impl CommitCommand {
    /// 把这条命令落成真正交给应用的文本（`selected` 是组句里已选文本）。
    pub(super) fn into_text(self, selected: &str) -> String {
        match self {
            Self::Replace(text) => text,
            Self::WithSelected(text) => format!("{selected}{text}"),
        }
    }
}

/// 「额外内容」区的一行：正文 + 可选角标（脚本的 `badge`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ExtraLine {
    pub text: String,
    pub badge: Option<String>,
}

/// 脚本对「额外内容」区的要求：写几行 / 清掉。
#[derive(Debug, Clone)]
pub(super) enum ExtraCommand {
    /// 清掉（`extra = false`）。
    Clear,

    /// 写这几行（空数组等同清掉）。
    Set(Vec<ExtraLine>),
}

/// 脚本要换的主题。
#[derive(Debug, Clone)]
pub(super) enum ThemeCommand {
    /// 回本进程启动时配置里的主题（`theme = false`）。
    Clear,

    /// 换到这份主题（`theme = "Panic"`）。
    Set(String),
}

impl ThemeCommand {
    /// `cloudime.apply_theme` 那个请求：`None` = 没提，`Some(None)` = 回本进程启动时那份，`Some(Some(名))` = 换到它。
    pub(super) fn from_request(request: Option<Option<String>>) -> Option<Self> {
        match request? {
            None => Some(Self::Clear),
            Some(name) => Some(Self::Set(name)),
        }
    }
}

/// 脚本对候选窗底部那一行（在线翻译）的要求。
#[derive(Debug, Clone)]
pub(super) enum OnlineCommand {
    /// 清掉那一行（`online = false`）。
    Clear,

    /// 写这一行（`online = "文本"` / `online = { text = …, state = … }`）。
    Set(OnlineLine),
}

impl ScriptActions {
    /// 把另一份已经合并好的动作并进来（后台副本按键结果用）；语义与表合并一致。
    pub(super) fn merge_actions(&mut self, other: Self) {
        if other.passthrough {
            self.passthrough = true;
        }
        if other.commit.is_some() {
            self.commit = other.commit;
        }
        if other.notice.is_some() {
            self.notice = other.notice;
        }
        if other.extra.is_some() {
            self.extra = other.extra;
        }
        if !other.order.is_empty() {
            self.order = other.order;
        }
        if !other.display.is_empty() {
            self.display = other.display;
        }
        if other.adjust.is_some() {
            self.adjust = other.adjust;
        }
        if other.online.is_some() {
            self.online = other.online;
        }
        if other.theme.is_some() {
            self.theme = other.theme;
        }
        self.caret |= other.caret;
        self.redraw |= other.redraw;
        if other.size.min_width.is_some() {
            self.size.min_width = other.size.min_width;
        }
        if other.size.page_size.is_some() {
            self.size.page_size = other.size.page_size;
        }
        if other.size.scale.is_some() {
            self.size.scale = other.size.scale;
        }
        if other.highlight_text.is_some() {
            self.highlight_text = other.highlight_text;
        }
        if other.cancel.is_some() {
            self.cancel = other.cancel;
        }
    }

    /// 有没有要改的东西。
    pub(super) fn is_empty(&self) -> bool {
        !self.passthrough
            && self.commit.is_none()
            && self.notice.is_none()
            && self.extra.is_none()
            && self.order.is_empty()
            && self.display.is_empty()
            && self.adjust.is_none()
            && self.online.is_none()
            && self.theme.is_none()
            && !self.caret
            && !self.redraw
            && self.size.is_empty()
            && self.highlight_text.is_none()
            && self.cancel.is_none()
    }

    /// 把一张返回的表并进来：认得的键逐个读，读不动的（类型不对）记一条日志当没写。
    pub(super) fn merge(&mut self, table: &mlua::Table) {
        if let Some(value) = read_bool(table, "passthrough") {
            self.passthrough = value;
        }
        if let Some(value) = read_string(table, "commit") {
            self.commit = Some(CommitCommand::Replace(value));
        }
        if let Some(value) = read_string(table, "commit_with_selected") {
            self.commit = Some(CommitCommand::WithSelected(value));
        }
        if let Some(value) = read_string(table, "notice") {
            self.notice = Some(value);
        }
        if let Some(value) = field(table, "extra") {
            self.extra = read_extra(&value);
        }
        if let Some(value) = field(table, "order") {
            match value {
                mlua::Value::Table(order) => self.order = read_order(&order),
                value => wrong_type("order", &value),
            }
        }
        if let Some(value) = field(table, "display") {
            match value {
                mlua::Value::Table(display) => self.display = read_display(&display),
                value => wrong_type("display", &value),
            }
        }
        if let Some(value) = field(table, "adjust") {
            match value {
                mlua::Value::Table(adjust) => self.adjust = Some(read_adjustments(&adjust)),
                value => wrong_type("adjust", &value),
            }
        }
        if let Some(value) = field(table, "online") {
            self.online = read_online(&value);
        }
        if let Some(value) = field(table, "theme") {
            self.theme = read_theme(&value);
        }
    }
}

/// 读一个布尔项：表里没写（`nil`）返回 `None`，类型不对记一条日志也当没写。
fn read_bool(table: &mlua::Table, key: &str) -> Option<bool> {
    match field(table, key)? {
        mlua::Value::Boolean(value) => Some(value),
        value => {
            wrong_type(key, &value);
            None
        }
    }
}

/// 读一个字符串项：同上。**不让 Lua 把数字悄悄转成字符串**（`commit = 42` 是写错了，不是想上屏 "42"）。
fn read_string(table: &mlua::Table, key: &str) -> Option<String> {
    match field(table, key)? {
        mlua::Value::String(value) => value.to_str().ok().map(|text| text.to_owned()),
        value => {
            wrong_type(key, &value);
            None
        }
    }
}

/// `online = "文本"` / `online = false` / `online = { text = "…", state = "waiting" }`：
/// 候选窗底部那一行（在线翻译）由脚本直接写；`false` / `nil` 是清掉。
fn read_online(value: &mlua::Value) -> Option<OnlineCommand> {
    match value {
        mlua::Value::Boolean(false) | mlua::Value::Nil => Some(OnlineCommand::Clear),
        mlua::Value::String(text) => match text.to_str() {
            Ok(text) => Some(OnlineCommand::Set(OnlineLine {
                text: text.to_owned(),
                state: OnlineState::Done,
            })),
            Err(_) => {
                wrong_type("online", value);
                None
            }
        },
        mlua::Value::Table(table) => {
            // 表里没写 `text` 就当没写这一项
            let text = read_string(table, "text")?;
            let state = match read_string(table, "state").as_deref() {
                None | Some("result") => OnlineState::Done,
                Some("waiting") => OnlineState::Waiting,
                Some("error") => OnlineState::Failed,
                Some(other) => {
                    tracing::warn!(
                        state = other,
                        "脚本给的 online.state 不认识，按 result 处理"
                    );
                    OnlineState::Done
                }
            };
            Some(OnlineCommand::Set(OnlineLine { text, state }))
        }
        value => {
            wrong_type("online", value);
            None
        }
    }
}

/// `extra = "文本"` / `{ text = "…", badge = "云" }` / `{ "第一行", { text = "…" } }` / `false`：
/// 候选窗「额外内容」区由脚本直接写 / 清。
fn read_extra(value: &mlua::Value) -> Option<ExtraCommand> {
    match value {
        mlua::Value::Boolean(false) | mlua::Value::Nil => Some(ExtraCommand::Clear),
        mlua::Value::String(text) => match text.to_str() {
            Ok(text) => Some(ExtraCommand::Set(vec![ExtraLine {
                text: text.to_owned(),
                badge: None,
            }])),
            Err(_) => {
                wrong_type("extra", value);
                None
            }
        },
        mlua::Value::Table(table) => {
            if field(table, "text").is_some() {
                return read_extra_line(table).map(|line| ExtraCommand::Set(vec![line]));
            }
            let mut lines = Vec::new();
            for item in table.sequence_values::<mlua::Value>() {
                match item {
                    Ok(mlua::Value::String(text)) => match text.to_str() {
                        Ok(text) => lines.push(ExtraLine {
                            text: text.to_owned(),
                            badge: None,
                        }),
                        Err(error) => {
                            tracing::warn!(%error, "脚本给的 extra 不是合法 UTF-8，跳过")
                        }
                    },
                    Ok(mlua::Value::Table(line)) => {
                        if let Some(line) = read_extra_line(&line) {
                            lines.push(line);
                        }
                    }
                    Ok(other) => wrong_type("extra 里的一项", &other),
                    Err(error) => {
                        tracing::warn!(%error, "脚本返回的 extra 读不动，后面的丢掉");
                        break;
                    }
                }
            }
            Some(ExtraCommand::Set(lines))
        }
        value => {
            wrong_type("extra", value);
            None
        }
    }
}

/// 额外内容的一行 `{ text = "…", badge = "…" }`；`badge` 可省。
fn read_extra_line(table: &mlua::Table) -> Option<ExtraLine> {
    let text = match field(table, "text")? {
        mlua::Value::String(text) => text.to_str().ok()?.to_owned(),
        value => {
            wrong_type("extra.text", &value);
            return None;
        }
    };
    let badge = match field(table, "badge") {
        None | Some(mlua::Value::Boolean(false)) | Some(mlua::Value::Nil) => None,
        Some(mlua::Value::String(badge)) => badge
            .to_str()
            .ok()
            .map(|badge| badge.to_owned())
            .filter(|badge| !badge.is_empty()),
        Some(value) => {
            wrong_type("extra.badge", &value);
            None
        }
    };
    Some(ExtraLine { text, badge })
}

/// `theme = "Panic"`（换到它）/ `theme = false`（回配置里的主题）：脚本换主题。
fn read_theme(value: &mlua::Value) -> Option<ThemeCommand> {
    match value {
        mlua::Value::Boolean(false) | mlua::Value::Nil => Some(ThemeCommand::Clear),
        mlua::Value::String(name) => match name.to_str() {
            Ok(name) => Some(ThemeCommand::Set(name.to_owned())),
            Err(_) => {
                wrong_type("theme", value);
                None
            }
        },
        value => {
            wrong_type("theme", value);
            None
        }
    }
}

/// `order = {2, 1}`：1 起的下标（不是正整数的跳过）。
fn read_order(table: &mlua::Table) -> Vec<u32> {
    let mut order = Vec::new();
    for item in table.sequence_values::<mlua::Value>() {
        let Ok(value) = item else {
            tracing::warn!("脚本返回的候选顺序读不动，后面的丢掉");
            break;
        };
        match value {
            mlua::Value::Integer(index) if index > 0 => order.push(index as u32),
            value => wrong_type("order 里的一项", &value),
        }
    }
    order
}

/// `display = {[1] = "译①"}`：1 起的下标 → 显示文本。
fn read_display(table: &mlua::Table) -> Vec<(u32, String)> {
    let mut display = Vec::new();
    for entry in table.pairs::<mlua::Value, mlua::Value>() {
        match entry {
            Ok((mlua::Value::Integer(index), mlua::Value::String(text))) if index > 0 => match text
                .to_str()
            {
                Ok(text) => display.push((index as u32, text.to_owned())),
                Err(error) => tracing::warn!(%error, index, "脚本给的候选显示不是合法 UTF-8，跳过"),
            },
            Ok((key, _value)) => wrong_type("display 的键", &key),
            Err(error) => {
                tracing::warn!(%error, "脚本返回的候选显示读不动，后面的丢掉");
                break;
            }
        }
    }
    display
}

/// `adjust = {["云朵"] = 2.0, ["今天"] = 0.5}`：词文本 → 系数（大于 1 加权、小于 1 降权）。
fn read_adjustments(table: &mlua::Table) -> Vec<(String, f64)> {
    let mut adjustments = Vec::new();
    for entry in table.pairs::<mlua::Value, mlua::Value>() {
        match entry {
            Ok((mlua::Value::String(word), value)) => {
                let Some(factor) = number(&value) else {
                    wrong_type("adjust 的系数", &value);
                    continue;
                };
                match word.to_str() {
                    Ok(word) => adjustments.push((word.to_owned(), factor)),
                    Err(error) => {
                        tracing::warn!(%error, "脚本给的加权里的词不是合法 UTF-8，跳过")
                    }
                }
            }
            Ok((key, _value)) => wrong_type("adjust 的键", &key),
            Err(error) => {
                tracing::warn!(%error, "脚本返回的加权读不动，后面的丢掉");
                break;
            }
        }
    }
    adjustments
}

/// Lua 的数字：整数与浮点都算。
fn number(value: &mlua::Value) -> Option<f64> {
    match value {
        mlua::Value::Integer(value) => Some(*value as f64),
        mlua::Value::Number(value) => Some(*value),
        _ => None,
    }
}

/// 取原始值（不走元表的 `__index`）：表里没写（`nil`）返回 `None`。
fn field(table: &mlua::Table, key: &str) -> Option<mlua::Value> {
    match table.raw_get::<mlua::Value>(key) {
        Ok(mlua::Value::Nil) => None,
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!(%error, key, "脚本返回值里这一项读不动，当没写");
            None
        }
    }
}

fn wrong_type(key: &str, value: &mlua::Value) {
    tracing::warn!(
        key,
        kind = value.type_name(),
        "脚本返回值里这一项类型不对，当没写"
    );
}

/// `caret` 事件的载荷：屏幕坐标一律换算成**点**（与 `win:show{ x, y }` / 内容坐标同一单位）。
pub(super) fn caret_payload(lua: &mlua::Lua, rect: ScreenRect) -> mlua::Result<mlua::Table> {
    let point = POINT {
        x: rect.left,
        y: rect.top,
    };
    let dpi = crate::ui::dpi_near(point).unwrap_or(96).max(1);
    let scale = dpi as f32 / 96.0;
    let work = crate::ui::work_area_near(point);
    let payload = lua.create_table()?;
    for (key, value) in [
        ("left", rect.left),
        ("top", rect.top),
        ("right", rect.right),
        ("bottom", rect.bottom),
        ("work_left", work.left),
        ("work_top", work.top),
        ("work_right", work.right),
        ("work_bottom", work.bottom),
    ] {
        payload.set(key, value as f32 / scale)?;
    }
    payload.set("scale", scale)?;
    Ok(payload)
}

impl Router {
    /// 把一次光标位置只派给主运行时的 `caret` 处理函数（系统热键没法走 DLL 的 `want_caret`
    /// 那一拍时用它补发缓存的上次光标矩形）。
    pub(super) fn post_caret_to_main_scripts(&mut self, rect: ScreenRect) {
        if self.scripts.has_handlers("caret") {
            self.sync_script_snapshot();
            let app = self.focused_app().map(str::to_owned);
            self.scripts.post(MainScriptEvent::Caret { rect, app });
        }
    }

    /// 脚本要的光标位置到了（DLL 量到的插入点，`ClientMessage::Caret`）：派给 `caret` 处理函数，
    /// 再把它们建 / 改 / 收窗口的请求转给 UI 线程。
    pub(super) fn dispatch_caret_to_scripts(&mut self, rect: ScreenRect) {
        self.post_caret_to_main_scripts(rect);
        // 后台实例调过 `cloudime.caret()`：DLL 量回来的光标位置只派给请求过它的实例。
        let waiters = std::mem::take(&mut self.background_caret_waiters);
        if waiters.is_empty() {
            return;
        }
        self.sync_script_snapshot();
        for instance in waiters {
            if !self
                .script_pool
                .send_command(instance, ScriptWorkerCommand::Caret { rect })
            {
                tracing::trace!(
                    instance = instance.raw(),
                    "后台脚本 worker 已退出，caret 事件忽略"
                );
            }
        }
    }

    /// 全部脚本加载完，可以开始派发事件了。没人关心 `startup` 就什么都不做。
    pub(super) fn dispatch_startup_to_scripts(&mut self) {
        if !self.scripts.has_handlers("startup") {
            return;
        }
        self.sync_script_snapshot();
        let timeout = self.script_sync_timeout;
        // `startup` 的返回值还没有约定，读了也没处用，丢掉；窗口请求照常转给 UI。
        if let Some(mut reply) = self.scripts.request(MainScriptEvent::Startup, timeout) {
            self.settle_main_failures(reply.metadata, reply.failures, &mut reply.windows);
            if reply.actions.caret {
                self.main_caret_wanted = true;
            }
            self.forward_script_windows(reply.windows);
        }
    }

    /// 运行期异常：弹提示框、关闭这个实例的窗口、把它从脚本池与元数据里移除，
    /// 同一进程里的其他脚本照常运行。
    fn fail_script(&mut self, failure: ScriptFailure) {
        tracing::error!(
            script = %failure.name,
            folder = %failure.id,
            instance = failure.instance_id.raw(),
            event = %failure.event,
            message = %failure.message,
            "脚本运行异常，从脚本池销毁"
        );
        self.auto_scripts.remove_failed(failure.instance_id);
        let windows = self.script_pool.remove_instance(failure.instance_id);
        self.background_caret_waiters.remove(&failure.instance_id);
        if self.background_caret_waiters.is_empty() {
            self.background_caret_wanted = false;
        }
        if let Some((window, _)) = &self.focused_script_window
            && windows.contains(window)
        {
            self.focused_script_window = None;
        }
        let close_requests = windows
            .into_iter()
            .map(cloudime_script::WindowRequest::Close)
            .collect();
        self.forward_script_windows(close_requests);
        if self.script_windows_ready {
            self.script_windows
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .script_failed(&failure);
        } else {
            self.pending_script_failures.push(failure);
        }
        self.refresh_script_v_mode();
        self.sync_system_hotkeys();
    }

    fn settle_main_failures(
        &mut self,
        metadata: Option<RuntimeMetadata>,
        failures: Vec<ScriptFailure>,
        windows: &mut Vec<cloudime_script::WindowRequest>,
    ) {
        if let Some(metadata) = metadata {
            self.scripts.apply_metadata(metadata);
        }
        if failures.is_empty() {
            self.sync_system_hotkeys();
            return;
        }
        windows.retain(|request| match request {
            cloudime_script::WindowRequest::Create(_, spec) => !failures
                .iter()
                .any(|failure| failure.instance_id == spec.script_instance),
            cloudime_script::WindowRequest::CreateAuxiliary(_, spec) => !failures
                .iter()
                .any(|failure| failure.instance_id == spec.script_instance),
            _ => true,
        });
        for failure in failures {
            self.fail_script(failure);
        }
        self.sync_system_hotkeys();
    }

    fn refresh_script_v_mode(&mut self) {
        let mut v_mode = self.scripts.v_mode().to_vec();
        v_mode.extend_from_slice(self.auto_scripts.v_mode());
        self.engine.set_script_v_mode(v_mode);
    }

    /// 后台副本自己的窗口拿到焦点时，找它的实例和脚本身份。
    fn focused_background_key_owner(&self) -> Option<(ScriptInstanceId, String)> {
        let (window, _) = self.focused_script_window.as_ref()?;
        let instance = self.script_pool.owner_of_window(*window)?;
        if !self.script_pool.is_background_running(instance) {
            return None;
        }
        let folder = self.script_pool.instance(instance)?.folder.clone();
        let listens = self.scripts.script_infos().iter().any(|info| {
            info.id.eq_ignore_ascii_case(&folder)
                && info.trigger == TriggerCondition::CombinationKey
        });
        listens.then_some((instance, folder))
    }

    /// 先把按键交给后台副本自己的 worker；通道断开（worker 已退出）返回 `None`，
    /// 调用方据此回退主运行时。
    fn start_background_key(
        &self,
        instance: ScriptInstanceId,
        event: &KeyEvent,
    ) -> Option<mpsc::Receiver<WorkerReply>> {
        let (reply, response) = mpsc::channel();
        let app = self.focused_app().map(str::to_owned);
        let command = ScriptWorkerCommand::KeyEvent {
            event: *event,
            app,
            mode: self.mode,
            composing: self.composed.is_some(),
            highlight: self.highlighted_text(),
            script_window: self.focused_script_window.clone(),
            cloud_commit: false,
            reply,
        };
        self.script_pool
            .send_command(instance, command)
            .then_some(response)
    }

    /// 等后台 worker 回信；超时 / 断开返回 `None`，由调用方回退主运行时。
    fn wait_background_key(
        &self,
        instance: ScriptInstanceId,
        response: mpsc::Receiver<WorkerReply>,
    ) -> Option<WorkerReply> {
        match response.recv_timeout(self.script_sync_timeout) {
            Ok(reply) => Some(reply),
            Err(error) => {
                tracing::warn!(
                    %error,
                    instance = instance.raw(),
                    "后台脚本按键处理超时 / 断开，回退主运行时"
                );
                None
            }
        }
    }

    /// 把一次按键派给脚本，合并出这一拍要改的东西。
    ///
    /// **没有任何脚本关心 `key` 时直接空手而归**（一次查表就返回）：没脚本就走老路，
    /// 按键路径上不该多花一点（连载荷都不拼）。
    pub(super) fn script_actions(&mut self, event: &KeyEvent) -> ScriptActions {
        let app = self.focused_app().map(str::to_owned);
        let composing = self.composed.is_some();
        let highlight = self.highlighted_text();
        self.script_actions_for(event, app, composing, highlight)
    }

    /// 与 [`Self::script_actions`] 相同，但用调用方给的按键上下文（系统级热键没有 TSF 会话：
    /// `app` 由前台窗口补齐，`composing` / `highlight` 按当前状态填）。
    pub(super) fn script_actions_for(
        &mut self,
        event: &KeyEvent,
        app: Option<String>,
        composing: bool,
        highlight: String,
    ) -> ScriptActions {
        // 只有自动触发脚本处理按键时也要刷新共享快照（`highlight.get_text()` / `is_showing()` 读它）。
        self.sync_script_snapshot();
        let background_owner = self.focused_background_key_owner();
        // 先真正把按键交给后台 worker：只有它接住了，才跳过主运行时里同文件夹的副本；
        // worker 已退出 / 通道断开时回退主运行时。
        let background = background_owner.and_then(|(instance, folder)| {
            self.start_background_key(instance, event)
                .map(|response| (instance, folder, response))
        });
        let mode = self.mode;
        let script_window = self.focused_script_window.clone();
        // 云输入上屏键：只在组句里、额外内容上有云候选、按键对上某个 `cloud_input` 脚本声明的快捷键、
        // 而且没有和输入法 / 别的脚本的快捷键冲突时才派给云输入脚本；冲突时这一键照常走别的快捷键。
        let cloud_commit = self.cloud_commit_event(event, composing);
        let main_event =
            |exclude_file: Option<String>, only_file: Option<String>| MainScriptEvent::Key {
                event: *event,
                app: app.clone(),
                mode,
                composing,
                highlight: highlight.clone(),
                script_window: script_window.clone(),
                cloud_commit,
                only_file,
                exclude_file,
            };
        let mut actions = ScriptActions::default();
        let mut windows = Vec::new();
        if self.scripts.has_handlers("key") {
            let excluded = background.as_ref().map(|(_, folder, _)| folder.clone());
            let timeout = self.script_sync_timeout;
            if let Some(mut reply) = self.scripts.request(main_event(excluded, None), timeout) {
                self.settle_main_failures(reply.metadata, reply.failures, &mut reply.windows);
                actions.merge_actions(reply.actions);
                windows.extend(reply.windows);
            }
        }
        let timeout = self.script_sync_timeout;
        let auto = self.auto_scripts.request_key(
            super::script_auto::AutoKeyInput {
                event,
                app: app.as_deref(),
                mode,
                composing,
                highlight: &highlight,
                script_window: script_window.clone(),
                cloud_commit,
            },
            timeout,
        );
        for failure in auto.failures {
            self.fail_script(failure);
        }
        if !auto.caret_instances.is_empty() {
            self.background_caret_wanted = true;
            self.background_caret_waiters.extend(auto.caret_instances);
        }
        actions.merge_actions(auto.actions);
        windows.extend(auto.windows);
        if let Some((instance, folder, response)) = background {
            if let Some(reply) = self.wait_background_key(instance, response) {
                if !reply.failures.is_empty() {
                    for failure in reply.failures {
                        self.fail_script(failure);
                    }
                } else {
                    if reply.actions.caret {
                        self.background_caret_waiters.insert(instance);
                    }
                    actions.merge_actions(reply.actions);
                    windows.extend(reply.windows);
                }
            } else if self.scripts.has_handlers("key") {
                // 超时 / worker 在按键处理中途退出：主运行时里同文件夹的副本接手这一键。
                let timeout = self.script_sync_timeout;
                if let Some(mut reply) = self
                    .scripts
                    .request(main_event(None, Some(folder)), timeout)
                {
                    self.settle_main_failures(reply.metadata, reply.failures, &mut reply.windows);
                    actions.merge_actions(reply.actions);
                    windows.extend(reply.windows);
                }
            }
        }
        // 脚本在 `key` 处理函数里建 / 改 / 收窗口：这一拍结束前转给 UI 线程
        self.forward_script_windows(windows);
        actions
    }

    /// 合并主运行时与自动触发后台实例的元数据：DLL 输入设置 / 脚本前文 / 候选事件都要看两边。
    pub(super) fn has_any_script_handlers(&self) -> bool {
        self.scripts.has_any_handlers() || self.auto_scripts.has_any_handlers()
    }

    pub(super) fn has_candidate_scripts(&self) -> bool {
        self.scripts.has_handlers("candidates") || self.auto_scripts.has_handlers("candidates")
    }

    pub(super) fn script_wanted_keys(&self) -> Vec<u32> {
        let mut keys = self.scripts.wanted_keys();
        keys.extend(self.auto_scripts.wanted_keys());
        keys.sort_unstable();
        keys.dedup();
        keys
    }

    pub(super) fn script_combination_hotkeys(&self) -> Vec<(u8, u32)> {
        let mut hotkeys = self.scripts.combination_hotkeys();
        hotkeys.extend(self.auto_scripts.combination_hotkeys());
        hotkeys.retain(|(modifiers, _)| *modifiers != 0);
        hotkeys.sort_unstable();
        hotkeys.dedup();
        hotkeys
    }

    pub(super) fn script_combination_masks(&self) -> u16 {
        self.scripts.combination_key_masks() | self.auto_scripts.combination_masks()
    }

    pub(super) fn script_wants_surrounding_text(&self) -> bool {
        self.scripts.wants_surrounding_text() || self.auto_scripts.wants_surrounding_text()
    }

    /// 当前所有脚本（主运行时 + 自动触发池）的清单信息。
    fn all_script_infos(&self) -> impl Iterator<Item = &cloudime_script::ScriptInfo> {
        self.scripts
            .script_infos()
            .iter()
            .chain(self.auto_scripts.script_infos())
    }

    /// 所有 `cloud_input` 脚本声明的上屏组合键（只含带修饰键的组合，排序去重）；DLL 在组句里送来。
    pub(super) fn cloud_input_hotkeys(&self) -> Vec<(u8, u32)> {
        let mut hotkeys = Vec::new();
        for info in self.all_script_infos() {
            if info.trigger != TriggerCondition::CloudInput || info.combination_modifiers == 0 {
                continue;
            }
            for key in &info.wanted_keys {
                hotkeys.push((info.combination_modifiers, *key));
            }
        }
        hotkeys.sort_unstable();
        hotkeys.dedup();
        hotkeys
    }

    /// 这一键现在是不是可以派给 `cloud_input` 脚本的上屏键：
    /// 正在组句、额外内容上有云候选、对上某个云输入脚本声明的快捷键，且不和输入法 / 别的脚本冲突。
    fn cloud_commit_event(&self, event: &KeyEvent, composing: bool) -> bool {
        if !composing || self.extra.is_empty() {
            return false;
        }
        let mask = event.modifiers.mask() as u8;
        let virtual_key = event.virtual_key;
        let cloud_matches = self
            .all_script_infos()
            .filter(|info| {
                info.trigger == TriggerCondition::CloudInput
                    && info.combination_modifiers == mask
                    && info.wanted_keys.contains(&virtual_key)
            })
            .count();
        if cloud_matches != 1
            || cloudime_script::is_reserved_combination(mask, virtual_key)
            || (self.config.key_map_reference
                == cloudime_platform::input_schemes::KeyMapReference::Hotkey
                && self.config.key_map_hotkey.modifiers.mask() == u16::from(mask)
                && self.config.key_map_hotkey.key.virtual_key() == virtual_key)
        {
            return false;
        }
        !self.all_script_infos().any(|info| {
            info.trigger == TriggerCondition::CombinationKey
                && info.combination_modifiers == mask
                && info.wanted_keys.contains(&virtual_key)
        })
    }

    /// 取走脚本（主运行时或后台 worker）要的光标位置请求：下一次按键顺路请 DLL 量。
    pub(super) fn take_script_caret_request(&mut self) -> bool {
        let main = std::mem::take(&mut self.main_caret_wanted);
        let background = std::mem::take(&mut self.background_caret_wanted);
        main || background
    }

    /// i 模式运行一个脚本；返回值里的 `commit` 交给调用方上屏。
    ///
    /// `manual` 脚本收 `manual` 事件；带修饰键的组合键脚本（清单 `show_in_i_mode = true`）
    /// 按它声明的第一组键合成一次 `key` 事件，让原来的键处理函数直接跑一遍。
    ///
    /// 只在主脚本运行时上同步执行；脚本期间产生的窗口 / 主题 / 提示等动作按普通规则落地。
    pub(super) fn run_manual_script(&mut self, id: &str) -> Option<String> {
        let Some(info) = self
            .scripts
            .script_infos()
            .iter()
            .find(|info| info.id.eq_ignore_ascii_case(id))
            .cloned()
        else {
            tracing::warn!(id, "找不到这个脚本");
            return None;
        };
        let app = self.focused_app().map(str::to_owned);
        let event = match info.trigger {
            TriggerCondition::Manual => MainScriptEvent::Manual {
                app,
                file: info.id.clone(),
                entry: info.file.clone(),
                only_file: Some(id.to_owned()),
            },
            TriggerCondition::CombinationKey => {
                let Some(vk) = info.wanted_keys.first().copied() else {
                    tracing::warn!(id, "组合键脚本没有声明 keys，i 模式无法运行");
                    return None;
                };
                let mask = info.combination_modifiers;
                let modifiers = modifiers_from_mask(mask);
                MainScriptEvent::Key {
                    event: KeyEvent::new(vk, None, modifiers),
                    app,
                    mode: self.mode,
                    composing: false,
                    highlight: String::new(),
                    script_window: self.focused_script_window.clone(),
                    cloud_commit: false,
                    only_file: Some(id.to_owned()),
                    exclude_file: None,
                }
            }
            _ => {
                tracing::warn!(id, "自动触发脚本不会在 i 模式里运行");
                return None;
            }
        };
        self.sync_script_snapshot();
        let timeout = self.script_sync_timeout;
        let mut reply = self.scripts.request(event, timeout)?;
        self.settle_main_failures(reply.metadata, reply.failures, &mut reply.windows);
        if reply.actions.caret {
            self.main_caret_wanted = true;
        }
        if let Some(keep_input) = reply.actions.cancel {
            let selected = self.cancel_composition(keep_input);
            self.forward_script_windows(reply.windows);
            return selected;
        }
        self.apply_manual_actions(&reply.actions);
        if reply.actions.redraw {
            self.recompose();
        }
        self.apply_size_request(reply.actions.size);
        self.forward_script_windows(reply.windows);
        reply.actions.commit.map(|command| {
            let selected = self.engine.composition().selected_text();
            command.into_text(&selected)
        })
    }

    /// Shift+数字：每个脚本最多只有一个运行实例；已有实例（主运行时里的那份）就直接复用它，
    /// 不再新开 Lua 状态 / 窗口。只有找不到任何运行实例时才走后台 worker 兜底。
    pub(super) fn spawn_manual_script(&mut self, id: &str) {
        if self.script_pool.has_running_folder(id) {
            tracing::debug!(id, "脚本已有运行实例，单实例规则下复用该实例");
            let _ = self.run_manual_script(id);
            return;
        }
        let Some(dir) = &self.config.scripts_dir else {
            tracing::warn!(id, "没有脚本目录，i 模式无法后台运行");
            return;
        };
        let Some(info) = self
            .scripts
            .script_infos()
            .iter()
            .find(|info| info.id.eq_ignore_ascii_case(id))
        else {
            tracing::warn!(id, "找不到这个脚本的入口文件");
            return;
        };
        let path = dir.join(&info.id).join(&info.file);
        if !info.i_mode {
            tracing::warn!(id, "自动触发脚本不会在 i 模式里运行");
            return;
        }
        let id = info.id.clone();
        let name = info.name.clone();
        let entry = info.file.clone();
        let trigger = match info.trigger {
            TriggerCondition::CombinationKey => {
                let Some(vk) = info.wanted_keys.first().copied() else {
                    tracing::warn!(id, "组合键脚本没有声明 keys，i 模式无法后台运行");
                    return;
                };
                WorkerTrigger::Key(KeyEvent::new(
                    vk,
                    None,
                    modifiers_from_mask(info.combination_modifiers),
                ))
            }
            TriggerCondition::Manual => WorkerTrigger::Manual { entry },
            _ => {
                tracing::warn!(id, "自动触发脚本不会在 i 模式里运行");
                return;
            }
        };
        let mode = self.mode;
        let app = self.focused_app().map(str::to_owned);
        self.sync_script_snapshot();
        let shared = self.script_runtime_shared();
        let (command_sender, command_receiver) = mpsc::channel();
        let instance = self
            .script_pool
            .start_background(&id, &name, command_sender);
        tracing::info!(
            script = %name,
            folder = %id,
            instance = instance.raw(),
            "i 模式后台脚本已启动"
        );
        let job = WorkerStart {
            instance,
            folder: id.clone(),
            path,
            app,
            mode,
            trigger,
            surrounding: shared.surrounding(),
            viewport: shared.viewport(),
            ready: None,
        };
        if !self.script_workers.submit(
            job,
            command_receiver,
            self.background_sender.clone(),
            shared,
        ) {
            tracing::error!(
                script = %name,
                folder = %id,
                instance = instance.raw(),
                "后台脚本池已关闭，无法启动 worker"
            );
            self.script_pool.finish_background(instance);
        }
    }

    /// 运行手动脚本后的动作：没有按键语义，`passthrough` / `commit` 由调用方处理。
    fn apply_manual_actions(&mut self, actions: &ScriptActions) {
        if let Some(adjustments) = &actions.adjust {
            self.engine
                .set_word_adjustments(adjustments.iter().cloned());
        }
        if actions.notice.is_some() {
            self.notice = actions.notice.clone();
        }
        self.apply_extra_actions(actions);
        self.apply_online_actions(actions);
        if let Some(command) = &actions.theme {
            self.apply_script_theme(Some(command.clone()));
        }
    }

    /// 引擎排完候选之后把这一屏交给脚本：`order` 改顺序、`display` 改显示。
    ///
    /// 改的是 `composed` 里那份布局本身（**不绕开引擎**）：之后的方向键、数字键、鼠标点选都按新顺序走，
    /// 选中第几个仍然由 Engine 去上屏 / 并进组句。高亮跟着原来那个候选走。
    pub(super) fn let_scripts_reorder_candidates(&mut self) {
        let (page_size, candidates, pinyin, weights) = {
            let Some(Composed::Candidates { layout, .. }) = self.composed.as_ref() else {
                return;
            };
            (
                layout.page_size(),
                layout.local().to_vec(),
                self.engine.raw_preedit().text,
                self.candidate_weights.clone(),
            )
        };
        self.sync_script_snapshot();
        let app = self.focused_app().map(str::to_owned);
        let timeout = self.script_sync_timeout;
        let mut merged = ScriptActions::default();
        let mut windows = Vec::new();
        if self.scripts.has_handlers("candidates") {
            let event = MainScriptEvent::Candidates {
                app: app.clone(),
                pinyin: pinyin.clone(),
                candidates: candidates.clone(),
                weights: weights.clone(),
            };
            if let Some(mut reply) = self.scripts.request(event, timeout) {
                self.settle_main_failures(reply.metadata, reply.failures, &mut reply.windows);
                if reply.actions.caret {
                    self.main_caret_wanted = true;
                }
                merged.merge_actions(reply.actions);
                windows.extend(reply.windows);
            }
        }
        let auto = self.auto_scripts.request_candidates(
            app.as_deref(),
            &pinyin,
            &candidates,
            &weights,
            timeout,
        );
        for failure in auto.failures {
            self.fail_script(failure);
        }
        if !auto.caret_instances.is_empty() {
            self.background_caret_wanted = true;
            self.background_caret_waiters.extend(auto.caret_instances);
        }
        merged.merge_actions(auto.actions);
        windows.extend(auto.windows);
        if merged.is_empty() && windows.is_empty() {
            return;
        }
        if let Some(keep_input) = merged.cancel {
            let selected = self.cancel_composition(keep_input);
            if selected.is_some() {
                self.pending_commit = selected;
            }
            self.reconcile_candidates(&self.self_drawn_frame());
            self.forward_script_windows(windows);
            return;
        }
        // 这一拍也认 `notice` / `adjust`（HTTP 回调那一拍同理）：`adjust` 影响下一次查询，
        // `passthrough` / `commit` 得有按键才行，这里没有，记一条日志当没写。
        self.apply_common_actions(&merged);
        self.apply_candidate_actions(&merged, candidates, page_size);
        // 这一拍本来就是「重算」来的：`redraw()` / 改尺寸 / 主题请求已随回信带回来，
        // 这里不再重复重算；窗口请求照常转给 UI。
        self.forward_script_windows(windows);
    }

    /// 两个「非按键」时机（`candidates` 事件、HTTP 回调）共用的那几项：提示与加权 / 降权。
    ///
    /// `passthrough` / `commit` 要有按键才谈得上，给了就记一条日志忽略。
    fn apply_common_actions(&mut self, actions: &ScriptActions) {
        if actions.passthrough || actions.commit.is_some() {
            tracing::warn!(
                "脚本在没有按键的那一拍给了 passthrough / commit / commit_with_selected：忽略"
            );
        }
        if let Some(adjustments) = &actions.adjust {
            self.engine
                .set_word_adjustments(adjustments.iter().cloned());
        }
        if actions.notice.is_some() {
            self.notice = actions.notice.clone();
        }
        if let Some(command) = &actions.theme {
            self.apply_script_theme(Some(command.clone()));
        }
        self.apply_extra_actions(actions);
        self.apply_online_actions(actions);
    }

    /// 脚本给的「额外内容」区：`extra = "…"` / `{ text = …, badge = … }` / 数组 / `false`。
    pub(super) fn apply_extra_actions(&mut self, actions: &ScriptActions) {
        let Some(command) = &actions.extra else {
            return;
        };
        if !self.composing() {
            self.extra.clear();
            return;
        }
        match command {
            ExtraCommand::Clear => self.extra.clear(),
            ExtraCommand::Set(lines) => {
                self.extra = lines
                    .iter()
                    .map(|line| ExtraLine {
                        text: line.text.clone(),
                        badge: line.badge.clone(),
                    })
                    .collect();
            }
        }
    }

    /// 脚本给的「在线翻译那一行」：`online = "文本"` / `{ text = …, state = … }` / `false`（清掉）。
    pub(super) fn apply_online_actions(&mut self, actions: &ScriptActions) {
        let Some(command) = &actions.online else {
            return;
        };
        match command {
            OnlineCommand::Clear => self.online.clear(),
            OnlineCommand::Set(line) => {
                // 记下「这是给哪个候选写的」：`Ctrl + 反引号` 只认还对应着当前高亮候选的那一行
                let word = self.highlighted_text();
                self.online.set(line.clone(), word);
            }
        }
    }

    /// 脚本设的候选窗尺寸回到配置值（组句结束时调）：它只活在一次组句里，与 `Ctrl + 滚轮` 同级。
    pub(super) fn clear_script_size(&mut self) {
        if self.config.script_min_width.is_none()
            && self.config.script_page_size.is_none()
            && self.config.script_scale.is_none()
        {
            return;
        }
        self.config.script_min_width = None;
        self.config.script_page_size = None;
        self.config.script_scale = None;
        let settings = self.config.render_settings();
        self.candidates.configure(settings);
    }

    /// 脚本要的候选窗尺寸（`cloudime.candidate.set_min_width` / `set_page_size` / `set_scale`）：
    /// **只在本次组句内有效**（`Router::reset_composition` 回配置值）。
    ///
    /// 最小宽度与缩放折进 [`RenderSettings`]（变了才重新下发，窗口自己按新设置重画）；
    /// 一页候选数要重排（`recompose`）才看得见。
    pub(super) fn apply_size_request(&mut self, request: SizeRequest) {
        if request.is_empty() {
            return;
        }
        let before = self.config.render_settings();
        if let Some(width) = request.min_width {
            self.config.script_min_width = width;
        }
        if let Some(scale) = request.scale {
            self.config.script_scale = scale;
        }
        if let Some(count) = request.page_size {
            self.config.script_page_size = count;
        }
        let settings = self.config.render_settings();
        if settings != before {
            self.candidates.configure(settings);
        }
        if request.page_size.is_some() {
            self.recompose();
        }
    }

    /// 当前主题名变了（`script_theme` / `curr_theme`）：`cloudime.get_theme()` 的钩子按它现读文件。
    pub(super) fn refresh_theme_name(&self) {
        *self
            .script_theme_name
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = self
            .config
            .script_theme
            .clone()
            .unwrap_or_else(|| self.config.curr_theme.clone());
    }

    /// 脚本换主题（`cloudime.apply_theme(...)` 与动作表的 `theme`）：**写进配置 `[theme] curr_theme`
    /// 并立刻重启输入法服务**（与设置页「应用主题」同一套语义 —— 重启才一定换上、选择也留了下来）。
    /// `None` = 没提，`Clear` = 回本进程启动时配置里那份。名字找不到时不写配置、不重启，只本次按缺省画。
    ///
    /// **候选窗开着时先挂起**（`pending_theme`）：换主题要重建 painter、整屏重画，正在看候选的人会觉得闪；
    /// 等这一段组句结束、候选窗关掉再补上（[`flush_pending_theme`](Self::flush_pending_theme)）。
    pub(super) fn apply_script_theme(&mut self, command: Option<ThemeCommand>) {
        let Some(command) = command else {
            return;
        };
        if self.composing() {
            self.pending_theme = Some(command);
            return;
        }
        self.switch_script_theme(command);
    }

    /// 候选窗关掉了（组句结束）：把组句里挂着的换主题补上；没有挂着的就什么也不做。
    pub(super) fn flush_pending_theme(&mut self) {
        let Some(command) = self.pending_theme.take() else {
            return;
        };
        self.switch_script_theme(command);
    }

    /// 真的换：先改 `RouterConfig.script_theme`（本次运行立刻换上）、重建 painter；要落到配置的主题名
    /// 和配置里那份不一样时，再写 `[theme] curr_theme` 并**重启输入法服务**（新实例按配置换上它）——
    /// 配置里已经是这份就不折腾，免得同一主题反复重启。
    fn switch_script_theme(&mut self, command: ThemeCommand) {
        let next = match &command {
            ThemeCommand::Clear => None,
            ThemeCommand::Set(name) => Some(name.clone()),
        };
        if self.config.script_theme == next {
            return;
        }
        // 配置里该写哪一份（`Clear` = 本进程启动时那份）
        let target = match &command {
            ThemeCommand::Clear => self.theme_at_startup.clone(),
            ThemeCommand::Set(name) => {
                if cloudime_platform::find_theme(
                    cloudime_platform::resources::bundled_root().as_deref(),
                    name,
                )
                .is_none()
                {
                    // 名字找不到：不写配置、不重启（免得下次启动按缺省画），只本次按缺省画并记一条
                    tracing::warn!(%name, "脚本要的主题不存在，按缺省主题画");
                    self.config.script_theme = next;
                    self.refresh_theme_name();
                    let settings = self.config.render_settings();
                    self.candidates.configure(settings);
                    self.reconcile_status();
                    return;
                }
                format!("{name}.json")
            }
        };
        self.config.script_theme = next;
        // 只有真跑（有配置路径）才写配置 + 重启；测试里没开热加载，`config_path` 是 `None`，别去拉新进程
        let can_persist = self.config_path().is_some();
        if can_persist && self.config.curr_theme != target {
            self.persist("theme", "curr_theme", target.clone());
            self.config.curr_theme = target;
            super::status::spawn_replacement_server();
            self.restart_pending = true;
        }
        self.refresh_theme_name();
        let settings = self.config.render_settings();
        self.candidates.configure(settings);
        self.reconcile_status();
    }

    /// 共享给后台 worker 的只读能力快照（配置 / 主题 / 前台应用 / 前文 / 量尺 / 文本 / 窗口输出端）。
    pub(super) fn script_runtime_shared(&self) -> ScriptRuntimeShared {
        ScriptRuntimeShared {
            config: self.script_config.clone(),
            render_settings: self.script_render_settings.clone(),
            measure: self.measure.clone(),
            theme_name: self.script_theme_name.clone(),
            focused_app: self.focused_app_snapshot.clone(),
            surrounding: self.surrounding.clone(),
            viewport: self.script_viewport_snapshot.clone(),
            candidate_showing: self.script_candidate_showing_snapshot.clone(),
            candidates: self.script_candidates_snapshot.clone(),
            document: self.document.clone(),
            script_windows: self.script_windows.clone(),
            mcp: self.mcp.clone(),
        }
    }

    /// 标记当前候选快照需要在下一次同步时重建（重算、重排、改显示、清组句后都要调）。
    pub(super) fn mark_script_candidates_dirty(&mut self) {
        self.script_candidates_dirty = true;
    }

    /// 把当前位置的前文、候选窗尺寸和当前候选同步到共享快照，主脚本线程 / 后台 worker 的定时器 / 回调也能读到。
    ///
    /// 没有主脚本线程也没有后台 worker 时快照没人读，连锁都不碰；候选列表只在脏标记置上时复制。
    pub(super) fn sync_script_snapshot(&mut self) {
        if !self.scripts.is_active() && !self.script_pool.has_running_background() {
            return;
        }
        *self
            .script_viewport_snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = self.candidates.viewport();
        self.script_candidate_showing_snapshot
            .store(self.candidates.is_showing(), Ordering::Relaxed);
        *self
            .script_render_settings
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = self.config.render_settings();
        // 高亮会随方向键 / 翻页 / 鼠标悬停变化，不能等候选列表脏了才刷新：
        // 列表只在脏时复制，高亮的显示文本每次同步便宜地写一份。
        let highlight = self.highlighted_display_text();
        if !self.script_candidates_dirty {
            self.script_candidates_snapshot
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .highlight = highlight;
            return;
        }
        let candidates = match &self.composed {
            Some(Composed::Candidates { layout, .. }) if !layout.is_empty() => {
                ScriptCandidatesSnapshot {
                    pinyin: self.engine.raw_preedit().text,
                    candidates: layout.local().to_vec(),
                    weights: self.candidate_weights.clone(),
                    highlight,
                }
            }
            _ => ScriptCandidatesSnapshot::default(),
        };
        *self
            .script_candidates_snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = candidates;
        self.script_candidates_dirty = false;
    }

    /// 当前候选窗口是否支持 Insert（只上屏已选文本）：以词定字、多释义选择、u 模式非字母态、
    /// i 模式脚本列表这些状态里 Insert 会被吞掉而不是上屏，脚本 `cancel(true)` 要回退到取消。
    fn insert_supported(&self) -> bool {
        if self.word_locate.is_some() || self.translate.choices().is_some() {
            return false;
        }
        if self.i_mode && self.engine.composition().text().chars().count() <= 1 {
            return false;
        }
        !self
            .u_mode
            .as_ref()
            .is_some_and(|u_mode| !u_mode.is_letter())
    }

    /// 脚本 `cloudime.candidate.cancel(keep_input)` 的落地：清掉组句 / 面板状态并收起候选窗口。
    /// `keep_input = true` 且当前态支持 Insert 时返回组句里已选的文本（交给调用方上屏）；
    /// 不支持 Insert 或组句已经不在时回退为直接取消（返回 `None`）。
    pub(super) fn cancel_composition(&mut self, keep_input: bool) -> Option<String> {
        if !self.composing() {
            return None;
        }
        let selected = if keep_input && self.insert_supported() {
            self.engine.take_selected()
        } else {
            None
        };
        self.reset_composition();
        selected
    }

    /// 当前高亮候选的**显示文本**（有 `display` 用它，否则是上屏文本）；没有候选时 `None`。
    /// 与 [`Self::highlighted_text`] 不同：后者给上屏 / 翻译 / 键载荷用，只看 `text`。
    pub(super) fn highlighted_display_text(&self) -> Option<String> {
        let Composed::Candidates { layout, .. } = self.composed.as_ref()? else {
            return None;
        };
        if layout.is_empty() {
            return None;
        }
        let index = self.highlight.min(layout.len() - 1);
        layout
            .candidate(index)
            .map(|candidate| candidate.display_text().to_owned())
    }

    /// 把动作表里的 `order` / `display` / 高亮候选改显示落到当前这一屏候选布局上
    /// （没有候选时什么也不做）。
    pub(super) fn apply_candidate_layout_actions(&mut self, actions: &ScriptActions) {
        if (!actions.order.is_empty()
            || !actions.display.is_empty()
            || actions.highlight_text.is_some())
            && let Some(Composed::Candidates { layout, .. }) = self.composed.as_ref()
        {
            let page_size = layout.page_size();
            let current = layout.local().to_vec();
            self.apply_candidate_actions(actions, current, page_size);
        }
    }

    /// 把一次「没有按键的那一拍」的脚本请求统一落地：
    /// 运行时请求（`redraw` / `size` / `theme`）+ 动作表 + 候选顺序 / 显示，最后重画。
    ///
    /// 主运行时的 `candidates` / `focus` / `caret` / `window` / HTTP 回调 / 定时回调，
    /// 以及后台 worker 结果都走这里，保证事件之间的行为一致。
    fn apply_no_key_script_actions(
        &mut self,
        actions: &ScriptActions,
        redraw: bool,
        size: SizeRequest,
        theme: Option<ThemeCommand>,
    ) {
        if let Some(keep_input) = actions.cancel {
            let selected = self.cancel_composition(keep_input);
            if selected.is_some() {
                self.pending_commit = selected;
            }
            self.reconcile_candidates(&self.self_drawn_frame());
            return;
        }
        if redraw {
            self.recompose();
        }
        self.apply_size_request(size);
        self.apply_script_theme(theme);
        // passthrough / commit 在无按键的这一拍没有意义，由 apply_common_actions 记日志忽略。
        self.apply_common_actions(actions);
        self.apply_candidate_layout_actions(actions);
        self.reconcile_candidates(&self.self_drawn_frame());
    }

    /// 把脚本要的重排 / 改显示落到 `composed` 的布局上。
    pub(super) fn apply_candidate_actions(
        &mut self,
        actions: &ScriptActions,
        mut candidates: Vec<Candidate>,
        page_size: usize,
    ) {
        // 先按**原下标**改显示（脚本看到的是原顺序）
        for (index, display) in &actions.display {
            match position(*index, candidates.len()) {
                Some(index) => candidates[index].display = Some(display.clone()),
                None => tracing::warn!(
                    index,
                    count = candidates.len(),
                    "脚本给的候选显示下标越界，跳过"
                ),
            }
        }
        // `highlight.set_text()`：只改当前高亮候选的显示文本，上屏仍是 `text`。
        // 先按原候选列表落到高亮那一格，再随 `order` 一起移动（高亮跟着原来那个候选走）。
        let mut highlight_display_changed = false;
        if let Some(edit) = &actions.highlight_text {
            if let Some(target) = candidates.get_mut(self.highlight) {
                target.display = edit.clone();
                highlight_display_changed = true;
            } else {
                tracing::warn!(
                    highlight = self.highlight,
                    count = candidates.len(),
                    "脚本改高亮候选显示文本时没有高亮候选，忽略"
                );
            }
        }
        // 再重排：`order` 列到的按它的顺序排前面，没列到的按原顺序接在后面
        let mut taken = vec![false; candidates.len()];
        let mut items = Vec::with_capacity(candidates.len());
        // 原下标 → 新下标：高亮要留在原来那个候选上（脚本把第 3 个提到最前，高亮也跟着过去）
        let mut moved = vec![0usize; candidates.len()];
        for index in &actions.order {
            let Some(source) = position(*index, candidates.len()) else {
                tracing::warn!(
                    index,
                    count = candidates.len(),
                    "脚本给的候选顺序越界，跳过"
                );
                continue;
            };
            if taken[source] {
                tracing::warn!(index, "脚本给的候选顺序里这一项重复，跳过");
                continue;
            }
            taken[source] = true;
            moved[source] = items.len();
            items.push(candidates[source].clone());
        }
        for (source, candidate) in candidates.iter().enumerate() {
            if !taken[source] {
                moved[source] = items.len();
                items.push(candidate.clone());
            }
        }
        let highlight = self.highlight.min(moved.len().saturating_sub(1));
        self.highlight = moved.get(highlight).copied().unwrap_or(0);
        if let Some(Composed::Candidates { layout, .. }) = self.composed.as_mut() {
            *layout = CandidateLayout::new(items, page_size);
            self.mark_script_candidates_dirty();
        } else if highlight_display_changed {
            self.mark_script_candidates_dirty();
        }
    }

    /// 收主脚本线程异步回传的结果（focus / caret / window / 定时器 / HTTP / MCP 回调），
    /// 与后台 worker 结果走同一套无按键动作落地路径。
    pub(super) fn poll_main_script_outputs(&mut self) {
        while let Some(mut output) = self.scripts.try_recv_output() {
            self.settle_main_failures(
                output.metadata.take(),
                std::mem::take(&mut output.failures),
                &mut output.windows,
            );
            if output.actions.caret {
                self.main_caret_wanted = true;
            }
            if !output.actions.is_empty() {
                let redraw = output.actions.redraw;
                let size = output.actions.size;
                self.apply_no_key_script_actions(&output.actions, redraw, size, None);
            }
            self.forward_script_windows(output.windows);
        }
    }

    /// 收后台脚本 worker 的结果：动作落到当前状态，窗口请求转给 UI 线程，
    /// worker 结束通知让登记表回收实例。
    pub(super) fn poll_background_scripts(&mut self) {
        while let Ok(output) = self.background_scripts.try_recv() {
            match output {
                ScriptWorkerOutput::Actions {
                    instance,
                    actions,
                    windows,
                } => {
                    if self.script_pool.instance(instance).is_none() {
                        tracing::trace!(
                            instance = instance.raw(),
                            "忽略已不在登记表里的后台脚本结果"
                        );
                        continue;
                    }
                    tracing::trace!(
                        instance = instance.raw(),
                        windows = windows.len(),
                        "收到后台脚本 worker 结果"
                    );
                    if actions.caret {
                        self.background_caret_wanted = true;
                        self.background_caret_waiters.insert(instance);
                    }
                    // 后台定时器 / 异步回调里的候选窗请求与主运行时回调走同一套落地规则。
                    if !actions.is_empty() {
                        self.apply_no_key_script_actions(
                            &actions,
                            actions.redraw,
                            actions.size,
                            None,
                        );
                    }
                    self.forward_script_windows(windows);
                }
                ScriptWorkerOutput::Finished { instance } => {
                    if self.background_caret_waiters.remove(&instance)
                        && self.background_caret_waiters.is_empty()
                    {
                        self.background_caret_wanted = false;
                    }
                    self.auto_scripts.on_finished(instance);
                    self.script_pool.finish_background(instance);
                }
                ScriptWorkerOutput::Failed { instance, failures } => {
                    tracing::warn!(instance = instance.raw(), "后台脚本运行异常，销毁实例");
                    for failure in failures {
                        self.fail_script(failure);
                    }
                }
            }
        }
    }

    /// UI 线程发来的一次脚本窗口鼠标事件：派给 `window` 处理函数。
    ///
    /// 与 `startup` / HTTP 回调一样，**不受清单 `trigger_condition` 的限制**（窗口是脚本自己建的，
    /// 事件当然归它）。事件投给主脚本线程或后台 worker，产生的窗口请求随回信 / 异步结果由
    /// [`Self::forward_script_windows`] 转回 UI 线程。
    pub fn handle_script_window_event(&mut self, event: cloudime_script::ScriptWindowEvent) {
        // 焦点先记下来：`key` 载荷要用（`window` / `window_id`）
        match event.action {
            cloudime_script::WindowAction::Focus => {
                self.focused_script_window = Some((event.window, event.name.clone()));
            }
            cloudime_script::WindowAction::Blur
                if self
                    .focused_script_window
                    .as_ref()
                    .is_some_and(|(id, _)| *id == event.window) =>
            {
                self.focused_script_window = None;
            }
            cloudime_script::WindowAction::Closed
                if self
                    .focused_script_window
                    .as_ref()
                    .is_some_and(|(id, _)| *id == event.window) =>
            {
                self.focused_script_window = None;
            }
            _ => {}
        }
        // 窗口事件按窗口归属回派；没有归属记录时退回事件自带的实例编号。
        let instance = self
            .script_pool
            .owner_of_window(event.window)
            .unwrap_or(event.script_instance);
        let background = self.script_pool.is_background(instance);
        if matches!(event.action, cloudime_script::WindowAction::Closed) {
            if !background {
                self.scripts.forget_window(event.window);
            }
            self.script_pool.window_closed(event.window);
        }
        if let Some(owner) = self.script_pool.instance(instance) {
            tracing::trace!(
                window = event.window,
                instance = instance.raw(),
                folder = %owner.folder,
                name = %owner.name,
                "脚本窗口事件"
            );
        }
        if background {
            self.sync_script_snapshot();
            if !self.script_pool.send_window_event(instance, event) {
                tracing::trace!(
                    instance = instance.raw(),
                    "后台脚本 worker 已退出，窗口事件忽略"
                );
            }
            return;
        }
        // `scroll_changed` 还要驱动 list_box 的虚拟窗口；即使脚本没注册 `window` 处理器，
        // 也得让脚本线程处理一次（Runtime 的自动窗口回调会刷新列表状态缓存）。
        let list_scroll = matches!(event.action, cloudime_script::WindowAction::ScrollChanged);
        if !self.scripts.has_handlers("window") && !list_scroll {
            return;
        }
        self.sync_script_snapshot();
        let app = self.focused_app().map(str::to_owned);
        self.scripts.post(MainScriptEvent::Window {
            event: Box::new(event),
            app,
            only_instance: Some(instance),
        });
    }

    /// 焦点切进某个程序了：给 `focus_app` 脚本派一次 `focus`（载荷 `{ app }`）。
    ///
    /// 应用没变就不派（同一程序里换输入框不算）；`apps` 对不上的脚本由派发那一层过滤。
    pub(super) fn dispatch_focus_scripts(&mut self) {
        let app = self.focused_app().map(str::to_owned);
        if app == self.last_script_focus_app {
            return;
        }
        self.last_script_focus_app = app.clone();
        let Some(app) = app else {
            return;
        };
        let main = self.scripts.has_handlers("focus");
        let auto = self.auto_scripts.has_handlers("focus");
        if !main && !auto {
            return;
        }
        self.sync_script_snapshot();
        if main {
            self.scripts.post(MainScriptEvent::Focus {
                app: Some(app.clone()),
            });
        }
        self.auto_scripts.dispatch_focus(&app);
    }

    /// 装载（或热重载）脚本目录：重探清单，停掉旧的主脚本线程与自动触发实例、启动新的，
    /// 刷新登记表 / V 模式，并关掉旧脚本窗口（i 模式起的后台实例与窗口保持不动）。
    pub(super) fn install_scripts(&mut self, dir: Option<PathBuf>, disabled: &[String]) {
        let shared = self.script_runtime_shared();

        let mut old_auto = std::mem::take(&mut self.auto_scripts);
        old_auto.shutdown(&mut self.script_pool);
        drop(old_auto);
        let old_main = std::mem::replace(&mut self.scripts, MainScriptHost::empty());
        drop(old_main);
        let close_windows = self.script_pool.take_script_windows();

        let (host, auto_entries) = MainScriptHost::spawn(
            dir,
            disabled.to_vec(),
            cloudime_platform::resources::bundled_root(),
            shared.clone(),
        );
        let main_infos = host.script_infos().to_vec();
        self.scripts = host;
        self.script_pool.register_main(&main_infos);
        let auto_scripts = AutoScriptManager::start(
            &auto_entries,
            &shared,
            &mut self.script_pool,
            &self.script_workers,
            self.background_sender.clone(),
        );
        self.auto_scripts = auto_scripts;

        self.main_caret_wanted = false;
        self.background_caret_waiters
            .retain(|instance| self.script_pool.is_background_running(*instance));
        self.background_caret_wanted = !self.background_caret_waiters.is_empty();
        if let Some((window, _)) = &self.focused_script_window
            && self.script_pool.owner_of_window(*window).is_none()
        {
            self.focused_script_window = None;
        }
        self.script_candidates_dirty = true;

        let mut v_mode = self.scripts.v_mode().to_vec();
        v_mode.extend_from_slice(self.auto_scripts.v_mode());
        self.engine.set_script_v_mode(v_mode);

        let close_requests = close_windows
            .into_iter()
            .map(cloudime_script::WindowRequest::Close)
            .collect();
        self.forward_script_windows(close_requests);
        self.apply_auto_startup();
        self.dispatch_startup_to_scripts();
        self.last_script_focus_app = None;
        self.dispatch_focus_scripts();
        self.sync_system_hotkeys();
    }

    /// 自动触发脚本在后台 worker 里跑完 `startup` 后，把光标请求与窗口请求并回主状态。
    pub(super) fn apply_auto_startup(&mut self) {
        let (caret_instances, windows) = self.auto_scripts.take_startup();
        if !caret_instances.is_empty() {
            self.background_caret_wanted = true;
            self.background_caret_waiters.extend(caret_instances);
        }
        self.forward_script_windows(windows);
    }

    /// 把一批已经归属好的窗口请求转给 UI 线程（主运行时或后台副本按键结果共用）。
    pub(super) fn forward_script_windows(&mut self, requests: Vec<cloudime_script::WindowRequest>) {
        self.script_pool.observe_requests(&requests);
        for request in requests {
            if self.script_windows_ready {
                self.script_windows
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .script_window(request);
            } else {
                self.pending_script_windows.push(request);
            }
        }
    }
}

/// 1 起下标 → 0 起下标；越界 / 不是正数返回 `None`。
fn position(index: u32, count: usize) -> Option<usize> {
    usize::try_from(index)
        .ok()
        .and_then(|index| index.checked_sub(1))
        .filter(|index| *index < count)
}

/// 清单的修饰键位图（bit0 ctrl / bit1 alt / bit2 shift / bit3 win）→ 协议里的修饰键。
pub(super) fn modifiers_from_mask(mask: u8) -> KeyModifiers {
    KeyModifiers {
        ctrl: mask & 0b0001 != 0,
        alt: mask & 0b0010 != 0,
        shift: mask & 0b0100 != 0,
        win: mask & 0b1000 != 0,
        ..KeyModifiers::default()
    }
}

/// 一次按键在脚本那边的样子（`app` 是宿主应用名 —— 脚本据此按应用分支，比如游戏里放行按键；
/// `highlight` 是这一刻**高亮候选的文本**，脚本想自己翻它时用，没有候选时是空串；
/// `script_window` 是这会儿拿着键盘焦点的脚本窗口 —— 有它时载荷里多带 `window` / `window_id`）。
#[allow(clippy::too_many_arguments)]
pub(super) fn key_payload(
    lua: &mlua::Lua,
    app: Option<&str>,
    mode: InputMode,
    composing: bool,
    highlight: &str,
    event: &KeyEvent,
    script_window: Option<&(cloudime_script::WindowId, String)>,
    cloud_commit: bool,
) -> mlua::Result<mlua::Table> {
    let modifiers = event.modifiers;
    let payload = lua.create_table()?;
    payload.set("app", app)?;
    payload.set("vk", event.virtual_key)?;
    payload.set("char", event.character.map(String::from))?;
    payload.set("ctrl", modifiers.ctrl)?;
    payload.set("alt", modifiers.alt)?;
    payload.set("shift", modifiers.shift)?;
    payload.set("win", modifiers.win)?;
    payload.set("caps", modifiers.caps)?;
    payload.set("english_mode", modifiers.english_mode)?;
    payload.set("composing", composing)?;
    payload.set("mode", mode_key(mode))?;
    payload.set("highlight", highlight)?;
    payload.set("cloud_commit", cloud_commit)?;
    if let Some((id, name)) = script_window {
        payload.set("window", name.clone())?;
        payload.set("window_id", *id)?;
    }
    Ok(payload)
}

/// 脚本 `cloudime.get_curr_config()` 看到的那张表：**整份配置**（键名与 `config.toml` 一致，
/// 分节同名），再给 `theme` 补一个 `available`（可选主题名列表 —— 这项不在配置文件里）。
pub(super) fn theme_table(
    lua: &mlua::Lua,
    theme: &cloudime_platform::ThemeFile,
) -> mlua::Result<mlua::Table> {
    let candidate = lua.create_table()?;
    for (name, color) in [
        ("background", theme.candidate.background),
        ("highlight", theme.candidate.highlight),
        ("shadow", theme.candidate.shadow),
        ("pinyin", theme.candidate.pinyin),
        ("pinyin_caret", theme.candidate.pinyin_caret),
        ("highlight_text", theme.candidate.highlight_text),
        ("text", theme.candidate.text),
        ("highlight_index", theme.candidate.highlight_index),
        ("index", theme.candidate.index),
        ("page_number", theme.candidate.page_number),
        ("badge", theme.candidate.badge),
        ("translate_meta", theme.candidate.translate_meta),
        ("translate_learned", theme.candidate.translate_learned),
        ("translate_fresh", theme.candidate.translate_fresh),
        ("extra", theme.candidate.extra),
    ] {
        candidate.set(name, color.hex())?;
    }

    let bar = lua.create_table()?;
    for (name, color) in [
        ("background", theme.bar.background),
        ("icon", theme.bar.icon),
        ("shadow", theme.bar.shadow),
    ] {
        bar.set(name, color.hex())?;
    }

    let tip = lua.create_table()?;
    for (name, color) in [
        ("background", theme.tip.background),
        ("icon", theme.tip.icon),
        ("shadow", theme.tip.shadow),
    ] {
        tip.set(name, color.hex())?;
    }

    let table = lua.create_table()?;
    table.set("candidate", candidate)?;
    table.set("bar", bar)?;
    table.set("tip", tip)?;
    Ok(table)
}

pub(super) fn config_table(lua: &mlua::Lua, config: &Config) -> mlua::Result<mlua::Table> {
    let table = lua.create_table()?;
    if let serde_json::Value::Object(sections) =
        serde_json::to_value(config).unwrap_or(serde_json::Value::Null)
    {
        for (name, value) in sections {
            table.set(name.as_str(), json_value(lua, &value)?)?;
        }
    }
    // 主题那一节：`curr_theme` 配置里就有，可选列表要读主题目录
    let theme = match table.get::<Option<mlua::Table>>("theme")? {
        Some(theme) => theme,
        None => {
            let theme = lua.create_table()?;
            table.set("theme", theme.clone())?;
            theme
        }
    };
    let root = cloudime_platform::resources::bundled_root();
    let names: Vec<String> = cloudime_platform::list_themes(root.as_deref())
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    theme.set("available", names)?;
    Ok(table)
}

/// `serde_json` 的值 → Lua 值：对象 → 表（键是字符串）、数组 → 1 起的表、其余标量照搬。
fn json_value(lua: &mlua::Lua, value: &serde_json::Value) -> mlua::Result<mlua::Value> {
    Ok(match value {
        serde_json::Value::Null => mlua::Value::Nil,
        serde_json::Value::Bool(flag) => mlua::Value::Boolean(*flag),
        serde_json::Value::Number(number) => match number.as_i64() {
            Some(int) => mlua::Value::Integer(int),
            None => mlua::Value::Number(number.as_f64().unwrap_or(0.0)),
        },
        serde_json::Value::String(text) => mlua::Value::String(lua.create_string(text)?),
        serde_json::Value::Array(items) => {
            let table = lua.create_table()?;
            for (index, item) in items.iter().enumerate() {
                table.set(index + 1, json_value(lua, item)?)?;
            }
            mlua::Value::Table(table)
        }
        serde_json::Value::Object(fields) => {
            let table = lua.create_table()?;
            for (key, item) in fields {
                table.set(key.as_str(), json_value(lua, item)?)?;
            }
            mlua::Value::Table(table)
        }
    })
}

/// 一屏候选在脚本那边的样子：1 起的数组，另有 `app`（哪个应用）与 `pinyin`（这一次组句的拼音串，
/// 候选窗触发按它比对）两个字段；每项 `{ text, display, pinyin, weight, kind }`
///（`weight` 是 Core 的排名权重，快捷候选没有这一项）。
pub(super) fn candidates_payload(
    lua: &mlua::Lua,
    app: Option<&str>,
    pinyin: &str,
    candidates: &[Candidate],
    weights: &HashMap<String, f64>,
) -> mlua::Result<mlua::Table> {
    let payload = lua.create_table()?;
    payload.set("app", app)?;
    payload.set("pinyin", pinyin)?;
    for (index, candidate) in candidates.iter().enumerate() {
        let entry = lua.create_table()?;
        entry.set("text", candidate.text.clone())?;
        entry.set("display", candidate.display_text().to_owned())?;
        entry.set("pinyin", candidate.syllables.join(" "))?;
        if let Some(weight) = weights.get(&candidate.text) {
            entry.set("weight", *weight)?;
        }
        entry.set("kind", kind_key(candidate.kind))?;
        payload.set(index + 1, entry)?;
    }
    Ok(payload)
}

/// 模式在脚本那边的写法。
fn mode_key(mode: InputMode) -> &'static str {
    match mode {
        InputMode::Chinese => "chinese",
        InputMode::English => "english",
        InputMode::Disabled => "disabled",
    }
}

/// 候选来源在脚本那边的写法。
fn kind_key(kind: CandidateKind) -> &'static str {
    match kind {
        CandidateKind::Chinese => "chinese",
        CandidateKind::English => "english",
        CandidateKind::Shortcut => "shortcut",
        CandidateKind::Custom => "custom",
        CandidateKind::Sentence => "sentence",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloudime_platform::protocol::KeyModifiers;

    /// `cloudime.get_theme()` 的表就是主题文件的三组色，颜色统一 `#AARRGGBB`。
    #[test]
    fn the_theme_table_mirrors_the_theme_file_colors() {
        let lua = mlua::Lua::new();
        let table = theme_table(&lua, &cloudime_platform::ThemeFile::default()).unwrap();
        let candidate: mlua::Table = table.get("candidate").unwrap();
        assert_eq!(candidate.get::<String>("background").unwrap(), "#FFFFFFFF");
        assert_eq!(candidate.get::<String>("page_number").unwrap(), "#FF888888");
        assert_eq!(candidate.get::<String>("extra").unwrap(), "#FF0F6CBD");
        let bar: mlua::Table = table.get("bar").unwrap();
        assert_eq!(bar.get::<String>("icon").unwrap(), "#FF231F20");
        let tip: mlua::Table = table.get("tip").unwrap();
        assert_eq!(tip.get::<String>("background").unwrap(), "#FFFFFFFF");
    }

    /// 有脚本窗口拿着键盘焦点时，`key` 载荷多带 `window` / `window_id`；没有就不带（`nil`）。
    #[test]
    fn the_key_payload_carries_the_focused_script_window() {
        let lua = mlua::Lua::new();
        let event = KeyEvent::new(0x1B, None, KeyModifiers::default());
        let payload = key_payload(
            &lua,
            Some("notepad.exe"),
            InputMode::Chinese,
            false,
            "",
            &event,
            Some(&(7, "面板".to_owned())),
            false,
        )
        .unwrap();
        assert_eq!(payload.get::<String>("window").unwrap(), "面板");
        assert_eq!(payload.get::<u32>("window_id").unwrap(), 7);
        assert!(!payload.get::<bool>("cloud_commit").unwrap());

        let payload = key_payload(
            &lua,
            None,
            InputMode::Chinese,
            false,
            "",
            &event,
            None,
            true,
        )
        .unwrap();
        assert!(payload.get::<bool>("cloud_commit").unwrap());
        assert!(
            payload.get::<Option<String>>("window").unwrap().is_none(),
            "没有焦点窗口时是 nil"
        );
    }
}
