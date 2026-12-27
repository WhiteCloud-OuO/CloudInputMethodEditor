//! 脚本的加载与事件派发。
//!
//! 脚本放安装目录的 `Scripts\` 下（[`DIRECTORY`]）：**一个脚本一个文件夹**，只扫一级子文件夹，
//! 按文件夹名排序；每个文件夹根部必须正好一个 `.lua`（入口），执行一遍。**每个脚本必须
//! 最先**调一次 `cloudime.script{…}` 声明清单（字段语义见 `docs/design/script.md`）：缺清单、字段
//! 缺失 / 类型不对、`api` 不认识、`sync` 与 `handover` 对不上 —— 那个脚本**判无效**（跳过 + 日志写明原因）。
//!
//! 给脚本的宿主 API 是全局表 `cloudime`（**锁住**：只读，写一律报错）：
//!
//! - `cloudime.script{…}`：清单，必须最先、只一次。
//! - `cloudime.on(事件名, function(载荷) … end)`：登记某类事件的处理函数，可以登记多个。
//! - `cloudime.log(文本)`：写进 Server 的日志（`%LOCALAPPDATA%\CloudIME\logs\server.*.log`）。
//! - `cloudime.context`：光标前文 —— 应用里已经输入、不在候选窗口里的那段文本（派发前刷新）。
//! - `cloudime.http_get(url, timeout_ms, callback)`：异步发一次 GET。**响应时间限制必给**，
//!   结果在派发线程下一次 [`Runtime::poll_requests`] 时交给 `callback(结果, 当前这一屏候选)`；
//!   `timeout_ms` 之后才回来的结果一律丢掉。请求在自己的线程里跑，不阻塞输入。
//! - `cloudime.http_post(url, body, options, callback)`：异步发一次 POST，`options` 是
//!   `{ timeout_ms = …, headers = { ["Content-Type"] = "application/json" } }`（表头可选）。
//!   结果表与 `http_get` 完全一样。
//! - `cloudime.http_request(url, options, callback)`：异步发任意合法 HTTP 方法，支持请求头、
//!   原始字节请求 / 响应体、响应头、重定向策略与 Basic / Bearer / Digest / NTLM 认证；
//!   `options` 必给 `method` 与 `timeout_ms`。
//! - `cloudime.candidate.redraw()`：请 Server 把当前这一屏**重算一遍再重画**
//!   （会重新派发 `candidates` 事件）—— 脚本在异步回调里改了自己的状态之后用它。
//! - `cloudime.run(命令)`：启动一个外部程序（**启动就返回、不等它**）；`os.execute` 转发到它。
//!
//! 事件名与载荷由派发方（Server）定，本 crate 不认识它们 —— 加一种事件只要在 Server 那边多派发一次。
//!
//! **脚本出错不影响输入法**：加载期出错 = 整个脚本无效；运行期出错 / 超预算 / 超时 = 先调清单里的
//! `on_error`，再登记一条 [`ScriptFailure`] 并把该脚本从运行时移除，其他脚本与按键照旧。

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, Table};

use cloudime_mcp_client::{McpRequest, RequestAction, ResponseBody, ServerSummary};

use crate::http;
use crate::install;
use crate::mcp;
use crate::window;

/// 脚本目录名：**安装目录**（与 `Phrases\`、`WordBank\` 同级）下的这个子目录。
pub const DIRECTORY: &str = "Scripts";

/// 随包的清单骨架参考：放在脚本目录里，但**不是**真脚本 —— 设置页不列它、加载器不执行它。
pub const TEMPLATE_FILE: &str = "template.lua";

/// 脚本面向的 API 版本：清单里的 `api` 必须是它，否则那个脚本判无效。
const API_VERSION: u32 = 2;

/// 一次「连着跑」允许用掉多少条指令的**全局上限**，超过就中止这一次。
///
/// 1 亿条在 LuaJIT 的解释器里约 **1–2 秒**：正常脚本远远用不到（一次按键的脚本工作通常几千条），
/// 写错的死循环最多卡这么久就自己回来。卡住的是**整条工人线程 —— 所有应用都会打不了字**，
/// 所以这道闸必须有；宁可 1–2 秒后回来，也不能无限卡住（见 `docs/design/script.md`）。
/// 脚本清单里的 `budget` 只能把它**收窄**。
const INSTRUCTION_BUDGET: u32 = 100_000_000;

/// 预算钩子每这么多条指令醒一次（钩子本身有开销，不能设得太密）。
const INSTRUCTION_STEP: u32 = 10_000;

/// 加载一个脚本文件时允许的墙钟上限（那会儿脚本的清单还没读出来，先用它兜住）。
const LOAD_TIMEOUT: Duration = Duration::from_secs(5);

/// 清单里 `timeout` 允许的最大值（毫秒）：再大也不该让一次调用占住工人线程那么久。
const MAX_TIMEOUT_MS: u64 = 60_000;

/// 宿主 API 的表名。
const HOST_TABLE: &str = "cloudime";

/// 控制权怎么交回 Server（清单的 `handover`）：必须与 `sync` 一致，对不上判无效。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Handover {
    /// 同步：处理函数算完返回就交回（配 `sync = true`）。
    Return,

    /// 异步：结果在 `cloudime.http_get` / `cloudime.http_post` / `cloudime.http_request`
    /// 的回调里给，回调返回时交回（配 `sync = false`）。
    Callback,
}

/// 脚本 V 模式注册表里的一条：一个前缀 + 一组静态候选。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VModeEntry {
    /// `v` 之后要敲的前缀（1–16 位小写字母）。
    pub prefix: String,

    /// 候选；查询时只读这一份数据。
    pub candidates: Vec<VModeCandidate>,
}

/// 脚本 V 模式的一条候选。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VModeCandidate {
    /// 上屏文本。
    pub text: String,

    /// 候选窗显示内容；`None` 时显示 `text`。
    pub display: Option<String>,

    /// 只在脚本候选之间排序；越大越靠前。
    pub priority: i64,
}

/// V 模式前缀最长多少位。
const V_MODE_MAX_PREFIX: usize = 16;

/// 一个前缀最多几条候选。
const V_MODE_MAX_CANDIDATES: usize = 128;

/// 整个运行时最多几条候选（所有脚本加起来）。
const V_MODE_MAX_TOTAL: usize = 8192;

/// 候选 `text` / `display` 最多几个字符。
const V_MODE_MAX_TEXT: usize = 256;

/// 与内置 V 模式冲突、不允许脚本注册的前缀。
const V_MODE_RESERVED: [&str; 4] = ["rq", "sj", "xq", "xz"];

/// 清单里的 `trigger_condition`：这个脚本**由什么触发**；Server 只按它派对应的事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerCondition {
    /// **组合键**（`key` 事件）：清单声明修饰键（`combination_modifiers`，可写 `"none"`）+
    /// 具体键（`keys`）。不论候选窗口开没开都收 —— DLL 走 TSF 的按键路径把它们送上来
    /// （命中清单的修饰键、或命中了声明的键）。脚本不吃就由 DLL 重放回应用。
    CombinationKey,

    /// **时间段**（`time` 事件）：本地时间落在清单 `time_range` 里；**每个时间段只触发一次**
    ///（跨夜的时间段按「昨晚 20:00 到今天 6:00」算同一个窗口）。
    TimeRange,

    /// **候选窗口里的拼音**（`candidates` 事件）：候选窗口出现、且拼音串正好等于清单的
    /// `candidate_pinyin`（比较时忽略分隔符与大小写）。
    CandidateContext,

    /// **编辑光标所在的程序**（`focus` 事件）：焦点切进清单 `apps` 里的某个程序时派一次。
    FocusApp,

    /// **手动触发**（预留给「i 模式」）：永不自动派发；脚本照样加载、登记处理函数。
    Manual,
}

/// 清单 `time_range` 的一个时间段（本地时间的分钟数 0–1439；跨夜时 `from > to`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TimeRange {
    from: u16,
    to: u16,
}

impl TimeRange {
    /// 这个分钟在不在时间段里（左闭右开）。
    fn contains(&self, minute: u16) -> bool {
        if self.from < self.to {
            self.from <= minute && minute < self.to
        } else {
            // 跨夜：20:00–06:00 是 [20:00, 24:00) ∪ [00:00, 06:00)
            minute >= self.from || minute < self.to
        }
    }

    /// 当前这一刻属于哪个「时间段窗口」：返回窗口开始那天的 `(年, 月, 日)`。
    /// `None` = 不在时间段里。跨夜时凌晨那半段算**昨天**开的窗口。
    fn window_start(&self, date: jiff::civil::Date, minute: u16) -> Option<(i16, i8, i8)> {
        if !self.contains(minute) {
            return None;
        }
        let start = if minute < self.from {
            date.yesterday().ok()?
        } else {
            date
        };
        Some((start.year(), start.month(), start.day()))
    }
}

/// 清单 `keys` 认的键名 → 虚拟键码。**不产生字符的键**（Enter / Tab / 方向键 / F1–F12）列在
/// [`KEY_NAMES`] 里；单个字母 / 数字 / 标点由 [`parse_key_name`] 现算。
const KEY_NAMES: [(u32, &str); 26] = [
    (0x0D, "enter"),
    (0x09, "tab"),
    (0x20, "space"),
    (0x08, "backspace"),
    (0x2E, "delete"),
    (0x1B, "esc"),
    (0x25, "left"),
    (0x26, "up"),
    (0x27, "right"),
    (0x28, "down"),
    (0x24, "home"),
    (0x23, "end"),
    (0x21, "pageup"),
    (0x22, "pagedown"),
    (0x70, "f1"),
    (0x71, "f2"),
    (0x72, "f3"),
    (0x73, "f4"),
    (0x74, "f5"),
    (0x75, "f6"),
    (0x76, "f7"),
    (0x77, "f8"),
    (0x78, "f9"),
    (0x79, "f10"),
    (0x7A, "f11"),
    (0x7B, "f12"),
];

/// 键名 → 虚拟键码：先查 [`KEY_NAMES`]，再认单个字母 / 数字 / 标点。
fn parse_key_name(name: &str) -> Option<u32> {
    let name = name.trim();
    if let Some((vk, _)) = KEY_NAMES
        .iter()
        .find(|(_, known)| known.eq_ignore_ascii_case(name))
    {
        return Some(*vk);
    }
    let mut chars = name.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    match c {
        'a'..='z' => Some(c.to_ascii_uppercase() as u32),
        'A'..='Z' => Some(c as u32),
        '0'..='9' => Some(c as u32),
        '`' => Some(0xC0),
        '-' => Some(0xBD),
        '=' => Some(0xBB),
        '[' => Some(0xDB),
        ']' => Some(0xDD),
        '\\' => Some(0xDC),
        ';' => Some(0xBA),
        '\'' => Some(0xDE),
        ',' => Some(0xBC),
        '.' => Some(0xBE),
        '/' => Some(0xBF),
        _ => None,
    }
}

/// 键名的说明（报错时用）。
const KEY_NAME_HELP: &str = "enter / tab / space / backspace / delete / esc / left / up / right / down / home / end / pageup / pagedown / f1..f12，或单个字母、数字、标点（a–z、0–9、` - = [ ] \\ ; ' , . /）";

/// 清单里 `combination_modifiers` 认的那些修饰键组合（位图：bit0 ctrl / bit1 alt / bit2 shift / bit3 win）。
/// `"none"` = 不按修饰键（单键，走 DLL 的 `script_keys` 那条路）；
/// 其余是 `ctrl` / `alt` / `shift` / `win` 的全部非空组合（`+` 连接的顺序随意、大小写不敏感）。
const COMBINATION_MODIFIERS: [(u8, &str); 16] = [
    (0b0000, "none"),
    (0b0001, "ctrl"),
    (0b0010, "alt"),
    (0b0011, "ctrl+alt"),
    (0b0100, "shift"),
    (0b0101, "ctrl+shift"),
    (0b0110, "alt+shift"),
    (0b0111, "ctrl+alt+shift"),
    (0b1000, "win"),
    (0b1001, "win+ctrl"),
    (0b1010, "win+alt"),
    (0b1011, "win+ctrl+alt"),
    (0b1100, "win+shift"),
    (0b1101, "win+ctrl+shift"),
    (0b1110, "win+alt+shift"),
    (0b1111, "win+ctrl+alt+shift"),
];

/// 报错里列出的 `combination_modifiers` 可选值。
fn combination_modifiers_help() -> String {
    COMBINATION_MODIFIERS
        .iter()
        .map(|(_, name)| *name)
        .collect::<Vec<_>>()
        .join(" / ")
}

/// 解析清单里的 `combination_modifiers`（`"ctrl"` / `"ctrl+alt"` / `"win+ctrl+alt"` / …；
/// `+` 连接的顺序随意，大小写不敏感）。`ctrl` / `alt` / `shift` / `win` 的任意非空组合都认。
fn parse_combination_modifiers(text: &str) -> mlua::Result<u8> {
    let invalid = || {
        mlua::Error::RuntimeError(format!(
            "清单的 combination_modifiers = \"{text}\" 不认识（只有这几种：{}）",
            combination_modifiers_help()
        ))
    };
    // `"none"`（不按修饰键）单独一种写法：不能与别的修饰键混着写
    if text.trim().eq_ignore_ascii_case("none") {
        return Ok(0);
    }
    let mut mask = 0u8;
    for part in text.split('+') {
        let bit = match part.trim().to_ascii_lowercase().as_str() {
            "ctrl" => 0b0001,
            "alt" => 0b0010,
            "shift" => 0b0100,
            "win" => 0b1000,
            _ => return Err(invalid()),
        };
        if mask & bit != 0 {
            return Err(invalid());
        }
        mask |= bit;
    }
    if !COMBINATION_MODIFIERS
        .iter()
        .any(|(allowed, _)| *allowed == mask)
    {
        return Err(invalid());
    }
    Ok(mask)
}

/// 输入法自己占用的组合键（2026-10-17）：**清单里声明这些组合的脚本判无效，Server 也不派发给脚本**。
///
/// 分三类：
/// - 现有的输入法操作：`Ctrl+Enter`（原样上屏）、`Ctrl+反引号`（翻译 Tip）/ `Shift+反引号`（发音）、
///   `Ctrl+数字`（主键盘 / 小键盘，杀词 / 选词）、`Ctrl+主键盘 /`（以词定字模式）、
///   `Ctrl+Alt+Space`（中英切换的可选组合）、`Ctrl+Alt+,` / `Ctrl+Alt+.`（简繁与标点，TSF 保留键）；
/// - **预留给非全拼模式**：`Ctrl+Alt+V` / `Ctrl+Alt+U` / `Ctrl+Alt+I`（v/u/i 模式，2026-10-17 起）；
/// - 按「精确匹配」：`Ctrl+Alt+V/U/I` 只要 Ctrl+Alt 按着（带不带 Shift 都算），别的组合键按清单那一套。
///
/// `modifiers` 是物理修饰键位图（bit0 ctrl / bit1 alt / bit2 shift / bit3 win），与清单同一位数。
pub fn is_reserved_combination(modifiers: u8, virtual_key: u32) -> bool {
    const CTRL: u8 = 0b0001;
    const ALT: u8 = 0b0010;
    const SHIFT: u8 = 0b0100;
    const WIN: u8 = 0b1000;

    // 现有的输入法操作 ------------------------------------------------------
    if modifiers & CTRL != 0 && modifiers & (ALT | WIN) == 0 {
        // Ctrl + Enter / 反引号 / 主键盘 `/`；Ctrl + 主键盘 / 小键盘数字
        if matches!(virtual_key, 0x0D | 0xC0 | 0xBF) {
            return true;
        }
        if (0x30..=0x39).contains(&virtual_key) || (0x60..=0x69).contains(&virtual_key) {
            return true;
        }
    }
    // Shift + 反引号：发音（不带 Ctrl / Alt / Win）
    if modifiers == SHIFT && virtual_key == 0xC0 {
        return true;
    }
    // 输入法自己的开关 / TSF 保留键
    // 中英切换（可选组合）、简繁（Ctrl+Alt+,）、中英标点（Ctrl+Alt+.）
    if modifiers == CTRL | ALT && matches!(virtual_key, 0x20 | 0xBC | 0xBE) {
        return true;
    }
    // 预留给非全拼模式：v / u / i 模式 --------------------------------
    // Ctrl+Alt 按着就保留（再带 Shift 也不给脚本）—— 免得以后模式改了才发现撞键。
    if modifiers & (CTRL | ALT) == CTRL | ALT
        && modifiers & WIN == 0
        && matches!(virtual_key, 0x56 | 0x55 | 0x49)
    {
        return true;
    }
    false
}

/// 组合键在报错 / 文档里的写法（`ctrl+alt+v`）。
pub fn combination_name(modifiers: u8, virtual_key: u32) -> String {
    let mask_name = COMBINATION_MODIFIERS
        .iter()
        .find(|(mask, _)| *mask == modifiers)
        .map(|(_, name)| (*name).to_owned())
        .unwrap_or_else(|| format!("mask={modifiers:#06b}"));
    let key = key_display_name(virtual_key);
    if modifiers == 0 {
        key
    } else {
        format!("{mask_name}+{key}")
    }
}

/// 虚拟键码在报错里怎么说（字母 / 数字 / 标点 / 功能键）。
fn key_display_name(virtual_key: u32) -> String {
    if let Some((_, name)) = KEY_NAMES.iter().find(|(code, _)| *code == virtual_key) {
        return (*name).to_owned();
    }
    match virtual_key {
        0x41..=0x5A => ((virtual_key as u8 as char).to_ascii_lowercase()).to_string(),
        0x30..=0x39 => (virtual_key as u8 as char).to_string(),
        0xBA => ";".to_owned(),
        0xBB => "=".to_owned(),
        0xBC => ",".to_owned(),
        0xBD => "-".to_owned(),
        0xBE => ".".to_owned(),
        0xBF => "/".to_owned(),
        0xC0 => "`".to_owned(),
        0xDB => "[".to_owned(),
        0xDC => "\\".to_owned(),
        0xDD => "]".to_owned(),
        0xDE => "'".to_owned(),
        other => format!("vk={other}"),
    }
}

/// 解析清单的 `keys`（键名数组）→ 虚拟键码（去重；至少一个）。
///
/// 命中输入法自己占用的组合（见 [`is_reserved_combination`]）直接报错 —— 这个脚本判无效。
fn parse_keys(options: &Table, modifiers: u8) -> mlua::Result<Vec<u32>> {
    let names = options.get::<Option<Table>>("keys")?.ok_or_else(|| {
        mlua::Error::RuntimeError(
            "trigger_condition = \"combination_key\" 时清单必须写 keys（键名数组，如 { \"w\" }；可用键名见 lua.md）"
                .to_owned(),
        )
    })?;
    let mut keys = Vec::new();
    for name in names.sequence_values::<String>() {
        let name = name?;
        let key = parse_key_name(&name).ok_or_else(|| {
            mlua::Error::RuntimeError(format!(
                "清单 keys 里的 \"{name}\" 不认识（可用：{KEY_NAME_HELP}）"
            ))
        })?;
        if is_reserved_combination(modifiers, key) {
            return Err(mlua::Error::RuntimeError(format!(
                "清单 keys 里的 \"{name}\"（{}）是输入法自己占用的组合键，脚本不能绑定 \
                 （Ctrl+Alt+V/U/I 预留给 v/u/i 模式；现有操作见 lua.md「触发条件」）",
                combination_name(modifiers, key)
            )));
        }
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    if keys.is_empty() {
        return Err(mlua::Error::RuntimeError(
            "清单的 keys 是空的：至少写一个键".to_owned(),
        ));
    }
    Ok(keys)
}

/// 解析 `time_range = { from = "20:00", to = "06:00" }` → 分钟数（跨夜时 `from > to`）。
fn parse_time_range(range: &Table) -> mlua::Result<TimeRange> {
    let clock = |key: &str| -> mlua::Result<u16> {
        let text = range.get::<Option<String>>(key)?.ok_or_else(|| {
            mlua::Error::RuntimeError(format!("time_range 缺 {key}（要 \"HH:MM\"，本地时间）"))
        })?;
        let (hour, minute) = parse_clock(&text)?;
        Ok(u16::try_from(hour).unwrap_or(0) * 60 + u16::try_from(minute).unwrap_or(0))
    };
    let from = clock("from")?;
    let to = clock("to")?;
    if from == to {
        return Err(mlua::Error::RuntimeError(
            "time_range 的 from 与 to 不能相同".to_owned(),
        ));
    }
    Ok(TimeRange { from, to })
}

/// 进程内不重复的脚本运行实例编号。
///
/// 文件夹名 `id` 表示「哪个脚本」，这个编号表示「哪一次运行」；每个脚本文件夹在运行时最多一个存活实例，
/// 异常销毁后重新加载会得到新编号。由启动该脚本的线程分配（Server 是工人线程），进程内单调递增不复用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScriptInstanceId(u64);

static NEXT_SCRIPT_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

impl ScriptInstanceId {
    /// 分配一个新的实例编号。
    pub fn allocate() -> Self {
        Self(NEXT_SCRIPT_INSTANCE_ID.fetch_add(1, Ordering::Relaxed))
    }

    /// 从原始数值构造（事件 / 测试里还原用）。
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// 原始数值（日志 / 载荷用）。
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for ScriptInstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// 一个已加载脚本的公开信息：i 模式按文件夹顺序列脚本、显示名称与介绍。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptInfo {
    /// 这一次运行的实例编号（每个脚本文件夹在运行时最多只有一个存活实例）。
    pub instance_id: ScriptInstanceId,

    /// 脚本文件夹名（`Scripts\<id>\`），i 模式与启用 / 禁用用它定位。
    pub id: String,

    /// 清单里 `cloudime.script{ name = ... }` 的名字。
    pub name: String,

    /// 清单里的 `description`；没写为 `None`。
    pub description: Option<String>,

    /// 脚本入口文件名（含 `.lua`），日志 / 「编辑此脚本」用。
    pub file: String,

    /// 清单的触发方式：i 模式按它决定运行哪个事件（`manual` / `key`）。
    pub trigger: TriggerCondition,

    /// `combination_key` 的修饰键位图（`none` = 0）。
    pub combination_modifiers: u8,

    /// `combination_key` 声明的那几个键（虚拟键码）；i 模式运行组合键脚本时取第一个。
    pub wanted_keys: Vec<u32>,

    /// 清单的 `system_hotkey`（缺省 false）：是否通过 Windows `RegisterHotKey` 注册为系统级热键。
    pub system_hotkey: bool,

    /// 会不会出现在 i 模式：`manual` 脚本恒为真；组合键脚本看 `show_in_i_mode`；
    /// 自动触发脚本恒为假。
    pub i_mode: bool,

    /// 清单里的合并优先级（大的盖小的；同值按加载顺序）。
    pub priority: i32,
}

impl ScriptInfo {
    /// **自动触发脚本**：时间段 / 候选拼音 / 焦点程序，或不带修饰键的单键组合。
    /// 这类脚本不会出现在 i 模式，Server 会把它们放进后台脚本池。
    pub fn is_auto_trigger(&self) -> bool {
        match self.trigger {
            TriggerCondition::TimeRange
            | TriggerCondition::CandidateContext
            | TriggerCondition::FocusApp => true,
            TriggerCondition::CombinationKey => self.combination_modifiers == 0,
            TriggerCondition::Manual => false,
        }
    }
}

/// 一次脚本运行期异常：Server 用它弹出提示框，并把对应脚本从脚本池销毁。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptFailure {
    /// 出错的运行实例编号。
    pub instance_id: ScriptInstanceId,

    /// 脚本文件夹名（`Scripts\<id>\`）。
    pub id: String,

    /// 清单里的脚本名。
    pub name: String,

    /// 出错的事件 / 回调名（`key` / `timer` / `http` / `mcp` 等）。
    pub event: String,

    /// 异常内容（Lua 错误 / 预算或超时中止的说明）。
    pub message: String,
}

/// 一个脚本的清单（`cloudime.script{…}`）：每个脚本必须**最先**声明一次。
struct Manifest {
    /// 这一次运行的实例编号；处理函数 / 定时器 / 异步请求都跟着它走。
    instance_id: ScriptInstanceId,

    /// 脚本文件夹名：设置页的启用 / 禁用、i 模式定位都用它。
    id: String,

    /// 脚本入口文件名（含 `.lua`）；清单没写 `name` 时也拿它当名字。
    file: String,

    /// 脚本文件夹的绝对 / 相对路径：`cloudime.shared_path` 这一组 API 按它解析。
    dir: PathBuf,

    /// 日志里点名用；缺省 = 文件夹名。
    name: String,

    /// 设置页列表里的一句话介绍；缺省 `None`（那边取文件夹名）。
    description: Option<String>,

    /// 单次调用的指令数上限；`None` = 用全局缺省。只能收窄（钳到 [`INSTRUCTION_BUDGET`]）。
    budget: Option<u32>,

    /// 单次调用的墙钟上限。
    timeout: Duration,

    /// 只在哪些应用里跑（exe 文件名，大小写不敏感）；空 = 所有应用。
    apps: Vec<String>,

    /// 出错回调；`None` = 脚本写的是 `false`（不处理，运行时直接中止这一次）。
    on_error: Option<Function>,

    /// 合并顺序：大的排在后面，于是盖住前面的（同值按登记顺序）。
    priority: i32,

    /// 由什么触发（清单**必填**）：只按它收对应的事件。
    trigger: TriggerCondition,

    /// `time_range` 的时间段；其余触发条件是 `None`。
    time_range: Option<TimeRange>,

    /// 这个时间段窗口（开始那天的年月日）已经触发过没有：每个窗口只派一次。
    time_fired: Cell<Option<(i16, i8, i8)>>,

    /// `combination_key` 要的修饰键位图（`0` = 不按修饰键，单键）；其余触发条件是 `0`。
    combination_modifiers: u8,

    /// `combination_key` 要的那些键（虚拟键码）；其余触发条件是空。
    wanted_keys: Vec<u32>,

    /// 清单的 `system_hotkey`（缺省 false）：`true` 时这套组合键由 Server 用 Windows
    /// `RegisterHotKey` 注册成系统级热键，不再走 TSF 的按键路径。
    system_hotkey: bool,

    /// `candidate_context` 要比对的拼音串（已规范化：去掉分隔符 / 空白、转小写）。
    candidate_pinyin: Option<String>,

    /// 要不要每次派发前刷新 `cloudime.context`（按键路径上 DLL 会多读一次光标前文）。
    needs_context: bool,

    /// 手动触发脚本要不要同时列进 i 模式（`show_in_i_mode`，缺省 false）。
    show_in_i_mode: bool,
}

impl Manifest {
    /// **自动触发脚本**：没有用户明确的「运行这个脚本」动作就会被派发 ——
    /// 时间段 / 候选拼音 / 焦点程序，以及不带修饰键的单键组合（例如自动序号的 Enter）。
    /// 这类脚本即使写了 `show_in_i_mode` 也不进 i 模式。
    fn auto_trigger(&self) -> bool {
        match self.trigger {
            TriggerCondition::TimeRange
            | TriggerCondition::CandidateContext
            | TriggerCondition::FocusApp => true,
            TriggerCondition::CombinationKey => self.combination_modifiers == 0,
            TriggerCondition::Manual => false,
        }
    }
}

impl Manifest {
    /// 这个应用跑不跑这个脚本（`apps` 空 = 所有应用都跑）。
    fn runs_in(&self, app: &str) -> bool {
        self.apps.is_empty()
            || self
                .apps
                .iter()
                .any(|name| name.trim().eq_ignore_ascii_case(app.trim()))
    }

    /// 这个事件该不该派给这个脚本。
    ///
    /// `key` 是 `(虚拟键码, 修饰键位图)`、`pinyin` 是这一次组句的拼音串（已规范化）——
    /// 只有当前触发条件对得上的脚本才收。`startup` / `window` 谁都收（窗口是脚本自己建的）。
    fn accepts(&self, event: &str, key: Option<(u32, u8)>, pinyin: Option<&str>) -> bool {
        match event {
            "startup" | "window" => true,
            "key" => key.is_some_and(|(vk, mask)| {
                self.trigger == TriggerCondition::CombinationKey
                    && mask == self.combination_modifiers
                    && self.wanted_keys.contains(&vk)
            }),
            "candidates" => {
                self.trigger == TriggerCondition::CandidateContext
                    && pinyin.is_some_and(|pinyin| self.candidate_pinyin.as_deref() == Some(pinyin))
            }
            "time" => {
                self.trigger == TriggerCondition::TimeRange
                    && current_minute().is_some_and(|minute| {
                        self.time_range.is_some_and(|range| range.contains(minute))
                    })
            }
            "focus" => self.trigger == TriggerCondition::FocusApp,
            _ => true,
        }
    }

    /// 到点了没有：本地时间落在这个脚本的时间段里、且这个窗口还没触发过。
    /// 触发过一次就记下窗口开始那天 —— 同一晚的 20:00–06:00 只派一次。
    fn mark_time_due(&self, now: &jiff::Zoned) -> bool {
        let Some(range) = self.time_range else {
            return false;
        };
        let minute = minute_of(now);
        let Some(start) = range.window_start(now.date(), minute) else {
            return false;
        };
        if self.time_fired.get() == Some(start) {
            return false;
        }
        self.time_fired.set(Some(start));
        true
    }

    /// 这一次调用用多少条指令（清单给了就收窄，不超全局上限）。
    fn instruction_budget(&self) -> u32 {
        self.budget
            .unwrap_or(INSTRUCTION_BUDGET)
            .min(INSTRUCTION_BUDGET)
    }
}

/// 一个已登记的处理函数：函数本体 + 它属于哪个脚本（清单里带着名字与限额）。
/// 按 `(priority, 登记顺序)` 派发 —— priority 大的在后面，于是合并时盖住前面的。
struct Handler {
    manifest: Rc<Manifest>,
    function: Function,

    /// 登记时的序号，用于同 priority 之间保持登记顺序。
    seq: u64,
}

/// `cloudime.every` 登记的周期回调：按脚本清单的限额执行，到点由工人循环的 tick 统一跑。
struct Timer {
    interval: Duration,
    next: Instant,
    manifest: Rc<Manifest>,
    function: Function,
}

/// 一次挂着的异步请求（`cloudime.http_get` / `cloudime.http_post` / `cloudime.http_request` / `cloudime.mcp.*` 共用这套管线）。
struct Pending {
    /// 日志里用的名字（HTTP 地址，或 `server/tool`）。
    label: String,

    /// 请求类型：决定结果怎么拼成给脚本的表。
    kind: PendingKind,

    /// 脚本给的响应时间限制：超过它才回来的结果一律丢掉。
    deadline: Instant,

    /// 结果回来时调的处理函数。
    callback: Function,

    /// 发请求那个脚本的清单（回调的限额与 `on_error` 按它来）。
    manifest: Rc<Manifest>,
}

/// 挂着的请求是 HTTP 还是 MCP。
enum PendingKind {
    /// `http_get` / `http_post` / `http_request`。
    Http { url: String },

    /// `cloudime.mcp.tools` / `cloudime.mcp.call`。
    Mcp { server: String, tool: String },
}

/// 一个脚本这一轮 MCP 任务链里显式启动过的外部 Server。
#[derive(Default)]
struct McpScope {
    /// 由这个脚本 `cloudime.mcp.start` 启动、尚未 `stop` 的 Server。
    servers: BTreeSet<String>,
}

/// 量一段文字要用哪个字体（`cloudime.ui.measure` 的第二个参数）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeasureFont {
    /// 拼音串那一行。
    Pinyin,

    /// 候选词（缺省）。
    Candidate,

    /// 候选项序号。
    ItemNumber,

    /// 翻译 Tip / 在线翻译那一行。
    Translate,
}

impl MeasureFont {
    /// 脚本里写的那几个名字。
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name {
            "pinyin" => Some(Self::Pinyin),
            "candidate" => Some(Self::Candidate),
            "item_number" => Some(Self::ItemNumber),
            "translate" => Some(Self::Translate),
            _ => None,
        }
    }

    /// 报错时列出来的合法名字。
    const NAMES: &'static str = "pinyin / candidate / item_number / translate";
}

/// `cloudime.ui.measure` 背后的量尺：由 Server 装（[`Runtime::set_measure`]），单位是**点**。
pub type MeasureHook = Rc<dyn Fn(&str, MeasureFont) -> Option<(f32, f32)>>;

/// `cloudime.get_theme()` 背后的主题：由 Server 装（[`Runtime::set_theme_hook`]），每次调用现读当前主题。
/// 表形如 `{ candidate = { … }, bar = { … }, tip = { … } }`，颜色是 `#AARRGGBB`。
pub type ThemeHook = Rc<dyn Fn(&Lua) -> mlua::Result<Table>>;

/// `cloudime.text.*` 要哪一段文本。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextRange {
    /// 整篇（超上限时留光标附近那一段）。
    All,

    /// 光标之前那一段。
    Before,

    /// 光标之后那一段。
    After,
}

/// `cloudime.text.*` 背后的取文本接口：由 Server 装（[`Runtime::set_text_hook`]）。
/// 返回 `(文本, 有没有被截过)`；**这一拍还拿不到就给 `None`** —— 脚本那边是 `nil`
/// （取文本要 DLL 读、走一个来回，第一次调用经常是 `nil`，下一次调用就有了）。
pub type TextHook = Rc<dyn Fn(TextRange, u64) -> Option<(String, bool)>>;

/// `cloudime.clipboard.settext` 背后的实现：由 Server 装（[`Runtime::set_clipboard`]）。
pub type ClipboardSetHook = Rc<dyn Fn(&str) -> Result<(), String>>;

/// `cloudime.clipboard.gettext` 背后的实现：由 Server 装（[`Runtime::set_clipboard`]）。
/// `Ok(None)` = 剪贴板里没有文本（图片 / 文件 / 空）。
pub type ClipboardGetHook = Rc<dyn Fn() -> Result<Option<String>, String>>;

/// `cloudime.clipboard.clear` 背后的实现：清空整个剪贴板（由 Server 装）。
pub type ClipboardClearHook = Rc<dyn Fn() -> Result<(), String>>;

/// `cloudime.keyboard.press` 背后的实现：由 Server 装（[`Runtime::set_keyboard`]）。
/// 参数是一组 `ctrl+alt+key` 形式的组合键；返回失败原因。
pub type KeyboardHook = Rc<dyn Fn(&str) -> Result<(), String>>;

/// `cloudime.get_curr_config` 背后的实现：由 Server 装（[`Runtime::set_config_hook`]），
/// 把当前配置拼成一张 Lua 表（键名与 `config.toml` 一致，另加 `theme.available`；见 `lua.md`）。
pub type ConfigHook = Rc<dyn Fn(&Lua) -> mlua::Result<Table>>;

/// `cloudime.candidate.is_showing()` 背后的候选窗可见状态：由 Server 装
/// （[`Runtime::set_candidate_showing_hook`]）。`true` = 候选窗当前实际可见。
pub type CandidateShowingHook = Rc<dyn Fn() -> bool>;

/// `cloudime.candidate.highlight.get_text()` 背后的当前高亮候选显示文本：由 Server 装
/// （[`Runtime::set_candidate_highlight_hook`]）。没有高亮候选时给 `None`（脚本那边是 `nil`）。
pub type CandidateHighlightHook = Rc<dyn Fn() -> Option<String>>;

/// `cloudime.foreground_app` 背后的实现：由 Server 装（[`Runtime::set_app_hook`]），
/// 返回当前聚焦的宿主程序 exe 名；没聚焦任何程序时给 `None`（脚本那边是 `nil`）。
pub type AppHook = Rc<dyn Fn() -> Option<String>>;

/// `cloudime.window.message_dialog` 背后的实现：由 Server 装（[`Runtime::set_message_dialog_hook`]）。
/// 工人线程在这里阻塞，等 UI 线程同步返回按钮下标。
pub type MessageDialogHook = Rc<dyn Fn(&window::MessageDialogRequest) -> u8>;

/// `cloudime.window.text_input_dialog` 背后的实现：由 Server 装
/// （[`Runtime::set_text_input_dialog_hook`]）。工人线程在这里阻塞，等 UI 线程同步返回文本。
pub type TextInputDialogHook = Rc<dyn Fn(&window::TextInputDialogRequest) -> String>;

/// `cloudime.window.save_file_dialog` 背后的实现：由 Server 装
/// （[`Runtime::set_save_file_dialog_hook`]）。工人线程在这里阻塞，等 UI 线程同步弹完
/// 系统「另存为」对话框；返回 `Ok(Some(path))` / `Ok(None)`（用户取消）/ `Err(原因)`。
pub type SaveFileDialogHook =
    Rc<dyn Fn(&window::SaveFileDialogRequest) -> Result<Option<String>, String>>;

/// 窗口里篮子句柄（`win:basket(name)`）背后的实现：由 Server 装
/// （[`Runtime::set_basket_hook`]），工人线程在这里阻塞，等 UI 线程同步执行并返回结果。
pub type BasketHook = Rc<dyn Fn(&window::BasketRequest) -> Result<window::BasketResult, String>>;

/// 脚本要的候选窗尺寸（`cloudime.candidate.set_*`）。
///
/// 每一项都是「这次有没有提 / 提了什么」：`None` = 没提，`Some(None)` = 恢复默认（配置 / 滚轮），
/// `Some(Some(v))` = 设成 `v`。Server 取一次就清（见 [`Runtime::take_size_request`]）。
#[derive(Debug, Clone, Copy, Default)]
pub struct SizeRequest {
    /// 候选窗口的最小宽度（像素）：竖排、横排都生效。
    pub min_width: Option<Option<f32>>,

    /// 一页几个候选（5–9）。
    pub page_size: Option<Option<usize>>,

    /// 缩放倍数（`1.0` = 100%）。
    pub scale: Option<Option<f32>>,
}

impl SizeRequest {
    /// 这次一项都没提（Server 据此可以跳过整段）。
    pub fn is_empty(&self) -> bool {
        self.min_width.is_none() && self.page_size.is_none() && self.scale.is_none()
    }
}

/// 脚本能给的最小宽度上限（与设置页那一项的夹取一致）；再大就是没有意义的巨窗。
const MAX_SCRIPT_MIN_WIDTH: f32 = 2000.0;

/// 一页候选数的范围（与 `cloudime_platform` 的 `MIN/MAX_CANDIDATE_COUNT` 一致）。
const SCRIPT_PAGE_SIZE_RANGE: (usize, usize) = (5, 9);

/// 脚本能给的最小 / 最大缩放（与候选窗 `Ctrl + 滚轮` 的级数范围一致：`1.2^-3` … `1.2^6`）。
const SCRIPT_SCALE_RANGE: (f32, f32) = (0.578_703_7, 2.985_984);

/// 异步请求那套共享状态：挂着的请求、请求号、工作线程发回结果的通道。
struct Requests {
    /// 请求号 → 挂着的请求。
    pending: RefCell<HashMap<u64, Pending>>,

    /// 下一个请求号。
    next_request: Cell<u64>,

    /// HTTP 工作线程发回的结果；[`Runtime::poll_requests`] 收。
    results: RefCell<mpsc::Receiver<(u64, http::Outcome)>>,

    /// 上面那个通道的发送端（clone 进工作线程）。
    tx: mpsc::Sender<(u64, http::Outcome)>,

    /// MCP 代理线程发回的结果；[`Runtime::poll_requests`] 收。
    mcp_results: RefCell<mpsc::Receiver<(u64, ResponseBody)>>,

    /// 上面那个通道的发送端（交给 Server 的 MCP 代理线程）。
    mcp_tx: mpsc::Sender<(u64, ResponseBody)>,
}

impl Requests {
    fn new() -> Self {
        let (tx, results) = mpsc::channel();
        let (mcp_tx, mcp_results) = mpsc::channel();
        Self {
            pending: RefCell::new(HashMap::new()),
            next_request: Cell::new(0),
            results: RefCell::new(results),
            tx,
            mcp_results: RefCell::new(mcp_results),
            mcp_tx,
        }
    }
}

/// 脚本运行时：一个 Lua 状态 + 从脚本目录里加载来的处理函数。
pub struct Runtime {
    /// Lua 状态：脚本的全局变量、`cloudime` 表都住在这里。
    lua: Lua,

    /// 事件名 → 处理函数。与 `cloudime.on` 的闭包共享。
    handlers: Rc<RefCell<HashMap<String, Vec<Handler>>>>,

    /// 正在执行 / 正在登记的那个脚本（`on` 记名、加载完取清单用）。
    current: Rc<RefCell<String>>,

    /// 正在执行的那个脚本所在的文件夹：`cloudime.shared_path` / `layout_path` / `dll_path` /
    /// `saved_path` 都按它解析。不在脚本里调用时是 `None`。
    script_dir: Rc<RefCell<Option<PathBuf>>>,

    /// 正在加载的那个脚本的清单（`cloudime.script` 里设、`cloudime.on` 里要求已有；
    /// 派发时按「正在跑的那个脚本」重设 —— 脚本里的 `log` / `http_get` 靠它认脚本）。
    manifest: Rc<RefCell<Option<Rc<Manifest>>>>,

    /// 正在加载脚本时预分配的运行实例编号：`cloudime.script` 建清单时写进 `Manifest`。
    current_instance: Rc<Cell<Option<ScriptInstanceId>>>,

    /// 是不是在**加载期**（`cloudime.on` 只允许这会儿调；运行期再登记就报错）。
    loading: Rc<Cell<bool>>,

    /// 这一次调用的限额：`(已用指令, 指令上限, 墙钟截止)`。钩子读它，每次调用前重设。
    limits: Rc<Cell<(u32, u32, Instant)>>,

    /// 处理函数登记序号（同 priority 之间保持登记顺序）。
    seq: Rc<Cell<u64>>,

    /// `cloudime.every` 登记的周期回调；工人循环每个 tick 检查一次。
    timers: Rc<RefCell<Vec<Timer>>>,

    /// 加载期登记、查询期只读的 V 模式前缀 / 候选。
    v_mode_entries: Rc<RefCell<Vec<VModeEntry>>>,

    /// 异步请求那套共享状态（`http_get` / `http_post`）。
    requests: Rc<Requests>,

    /// `mcp.toml` 里的 Server（`cloudime.mcp.servers()` 与白名单校验用）。
    mcp_servers: Rc<RefCell<Vec<ServerSummary>>>,

    /// 发往 MCP 代理线程的请求通道；Server 没接 MCP 时是 `None`。
    mcp_requests: Rc<RefCell<Option<mpsc::Sender<McpRequest>>>>,

    /// 这一轮 MCP 任务链里各脚本显式启动的 Server；链尾自动 stop。
    mcp_scope: Rc<RefCell<HashMap<String, McpScope>>>,

    /// sidecar 是不是由 Lua 的 `cloudime.mcp.start` 拉起的；链尾要把它关掉。
    mcp_client_lua_owned: Rc<Cell<bool>>,

    /// 脚本调过 `cloudime.candidate.redraw()`：请 Server 把当前这一屏重算一遍再重画。
    /// 就是一个「脏」标记 —— 派发/回调结束后 Server 取一次（取了就清）。
    redraw: Rc<Cell<bool>>,

    /// 脚本调过 `cloudime.caret()`：请 Server 让 DLL 量一次光标位置（下一次按键时）。
    /// 派发/回调结束后 Server 取一次（取了就清）。
    caret: Rc<Cell<bool>>,

    /// 安装目录（`Images\` / `Scripts\` 的上一级）：`cloudime.install_dir()` / `install_path()`
    /// 用它。不是正式安装（测试 / CLI）时是 `None`。
    install: Rc<install::InstallDir>,

    /// 脚本要的候选窗尺寸（`cloudime.candidate.set_*`）：派发/回调结束后 Server 取一次。
    size: Rc<RefCell<SizeRequest>>,

    /// 脚本要换的主题（`cloudime.apply_theme`）：`None` = 没提，`Some(None)` = 去掉这次设的主题，
    /// `Some(Some(名))` = 换到它。派发/回调结束后 Server 取一次。
    theme: Rc<RefCell<Option<Option<String>>>>,

    /// 候选窗最近一次画出来的内容区尺寸（点）；`cloudime.candidate.width()` 读它。
    viewport: Rc<RefCell<Option<(f32, f32)>>>,

    /// 候选窗当前是否实际可见：`cloudime.candidate.is_showing()` 读它，Server 装 hook。
    candidate_showing: Rc<RefCell<Option<CandidateShowingHook>>>,

    /// 当前高亮候选的显示文本：`cloudime.candidate.highlight.get_text()` 读它，Server 装 hook。
    candidate_highlight: Rc<RefCell<Option<CandidateHighlightHook>>>,

    /// 脚本调过 `cloudime.candidate.highlight.set_text()`：待 Server 应用的高亮候选显示文本
    /// （`None` = 没请求；`Some(None)` = 恢复默认显示；`Some(Some(text))` = 改成 `text`）。
    highlight_text: Rc<RefCell<Option<Option<String>>>>,

    /// 脚本调过 `cloudime.candidate.cancel(keep_input)`：待 Server 落地的取消 / 打断请求。
    cancel: Rc<RefCell<Option<bool>>>,

    /// 量尺（`cloudime.ui.measure`）：Server 用 [`Runtime::set_measure`] 装进来。
    measure: Rc<RefCell<Option<MeasureHook>>>,

    /// 当前主题（`cloudime.get_theme()`）：Server 用 [`Runtime::set_theme_hook`] 装进来。
    theme_hook: Rc<RefCell<Option<ThemeHook>>>,

    /// 取输入框文本的接口（`cloudime.text.*`）：Server 用 [`Runtime::set_text_hook`] 装进来。
    text_hook: Rc<RefCell<Option<TextHook>>>,

    /// 剪贴板（`cloudime.clipboard.*`）：Server 用 [`Runtime::set_clipboard`] 装进来。
    clipboard_set: Rc<RefCell<Option<ClipboardSetHook>>>,
    clipboard_get: Rc<RefCell<Option<ClipboardGetHook>>>,
    clipboard_clear: Rc<RefCell<Option<ClipboardClearHook>>>,
    /// 模拟组合键（`cloudime.keyboard.press`）；Server 用 Windows `SendInput` 实现。
    keyboard: Rc<RefCell<Option<KeyboardHook>>>,

    /// 当前配置（`cloudime.get_curr_config`）：Server 用 [`Runtime::set_config_hook`] 装进来。
    config_hook: Rc<RefCell<Option<ConfigHook>>>,

    /// 当前前台程序名（`cloudime.foreground_app`）：Server 用 [`Runtime::set_app_hook`] 装进来。
    app_hook: Rc<RefCell<Option<AppHook>>>,

    /// 同步消息对话框（`cloudime.window.message_dialog`）：Server 装进来。
    message_dialog_hook: Rc<RefCell<Option<MessageDialogHook>>>,

    /// 同步文本输入对话框（`cloudime.window.text_input_dialog`）：Server 装进来。
    text_input_dialog_hook: Rc<RefCell<Option<TextInputDialogHook>>>,

    /// 同步系统「另存为」对话框（`cloudime.window.save_file_dialog`）：Server 装进来。
    save_file_dialog_hook: Rc<RefCell<Option<SaveFileDialogHook>>>,

    /// 窗口里篮子句柄的同步调用（`win:basket(name).*`）：Server 装进来。
    basket_hook: Rc<RefCell<Option<BasketHook>>>,

    /// `cloudime` 表本体：脚本只拿到只读代理，运行时自己写 `context` 这类刷新值。
    host: Rc<RefCell<Option<Table>>>,

    /// 已加载脚本的清单（按加载顺序）；运行期异常时只移除出错的那个实例。
    manifests: RefCell<Vec<Rc<Manifest>>>,

    /// V 模式前缀 / 候选与所属脚本实例一一对应（移除脚本时一起撤回）。
    v_mode_owners: Rc<RefCell<Vec<ScriptInstanceId>>>,

    /// 运行期异常队列：由脚本线程 / worker 在派发后取走并交给 Server。
    failures: RefCell<Vec<ScriptFailure>>,

    /// 脚本要建的窗口 / 对窗口的操作（`cloudime.window.*`）：派发 / 回调结束后 Server 取一次。
    window_requests: Rc<RefCell<Vec<window::Request>>>,

    /// 窗口编号分配器（脚本句柄上的 `id`；UI 线程按它认窗口）。
    /// 默认从 1 递增；后台 worker 可换成共享的进程级高号段计数器，避免多实例撞号。
    window_ids: Rc<RefCell<Box<dyn Fn() -> window::WindowId>>>,

    /// 脚本侧看到的编辑框文本缓存（UI 线程的 `text_changed` 事件刷新）。
    window_texts: window::TextCache,
}

impl Runtime {
    /// 建一个不读盘、也没有脚本的运行时：`RouterConfig::scripts_dir` 为空（测试、或以后「脚本开关
    /// 关掉」）时用它，Lua 状态照建，派发照样安全地什么都不做。
    pub fn none() -> Self {
        let runtime = Self {
            lua: Lua::new(),
            handlers: Rc::new(RefCell::new(HashMap::new())),
            current: Rc::new(RefCell::new(String::new())),
            script_dir: Rc::new(RefCell::new(None)),
            manifest: Rc::new(RefCell::new(None)),
            current_instance: Rc::new(Cell::new(None)),
            loading: Rc::new(Cell::new(false)),
            limits: Rc::new(Cell::new((0, INSTRUCTION_BUDGET, Instant::now()))),
            seq: Rc::new(Cell::new(0)),
            timers: Rc::new(RefCell::new(Vec::new())),
            v_mode_entries: Rc::new(RefCell::new(Vec::new())),
            v_mode_owners: Rc::new(RefCell::new(Vec::new())),
            failures: RefCell::new(Vec::new()),
            manifests: RefCell::new(Vec::new()),
            requests: Rc::new(Requests::new()),
            mcp_servers: Rc::new(RefCell::new(Vec::new())),
            mcp_requests: Rc::new(RefCell::new(None)),
            mcp_scope: Rc::new(RefCell::new(HashMap::new())),
            mcp_client_lua_owned: Rc::new(Cell::new(false)),
            redraw: Rc::new(Cell::new(false)),
            caret: Rc::new(Cell::new(false)),
            install: Rc::new(install::InstallDir::default()),
            size: Rc::new(RefCell::new(SizeRequest::default())),
            theme: Rc::new(RefCell::new(None)),
            viewport: Rc::new(RefCell::new(None)),
            candidate_showing: Rc::new(RefCell::new(None)),
            candidate_highlight: Rc::new(RefCell::new(None)),
            highlight_text: Rc::new(RefCell::new(None)),
            cancel: Rc::new(RefCell::new(None)),
            measure: Rc::new(RefCell::new(None)),
            theme_hook: Rc::new(RefCell::new(None)),
            text_hook: Rc::new(RefCell::new(None)),
            clipboard_set: Rc::new(RefCell::new(None)),
            clipboard_get: Rc::new(RefCell::new(None)),
            clipboard_clear: Rc::new(RefCell::new(None)),
            keyboard: Rc::new(RefCell::new(None)),
            config_hook: Rc::new(RefCell::new(None)),
            app_hook: Rc::new(RefCell::new(None)),
            message_dialog_hook: Rc::new(RefCell::new(None)),
            text_input_dialog_hook: Rc::new(RefCell::new(None)),
            save_file_dialog_hook: Rc::new(RefCell::new(None)),
            basket_hook: Rc::new(RefCell::new(None)),
            host: Rc::new(RefCell::new(None)),
            window_requests: Rc::new(RefCell::new(Vec::new())),
            window_ids: Rc::new(RefCell::new(Box::new({
                let seq = Rc::new(Cell::new(0u32));
                move || next_window_id(&seq)
            }))),
            window_texts: Rc::new(RefCell::new(HashMap::new())),
        };
        if let Err(error) = install_host_api(&runtime) {
            // 装不上就少了 `cloudime` 表，脚本会报 nil：记一条，别让 Server 起不来。
            tracing::warn!(%error, "装脚本宿主 API 失败，脚本将没有 cloudime 表");
        }
        runtime
    }

    /// 按清单给这一次调用上紧限额（`limits` 就是钩子读的那一份）。
    fn arm(&self, manifest: &Manifest) {
        self.limits.set((
            0,
            manifest.instruction_budget(),
            Instant::now() + manifest.timeout,
        ));
    }

    /// 读 `dir` 下的脚本文件夹（按文件夹名排序）依次执行。目录不在 / 读不了就什么都不加载。
    ///
    /// 每个文件夹就是一个脚本：根部必须**正好有一个** `.lua`（入口）；`shared` / `layouts` /
    /// `dlls` / `saved` 子目录不参与启动加载。跳过根部的 [`TEMPLATE_FILE`]（随包的清单骨架）
    /// 与 `disabled` 里列到的**文件夹名**（大小写不敏感；来自 `[script] disabled`）。
    pub fn load(dir: &Path, disabled: &[String]) -> Self {
        Self::load_internal(dir, disabled, &[])
    }

    /// 和 [`Self::load`] 一样，但跳过 `excluded` 里的脚本文件夹名（大小写不敏感）。
    /// Server 用它在主运行时里跳过已经进后台脚本池的自动触发脚本。
    pub fn load_excluding(dir: &Path, disabled: &[String], excluded: &[String]) -> Self {
        Self::load_internal(dir, disabled, excluded)
    }

    fn load_internal(dir: &Path, disabled: &[String], excluded: &[String]) -> Self {
        let mut runtime = Self::none();
        // 脚本目录的上一级就是安装目录：加载期就能用 `cloudime.install_dir()` / `install_path()`
        //（`Scripts\` 与 `Images\` 同级）。相对路径 / 没有上一级时留 `None`。
        if let Some(root) = dir.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            runtime.set_install_dir(root.to_path_buf());
        }
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) => {
                tracing::debug!(%error, dir = %dir.display(), "脚本目录读不了，这次不加载脚本");
                return runtime;
            }
        };
        let mut folders = Vec::new();
        let mut flat = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("lua"))
                && !path
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case(TEMPLATE_FILE))
            {
                flat.push(
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                );
            }
        }
        folders.sort();
        for folder in folders {
            let Some(id) = folder.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if is_disabled(id, disabled) {
                tracing::debug!(folder = id, "跳过（已禁用）");
                continue;
            }
            if is_excluded(id, excluded) {
                tracing::debug!(folder = id, "跳过（由后台脚本池加载）");
                continue;
            }
            let entries = match script_entries_in(&folder) {
                Ok(entries) => entries,
                Err(error) => {
                    tracing::warn!(%error, folder = %folder.display(), "脚本文件夹读不了，跳过");
                    continue;
                }
            };
            match entries.as_slice() {
                [entry] => runtime.run(entry, &folder),
                [] => tracing::debug!(folder = id, "脚本文件夹里没有 .lua，跳过"),
                _ => tracing::warn!(
                    folder = id,
                    count = entries.len(),
                    "脚本文件夹根部只能有一个 .lua（入口），这个文件夹不加载"
                ),
            }
        }
        if !flat.is_empty() {
            tracing::warn!(
                files = ?flat,
                "Scripts 根部的 .lua 不再加载；请为每个脚本建一个文件夹，把入口 .lua 放进去"
            );
        }
        tracing::info!(
            dir = %dir.display(),
            scripts = runtime.manifests.borrow().len(),
            handlers = runtime.handler_count(),
            "脚本已加载"
        );
        runtime
    }

    /// 只加载一个脚本文件夹里的入口文件（i 模式的 Shift+数字在独立线程里跑脚本时用）：
    /// 不读同目录其它脚本。
    ///
    /// 安装目录按「脚本文件夹 → `Scripts` → 安装目录」推；和 [`Self::load`] 的规则一致。
    pub fn load_file(path: &Path) -> Self {
        let instance_id = ScriptInstanceId::allocate();
        Self::load_file_instance(path, instance_id)
    }

    /// 和 [`Self::load_file`] 一样，但使用调用方预先分配的实例编号（后台脚本由工人线程分配）。
    pub fn load_file_instance(path: &Path, instance_id: ScriptInstanceId) -> Self {
        let mut runtime = Self::none();
        if let Some(folder) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            if let Some(root) = folder.parent().and_then(Path::parent)
                && !root.as_os_str().is_empty()
            {
                runtime.set_install_dir(root.to_path_buf());
            }
            runtime.run_instance(path, folder, instance_id);
        }
        runtime
    }

    /// 执行一个脚本文件夹里的入口文件，并分配新的运行实例编号。
    fn run(&mut self, path: &Path, folder: &Path) {
        let instance_id = ScriptInstanceId::allocate();
        self.run_instance(path, folder, instance_id);
    }

    /// 执行一个脚本文件夹里的入口文件。**加载期出错（含清单不合法）= 这个脚本无效**：记一条日志、
    /// 继续下一个；它注册过一半的处理函数也一并撤掉（不然「无效」的脚本还会被派发到）。
    fn run_instance(&mut self, path: &Path, folder: &Path, instance_id: ScriptInstanceId) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let source = match std::fs::read_to_string(path) {
            Ok(source) => source,
            Err(error) => {
                tracing::warn!(%error, script = %name, "脚本读不了，跳过");
                return;
            }
        };
        let first_new_seq = self.seq.get() + 1;
        let first_new_v_mode = self.v_mode_entries.borrow().len();
        let first_new_timer = self.timers.borrow().len();
        *self.current.borrow_mut() = name.clone();
        *self.script_dir.borrow_mut() = Some(folder.to_path_buf());
        *self.manifest.borrow_mut() = None;
        self.current_instance.set(Some(instance_id));
        self.loading.set(true);
        // 清单还没读出来，先用全局上限与 `LOAD_TIMEOUT` 兜住加载期
        self.limits
            .set((0, INSTRUCTION_BUDGET, Instant::now() + LOAD_TIMEOUT));
        let executed = self
            .lua
            .load(&source)
            .set_name(path.to_string_lossy().as_ref())
            .exec();
        self.loading.set(false);
        self.current_instance.set(None);
        self.current.borrow_mut().clear();
        self.script_dir.borrow_mut().take();
        let (executed_ok, manifest) = match executed {
            Ok(()) => (true, self.manifest.borrow_mut().take()),
            Err(error) => {
                tracing::warn!(%error, script = %name, "脚本执行出错，判无效，跳过");
                (false, None)
            }
        };
        let Some(manifest) = manifest else {
            if executed_ok {
                tracing::warn!(
                    script = %name,
                    "脚本没有在最前面声明清单（cloudime.script{{…}}），判无效，跳过"
                );
            }
            self.retract_handlers(first_new_seq);
            self.v_mode_entries.borrow_mut().truncate(first_new_v_mode);
            self.v_mode_owners.borrow_mut().truncate(first_new_v_mode);
            self.timers.borrow_mut().truncate(first_new_timer);
            return;
        };
        tracing::info!(
            script = %manifest.name,
            folder = %manifest.id,
            instance = manifest.instance_id.raw(),
            description = manifest.description.as_deref().unwrap_or("-"),
            file = %name,
            "脚本已加载"
        );
        let auto = manifest.auto_trigger();
        if auto && manifest.show_in_i_mode {
            tracing::warn!(
                script = %manifest.name,
                folder = %manifest.id,
                "自动触发脚本的 show_in_i_mode 已忽略（不会出现在 i 模式）"
            );
        }
        self.manifests.borrow_mut().push(manifest);
    }

    fn script_infos_in(manifests: &[Rc<Manifest>]) -> Vec<ScriptInfo> {
        manifests
            .iter()
            .map(|manifest| ScriptInfo {
                instance_id: manifest.instance_id,
                id: manifest.id.clone(),
                name: manifest.name.clone(),
                description: manifest.description.clone(),
                file: manifest.file.clone(),
                trigger: manifest.trigger,
                combination_modifiers: manifest.combination_modifiers,
                wanted_keys: manifest.wanted_keys.clone(),
                system_hotkey: manifest.system_hotkey,
                i_mode: match manifest.trigger {
                    TriggerCondition::Manual => true,
                    TriggerCondition::CombinationKey => {
                        !manifest.auto_trigger() && manifest.show_in_i_mode
                    }
                    _ => false,
                },
                priority: manifest.priority,
            })
            .collect()
    }

    fn is_alive(&self, instance_id: ScriptInstanceId) -> bool {
        self.manifests
            .borrow()
            .iter()
            .any(|manifest| manifest.instance_id == instance_id)
    }

    /// 撤掉这次加载里登记的处理函数（序号 `>= first_new_seq` 的），别的脚本的原样留着。
    fn retract_handlers(&self, first_new_seq: u64) {
        let mut handlers = self.handlers.borrow_mut();
        for list in handlers.values_mut() {
            list.retain(|handler| handler.seq < first_new_seq);
        }
        handlers.retain(|_, list| !list.is_empty());
    }

    /// 把一类事件派给登记过的处理函数，`payload` 是它们收到的表。
    ///
    /// `app` 是这一刻的宿主应用名（exe 文件名）：给 `Some` 时**跳过清单里 `apps` 对不上的脚本**；
    /// 给 `None`（`startup`、HTTP 回调）就不按应用过滤。
    ///
    /// 返回处理函数们**返回的表**（按 `priority` + 登记顺序）：返回 `nil` 或别的东西的当没说话，跳过。
    /// 某个处理函数报错 / 超限额只中止这一次（先调它清单里的 `on_error`），其余照常。
    pub fn dispatch(&self, event: &str, payload: Table, app: Option<&str>) -> Vec<Table> {
        self.dispatch_filtered(event, payload, app, None, None, None)
    }

    /// 只把事件派给 `id` 这个脚本文件夹（i 模式按数字运行指定脚本）。
    pub fn dispatch_to_script(
        &self,
        id: &str,
        event: &str,
        payload: Table,
        app: Option<&str>,
    ) -> Vec<Table> {
        self.dispatch_filtered(event, payload, app, Some(id), None, None)
    }

    /// 把事件派给除 `exclude_id` 文件夹之外的主运行时脚本（后台副本接管自己窗口的按键时用）。
    pub fn dispatch_except_script(
        &self,
        exclude_id: &str,
        event: &str,
        payload: Table,
        app: Option<&str>,
    ) -> Vec<Table> {
        self.dispatch_filtered(event, payload, app, None, None, Some(exclude_id))
    }

    /// 只把事件派给指定运行实例（窗口事件按窗口所属实例回派）。
    pub fn dispatch_to_instance(
        &self,
        instance_id: ScriptInstanceId,
        event: &str,
        payload: Table,
        app: Option<&str>,
    ) -> Vec<Table> {
        self.dispatch_filtered(event, payload, app, None, Some(instance_id), None)
    }

    fn dispatch_filtered(
        &self,
        event: &str,
        payload: Table,
        app: Option<&str>,
        only_id: Option<&str>,
        only_instance: Option<ScriptInstanceId>,
        exclude_id: Option<&str>,
    ) -> Vec<Table> {
        // UI 线程的编辑框文本变化先落进脚本侧缓存，`win:get_text` 不用等下一个来回。
        if event == "window" {
            crate::window::observe_list_box_event(&payload);
            let id = payload.get::<u32>("id").ok();
            let control = payload.get::<String>("control").ok();
            let text = payload.get::<String>("text").ok();
            if let (Some(id), Some(control), Some(text)) = (id, control.clone(), text) {
                self.window_texts.borrow_mut().insert((id, control), text);
            }
        }
        // `key`：组句里 Server 会派发**所有**按键，组合键脚本只该收它声明的那一组（修饰键 + 键）。
        let key = (event == "key")
            .then(|| {
                let vk = payload.get::<u32>("vk").ok()?;
                let mask = u8::from(payload.get::<bool>("ctrl").unwrap_or(false))
                    | (u8::from(payload.get::<bool>("alt").unwrap_or(false)) << 1)
                    | (u8::from(payload.get::<bool>("shift").unwrap_or(false)) << 2)
                    | (u8::from(payload.get::<bool>("win").unwrap_or(false)) << 3);
                Some((vk, mask))
            })
            .flatten();
        // `candidates`：只派给「拼音串正好等于清单里那一段」的脚本（比较前去掉分隔符 / 空白）。
        let pinyin = (event == "candidates")
            .then(|| payload.get::<String>("pinyin").ok())
            .flatten()
            .map(|pinyin| normalize_pinyin(&pinyin));
        // 先把要调的东西 clone 出来再放开借用：处理函数里再 `cloudime.on` 会重入 `handlers`。
        let handlers: Vec<(Rc<Manifest>, Function)> = self
            .handlers
            .borrow()
            .get(event)
            .map(|list| {
                list.iter()
                    .filter(|handler| {
                        only_id.is_none_or(|id| handler.manifest.id.eq_ignore_ascii_case(id))
                    })
                    .filter(|handler| {
                        exclude_id.is_none_or(|id| !handler.manifest.id.eq_ignore_ascii_case(id))
                    })
                    .filter(|handler| {
                        only_instance
                            .is_none_or(|instance| handler.manifest.instance_id == instance)
                    })
                    .filter(|handler| app.is_none_or(|app| handler.manifest.runs_in(app)))
                    .filter(|handler| handler.manifest.accepts(event, key, pinyin.as_deref()))
                    .map(|handler| (handler.manifest.clone(), handler.function.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let mut responses = Vec::new();
        for (manifest, function) in &handlers {
            if !self.is_alive(manifest.instance_id) {
                continue;
            }
            // 让脚本里的 `log` / `http_get` / `*_path` 认得出「现在跑的是哪个脚本」
            //（限额与出错回调也按它）
            *self.current.borrow_mut() = manifest.name.clone();
            *self.script_dir.borrow_mut() = Some(manifest.dir.clone());
            *self.manifest.borrow_mut() = Some(manifest.clone());
            // 这一次调用按这个脚本的清单上紧限额（budget / timeout）
            self.arm(manifest);
            match function.call::<mlua::Value>(payload.clone()) {
                Ok(mlua::Value::Table(table)) => responses.push(table),
                // 返回 nil / 数字 / 字符串…：当它没说话
                Ok(_) => {}
                Err(error) => self.handle_call_error(manifest, event, &error),
            }
        }
        self.finish_mcp_scopes();
        self.script_dir.borrow_mut().take();
        responses
    }

    /// 处理一次运行期异常：记日志、调清单的 `on_error`，登记异常并把这个脚本从运行时移除。
    /// 同一 Lua 状态里其余脚本不受影响。
    fn handle_call_error(&self, manifest: &Rc<Manifest>, event: &str, error: &mlua::Error) {
        let mut message = error.to_string();
        tracing::warn!(
            %error,
            event,
            script = %manifest.name,
            folder = %manifest.id,
            instance = manifest.instance_id.raw(),
            "脚本运行异常，从脚本池销毁"
        );
        if let Err(on_error_error) = self.report_error(manifest, event, &message) {
            message.push_str(&format!("\non_error 回调也出错：{on_error_error}"));
        }
        self.failures.borrow_mut().push(ScriptFailure {
            instance_id: manifest.instance_id,
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            event: event.to_owned(),
            message,
        });
        self.remove_script(manifest.instance_id);
    }

    /// 出错时先调脚本清单里的 `on_error(event, message)`（它自己也按同一个清单限额）；
    /// 脚本写的是 `false`（不处理）时什么都不做。
    fn report_error(&self, manifest: &Manifest, event: &str, message: &str) -> Result<(), String> {
        let Some(on_error) = &manifest.on_error else {
            return Ok(());
        };
        *self.script_dir.borrow_mut() = Some(manifest.dir.clone());
        self.arm(manifest);
        if let Err(error) = on_error.call::<()>((event, message)) {
            tracing::warn!(%error, script = %manifest.name, "脚本的 on_error 回调也出错，忽略");
            return Err(error.to_string());
        }
        Ok(())
    }

    /// Lua 状态：派发方拿它拼事件载荷，以后要加宿主能力也从这里进。
    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// 加载成功且仍存活的脚本名（清单里的 `name`；日志 / 设置页显示用）。
    pub fn scripts(&self) -> Vec<String> {
        self.manifests
            .borrow()
            .iter()
            .map(|manifest| manifest.name.clone())
            .collect()
    }

    /// 加载期登记的 V 模式前缀与候选（纯数据快照；查询期不再碰 Lua）。
    pub fn v_mode_entries(&self) -> Vec<VModeEntry> {
        self.v_mode_entries.borrow().clone()
    }

    /// 加载成功且仍存活的脚本信息，顺序与 [`Self::scripts`] 一致（按脚本文件夹名排序）。
    pub fn script_infos(&self) -> Vec<ScriptInfo> {
        Self::script_infos_in(&self.manifests.borrow())
    }

    /// 取走运行期异常记录（每记录一条，就有一个脚本已从运行时移除）。
    pub fn take_failures(&self) -> Vec<ScriptFailure> {
        std::mem::take(&mut *self.failures.borrow_mut())
    }

    /// 从运行时移除一个脚本实例：撤掉它的处理函数、定时器、挂起请求与 V 模式候选，
    /// 让同一 Lua 状态里其余脚本继续运行。
    pub fn remove_script(&self, instance_id: ScriptInstanceId) -> bool {
        let removed = {
            let mut manifests = self.manifests.borrow_mut();
            let before = manifests.len();
            manifests.retain(|manifest| manifest.instance_id != instance_id);
            manifests.len() != before
        };
        if !removed {
            return false;
        }
        {
            let mut handlers = self.handlers.borrow_mut();
            for list in handlers.values_mut() {
                list.retain(|handler| handler.manifest.instance_id != instance_id);
            }
            handlers.retain(|_, list| !list.is_empty());
        }
        self.timers
            .borrow_mut()
            .retain(|timer| timer.manifest.instance_id != instance_id);
        self.requests
            .pending
            .borrow_mut()
            .retain(|_, pending| pending.manifest.instance_id != instance_id);
        let mut entries = self.v_mode_entries.borrow_mut();
        let mut owners = self.v_mode_owners.borrow_mut();
        let mut index = 0usize;
        entries.retain(|_| {
            let keep = owners.get(index).is_none_or(|owner| *owner != instance_id);
            index += 1;
            keep
        });
        owners.retain(|owner| *owner != instance_id);
        drop(owners);
        drop(entries);
        self.finish_mcp_scopes();
        true
    }

    /// 当前正在执行的脚本实例编号（处理函数 / 定时器 / 回调里）；不在脚本里调用时为 `None`。
    pub fn current_instance_id(&self) -> Option<ScriptInstanceId> {
        self.manifest
            .borrow()
            .as_ref()
            .map(|manifest| manifest.instance_id)
    }

    /// 有没有脚本关心这类事件。没人登记时派发方连载荷都不用拼。
    pub fn has_handlers(&self, event: &str) -> bool {
        self.handlers
            .borrow()
            .get(event)
            .is_some_and(|list| !list.is_empty())
    }

    /// 取一次「脚本请求重画候选窗」的标记（`cloudime.candidate.redraw()`）：取了就清。
    /// 派发完按键、或收完异步回调之后由 Server 调；为真时它会把当前这一屏重算一遍再重画。
    pub fn take_redraw_request(&self) -> bool {
        self.redraw.replace(false)
    }

    /// 取一次「脚本要的候选窗尺寸」（`cloudime.candidate.set_min_width` / `set_page_size` / `set_scale`）：
    /// 取了就清。Server 据此在本组句内改候选窗的大小（组句结束它自己回配置值，不归这里管）。
    pub fn take_size_request(&self) -> SizeRequest {
        std::mem::take(&mut *self.size.borrow_mut())
    }

    /// 取一次「脚本要改当前高亮候选的显示文本」（`cloudime.candidate.highlight.set_text`）：
    /// 取了就清。`None` = 没请求；`Some(None)` = 恢复默认显示；`Some(Some(text))` = 改成 `text`。
    pub fn take_highlight_text_request(&self) -> Option<Option<String>> {
        self.highlight_text.borrow_mut().take()
    }

    /// 取一次「脚本要取消 / 打断候选窗」（`cloudime.candidate.cancel(keep_input)`）：取了就清。
    /// `Some(false)` = 取消（Escape），`Some(true)` = 保留已选文本（Insert）。
    pub fn take_cancel_request(&self) -> Option<bool> {
        self.cancel.borrow_mut().take()
    }

    /// 取一次「脚本要换的主题」（`cloudime.apply_theme`）：取了就清。
    /// `None` = 没提；`Some(None)` = 回配置里的主题；`Some(Some(名))` = 换到它。
    pub fn take_theme_request(&self) -> Option<Option<String>> {
        self.theme.borrow_mut().take()
    }

    /// 脚本要光标位置（`cloudime.caret()`）：取一次（取了就清），Server 在 `KeyResult.want_caret`
    /// 里请 DLL 量。
    pub fn take_caret_request(&self) -> bool {
        self.caret.replace(false)
    }

    /// 装安装目录（`cloudime.install_dir()` / `install_path()` 用）。Server 建 Router 时调一次。
    pub fn set_install_dir(&self, dir: PathBuf) {
        self.install.set(dir);
    }

    /// 换本运行时的窗口编号分配器（后台 worker 共用进程级高号段计数器，避免多实例撞号）。
    pub fn set_window_id_allocator<F>(&self, allocator: F)
    where
        F: Fn() -> window::WindowId + 'static,
    {
        *self.window_ids.borrow_mut() = Box::new(allocator);
    }

    /// 取一次脚本对窗口的操作（`cloudime.window.*`），取了就清。
    ///
    /// 脚本在**工人线程**上产出这些请求，窗口在 **UI 线程**上建 / 改 / 收：Server 每次派发
    ///（按键、候选、`time`、HTTP 回调、窗口事件）结束后取一次，按顺序转给 UI 线程即可。
    /// UI 侧窗口已销毁：清理该窗口的虚拟列表 handler / 状态缓存。
    pub fn forget_window(&self, id: window::WindowId) {
        window::forget_window(id);
        self.window_texts
            .borrow_mut()
            .retain(|(window, _), _| *window != id);
    }

    pub fn take_window_requests(&self) -> Vec<window::Request> {
        let requests = std::mem::take(&mut *self.window_requests.borrow_mut());
        for request in &requests {
            if let window::Request::Close(id) = request {
                self.forget_window(*id);
            }
        }
        requests
    }

    /// 有没有攒着的窗口操作（`take_window_requests` 取走之前先看它 —— 别让「响应为空」把
    /// 只动窗口的那一拍提前返回掉）。
    pub fn has_window_requests(&self) -> bool {
        !self.window_requests.borrow().is_empty()
    }

    /// 有没有清单声明的触发条件是 `trigger` 的存活脚本：Server 据此决定要不要让 DLL 在没有组句时
    /// 也送 Ctrl 组合（`CombinationKey`）、要不要每次 tick 检查到点（`SysTime`）。
    pub fn uses_trigger(&self, trigger: TriggerCondition) -> bool {
        self.manifests
            .borrow()
            .iter()
            .any(|manifest| manifest.trigger == trigger)
    }

    /// 有没有存活脚本要「按键那一刻的光标前文」（清单 `needs_context = true`）：
    /// Server 据此让 DLL 在每个按键**之前**现读一份光标前文送上来（`cloudime.text.*` 读到的就是它）。
    /// 没有这类脚本时为 `false`，按键路径上一分钱不花。
    pub fn wants_surrounding_text(&self) -> bool {
        self.manifests
            .borrow()
            .iter()
            .any(|manifest| manifest.needs_context)
    }

    /// 脚本声明的那些键（清单 `keys`）的并集（虚拟键码，去重升序）：DLL 据此在没组句时也把这些键
    /// 送来问一趟（脚本不吃就重放回应用）。组合键的键也在这里 —— 修饰键那一条由
    /// [`Self::combination_key_masks`] 另外送。
    pub fn wanted_keys(&self) -> Vec<u32> {
        let mut keys = Vec::new();
        for manifest in self.manifests.borrow().iter() {
            if manifest.trigger == TriggerCondition::CombinationKey && !manifest.system_hotkey {
                keys.extend(manifest.wanted_keys.iter().copied());
            }
        }
        keys.sort_unstable();
        keys.dedup();
        keys
    }

    /// 脚本声明的「修饰键 + 键」配对（只含带修饰键的组合键，且不含 `system_hotkey = true`），
    /// 给 DLL 注册 TSF 保留键。`combination_modifiers = "none"` 的单键仍走 `script_keys` / 按键 sink。
    pub fn combination_hotkeys(&self) -> Vec<(u8, u32)> {
        let mut hotkeys = Vec::new();
        for manifest in self.manifests.borrow().iter() {
            if manifest.trigger != TriggerCondition::CombinationKey
                || manifest.combination_modifiers == 0
                || manifest.system_hotkey
            {
                continue;
            }
            for key in &manifest.wanted_keys {
                hotkeys.push((manifest.combination_modifiers, *key));
            }
        }
        hotkeys.sort_unstable();
        hotkeys.dedup();
        hotkeys
    }

    /// `system_hotkey = true` 的脚本声明的「修饰键 + 键」配对：Server 用 Windows `RegisterHotKey`
    /// 注册成系统级热键（只含带修饰键的组合，按修饰键 + 键排序去重）。
    pub fn system_hotkeys(&self) -> Vec<(u8, u32)> {
        let mut hotkeys = Vec::new();
        for manifest in self.manifests.borrow().iter() {
            if !manifest.system_hotkey
                || manifest.trigger != TriggerCondition::CombinationKey
                || manifest.combination_modifiers == 0
            {
                continue;
            }
            for key in &manifest.wanted_keys {
                hotkeys.push((manifest.combination_modifiers, *key));
            }
        }
        hotkeys.sort_unstable();
        hotkeys.dedup();
        hotkeys
    }

    /// 组合键脚本们要的那几套修饰键（清单 `combination_modifiers` 的并集，不含 `system_hotkey`）：
    /// 返回值的第 N 位置位 = 「修饰键位图 N」这套组合键要送上来（bit0 ctrl / bit1 alt / bit2 shift / bit3 win）。
    /// `0` = 一个带修饰键的组合键脚本都没有，DLL 那边按键路径与以前逐字节一致。
    pub fn combination_key_masks(&self) -> u16 {
        self.manifests
            .borrow()
            .iter()
            .fold(0u16, |masks, manifest| {
                if manifest.trigger != TriggerCondition::CombinationKey
                    || manifest.combination_modifiers == 0
                    || manifest.system_hotkey
                {
                    masks
                } else {
                    masks | (1u16 << manifest.combination_modifiers)
                }
            })
    }

    /// 有没有脚本在时间段里到点了（**每个时间段窗口每个脚本只算一次**）。
    /// 没有 `time_range` 脚本时永远 `false`（一秒都不花）。到点由 `dispatch("time", …)` 里的
    /// `Manifest::accepts` 逐脚本核对。
    pub fn time_due(&self) -> bool {
        if !self.uses_trigger(TriggerCondition::TimeRange) {
            return false;
        }
        let now = jiff::Zoned::now();
        let handlers = self.handlers.borrow();
        let Some(list) = handlers.get("time") else {
            return false;
        };
        let mut due = false;
        // 同一个脚本可能登记了多个 `time` 处理函数：清单只有一份，只判一次
        let mut seen: Vec<*const Manifest> = Vec::new();
        for handler in list {
            let manifest = Rc::as_ptr(&handler.manifest);
            if seen.contains(&manifest) {
                continue;
            }
            seen.push(manifest);
            if handler.manifest.mark_time_due(&now) {
                due = true;
            }
        }
        due
    }

    /// 有没有登记过 `cloudime.every` 周期回调。
    pub fn has_timers(&self) -> bool {
        !self.timers.borrow().is_empty()
    }

    /// 下一次周期回调的到点时间；没登记回调时是 `None`。后台脚本 worker 用它决定等待时长。
    pub fn next_timer_deadline(&self) -> Option<Instant> {
        self.timers.borrow().iter().map(|timer| timer.next).min()
    }

    /// 有没有 `cloudime.every` 的周期回调到点了。工人循环每个 tick 问一次。
    pub fn timers_due(&self) -> bool {
        let now = Instant::now();
        self.timers.borrow().iter().any(|timer| timer.next <= now)
    }

    /// 跑到点的周期回调，返回它们要改的东西（与事件处理函数的返回值同一条合并路径）。
    ///
    /// 每个回调都按**登记它的那份清单**上紧限额、认得出 `cloudime.saved_path` /
    /// `shared_path` 等路径；出错时调该脚本的 `on_error`。回调可以调窗口方法，
    /// 产生的请求照常由调用方 `flush_script_windows`。
    pub fn run_due_timers(&self) -> Vec<Table> {
        let now = Instant::now();
        let due: Vec<(Rc<Manifest>, Function)> = {
            let mut timers = self.timers.borrow_mut();
            let mut due = Vec::new();
            for timer in timers.iter_mut() {
                if timer.next <= now {
                    // 用「现在 + 间隔」而不是累加：回调跑太久时不补跑、也别连着触发。
                    timer.next = now + timer.interval;
                    due.push((timer.manifest.clone(), timer.function.clone()));
                }
            }
            due
        };
        let mut responses = Vec::new();
        for (manifest, function) in due {
            if !self.is_alive(manifest.instance_id) {
                continue;
            }
            *self.current.borrow_mut() = manifest.name.clone();
            *self.script_dir.borrow_mut() = Some(manifest.dir.clone());
            *self.manifest.borrow_mut() = Some(manifest.clone());
            self.arm(&manifest);
            match function.call::<mlua::Value>(()) {
                Ok(mlua::Value::Table(table)) => responses.push(table),
                Ok(_) => {}
                Err(error) => self.handle_call_error(&manifest, "timer", &error),
            }
        }
        self.finish_mcp_scopes();
        self.script_dir.borrow_mut().take();
        responses
    }

    /// `time` 事件的载荷：与 `cloudime.get_time()` 同一张表，另加 `app`
    /// （这一刻聚焦的宿主程序 exe 名，没有则 `nil`）。
    pub fn time_payload(&self, app: Option<&str>) -> mlua::Result<Table> {
        let fields = time_table(&self.lua)?;
        fields.set("app", app)?;
        Ok(fields)
    }

    /// 装一个「当前配置」接口：脚本调 `cloudime.get_curr_config` 时用它拼一张表。
    /// 由 Server 在建好 Router 时与每次配置热加载后调（没装时脚本调它会报错）。
    pub fn set_config_hook(&self, hook: ConfigHook) {
        *self.config_hook.borrow_mut() = Some(hook);
    }

    /// 装一个「当前前台程序」接口：脚本调 `cloudime.foreground_app` 时用它问（`None` = 没聚焦任何程序）。
    /// 由 Server 在建好 Router 时调（没装时脚本调它会报错）。
    pub fn set_app_hook(&self, hook: AppHook) {
        *self.app_hook.borrow_mut() = Some(hook);
    }

    /// 装同步消息对话框的实现（`cloudime.window.message_dialog`）。没有 UI 线程时不装。
    pub fn set_message_dialog_hook(&self, hook: MessageDialogHook) {
        *self.message_dialog_hook.borrow_mut() = Some(hook);
    }

    /// 装同步文本输入对话框的实现（`cloudime.window.text_input_dialog`）。没有 UI 线程时不装。
    pub fn set_text_input_dialog_hook(&self, hook: TextInputDialogHook) {
        *self.text_input_dialog_hook.borrow_mut() = Some(hook);
    }

    /// 装同步系统「另存为」对话框的实现（`cloudime.window.save_file_dialog`）。没有 UI 线程时不装。
    pub fn set_save_file_dialog_hook(&self, hook: SaveFileDialogHook) {
        *self.save_file_dialog_hook.borrow_mut() = Some(hook);
    }

    /// 装窗口里篮子句柄的实现（`win:basket(name).*`）。没有 UI 线程时不装。
    pub fn set_basket_hook(&self, hook: BasketHook) {
        *self.basket_hook.borrow_mut() = Some(hook);
    }

    /// 装一个量尺：脚本调 `cloudime.ui.measure` / `measure_tip` 时用它量文字宽度（单位点）。
    /// 由 Server 在 [`Runtime::load`] / [`Runtime::none`] 之后调（拿不到渲染器时可以一直不装，
    /// 那时脚本调 measure 会报「量不了」）。
    pub fn set_measure(&self, hook: MeasureHook) {
        *self.measure.borrow_mut() = Some(hook);
    }

    /// 装候选窗可见状态（`cloudime.candidate.is_showing()`）：由 Server 在加载脚本后装。
    pub fn set_candidate_showing_hook(&self, hook: CandidateShowingHook) {
        *self.candidate_showing.borrow_mut() = Some(hook);
    }

    /// 装当前高亮候选显示文本（`cloudime.candidate.highlight.get_text()`）：由 Server 在加载脚本后装。
    pub fn set_candidate_highlight_hook(&self, hook: CandidateHighlightHook) {
        *self.candidate_highlight.borrow_mut() = Some(hook);
    }

    /// 装「当前主题」（`cloudime.get_theme()`）：Server 每次调用现读当前生效的主题，
    /// 返回 `{ candidate = { … }, bar = { … }, tip = { … } }`（颜色是 `#AARRGGBB`）。
    pub fn set_theme_hook(&self, hook: ThemeHook) {
        *self.theme_hook.borrow_mut() = Some(hook);
    }

    /// 接上 MCP 代理：记下 `mcp.toml` 里的 Server，并给出请求通道。
    ///
    /// 返回结果通道的发送端，由 Server 的代理线程把 `(请求号, 响应)` 送回来；脚本侧在
    /// [`Runtime::poll_requests`] 里收。没调用它时 `cloudime.mcp.*` 报「没有配置」。
    pub fn attach_mcp(
        &self,
        servers: Vec<ServerSummary>,
        requests: mpsc::Sender<McpRequest>,
    ) -> mpsc::Sender<(u64, ResponseBody)> {
        *self.mcp_servers.borrow_mut() = servers;
        *self.mcp_requests.borrow_mut() = Some(requests);
        self.requests.mcp_tx.clone()
    }

    /// 这轮 MCP 任务链结束的脚本：关掉它启动的 Server；sidecar 是 Lua 拉起的且没人再用时也关掉。
    ///
    /// 在事件处理函数和每个异步回调返回后调用，所以进程不会活过脚本这一轮异步任务链。
    pub fn finish_mcp_scopes(&self) {
        let finished = self.take_finished_mcp_scopes();
        if finished.is_empty() {
            return;
        }
        let Some(channel) = self.mcp_requests.borrow().clone() else {
            return;
        };
        if self.mcp_client_lua_owned.get() && self.mcp_scope.borrow().is_empty() {
            self.mcp_client_lua_owned.set(false);
            let _ = channel.send(McpRequest {
                id: next_request_id(&self.requests),
                action: RequestAction::Shutdown,
            });
            return;
        }
        for (_, servers) in finished {
            for server in servers {
                let _ = channel.send(McpRequest {
                    id: next_request_id(&self.requests),
                    action: RequestAction::StopServer { server },
                });
            }
        }
    }

    /// 任何 MCP 响应都要看一眼：如果 sidecar 是 Lua 拉起的，链已经结束时立刻关掉它。
    fn observe_mcp_ownership(&self, body: &ResponseBody) {
        let owned = matches!(
            body,
            ResponseBody::Started {
                client_owned: true,
                ..
            } | ResponseBody::Error {
                client_owned: true,
                ..
            }
        );
        if !owned {
            return;
        }
        let was_owned = self.mcp_client_lua_owned.replace(true);
        if was_owned || !self.mcp_scope.borrow().is_empty() {
            return;
        }
        self.mcp_client_lua_owned.set(false);
        let Some(channel) = self.mcp_requests.borrow().clone() else {
            return;
        };
        let _ = channel.send(McpRequest {
            id: next_request_id(&self.requests),
            action: RequestAction::Shutdown,
        });
    }

    fn take_finished_mcp_scopes(&self) -> Vec<(String, BTreeSet<String>)> {
        let pending = self.requests.pending.borrow();
        let mut scopes = self.mcp_scope.borrow_mut();
        let finished: Vec<String> = scopes
            .iter()
            .filter(|(script, _)| {
                !pending.values().any(|request| {
                    matches!(request.kind, PendingKind::Mcp { .. })
                        && &request.manifest.name == *script
                })
            })
            .map(|(script, _)| script.clone())
            .collect();
        finished
            .into_iter()
            .map(|script| {
                let servers = scopes
                    .remove(&script)
                    .map(|scope| scope.servers)
                    .unwrap_or_default();
                (script, servers)
            })
            .collect()
    }

    /// 有没有挂着的异步请求（HTTP 或 MCP）。调用方据此决定要不要收结果、要不要拼候选载荷。
    pub fn has_pending_requests(&self) -> bool {
        !self.requests.pending.borrow().is_empty()
    }

    /// 收脚本发起的异步请求结果：**没超过脚本给的时间限制**的调它的回调，回调返回的表按事件那套语义
    /// 由调用方合并；超过时限才回来的**直接丢掉**（记一条日志）。
    ///
    /// `candidates` 是这一刻那一屏候选，回调的第二个参数就是它 —— 这样回调不必依赖发请求时那份
    /// 已经可能过期的候选下标。
    pub fn poll_requests(&self, candidates: Table) -> Vec<Table> {
        /// 工作线程送回来的东西。
        enum Reply {
            Http(http::Outcome),
            Mcp(ResponseBody),
        }

        // 先把结果摘出来（回调里可能再发请求，不能握着 `pending` 的借用）
        let mut ready = Vec::new();
        {
            let mut pending = self.requests.pending.borrow_mut();
            {
                let results = self.requests.results.borrow_mut();
                while let Ok((id, outcome)) = results.try_recv() {
                    let Some(request) = pending.remove(&id) else {
                        continue;
                    };
                    if !matches!(request.kind, PendingKind::Http { .. }) {
                        tracing::warn!(label = %request.label, "HTTP 结果对不上挂着的请求，丢掉");
                        continue;
                    }
                    ready.push((request, Reply::Http(outcome)));
                }
            }
            {
                let results = self.requests.mcp_results.borrow_mut();
                while let Ok((id, body)) = results.try_recv() {
                    self.observe_mcp_ownership(&body);
                    let Some(request) = pending.remove(&id) else {
                        continue;
                    };
                    if !matches!(request.kind, PendingKind::Mcp { .. }) {
                        tracing::warn!(label = %request.label, "MCP 结果对不上挂着的请求，丢掉");
                        continue;
                    }
                    ready.push((request, Reply::Mcp(body)));
                }
            }
        }
        let mut responses = Vec::new();
        for (request, reply) in ready {
            if !self.is_alive(request.manifest.instance_id) {
                continue;
            }
            if Instant::now() > request.deadline {
                tracing::warn!(label = %request.label, "脚本的异步结果超过了它给的时限，丢掉");
                continue;
            }
            let payload = match (&request.kind, reply) {
                (PendingKind::Http { url }, Reply::Http(outcome)) => {
                    http_payload(self.lua(), url, outcome)
                }
                (PendingKind::Mcp { server, tool }, Reply::Mcp(body)) => {
                    mcp::response_payload(self.lua(), server, tool, body)
                }
                _ => continue,
            };
            let payload = match payload {
                Ok(payload) => payload,
                Err(error) => {
                    tracing::warn!(%error, "拼异步结果给脚本失败");
                    continue;
                }
            };
            self.arm(&request.manifest);
            *self.current.borrow_mut() = request.manifest.name.clone();
            *self.script_dir.borrow_mut() = Some(request.manifest.dir.clone());
            *self.manifest.borrow_mut() = Some(request.manifest.clone());
            match request
                .callback
                .call::<mlua::Value>((payload, candidates.clone()))
            {
                Ok(mlua::Value::Table(table)) => responses.push(table),
                Ok(_) => {}
                Err(error) => {
                    let tool = match &request.kind {
                        PendingKind::Http { .. } => "http",
                        PendingKind::Mcp { .. } => "mcp",
                    };
                    self.handle_call_error(&request.manifest, tool, &error);
                }
            }
        }
        self.finish_mcp_scopes();
        self.script_dir.borrow_mut().take();
        responses
    }

    /// 把「光标前文」（应用里已经输入、不在候选窗口里的那段文本）放进 `cloudime.context`。
    /// 派发前调用：脚本每次读到的都是这一刻的文本。写的是 `cloudime` 表**本体**（脚本只拿到只读代理）。
    pub fn set_context(&self, text: &str) {
        let Some(host) = self.host.borrow().clone() else {
            return;
        };
        if let Err(error) = host.set("context", text) {
            tracing::warn!(%error, "写 cloudime.context 失败");
        }
    }

    /// 记下候选窗最近画出来的内容区尺寸（点）：脚本的 `cloudime.candidate.width()` 读它。
    /// 与 [`Runtime::set_context`] 同一时机（每次派发 / 收回调之前）由 Server 刷一次。
    pub fn set_viewport(&self, size: Option<(f32, f32)>) {
        *self.viewport.borrow_mut() = size;
    }

    /// 装取输入框文本的接口：脚本调 `cloudime.text.all` / `before` 时用它要一份快照。
    /// 由 Server 在 [`Runtime::load`] / [`Runtime::none`] 之后调（没装时脚本调这两个会报错）。
    pub fn set_text_hook(&self, hook: TextHook) {
        *self.text_hook.borrow_mut() = Some(hook);
    }

    /// 装剪贴板的三条路：脚本的 `cloudime.clipboard.settext` / `gettext` / `clear` 走它们。
    /// Lua 标准库里没有剪贴板，实现在 Server 那边（Windows 剪贴板 API）。
    pub fn set_clipboard(
        &self,
        set: ClipboardSetHook,
        get: ClipboardGetHook,
        clear: ClipboardClearHook,
    ) {
        *self.clipboard_set.borrow_mut() = Some(set);
        *self.clipboard_get.borrow_mut() = Some(get);
        *self.clipboard_clear.borrow_mut() = Some(clear);
    }

    /// 装“模拟组合键”接口（`cloudime.keyboard.press`），Server 用 Windows `SendInput` 实现。
    pub fn set_keyboard(&self, press: KeyboardHook) {
        *self.keyboard.borrow_mut() = Some(press);
    }

    /// 登记过任何处理函数没有（Server 据此决定要不要去读整篇文本 —— 没脚本就不读）。
    pub fn has_any_handlers(&self) -> bool {
        self.handlers
            .borrow()
            .values()
            .any(|handlers| !handlers.is_empty())
    }

    /// 登记过的处理函数总数。
    fn handler_count(&self) -> usize {
        self.handlers.borrow().values().map(Vec::len).sum()
    }
}

/// 装宿主 API：`cloudime` 表（`script` / `on` / `log` / `context` / `http_get` / `run`）+ 几处刻意改动
/// （`os.exit` / `os.execute` / `io.popen` / `io.stdin` / `coroutine`）+ 指令预算钩子 + 锁住 `cloudime`。
/// 取当前脚本文件夹；`*_path` 这几只 API 只能从脚本里调（加载期与处理函数里都一定有）。
fn require_script_dir(state: &Rc<RefCell<Option<PathBuf>>>, api: &str) -> mlua::Result<PathBuf> {
    state.borrow().clone().ok_or_else(|| {
        mlua::Error::RuntimeError(format!(
            "cloudime.{api} 只能在脚本里调用（找不到当前脚本文件夹）"
        ))
    })
}

fn install_host_api(runtime: &Runtime) -> mlua::Result<()> {
    let lua = &runtime.lua;
    let handlers = &runtime.handlers;
    let current = &runtime.current;
    let manifest = &runtime.manifest;
    let loading = &runtime.loading;
    let limits = &runtime.limits;
    let seq = &runtime.seq;
    let timers = &runtime.timers;
    let requests = &runtime.requests;
    let redraw = &runtime.redraw;
    let caret = &runtime.caret;
    let install = &runtime.install;
    let script_dir = &runtime.script_dir;
    let size = &runtime.size;
    let theme = &runtime.theme;
    let viewport = &runtime.viewport;
    let candidate_showing = &runtime.candidate_showing;
    let candidate_highlight = &runtime.candidate_highlight;
    let highlight_text = &runtime.highlight_text;
    let cancel_request = &runtime.cancel;
    let measure = &runtime.measure;
    let text_hook = &runtime.text_hook;
    let clipboard_set = &runtime.clipboard_set;
    let clipboard_get = &runtime.clipboard_get;
    let clipboard_clear = &runtime.clipboard_clear;
    let keyboard = &runtime.keyboard;
    let config_hook = &runtime.config_hook;
    let app_hook = &runtime.app_hook;
    let host = &runtime.host;
    let v_mode_entries = &runtime.v_mode_entries;
    let v_mode_owners = runtime.v_mode_owners.clone();
    let v_mode_current_instance = runtime.current_instance.clone();
    let table = lua.create_table()?;
    // 光标前文：第一次派发前也能读到（空串），不用先判断 nil
    table.set("context", "")?;
    // 光标位置：`cloudime.caret()` 只是**请求**一次，结果以 `caret` 事件送来
    //（`{ left, top, right, bottom, work_left, …, scale }`，屏幕坐标 / 点）。
    let caret_flag = caret.clone();
    let caret_current = current.clone();
    table.set(
        "caret",
        lua.create_function(move |_, ()| {
            caret_flag.set(true);
            tracing::debug!(script = %caret_current.borrow(), "脚本请求光标位置");
            Ok(())
        })?,
    )?;
    // 安装目录：`cloudime.install_dir()` → 绝对路径（测试 / 没装时是 nil）；
    // `cloudime.install_path("Images/SVG/打叉.svg")` → 安装目录里的文件绝对路径（不存在给 nil / 越界报错）。
    let dir_state = install.clone();
    table.set(
        "install_dir",
        lua.create_function(move |_, ()| {
            Ok(dir_state
                .root()
                .map(|dir| dir.to_string_lossy().into_owned()))
        })?,
    )?;
    let path_state = install.clone();
    table.set(
        "install_path",
        lua.create_function(move |_, relative: String| -> mlua::Result<Option<String>> {
            path_state
                .resolve(&relative)
                .map_err(mlua::Error::RuntimeError)
        })?,
    )?;
    for (name, kind) in [
        ("shared_path", "shared"),
        ("layout_path", "layouts"),
        ("dll_path", "dlls"),
    ] {
        let state = install.clone();
        let script = script_dir.clone();
        table.set(
            name,
            lua.create_function(move |_, relative: String| -> mlua::Result<Option<String>> {
                let folder = require_script_dir(&script, name)?;
                state
                    .resolve_script(&folder, kind, &relative)
                    .map_err(mlua::Error::RuntimeError)
            })?,
        )?;
    }
    let saved_state = install.clone();
    let saved_script = script_dir.clone();
    table.set(
        "saved_path",
        lua.create_function(
            move |_, relative: Option<String>| -> mlua::Result<Option<String>> {
                let folder = require_script_dir(&saved_script, "saved_path")?;
                saved_state
                    .saved(&folder, relative.as_deref())
                    .map_err(mlua::Error::RuntimeError)
            },
        )?,
    )?;
    let log_current = current.clone();
    table.set(
        "log",
        lua.create_function(move |_, message: String| {
            let script = log_current.borrow().clone();
            tracing::info!(target: "cloudime_script", script = %script, "{message}");
            Ok(())
        })?,
    )?;
    // 周期回调：加载期登记，工人循环每个 tick 检查一次。回调按登记它的清单上紧限额。
    let timer_state = timers.clone();
    let timer_manifest = manifest.clone();
    let timer_loading = loading.clone();
    table.set(
        "every",
        lua.create_function(move |_, (interval_ms, callback): (u64, Function)| {
            if !timer_loading.get() {
                return Err(mlua::Error::RuntimeError(
                    "cloudime.every 只能在加载脚本的时候调（运行期不能再登记）".to_owned(),
                ));
            }
            if interval_ms == 0 || interval_ms > MAX_TIMEOUT_MS {
                return Err(mlua::Error::RuntimeError(format!(
                    "cloudime.every 的间隔要在 1–{MAX_TIMEOUT_MS} 毫秒，写的是 {interval_ms}"
                )));
            }
            let Some(script) = timer_manifest.borrow().clone() else {
                return Err(mlua::Error::RuntimeError(
                    "cloudime.every 要在 cloudime.script 之后调".to_owned(),
                ));
            };
            let interval = Duration::from_millis(interval_ms);
            timer_state.borrow_mut().push(Timer {
                interval,
                next: Instant::now() + interval,
                manifest: script,
                function: callback,
            });
            Ok(())
        })?,
    )?;
    // 清单：每个脚本必须**最先**调一次。缺字段 / 类型不对 / `api` 不认识 / `sync` 与 `handover`
    // 对不上 → 这里直接报错 → 加载失败 → 这个脚本判无效（见 `Runtime::run`）。
    let script_current = current.clone();
    let script_manifest = manifest.clone();
    let script_folder = script_dir.clone();
    let script_instance = runtime.current_instance.clone();
    table.set(
        "script",
        lua.create_function(move |_, options: Table| {
            if script_manifest.borrow().is_some() {
                return Err(mlua::Error::RuntimeError(
                    "清单（cloudime.script{…}）只能声明一次".to_owned(),
                ));
            }
            let folder = script_folder.borrow().clone();
            let instance_id = script_instance
                .get()
                .ok_or_else(|| mlua::Error::RuntimeError("脚本实例编号还没准备好".to_owned()))?;
            let parsed = parse_manifest(
                &options,
                &script_current.borrow(),
                folder.as_deref(),
                instance_id,
            )?;
            *script_manifest.borrow_mut() = Some(Rc::new(parsed));
            Ok(())
        })?,
    )?;
    let on_handlers = handlers.clone();
    let on_manifest = manifest.clone();
    let on_loading = loading.clone();
    let on_seq = seq.clone();
    table.set(
        "on",
        lua.create_function(move |_, (event, function): (String, Function)| {
            if !on_loading.get() {
                return Err(mlua::Error::RuntimeError(
                    "cloudime.on 只能在加载脚本的时候调（运行期不能再登记处理函数）".to_owned(),
                ));
            }
            let Some(manifest) = on_manifest.borrow().clone() else {
                return Err(mlua::Error::RuntimeError(
                    "清单（cloudime.script{…}）必须写在最前面：它给这个脚本定限额与能跑的应用"
                        .to_owned(),
                ));
            };
            let seq = on_seq.get().wrapping_add(1);
            on_seq.set(seq);
            tracing::debug!(script = %manifest.name, event, "脚本登记了处理函数");
            let mut handlers = on_handlers.borrow_mut();
            let list = handlers.entry(event).or_default();
            list.push(Handler {
                manifest,
                function,
                seq,
            });
            // priority 大的排在后面（合并时盖住前面的）；同 priority 保持登记顺序
            list.sort_by_key(|handler| (handler.manifest.priority, handler.seq));
            Ok(())
        })?,
    )?;
    // `cloudime.v_mode.register`：加载期登记静态候选。查询期只读注册表，不执行 Lua。
    let v_mode_state = v_mode_entries.clone();
    let v_mode_loading = loading.clone();
    let v_mode_current = current.clone();
    let v_mode = lua.create_table()?;
    v_mode.set(
        "register",
        lua.create_function(move |_, (prefix, candidates): (String, Table)| {
            let script = v_mode_current.borrow().clone();
            if !v_mode_loading.get() {
                tracing::warn!(script = %script, "cloudime.v_mode.register 只能在加载期调");
                return Ok(false);
            }
            let entry = match parse_v_mode_entry(&prefix, &candidates) {
                Ok(entry) => entry,
                Err(reason) => {
                    tracing::warn!(script = %script, prefix = %prefix, %reason, "V 模式注册被拒绝");
                    return Ok(false);
                }
            };
            let mut entries = v_mode_state.borrow_mut();
            if entries.iter().any(|entry| entry.prefix == prefix) {
                tracing::warn!(script = %script, prefix = %prefix, "V 模式前缀已经注册过");
                return Ok(false);
            }
            let total: usize = entries
                .iter()
                .map(|entry| entry.candidates.len())
                .sum::<usize>();
            if total + entry.candidates.len() > V_MODE_MAX_TOTAL {
                tracing::warn!(
                    script = %script,
                    prefix = %prefix,
                    total,
                    limit = V_MODE_MAX_TOTAL,
                    "V 模式候选总数超过上限"
                );
                return Ok(false);
            }
            tracing::debug!(
                script = %script,
                prefix = %prefix,
                candidates = entry.candidates.len(),
                "脚本登记了 V 模式候选"
            );
            entries.push(entry);
            if let Some(owner) = v_mode_current_instance.get() {
                v_mode_owners.borrow_mut().push(owner);
            } else {
                v_mode_owners
                    .borrow_mut()
                    .push(ScriptInstanceId::from_raw(0));
            }
            Ok(true)
        })?,
    )?;
    table.set("v_mode", v_mode)?;
    // 候选窗口的命名空间：`cloudime.candidate.redraw()` —— 请求 Server 把当前这一屏重算一遍
    // （会重新派发 `candidates` 事件）再重画。脚本在异步回调里改了自己的状态之后用它；
    // 它只是置一个「脏」标记，真正的重算/重画在 Server 那一拍结束前做。
    let redraw_flag = redraw.clone();
    let redraw_current = current.clone();
    let size_state = size.clone();
    let size_current = current.clone();
    let candidate = lua.create_table()?;
    // 候选窗现在的宽度（点）：折行就按窗口宽度来，不用在脚本里写死一个数。
    // 没画过（不在组句 / 已经收起）时给 `nil`，脚本自己回退。
    let width_state = viewport.clone();
    let width_current = current.clone();
    candidate.set(
        "width",
        lua.create_function(move |_, ()| {
            let width = width_state.borrow().map(|(width, _)| width);
            tracing::debug!(script = %width_current.borrow(), ?width, "脚本问候选窗宽度");
            Ok(width)
        })?,
    )?;
    let height_state = viewport.clone();
    let height_current = current.clone();
    candidate.set(
        "height",
        lua.create_function(move |_, ()| {
            let height = height_state.borrow().map(|(_, height)| height);
            tracing::debug!(script = %height_current.borrow(), ?height, "脚本问候选窗高度");
            Ok(height)
        })?,
    )?;
    candidate.set(
        "redraw",
        lua.create_function(move |_, ()| {
            redraw_flag.set(true);
            tracing::debug!(script = %redraw_current.borrow(), "脚本请求重画候选窗");
            Ok(())
        })?,
    )?;
    // 候选窗当前是否实际可见（由 Server 装 hook 提供；没装时按不可见）。
    let showing_hook = candidate_showing.clone();
    let showing_current = current.clone();
    candidate.set(
        "is_showing",
        lua.create_function(move |_, ()| {
            let showing = showing_hook.borrow().as_ref().is_some_and(|hook| hook());
            tracing::debug!(script = %showing_current.borrow(), showing, "脚本问候选窗是否显示");
            Ok(showing)
        })?,
    )?;
    // 当前高亮候选：`get_text()` 读显示文本（没有候选时是 nil），`set_text(text)` 改显示文本
    // （nil / 不带参数恢复默认显示）；只改显示，上屏仍是候选的 `text`。请求由 Server 在这一拍结束后落地。
    let highlight = lua.create_table()?;
    let highlight_get_hook = candidate_highlight.clone();
    let highlight_get_current = current.clone();
    highlight.set(
        "get_text",
        lua.create_function(move |_, ()| {
            let text = highlight_get_hook
                .borrow()
                .as_ref()
                .and_then(|hook| hook());
            tracing::debug!(script = %highlight_get_current.borrow(), ?text, "脚本问高亮候选显示文本");
            Ok(text)
        })?,
    )?;
    let highlight_request = highlight_text.clone();
    let highlight_set_current = current.clone();
    highlight.set(
        "set_text",
        lua.create_function(move |_, value: Option<mlua::Value>| {
            let text = match value {
                None | Some(mlua::Value::Nil) => None,
                Some(mlua::Value::String(text)) => Some(
                    text.to_str()
                        .map_err(|error| {
                            mlua::Error::RuntimeError(format!(
                                "cloudime.candidate.highlight.set_text 的文本不是合法 UTF-8：{error}"
                            ))
                        })?
                        .to_owned(),
                ),
                Some(other) => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "cloudime.candidate.highlight.set_text 要字符串或 nil（得到 {}）",
                        other.type_name()
                    )));
                }
            };
            *highlight_request.borrow_mut() = Some(text);
            tracing::debug!(script = %highlight_set_current.borrow(), "脚本改高亮候选显示文本");
            Ok(())
        })?,
    )?;
    candidate.set("highlight", highlight)?;
    // 取消候选窗 / 打断组句：`cancel()` / `cancel(false)` = Escape（放弃本次组句、关闭候选窗）；
    // `cancel(true)` = Insert（只上屏已选文本、丢弃未选拼音并关闭；当前态不支持 Insert 时回退到取消）。
    let cancel_state = cancel_request.clone();
    let cancel_current = current.clone();
    candidate.set(
        "cancel",
        lua.create_function(move |_, value: Option<mlua::Value>| {
            let keep_input = match value {
                None | Some(mlua::Value::Nil) => false,
                Some(mlua::Value::Boolean(keep_input)) => keep_input,
                Some(other) => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "cloudime.candidate.cancel 的 keep_input 要是布尔值（得到 {}）",
                        other.type_name()
                    )));
                }
            };
            *cancel_state.borrow_mut() = Some(keep_input);
            tracing::debug!(
                script = %cancel_current.borrow(),
                keep_input,
                "脚本请求取消候选窗"
            );
            Ok(())
        })?,
    )?;
    // 尺寸三项：只在**本次组句**内有效（组句结束 Server 自己回配置值）；不带参数就是恢复默认。
    candidate.set(
        "set_min_width",
        lua.create_function(move |_, width: Option<f32>| {
            let script = size_current.borrow().clone();
            size_state.borrow_mut().min_width = Some(width.map(|width| {
                let width = width.clamp(0.0, MAX_SCRIPT_MIN_WIDTH);
                tracing::debug!(script = %script, width, "脚本设候选窗最小宽度");
                width
            }));
            Ok(())
        })?,
    )?;
    let page_size_state = size.clone();
    let page_size_current = current.clone();
    candidate.set(
        "set_page_size",
        lua.create_function(move |_, count: Option<u32>| {
            let script = page_size_current.borrow().clone();
            let (min, max) = SCRIPT_PAGE_SIZE_RANGE;
            page_size_state.borrow_mut().page_size = Some(count.map(|count| {
                let count = (count as usize).clamp(min, max);
                tracing::debug!(script = %script, count, "脚本设一页候选数");
                count
            }));
            Ok(())
        })?,
    )?;
    let scale_state = size.clone();
    let scale_current = current.clone();
    candidate.set(
        "set_scale",
        lua.create_function(move |_, factor: Option<f32>| {
            let script = scale_current.borrow().clone();
            let (min, max) = SCRIPT_SCALE_RANGE;
            scale_state.borrow_mut().scale = Some(factor.map(|factor| {
                let factor = if factor.is_finite() {
                    factor.clamp(min, max)
                } else {
                    1.0
                };
                tracing::debug!(script = %script, factor, "脚本设候选窗缩放");
                factor
            }));
            Ok(())
        })?,
    )?;
    table.set("candidate", candidate)?;
    // 量文字：`cloudime.ui.measure(文本, 字体名?)` 返回 `{ width, height }`（单位点，
    // 直接喂 `cloudime.candidate.set_min_width` 就装得下）；`measure_tip` 是「底部那一行（翻译 / 在线）」
    // 那个字体的捷径。量尺由 Server 装（`Runtime::set_measure`）—— 没装就报错。
    let ui = lua.create_table()?;
    let measure_state = measure.clone();
    let measure_current = current.clone();
    ui.set(
        "measure",
        lua.create_function(move |lua, (text, font): (String, Option<String>)| {
            let font = match font.as_deref() {
                None => MeasureFont::Candidate,
                Some(name) => parse_font(name)?,
            };
            measure_table(lua, &measure_state, &measure_current, &text, font)
        })?,
    )?;
    let tip_state = measure.clone();
    let tip_current = current.clone();
    ui.set(
        "measure_tip",
        lua.create_function(move |lua, text: String| {
            measure_table(lua, &tip_state, &tip_current, &text, MeasureFont::Translate)
        })?,
    )?;
    // 截断 / 折行：`cloudime.ui.truncate(文本, 行宽 [, 选项])`，选项表
    // `{ mode = "ellipsis"（缺省，单行补「…」）| "wrap"（切到下一行）, max_lines = 5, font = "candidate" }`。
    // 返回 `{ text, lines, truncated, width }`；`"wrap"` 时 `text` 里带换行，直接写进 `online` 就显示成多行。
    let truncate_state = measure.clone();
    let truncate_current = current.clone();
    ui.set(
        "truncate",
        lua.create_function(
            move |lua, (text, max_width, options): (String, f32, Option<Table>)| {
                let options = TruncateOptions::parse(options)?;
                truncate_table(
                    lua,
                    &truncate_state,
                    &truncate_current,
                    &text,
                    max_width,
                    options,
                )
            },
        )?,
    )?;
    table.set("ui", ui)?;
    // 当前主题（`cloudime.get_theme()`）：Server 装进来的钩子每次现读，颜色都是 `#AARRGGBB`。
    // 没有装（测试 / 加载期）给 `nil`，脚本自己回退。
    let theme_state = runtime.theme_hook.clone();
    table.set(
        "get_theme",
        lua.create_function(move |lua, ()| {
            let hook = theme_state.borrow().clone();
            match hook {
                Some(hook) => Ok(mlua::Value::Table(hook(lua)?)),
                None => Ok(mlua::Value::Nil),
            }
        })?,
    )?;
    // 脚本窗口：`cloudime.window.create{…}` 建一块独立窗口，`create_auxiliary{ owner = …, … }`
    // 在它名下挂一件辅助窗口（资产）。这里只产出请求（见 `window` 模块），窗口在 UI 线程上建；
    // 句柄上的方法把后续操作推进同一条队列，Server 每次派发结束后 `take_window_requests` 取走。
    let window_table = lua.create_table()?;
    let message_dialog_state = runtime.message_dialog_hook.clone();
    let text_input_dialog_state = runtime.text_input_dialog_hook.clone();
    let save_file_dialog_state = runtime.save_file_dialog_hook.clone();
    let create_requests = runtime.window_requests.clone();
    let create_ids = runtime.window_ids.clone();
    let create_texts = runtime.window_texts.clone();
    let create_basket = runtime.basket_hook.clone();
    let create_manifest = manifest.clone();
    window_table.set(
        "create",
        lua.create_function(move |lua, options: mlua::Table| {
            let script_instance = create_manifest
                .borrow()
                .as_ref()
                .map(|manifest| manifest.instance_id)
                .ok_or_else(|| mlua::Error::RuntimeError("脚本实例编号还没准备好".to_owned()))?;
            let mut spec = window::parse_window(&options, script_instance)?;
            let explicit_width = options.get::<Option<f32>>("width")?.is_some();
            let explicit_height = options.get::<Option<f32>>("height")?.is_some();
            let layout = options
                .get::<Option<String>>("layout")?
                .filter(|path| !path.trim().is_empty());
            let data = options
                .get::<Option<mlua::Table>>("data")?
                .map(|table| window::lua_data(mlua::Value::Table(table)))
                .transpose()?
                .unwrap_or(serde_json::Value::Null);
            let app_layout = if let Some(path) = layout.as_deref() {
                if let Some((width, height)) = crate::layout_file::app_size(Path::new(path))? {
                    if !explicit_width {
                        spec.width = width;
                    }
                    if !explicit_height {
                        spec.height = height;
                    }
                }
                Some(window::LayoutSpec {
                    path: PathBuf::from(path),
                    data: data.clone(),
                })
            } else {
                None
            };
            let id = (create_ids.borrow())();
            create_requests
                .borrow_mut()
                .push(window::Request::Create(id, spec.clone()));
            if let Some(layout) = app_layout {
                create_requests
                    .borrow_mut()
                    .push(window::Request::LoadLayout(id, layout));
            }
            window::handle(
                lua,
                window::Kind::Independent,
                id,
                &spec.name,
                (Some(spec.width), Some(spec.height)),
                create_requests.clone(),
                create_texts.clone(),
                create_basket.clone(),
                layout.as_ref().map(PathBuf::from),
                data,
            )
        })?,
    )?;
    let auxiliary_requests = runtime.window_requests.clone();
    let auxiliary_ids = runtime.window_ids.clone();
    let auxiliary_texts = runtime.window_texts.clone();
    let auxiliary_basket = runtime.basket_hook.clone();
    let auxiliary_manifest = manifest.clone();
    window_table.set(
        "create_auxiliary",
        lua.create_function(move |lua, options: mlua::Table| {
            let script_instance = auxiliary_manifest
                .borrow()
                .as_ref()
                .map(|manifest| manifest.instance_id)
                .ok_or_else(|| mlua::Error::RuntimeError("脚本实例编号还没准备好".to_owned()))?;
            let id = (auxiliary_ids.borrow())();
            let mut spec = window::parse_auxiliary(&options, id, script_instance)?;
            let explicit_width = options.get::<Option<f32>>("width")?.is_some();
            let explicit_height = options.get::<Option<f32>>("height")?.is_some();
            let layout = options
                .get::<Option<String>>("layout")?
                .filter(|path| !path.trim().is_empty());
            let data = options
                .get::<Option<mlua::Table>>("data")?
                .map(|table| window::lua_data(mlua::Value::Table(table)))
                .transpose()?
                .unwrap_or(serde_json::Value::Null);
            let app_layout = if let Some(path) = layout.as_deref() {
                if let Some((width, height)) = crate::layout_file::app_size(Path::new(path))? {
                    if !explicit_width {
                        spec.width = Some(width);
                    }
                    if !explicit_height {
                        spec.height = Some(height);
                    }
                }
                Some(window::LayoutSpec {
                    path: PathBuf::from(path),
                    data: data.clone(),
                })
            } else {
                None
            };
            auxiliary_requests
                .borrow_mut()
                .push(window::Request::CreateAuxiliary(id, spec.clone()));
            if let Some(layout) = app_layout {
                auxiliary_requests
                    .borrow_mut()
                    .push(window::Request::LoadLayout(id, layout));
            }
            window::handle(
                lua,
                window::Kind::Auxiliary,
                id,
                &spec.name,
                (spec.width, spec.height),
                auxiliary_requests.clone(),
                auxiliary_texts.clone(),
                auxiliary_basket.clone(),
                layout.as_ref().map(PathBuf::from),
                data,
            )
        })?,
    )?;
    window_table.set(
        "message_dialog",
        lua.create_function(move |lua, options: mlua::Table| {
            lua.create_userdata(window::MessageDialogHandle::new(
                &options,
                message_dialog_state.clone(),
            )?)
        })?,
    )?;
    window_table.set(
        "text_input_dialog",
        lua.create_function(move |lua, options: mlua::Table| {
            lua.create_userdata(window::TextInputDialogHandle::new(
                &options,
                text_input_dialog_state.clone(),
            )?)
        })?,
    )?;
    window_table.set(
        "save_file_dialog",
        lua.create_function(move |lua, options: mlua::Table| {
            lua.create_userdata(window::SaveFileDialogHandle::new(
                &options,
                save_file_dialog_state.clone(),
            )?)
        })?,
    )?;
    table.set("window", window_table)?;
    // 输入框文本：`cloudime.text.all(上限?)` / `cloudime.text.before(上限?)` → `{ text, truncated }`；
    // 这一拍还拿不到（DLL 要读一趟、走个来回）给 `nil`，脚本下一次调用再试。
    // 上限按**显示宽度**算：西文 / 半角 1、中文 / 全角 2；缺省 2^64-1（等于不限）
    //（`all` 超上限留光标附近那一段，`before` 取光标之前那一段）。
    let text = lua.create_table()?;
    let all_state = text_hook.clone();
    text.set(
        "all",
        lua.create_function(move |lua, limit: Option<u64>| {
            text_table(lua, &all_state, TextRange::All, limit)
        })?,
    )?;
    let before_state = text_hook.clone();
    text.set(
        "before",
        lua.create_function(move |lua, limit: Option<u64>| {
            text_table(lua, &before_state, TextRange::Before, limit)
        })?,
    )?;
    let after_state = text_hook.clone();
    text.set(
        "after",
        lua.create_function(move |lua, limit: Option<u64>| {
            text_table(lua, &after_state, TextRange::After, limit)
        })?,
    )?;
    table.set("text", text)?;
    // 剪贴板：`cloudime.clipboard.settext(文本)` / `cloudime.clipboard.gettext()` → 字符串 / nil。
    // Lua 标准库里没有剪贴板，实现在 Server 那边（Windows 剪贴板 API，见 `dispatch/clipboard.rs`）；
    // 没装接口报错，「打不开剪贴板」也报错，「剪贴板里没有文本」给 nil（见 `lua.md`）。
    let clipboard = lua.create_table()?;
    let set_state = clipboard_set.clone();
    clipboard.set(
        "settext",
        lua.create_function(move |_, text: String| {
            let hook = set_state.borrow().clone().ok_or_else(|| {
                mlua::Error::RuntimeError(
                    "cloudime.clipboard 用不了：这次运行没有装这个接口".to_owned(),
                )
            })?;
            hook(&text).map_err(mlua::Error::RuntimeError)
        })?,
    )?;
    let get_state = clipboard_get.clone();
    clipboard.set(
        "gettext",
        lua.create_function(move |_, ()| {
            let hook = get_state.borrow().clone().ok_or_else(|| {
                mlua::Error::RuntimeError(
                    "cloudime.clipboard 用不了：这次运行没有装这个接口".to_owned(),
                )
            })?;
            hook().map_err(mlua::Error::RuntimeError)
        })?,
    )?;
    let clear_state = clipboard_clear.clone();
    clipboard.set(
        "clear",
        lua.create_function(move |_, ()| {
            let hook = clear_state.borrow().clone().ok_or_else(|| {
                mlua::Error::RuntimeError(
                    "cloudime.clipboard 用不了：这次运行没有装这个接口".to_owned(),
                )
            })?;
            hook().map_err(mlua::Error::RuntimeError)
        })?,
    )?;
    table.set("clipboard", clipboard)?;
    // 模拟组合键：`cloudime.keyboard.press("ctrl+c")`。真实现由 Server 用 SendInput 装。
    let keyboard_table = lua.create_table()?;
    let keyboard_state = keyboard.clone();
    keyboard_table.set(
        "press",
        lua.create_function(move |_, chord: String| {
            let hook = keyboard_state.borrow().clone().ok_or_else(|| {
                mlua::Error::RuntimeError(
                    "cloudime.keyboard 用不了：服务器没有安装键盘接口".to_owned(),
                )
            })?;
            hook(&chord).map_err(mlua::Error::RuntimeError)
        })?,
    )?;
    table.set("keyboard", keyboard_table)?;
    // 当前时间：`cloudime.get_time()` → `{ year, month, day, hour, minute, second, weekday, unix }`。
    // 前七个字段是**本地时间**；`weekday` 1 = 周一 … 7 = 周日；`unix` 是 Unix 秒。
    // （脚本本来也能用标准库的 `os.date` / `os.time`，这一份是不依赖标准库的稳定形状。）
    let config_state = config_hook.clone();
    table.set(
        "get_curr_config",
        lua.create_function(move |lua, ()| {
            let hook = config_state.borrow().clone().ok_or_else(|| {
                mlua::Error::RuntimeError(
                    "cloudime.get_curr_config 用不了：这次运行没有装这个接口".to_owned(),
                )
            })?;
            hook(lua)
        })?,
    )?;
    let app_state = app_hook.clone();
    table.set(
        "foreground_app",
        lua.create_function(move |_, ()| {
            let hook = app_state.borrow().clone().ok_or_else(|| {
                mlua::Error::RuntimeError(
                    "cloudime.foreground_app 用不了：这次运行没有装这个接口".to_owned(),
                )
            })?;
            Ok(hook())
        })?,
    )?;
    table.set("get_time", lua.create_function(|lua, ()| time_table(lua))?)?;
    // 换主题：`cloudime.apply_theme("Panic")` 换上（按名字找，可带 / 不带 `.json`）；
    // `cloudime.apply_theme(false)` 去掉这次设的主题。具体的落法（写配置 + 重启输入法服务）由 Server 定，
    // 这里只留一个请求；Server 在派发 / 回调结束后取一次（见 `Runtime::take_theme_request`）。
    let theme_state = theme.clone();
    table.set(
        "apply_theme",
        lua.create_function(move |_, name: mlua::Value| {
            let request = match name {
                mlua::Value::String(name) => Some(
                    name.to_str()
                        .map_err(|_| {
                            mlua::Error::RuntimeError(
                                "cloudime.apply_theme 的主题名不是合法 UTF-8".to_owned(),
                            )
                        })?
                        .to_string(),
                ),
                mlua::Value::Boolean(false) | mlua::Value::Nil => None,
                value => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "cloudime.apply_theme 要主题名字符串（想去掉这次设的主题就传 false），给的是 {}",
                        value.type_name()
                    )));
                }
            };
            *theme_state.borrow_mut() = Some(request);
            Ok(())
        })?,
    )?;
    let requests_state = requests.clone();
    let requests_current = current.clone();
    let requests_manifest = manifest.clone();
    table.set(
        "http_get",
        lua.create_function(
            move |_, (url, timeout_ms, callback): (String, u64, Function)| {
                if url.trim().is_empty() {
                    return Err(mlua::Error::RuntimeError(
                        "cloudime.http_get 的地址是空的".to_owned(),
                    ));
                }
                let (timeout, manifest) =
                    check_timeout("cloudime.http_get", timeout_ms, &requests_manifest)?;
                spawn_http_request(
                    &requests_state,
                    &requests_current,
                    callback,
                    manifest,
                    http::Request {
                        method: "GET".to_owned(),
                        url,
                        headers: Vec::new(),
                        body: Vec::new(),
                        timeout,
                        redirect: http::Redirect::Follow,
                        auth: None,
                    },
                );
                Ok(())
            },
        )?,
    )?;
    // POST：体 + 表头（`options = { timeout_ms = …, headers = { … } }`）。
    // 表头名字 / 值在这儿先验一遍，报一条清楚的 Lua 错 —— 别丢给后台线程 panic。
    let post_state = requests.clone();
    let post_current = current.clone();
    let post_manifest = manifest.clone();
    table.set(
        "http_post",
        lua.create_function(
            move |_, (url, body, options, callback): (String, mlua::LuaString, Table, Function)| {
                if url.trim().is_empty() {
                    return Err(mlua::Error::RuntimeError(
                        "cloudime.http_post 的地址是空的".to_owned(),
                    ));
                }
                let timeout_ms = options.get::<Option<u64>>("timeout_ms")?.ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "cloudime.http_post 的 options 里必须给 timeout_ms（毫秒，> 0）".to_owned(),
                    )
                })?;
                let mut headers = Vec::new();
                if let Some(table) = options.get::<Option<Table>>("headers")? {
                    for entry in table.pairs::<String, String>() {
                        headers.push(entry?);
                    }
                }
                if let Err(error) = http::check_headers(&headers) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "cloudime.http_post：{error}"
                    )));
                }
                let (timeout, manifest) =
                    check_timeout("cloudime.http_post", timeout_ms, &post_manifest)?;
                spawn_http_request(
                    &post_state,
                    &post_current,
                    callback,
                    manifest,
                    http::Request {
                        method: "POST".to_owned(),
                        url,
                        headers,
                        body: body.as_bytes().to_vec(),
                        timeout,
                        redirect: http::Redirect::Follow,
                        auth: None,
                    },
                );
                Ok(())
            },
        )?,
    )?;
    // 通用请求：任意合法方法、原始字节体、响应头、重定向策略与认证。
    let request_state = requests.clone();
    let request_current = current.clone();
    let request_manifest = manifest.clone();
    table.set(
        "http_request",
        lua.create_function(
            move |_, (url, options, callback): (String, Table, Function)| {
                if url.trim().is_empty() {
                    return Err(mlua::Error::RuntimeError(
                        "cloudime.http_request 的地址是空的".to_owned(),
                    ));
                }
                let timeout_ms = options.get::<Option<u64>>("timeout_ms")?.ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "cloudime.http_request 的 options 里必须给 timeout_ms（毫秒，> 0）".to_owned(),
                    )
                })?;
                let method = options.get::<Option<String>>("method")?.ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "cloudime.http_request 的 options 里必须给 method（如 GET / PUT / PROPFIND）"
                            .to_owned(),
                    )
                })?;
                let redirect = match options.get::<Option<String>>("redirect")? {
                    Some(name) => match name.trim().to_ascii_lowercase().as_str() {
                        "follow" => http::Redirect::Follow,
                        "manual" => http::Redirect::Manual,
                        _ => {
                            return Err(mlua::Error::RuntimeError(format!(
                                "cloudime.http_request 的 redirect 只能是 follow / manual，给的是 {name}"
                            )));
                        }
                    },
                    None => http::Redirect::Follow,
                };
                let mut headers = Vec::new();
                if let Some(table) = options.get::<Option<Table>>("headers")? {
                    for entry in table.pairs::<String, String>() {
                        headers.push(entry?);
                    }
                }
                let body = options
                    .get::<Option<mlua::LuaString>>("body")?
                    .map(|body| body.as_bytes().to_vec())
                    .unwrap_or_default();
                let auth = parse_auth(&options, "cloudime.http_request")?;
                let request = http::Request {
                    method,
                    url: url.clone(),
                    headers,
                    body,
                    timeout: Duration::ZERO,
                    redirect,
                    auth,
                };
                if let Err(error) = http::check_request(&request) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "cloudime.http_request：{error}"
                    )));
                }
                let (timeout, manifest) =
                    check_timeout("cloudime.http_request", timeout_ms, &request_manifest)?;
                spawn_http_request(
                    &request_state,
                    &request_current,
                    callback,
                    manifest,
                    http::Request { timeout, ..request },
                );
                Ok(())
            },
        )?,
    )?;
    // MCP Client（`cloudime.mcp.*`）：必须由脚本显式 `start`；请求交给 sidecar 代理线程，
    // 结果同样在 `poll_requests` 里回给回调。
    let mcp_table = lua.create_table()?;
    let mcp_servers_state = runtime.mcp_servers.clone();
    mcp_table.set(
        "servers",
        lua.create_function(move |lua, ()| {
            let names = lua.create_table()?;
            for (index, server) in mcp_servers_state.borrow().iter().enumerate() {
                names.set(index + 1, server.name.clone())?;
            }
            Ok(names)
        })?,
    )?;
    let tools_requests = requests.clone();
    let tools_servers = runtime.mcp_servers.clone();
    let tools_channel = runtime.mcp_requests.clone();
    let tools_manifest = manifest.clone();
    let tools_current = current.clone();
    let tools_scope = runtime.mcp_scope.clone();
    mcp_table.set(
        "tools",
        lua.create_function(
            move |_, (server, timeout_ms, callback): (String, u64, Function)| {
                if !tools_servers
                    .borrow()
                    .iter()
                    .any(|configured| configured.name == server)
                {
                    return Err(mlua::Error::RuntimeError(format!(
                        "没有配置名为 {server} 的 MCP Server"
                    )));
                }
                let id = enqueue_mcp(
                    &tools_requests,
                    &tools_channel,
                    &tools_manifest,
                    "cloudime.mcp.tools",
                    server.clone(),
                    "tools".to_owned(),
                    RequestAction::ListTools {
                        server: server.clone(),
                    },
                    timeout_ms,
                    callback,
                )?;
                let script = tools_current.borrow().clone();
                tools_scope.borrow_mut().entry(script).or_default();
                tracing::debug!(server = %server, id, "脚本请求 MCP 工具列表");
                Ok(())
            },
        )?,
    )?;
    let call_requests = requests.clone();
    let call_servers = runtime.mcp_servers.clone();
    let call_channel = runtime.mcp_requests.clone();
    let call_manifest = manifest.clone();
    let call_current = current.clone();
    let call_scope = runtime.mcp_scope.clone();
    mcp_table.set(
        "call",
        lua.create_function(
            move |_,
                  (server, tool, arguments, timeout_ms, callback): (
                String,
                String,
                mlua::Value,
                u64,
                Function,
            )| {
                let allowed = call_servers
                    .borrow()
                    .iter()
                    .find(|configured| configured.name == server)
                    .map(|configured| configured.allowed_tools.iter().any(|name| name == &tool));
                match allowed {
                    Some(true) => {}
                    Some(false) => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "工具 {server}/{tool} 不在 mcp.toml 的 allowed_tools 里"
                        )));
                    }
                    None => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "没有配置名为 {server} 的 MCP Server"
                        )));
                    }
                }
                let arguments = match mcp::lua_to_json(arguments)? {
                    serde_json::Value::Null => serde_json::Value::Object(Default::default()),
                    serde_json::Value::Object(arguments) => serde_json::Value::Object(arguments),
                    _ => {
                        return Err(mlua::Error::RuntimeError(
                            "cloudime.mcp.call 的 arguments 必须是 table".to_owned(),
                        ));
                    }
                };
                let id = enqueue_mcp(
                    &call_requests,
                    &call_channel,
                    &call_manifest,
                    "cloudime.mcp.call",
                    server.clone(),
                    tool.clone(),
                    RequestAction::Call {
                        server: server.clone(),
                        tool: tool.clone(),
                        arguments,
                        timeout_ms,
                    },
                    timeout_ms,
                    callback,
                )?;
                let script = call_current.borrow().clone();
                call_scope.borrow_mut().entry(script).or_default();
                tracing::debug!(server = %server, tool = %tool, id, "脚本调用 MCP 工具");
                Ok(())
            },
        )?,
    )?;
    let start_requests = requests.clone();
    let start_servers = runtime.mcp_servers.clone();
    let start_channel = runtime.mcp_requests.clone();
    let start_manifest = manifest.clone();
    let start_current = current.clone();
    let start_scope = runtime.mcp_scope.clone();
    mcp_table.set(
        "start",
        lua.create_function(
            move |_, (server, timeout_ms, callback): (String, u64, Function)| {
                if !start_servers
                    .borrow()
                    .iter()
                    .any(|configured| configured.name == server)
                {
                    return Err(mlua::Error::RuntimeError(format!(
                        "没有配置名为 {server} 的 MCP Server"
                    )));
                }
                let id = enqueue_mcp(
                    &start_requests,
                    &start_channel,
                    &start_manifest,
                    "cloudime.mcp.start",
                    server.clone(),
                    "start".to_owned(),
                    RequestAction::StartServer {
                        server: server.clone(),
                    },
                    timeout_ms,
                    callback,
                )?;
                let script = start_current.borrow().clone();
                start_scope
                    .borrow_mut()
                    .entry(script)
                    .or_default()
                    .servers
                    .insert(server.clone());
                tracing::debug!(server = %server, id, "脚本启动 MCP Server");
                Ok(())
            },
        )?,
    )?;
    let stop_requests = requests.clone();
    let stop_servers = runtime.mcp_servers.clone();
    let stop_channel = runtime.mcp_requests.clone();
    let stop_manifest = manifest.clone();
    let stop_current = current.clone();
    let stop_scope = runtime.mcp_scope.clone();
    mcp_table.set(
        "stop",
        lua.create_function(
            move |_, (server, timeout_ms, callback): (String, u64, Function)| {
                if !stop_servers
                    .borrow()
                    .iter()
                    .any(|configured| configured.name == server)
                {
                    return Err(mlua::Error::RuntimeError(format!(
                        "没有配置名为 {server} 的 MCP Server"
                    )));
                }
                let id = enqueue_mcp(
                    &stop_requests,
                    &stop_channel,
                    &stop_manifest,
                    "cloudime.mcp.stop",
                    server.clone(),
                    "stop".to_owned(),
                    RequestAction::StopServer {
                        server: server.clone(),
                    },
                    timeout_ms,
                    callback,
                )?;
                let script = stop_current.borrow().clone();
                if let Some(scope) = stop_scope.borrow_mut().get_mut(&script) {
                    scope.servers.remove(&server);
                }
                tracing::debug!(server = %server, id, "脚本停止 MCP Server");
                Ok(())
            },
        )?,
    )?;
    table.set("mcp", mcp_table)?;

    // 启动外部程序：**启动就返回、不等**子进程（同步等一样会堵住工人线程）。
    // 脚本那边是 `os.execute(...)`，转发到这里；`cmd /c start ""` 让子进程自己独立在窗口 / 控制台里跑。
    let run_current = current.clone();
    table.set(
        "run",
        lua.create_function(move |_, command: String| {
            let script = run_current.borrow().clone();
            tracing::info!(script = %script, command = %command, "脚本启动外部程序");
            let spawned = {
                let mut command_line = std::process::Command::new("cmd");
                command_line.args(["/c", "start", "", &command]);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                    command_line.creation_flags(CREATE_NO_WINDOW);
                }
                command_line.spawn()
            };
            match spawned {
                Ok(_) => Ok(()),
                Err(error) => Err(mlua::Error::RuntimeError(format!(
                    "启动外部程序失败：{error}"
                ))),
            }
        })?,
    )?;

    // 先把 `cloudime` 表本体留给运行时（写 `context` 这类刷新值用），脚本只拿到**只读代理**：
    // 读走本体，写一律报错（清单规则里「不许改 cloudime 表」）。
    *host.borrow_mut() = Some(table.clone());
    let proxy = lua.create_table()?;
    let meta = lua.create_table()?;
    meta.set("__index", table.clone())?;
    meta.set(
        "__newindex",
        lua.create_function(|_, (_, key): (Table, mlua::Value)| -> mlua::Result<()> {
            Err(mlua::Error::RuntimeError(format!(
                "不许改 cloudime 表（想写 {}）",
                key.type_name()
            )))
        })?,
    )?;
    proxy.set_metatable(Some(meta))?;
    lua.globals().set(HOST_TABLE, proxy)?;

    // 会退掉 Server 或堵死工人线程的那几样，就地换掉（放在 Rust 里，不靠 Lua 片段 —— 便于确认生效）。
    let os = lua.globals().get::<Table>("os")?;
    let exit_current = current.clone();
    os.set(
        "exit",
        lua.create_function(move |_, code: Option<mlua::Value>| {
            let script = exit_current.borrow().clone();
            tracing::warn!(
                %script,
                "脚本调用了 os.exit：已忽略 —— 那会退掉整个输入法服务（所有应用都会断线）"
            );
            let _ = code;
            Ok(())
        })?,
    )?;
    let execute_current = current.clone();
    let run: Function = table.get("run")?;
    os.set(
        "execute",
        lua.create_function(move |_, command: String| {
            let script = execute_current.borrow().clone();
            tracing::info!(%script, %command, "脚本启动外部程序（不等它）");
            run.call::<()>(command)?;
            Ok(0)
        })?,
    )?;
    let io = lua.globals().get::<Table>("io")?;
    io.set(
        "popen",
        lua.create_function(|_, _: mlua::MultiValue| -> mlua::Result<()> {
            Err(mlua::Error::RuntimeError(
                "io.popen 是同步的，会把输入法卡住（所有应用都打不了字）；要发网络请求用 cloudime.http_get / cloudime.http_request"
                    .to_owned(),
            ))
        })?,
    )?;
    // 标准输入关掉：Server 由控制台启动时（开发机上自己跑）`io.read()` 会一直等输入，把工人线程堵死。
    io.set("stdin", mlua::Value::Nil)?;

    // 不给协程：Lua 的调试钩子是**每个线程**一份，脚本在协程里转圈预算拦不住（会卡住所有应用）。
    // 输入法脚本用不到协程，直接不给建 —— 比「看门狗重启进程」干净（用户不会看到输入法闪一下、丢句子）。
    let coroutine = lua.globals().get::<Table>("coroutine")?;
    let no_coroutine = lua.create_function(|_, _: mlua::MultiValue| -> mlua::Result<()> {
        Err(mlua::Error::RuntimeError(
            "脚本里不提供协程（coroutine）：Lua 的调试钩子每个线程一份，协程里的死循环会把输入法卡住"
                .to_owned(),
        ))
    })?;
    coroutine.set("create", no_coroutine.clone())?;
    coroutine.set("wrap", no_coroutine)?;

    // 指令预算 + 墙钟：mlua 的钩子每 `INSTRUCTION_STEP` 条指令醒一次，超了就从钩子里报错中止这一次。
    // 限额由 `Runtime::arm` 在每次调用前按**该脚本清单**里的 `budget` / `timeout` 设好
    //（加载期用全局上限与 `LOAD_TIMEOUT`）。为什么必须有：脚本卡住堵的是**整条工人线程** ——
    // 所有应用都会打不了字，不是一个应用。见 `docs/design/script.md`。
    let hook_limits = limits.clone();
    lua.set_hook(
        mlua::HookTriggers::new().every_nth_instruction(INSTRUCTION_STEP),
        move |_, _| {
            let (used, budget, deadline) = hook_limits.get();
            if Instant::now() > deadline {
                return Err(mlua::Error::RuntimeError(
                    "脚本这一次超过了清单里给的 timeout，本次中止".to_owned(),
                ));
            }
            let used = used.saturating_add(INSTRUCTION_STEP);
            hook_limits.set((used, budget, deadline));
            if used > budget {
                return Err(mlua::Error::RuntimeError(format!(
                    "脚本这一次跑得太久（超过 {budget} 条指令），本次中止"
                )));
            }
            Ok(mlua::VmState::Continue)
        },
    )?;
    // LuaJIT 编成 trace 之后不再检查调试钩子（实测 `while true do end` 会真的跑飞），所以脚本的 JIT 关掉；
    // `jit.on` 也收掉，免得脚本再打开。mlua 的 `Lua::new()` 只开**安全子集**：没有 `debug` 库，
    // 所以脚本本来就摘不掉钩子（`debug` 为 nil 时这行也不该报错）。
    lua.load(
        "if jit and jit.off then jit.off() jit.on = nil end\n\
         if debug then debug.sethook = nil end\n",
    )
    .exec()?;
    Ok(())
}

/// 下一个窗口编号（从 1 开始）：脚本句柄上的 `id`，UI 线程按它认窗口。
fn next_window_id(seq: &Cell<u32>) -> u32 {
    let id = seq.get().wrapping_add(1).max(1);
    seq.set(id);
    id
}

/// 解析清单里的 `HH:MM`（本地时间，24 小时制）→ `(小时, 分钟)`。
fn parse_clock(text: &str) -> mlua::Result<(i8, i8)> {
    let invalid = || {
        mlua::Error::RuntimeError(format!(
            "清单的 time_range 里的 \"{text}\" 读不出时间（要 \"HH:MM\"，本地时间，24 小时制）"
        ))
    };
    let (hour, minute) = text.trim().split_once(':').ok_or_else(invalid)?;
    let hour: i8 = hour.trim().parse().map_err(|_| invalid())?;
    let minute: i8 = minute.trim().parse().map_err(|_| invalid())?;
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) {
        return Err(invalid());
    }
    Ok((hour, minute))
}

/// 本地时间换算成分钟（0–1439）。
fn minute_of(now: &jiff::Zoned) -> u16 {
    u16::try_from(now.hour()).unwrap_or(0) * 60 + u16::try_from(now.minute()).unwrap_or(0)
}

/// 当前的本地分钟数；拿不到时间给 `None`（那会儿任何 `time_range` 都不命中）。
fn current_minute() -> Option<u16> {
    Some(minute_of(&jiff::Zoned::now()))
}

/// 拼音串规范化：去掉分隔符（`'` / 空白）并转小写 —— `Ni'Hao` 与 `nihao` 算同一段。
fn normalize_pinyin(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && *c != '\'')
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 当前本地时间的一张表：`cloudime.get_time()` 与 `time` 事件的载荷共用。
fn time_table(lua: &Lua) -> mlua::Result<Table> {
    let now = jiff::Zoned::now();
    let fields = lua.create_table()?;
    fields.set("year", now.year())?;
    fields.set("month", now.month())?;
    fields.set("day", now.day())?;
    fields.set("hour", now.hour())?;
    fields.set("minute", now.minute())?;
    fields.set("second", now.second())?;
    fields.set("weekday", now.date().weekday().to_monday_one_offset())?;
    fields.set("unix", now.timestamp().as_second())?;
    Ok(fields)
}

/// 校验 `cloudime.v_mode.register` 的参数，转成纯数据。
fn parse_v_mode_entry(prefix: &str, candidates: &Table) -> Result<VModeEntry, String> {
    if prefix.is_empty() {
        return Err("前缀不能是空的".to_owned());
    }
    if prefix.chars().count() > V_MODE_MAX_PREFIX {
        return Err(format!("前缀最多 {V_MODE_MAX_PREFIX} 位"));
    }
    if !prefix.chars().all(|c| c.is_ascii_lowercase()) {
        return Err("前缀只认小写字母 a-z".to_owned());
    }
    if V_MODE_RESERVED.contains(&prefix) {
        return Err("前缀被内置 V 模式占用（rq / sj / xq / xz）".to_owned());
    }
    let count = candidates.raw_len();
    if count == 0 {
        return Err("候选表不能是空的".to_owned());
    }
    if count > V_MODE_MAX_CANDIDATES {
        return Err(format!("一个前缀最多 {V_MODE_MAX_CANDIDATES} 条候选"));
    }
    let mut parsed = Vec::with_capacity(count);
    for value in candidates.sequence_values::<Table>() {
        let candidate = value.map_err(|error| format!("候选必须是表：{error}"))?;
        let text = candidate
            .get::<Option<String>>("text")
            .map_err(|error| format!("text 必须是字符串：{error}"))?
            .filter(|text| !text.is_empty())
            .ok_or_else(|| "候选缺少 text".to_owned())?;
        if text.chars().count() > V_MODE_MAX_TEXT {
            return Err(format!("text 最多 {V_MODE_MAX_TEXT} 个字符"));
        }
        if text.chars().any(char::is_control) {
            return Err("text 不能含换行 / 制表 / 控制字符".to_owned());
        }
        let display = candidate
            .get::<Option<String>>("display")
            .map_err(|error| format!("display 必须是字符串：{error}"))?
            .filter(|display| !display.is_empty());
        if display
            .as_ref()
            .is_some_and(|display| display.chars().count() > V_MODE_MAX_TEXT)
        {
            return Err(format!("display 最多 {V_MODE_MAX_TEXT} 个字符"));
        }
        if display
            .as_ref()
            .is_some_and(|display| display.chars().any(char::is_control))
        {
            return Err("display 不能含换行 / 制表 / 控制字符".to_owned());
        }
        let priority = candidate
            .get::<Option<i64>>("priority")
            .map_err(|error| format!("priority 必须是整数：{error}"))?
            .unwrap_or(0)
            .clamp(-1000, 1000);
        parsed.push(VModeCandidate {
            text,
            display,
            priority,
        });
    }
    Ok(VModeEntry {
        prefix: prefix.to_owned(),
        candidates: parsed,
    })
}

fn parse_manifest(
    options: &Table,
    default_name: &str,
    folder: Option<&Path>,
    instance_id: ScriptInstanceId,
) -> mlua::Result<Manifest> {
    let folder = folder.ok_or_else(|| {
        mlua::Error::RuntimeError(
            "清单只能在脚本文件夹里的入口脚本中声明（找不到当前脚本文件夹）".to_owned(),
        )
    })?;
    let id = folder
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| mlua::Error::RuntimeError("脚本文件夹没有合法名字".to_owned()))?
        .to_owned();
    let api = options.get::<Option<u32>>("api")?.ok_or_else(|| {
        mlua::Error::RuntimeError(format!("清单必须写 api（当前只有 {API_VERSION}）"))
    })?;
    if api != API_VERSION {
        return Err(mlua::Error::RuntimeError(format!(
            "清单的 api = {api} 不认识（当前只有 {API_VERSION}）"
        )));
    }
    let sync = options.get::<Option<bool>>("sync")?.ok_or_else(|| {
        mlua::Error::RuntimeError("清单必须写 sync（true 同步 / false 异步）".to_owned())
    })?;
    let handover = match options.get::<Option<String>>("handover")?.as_deref() {
        Some("return") => Handover::Return,
        Some("callback") => Handover::Callback,
        Some(other) => {
            return Err(mlua::Error::RuntimeError(format!(
                "清单的 handover = \"{other}\" 不认识（只有 \"return\" / \"callback\"）"
            )));
        }
        None => {
            return Err(mlua::Error::RuntimeError(
                "清单必须写 handover（\"return\" / \"callback\"）".to_owned(),
            ));
        }
    };
    let expected = if sync {
        Handover::Return
    } else {
        Handover::Callback
    };
    if handover != expected {
        return Err(mlua::Error::RuntimeError(format!(
            "清单里 sync = {sync} 与 handover 对不上（true 配 \"return\"、false 配 \"callback\"）"
        )));
    }
    let timeout_ms = options.get::<Option<u64>>("timeout")?.ok_or_else(|| {
        mlua::Error::RuntimeError("清单必须写 timeout（单次调用的墙钟上限，毫秒）".to_owned())
    })?;
    if timeout_ms == 0 || timeout_ms > MAX_TIMEOUT_MS {
        return Err(mlua::Error::RuntimeError(format!(
            "清单的 timeout = {timeout_ms} 超出范围（1–{MAX_TIMEOUT_MS} 毫秒）"
        )));
    }
    // 触发条件（**必填**）：Server 只按它派对应的事件。
    let trigger = match options
        .get::<Option<String>>("trigger_condition")?
        .as_deref()
    {
        Some("combination_key") => TriggerCondition::CombinationKey,
        Some("time_range") => TriggerCondition::TimeRange,
        Some("candidate_context") => TriggerCondition::CandidateContext,
        Some("focus_app") => TriggerCondition::FocusApp,
        Some("manual") => TriggerCondition::Manual,
        Some(other) => {
            return Err(mlua::Error::RuntimeError(format!(
                "清单的 trigger_condition = \"{other}\" 不认识（只有 \"combination_key\" / \"time_range\" / \"candidate_context\" / \"focus_app\" / \"manual\"）"
            )));
        }
        None => {
            return Err(mlua::Error::RuntimeError(
                "清单必须写 trigger_condition（combination_key 组合键 / time_range 时间段 / candidate_context 候选窗拼音 / focus_app 光标所在程序 / manual 手动触发）".to_owned(),
            ));
        }
    };
    // `system_hotkey`（可选，缺省 false）：为 true 时必须是带修饰键的组合键，走 Windows
    // `RegisterHotKey`；裸键不适合全局抢占，`combination_modifiers = "none"` 判无效。
    let system_hotkey = match options.raw_get::<mlua::Value>("system_hotkey")? {
        mlua::Value::Nil => false,
        mlua::Value::Boolean(value) => value,
        value => {
            return Err(mlua::Error::RuntimeError(format!(
                "清单的 system_hotkey 必须是布尔值（true / false），实际是 {}",
                value.type_name()
            )));
        }
    };
    if system_hotkey && trigger != TriggerCondition::CombinationKey {
        return Err(mlua::Error::RuntimeError(
            "清单里 system_hotkey = true 时 trigger_condition 必须是 \"combination_key\""
                .to_owned(),
        ));
    }
    // `combination_key`：修饰键（可 "none"）+ 具体键（`keys`）。
    let (combination_modifiers, wanted_keys) = if trigger == TriggerCondition::CombinationKey {
        let text = options
            .get::<Option<String>>("combination_modifiers")?
            .ok_or_else(|| {
                mlua::Error::RuntimeError(format!(
                    "trigger_condition = \"combination_key\" 时清单必须写 combination_modifiers（{}）",
                    combination_modifiers_help()
                ))
            })?;
        let modifiers = parse_combination_modifiers(&text)?;
        (modifiers, parse_keys(options, modifiers)?)
    } else {
        (0, Vec::new())
    };
    if system_hotkey && combination_modifiers == 0 {
        return Err(mlua::Error::RuntimeError(
            "清单里 system_hotkey = true 时需要带修饰键的组合（combination_modifiers 不能是 \"none\"）"
                .to_owned(),
        ));
    }
    // `time_range`：`{ from = "20:00", to = "06:00" }`（跨夜也行，只触发一次）。
    let time_range = if trigger == TriggerCondition::TimeRange {
        let range = options.get::<Option<Table>>("time_range")?.ok_or_else(|| {
            mlua::Error::RuntimeError(
                "trigger_condition = \"time_range\" 时清单必须写 time_range = { from = \"20:00\", to = \"06:00\" }"
                    .to_owned(),
            )
        })?;
        Some(parse_time_range(&range)?)
    } else {
        None
    };
    // `candidate_context`：候选窗口出现且拼音串等于它（比较时忽略分隔符与大小写）。
    let candidate_pinyin = if trigger == TriggerCondition::CandidateContext {
        let text = options
            .get::<Option<String>>("candidate_pinyin")?
            .ok_or_else(|| {
                mlua::Error::RuntimeError(
                    "trigger_condition = \"candidate_context\" 时清单必须写 candidate_pinyin（比如 \"nihao\"）"
                        .to_owned(),
                )
            })?;
        let normalized = normalize_pinyin(&text);
        if normalized.is_empty() {
            return Err(mlua::Error::RuntimeError(
                "清单的 candidate_pinyin 是空的".to_owned(),
            ));
        }
        Some(normalized)
    } else {
        None
    };
    let budget = match options.get::<Option<u32>>("budget")? {
        Some(0) => {
            return Err(mlua::Error::RuntimeError(
                "清单的 budget 不能是 0（不写就用全局上限）".to_owned(),
            ));
        }
        Some(budget) => {
            if budget > INSTRUCTION_BUDGET {
                tracing::warn!(budget, "清单的 budget 超过全局上限，按全局上限走");
            }
            Some(budget)
        }
        None => None,
    };
    let on_error = match options.get::<Option<mlua::Value>>("on_error")? {
        Some(mlua::Value::Function(function)) => Some(function),
        Some(mlua::Value::Boolean(false)) => None,
        Some(value) => {
            return Err(mlua::Error::RuntimeError(format!(
                "清单的 on_error 必须是函数或 false，实际是 {}",
                value.type_name()
            )));
        }
        None => {
            return Err(mlua::Error::RuntimeError(
                "清单必须写 on_error（出错回调函数，或 false 表示不处理、直接中止这一次）"
                    .to_owned(),
            ));
        }
    };
    let apps = match options.get::<Option<Table>>("apps")? {
        Some(apps) => apps
            .sequence_values::<String>()
            .collect::<mlua::Result<Vec<String>>>()?,
        None => Vec::new(),
    };
    if trigger == TriggerCondition::FocusApp && apps.is_empty() {
        return Err(mlua::Error::RuntimeError(
            "trigger_condition = \"focus_app\" 时清单必须写 apps（光标在哪些程序里触发，如 { \"Code.exe\" }）"
                .to_owned(),
        ));
    }
    let needs_context = options
        .get::<Option<bool>>("needs_context")?
        .unwrap_or(false);
    let show_in_i_mode = options
        .get::<Option<bool>>("show_in_i_mode")?
        .unwrap_or(false);
    let priority = options.get::<Option<i32>>("priority")?.unwrap_or(0);
    let name = options
        .get::<Option<String>>("name")?
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| id.clone());
    let description = options
        .get::<Option<String>>("description")?
        .filter(|description| !description.trim().is_empty());
    Ok(Manifest {
        instance_id,
        id,
        file: default_name.to_owned(),
        dir: folder.to_path_buf(),
        name,
        description,
        budget,
        timeout: Duration::from_millis(timeout_ms),
        apps,
        on_error,
        trigger,
        time_range,
        time_fired: Cell::new(None),
        combination_modifiers,
        wanted_keys,
        system_hotkey,
        candidate_pinyin,
        needs_context,
        show_in_i_mode,
        priority,
    })
}

/// 扫描脚本目录并读取每个有效脚本的清单（只执行到 `cloudime.script{…}` 声明为止，不执行清单之后的脚本体）。
///
/// Server 用它把脚本分到主运行时 / 后台脚本池；真正加载仍由 [`Runtime::load_excluding`] /
/// [`Runtime::load_file_instance`] 执行。清单动态构造导致探针读不出来的脚本不在这里返回，
/// 会留在主运行时按原规则加载。
#[derive(Debug, Clone)]
pub struct ScriptEntry {
    /// 入口 `.lua` 的完整路径。
    pub path: PathBuf,

    /// 从清单读出来的公开信息（`instance_id` 是探针临时分配的，真正加载时会换）。
    pub info: ScriptInfo,
}

/// 扫描 `dir` 下有效脚本的清单信息（规则与 [`Runtime::load`] 一致：跳过禁用文件夹与模板）。
pub fn probe_scripts(dir: &Path, disabled: &[String]) -> Vec<ScriptEntry> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    let mut scripts = Vec::new();
    for folder in folders {
        let Some(id) = folder.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if is_disabled(id, disabled) {
            continue;
        }
        let Ok(entries) = script_entries_in(&folder) else {
            continue;
        };
        let [path] = entries.as_slice() else {
            continue;
        };
        let Some(manifest) = probe_manifest(path, &folder) else {
            continue;
        };
        scripts.push(ScriptEntry {
            path: path.clone(),
            info: manifest_script_info(&manifest),
        });
    }
    scripts
}

/// 在一次性 Lua 状态里执行到 `cloudime.script{…}` 为止：解析出清单后立刻报错中止脚本体。
fn probe_manifest(path: &Path, folder: &Path) -> Option<Manifest> {
    let source = std::fs::read_to_string(path).ok()?;
    let file = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let lua = Lua::new();
    let manifest = Rc::new(RefCell::new(None));
    let cloudime = lua.create_table().ok()?;
    let slot = manifest.clone();
    let default_name = file.clone();
    let folder_owned = folder.to_path_buf();
    cloudime
        .set(
            "script",
            lua.create_function(move |_, options: Table| -> mlua::Result<()> {
                let parsed = parse_manifest(
                    &options,
                    &default_name,
                    Some(&folder_owned),
                    ScriptInstanceId::from_raw(0),
                )?;
                *slot.borrow_mut() = Some(parsed);
                Err(mlua::Error::RuntimeError(
                    "__cloudime_manifest_probe_done__".to_owned(),
                ))
            })
            .ok()?,
        )
        .ok()?;
    lua.globals().set("cloudime", cloudime).ok()?;
    let _ = lua
        .load(&source)
        .set_name(path.to_string_lossy().as_ref())
        .exec();
    manifest.borrow_mut().take()
}

fn manifest_i_mode(manifest: &Manifest) -> bool {
    match manifest.trigger {
        TriggerCondition::Manual => true,
        TriggerCondition::CombinationKey => !manifest.auto_trigger() && manifest.show_in_i_mode,
        _ => false,
    }
}

fn manifest_script_info(manifest: &Manifest) -> ScriptInfo {
    ScriptInfo {
        instance_id: manifest.instance_id,
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        description: manifest.description.clone(),
        file: manifest.file.clone(),
        trigger: manifest.trigger,
        combination_modifiers: manifest.combination_modifiers,
        wanted_keys: manifest.wanted_keys.clone(),
        system_hotkey: manifest.system_hotkey,
        i_mode: manifest_i_mode(manifest),
        priority: manifest.priority,
    }
}

/// 只扫描 `dir` 是否有可加载脚本（规则与 [`Runtime::load`] 完全一致，但不建 Lua 状态、不执行脚本）。
///
/// Server 用它做惰性创建：没有可加载脚本时连脚本线程 / 空 Lua 状态都不建。
pub fn has_scripts(dir: &Path, disabled: &[String]) -> bool {
    has_scripts_excluding(dir, disabled, &[])
}

/// 和 [`has_scripts`] 一样，但忽略 `excluded` 里的文件夹名（主运行时跳过后台脚本池里的脚本）。
pub fn has_scripts_excluding(dir: &Path, disabled: &[String], excluded: &[String]) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut folders: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    folders.into_iter().any(|folder| {
        let Some(id) = folder.file_name().and_then(|name| name.to_str()) else {
            return false;
        };
        !is_disabled(id, disabled)
            && !is_excluded(id, excluded)
            && script_entries_in(&folder).is_ok_and(|entries| entries.len() == 1)
    })
}

/// 脚本文件夹根部的 `.lua` 入口（按文件名排序）；加载与惰性扫描共用同一套筛选。
fn script_entries_in(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(folder)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("lua"))
        })
        .collect();
    entries.sort();
    Ok(entries)
}

/// 这个文件夹在禁用名单里没有：名单写的是文件夹名，旧配置里可能还带着 `.lua`。
fn is_disabled(id: &str, disabled: &[String]) -> bool {
    disabled.iter().any(|entry| {
        let entry = entry.trim();
        entry.eq_ignore_ascii_case(id)
            || entry.rsplit_once('.').is_some_and(|(stem, extension)| {
                extension.eq_ignore_ascii_case("lua") && stem.eq_ignore_ascii_case(id)
            })
    })
}

fn is_excluded(id: &str, excluded: &[String]) -> bool {
    excluded
        .iter()
        .any(|entry| entry.trim().eq_ignore_ascii_case(id))
}

/// 量一段文字，拼成脚本要的表 `{ width, height }`（单位点）；没装量尺 / 量不了就报错。
fn measure_table(
    lua: &Lua,
    state: &Rc<RefCell<Option<MeasureHook>>>,
    current: &Rc<RefCell<String>>,
    text: &str,
    font: MeasureFont,
) -> mlua::Result<Table> {
    let hook = measure_hook(state, "cloudime.ui.measure")?;
    let (width, height) = hook(text, font).ok_or_else(|| {
        mlua::Error::RuntimeError("cloudime.ui.measure 量不了：字体库没建起来".to_owned())
    })?;
    tracing::debug!(script = %current.borrow(), text, width, height, "脚本量文字宽度");
    let table = lua.create_table()?;
    table.set("width", width)?;
    table.set("height", height)?;
    Ok(table)
}

/// `measure` / `truncate` 里那个字体名：不认识就报错并列出可用的。
fn parse_font(name: &str) -> mlua::Result<MeasureFont> {
    MeasureFont::from_name(name).ok_or_else(|| {
        mlua::Error::RuntimeError(format!(
            "字体名不认识：{name}（可用：{}）",
            MeasureFont::NAMES
        ))
    })
}

/// 取一次量尺（`measure` / `truncate` 共用）；没装就报错。
fn measure_hook(state: &Rc<RefCell<Option<MeasureHook>>>, api: &str) -> mlua::Result<MeasureHook> {
    state.borrow().clone().ok_or_else(|| {
        mlua::Error::RuntimeError(format!(
            "{api} 量不了：这次运行没有装量尺（一般是没走渲染器）"
        ))
    })
}

/// 截断时补上的省略号（与渲染器那边同一颗）。
const ELLIPSIS: &str = "…";

/// `cloudime.ui.truncate` 的选项表。
struct TruncateOptions {
    /// 用哪个字体量。
    font: MeasureFont,

    /// `true` 折行（`"wrap"`）；`false` 单行补「…」（`"ellipsis"`）。
    wrap: bool,

    /// 折行最多几行。
    max_lines: usize,
}

impl TruncateOptions {
    /// 从脚本给的表里读；缺省：候选词字体、补「…」、最多 5 行。
    fn parse(options: Option<Table>) -> mlua::Result<Self> {
        let mut parsed = Self {
            font: MeasureFont::Candidate,
            wrap: false,
            max_lines: 5,
        };
        let Some(options) = options else {
            return Ok(parsed);
        };
        if let Some(name) = options.get::<Option<String>>("font")? {
            parsed.font = parse_font(&name)?;
        }
        match options.get::<Option<String>>("mode")?.as_deref() {
            None | Some("ellipsis") => parsed.wrap = false,
            Some("wrap") => parsed.wrap = true,
            Some(mode) => {
                return Err(mlua::Error::RuntimeError(format!(
                    "cloudime.ui.truncate 的 mode 不认识：{mode}（可用：ellipsis / wrap）"
                )));
            }
        }
        if let Some(lines) = options.get::<Option<f64>>("max_lines")? {
            parsed.max_lines = (lines.round() as i64).clamp(1, 20) as usize;
        }
        Ok(parsed)
    }
}

/// 截断 / 折行，拼成脚本要的表 `{ text, lines, truncated, width }`（宽度单位点）。
fn truncate_table(
    lua: &Lua,
    state: &Rc<RefCell<Option<MeasureHook>>>,
    current: &Rc<RefCell<String>>,
    text: &str,
    max_width: f32,
    options: TruncateOptions,
) -> mlua::Result<Table> {
    if !max_width.is_finite() || max_width <= 0.0 {
        return Err(mlua::Error::RuntimeError(
            "cloudime.ui.truncate 的行宽要是正数（单位点）".to_owned(),
        ));
    }
    let hook = measure_hook(state, "cloudime.ui.truncate")?;
    let (text, lines, truncated, width) = truncate_text(
        &hook,
        text,
        options.font,
        max_width,
        options.wrap,
        options.max_lines,
    )
    .ok_or_else(|| {
        mlua::Error::RuntimeError("cloudime.ui.truncate 量不了：字体库没建起来".to_owned())
    })?;
    tracing::debug!(
        script = %current.borrow(),
        lines,
        truncated,
        width,
        "脚本截断 / 折行文字"
    );
    let table = lua.create_table()?;
    table.set("text", text)?;
    table.set("lines", lines)?;
    table.set("truncated", truncated)?;
    table.set("width", width)?;
    Ok(table)
}

/// 截断 / 折行的本体：`wrap = false` 单行补「…」，`wrap = true` 折成最多 `max_lines` 行。
///
/// 返回 `(最终文本, 行数, 是否截断过, 最宽一行的宽度)`；量不了返回 `None`。
fn truncate_text(
    hook: &MeasureHook,
    text: &str,
    font: MeasureFont,
    max_width: f32,
    wrap: bool,
    max_lines: usize,
) -> Option<(String, usize, bool, f32)> {
    if text.is_empty() {
        return Some((String::new(), 1, false, 0.0));
    }
    if !wrap {
        let (shown, truncated, width) = ellipsize(hook, text, font, max_width)?;
        return Some((shown, 1, truncated, width));
    }

    let mut rest: Vec<char> = text.chars().collect();
    let mut lines: Vec<String> = Vec::new();
    let mut truncated = false;
    while !rest.is_empty() {
        if lines.len() + 1 >= max_lines {
            // 最后一行：剩下的全塞进去，放不下就从尾部去字补「…」
            let remaining: String = rest.iter().collect();
            let (shown, cut, _) = ellipsize(hook, &remaining, font, max_width)?;
            lines.push(shown);
            truncated |= cut;
            break;
        }
        let (line, used) = take_line(hook, &rest, font, max_width)?;
        lines.push(line);
        rest.drain(..used);
    }
    let mut width = 0.0_f32;
    for line in &lines {
        width = width.max(hook(line, font)?.0);
    }
    Some((lines.join("\n"), lines.len(), truncated, width))
}

/// 从尾部去字直到「文字 + …」放得下。返回 `(显示文本, 是否截断过, 宽度)`。
fn ellipsize(
    hook: &MeasureHook,
    text: &str,
    font: MeasureFont,
    max_width: f32,
) -> Option<(String, bool, f32)> {
    let width = hook(text, font)?.0;
    if width <= max_width {
        return Some((text.to_owned(), false, width));
    }
    let mut kept: Vec<char> = text.chars().collect();
    while kept.pop().is_some() {
        let mut candidate: String = kept.iter().collect();
        candidate.push_str(ELLIPSIS);
        let width = hook(&candidate, font)?.0;
        if kept.is_empty() || width <= max_width {
            return Some((candidate, true, width));
        }
    }
    None
}

/// 贪心取一行：放得下的最长前缀；优先在空白处断（那个空白甩掉、不带进下一行）。
/// 返回 `(这一行的文字, 吃掉几个字)`。
fn take_line(
    hook: &MeasureHook,
    chars: &[char],
    font: MeasureFont,
    max_width: f32,
) -> Option<(String, usize)> {
    let mut fits = 0;
    for end in 1..=chars.len() {
        let probe: String = chars[..end].iter().collect();
        if hook(&probe, font)?.0 > max_width {
            break;
        }
        fits = end;
    }
    if fits == 0 {
        // 一个字都放不下也得吃一个，免得原地打转
        fits = 1;
    }
    if fits >= chars.len() {
        return Some((chars.iter().collect(), chars.len()));
    }
    if let Some(space) = chars[..fits].iter().rposition(|c| c.is_whitespace())
        && space > 0
    {
        return Some((chars[..space].iter().collect(), space + 1));
    }
    Some((chars[..fits].iter().collect(), fits))
}

/// `cloudime.text.*`：问 Server 要一份文本快照，拼成脚本要的表 `{ text, truncated }`；
/// 这一拍拿不到给 `nil`（Server 那头会顺手请 DLL 下次带上）。
fn text_table(
    lua: &Lua,
    state: &Rc<RefCell<Option<TextHook>>>,
    range: TextRange,
    limit: Option<u64>,
) -> mlua::Result<mlua::Value> {
    let hook = state.borrow().clone().ok_or_else(|| {
        mlua::Error::RuntimeError(
            "cloudime.text 拿不到文本：这次运行没有装这个接口（一般是没走 Server）".to_owned(),
        )
    })?;
    let Some((text, truncated)) = hook(range, limit.unwrap_or(u64::MAX)) else {
        return Ok(mlua::Value::Nil);
    };
    let table = lua.create_table()?;
    table.set("text", text)?;
    table.set("truncated", truncated)?;
    Ok(mlua::Value::Table(table))
}

/// 把一条校验好的 HTTP 请求挂到异步管线，并在自己的线程里跑传输。
/// 结果回到 [`Runtime::poll_requests`] 时按请求号找回调；超时结果会被丢掉。
fn spawn_http_request(
    requests: &Rc<Requests>,
    current: &Rc<RefCell<String>>,
    callback: Function,
    manifest: Rc<Manifest>,
    request: http::Request,
) {
    let timeout_ms = request.timeout.as_millis() as u64;
    let url = request.url.clone();
    let method = request.method.clone();
    let bytes = request.body.len();
    let has_auth = request.auth.is_some();
    let id = start_request(
        requests,
        Pending {
            label: url.clone(),
            kind: PendingKind::Http { url: url.clone() },
            deadline: Instant::now() + request.timeout,
            callback,
            manifest,
        },
    );
    tracing::debug!(
        script = %current.borrow(),
        url = %url,
        method = %method,
        bytes,
        timeout_ms,
        auth = has_auth,
        "脚本发起 HTTP 请求"
    );
    // 请求在自己的线程里跑，派发线程立刻回去处理输入（见 `http`）
    let tx = requests.tx.clone();
    std::thread::spawn(move || {
        let outcome = http::request(request);
        // 收不到（Runtime 已经没了）就算了
        let _ = tx.send((id, outcome));
    });
}

/// 解析 `cloudime.http_request` 的 `auth` 表；凭据只在内存里，不写日志。
fn parse_auth(options: &Table, tool: &str) -> mlua::Result<Option<http::Auth>> {
    let Some(auth) = options.get::<Option<Table>>("auth")? else {
        return Ok(None);
    };
    let scheme = auth
        .get::<Option<String>>("scheme")?
        .ok_or_else(|| {
            mlua::Error::RuntimeError(format!(
                "{tool} 的 auth 里必须给 scheme（basic / bearer / digest / ntlm）"
            ))
        })?
        .trim()
        .to_ascii_lowercase();
    let required = |field: &str| -> mlua::Result<String> {
        auth.get::<Option<String>>(field)?.ok_or_else(|| {
            mlua::Error::RuntimeError(format!("{tool} 的 auth（{scheme}）缺少 {field}"))
        })
    };
    let auth = match scheme.as_str() {
        "basic" => http::Auth::Basic {
            username: required("username")?,
            password: required("password")?,
        },
        "bearer" => {
            let token = required("token")?;
            if token.is_empty() {
                return Err(mlua::Error::RuntimeError(format!(
                    "{tool} 的 auth.token 不能为空"
                )));
            }
            http::Auth::Bearer { token }
        }
        "digest" => http::Auth::Digest {
            username: required("username")?,
            password: required("password")?,
        },
        "ntlm" => {
            let mut username = required("username")?;
            let password = required("password")?;
            let mut domain = auth.get::<Option<String>>("domain")?.unwrap_or_default();
            if domain.is_empty()
                && let Some((left, right)) = username.split_once('\\')
            {
                domain = left.to_owned();
                username = right.to_owned();
            }
            let workstation = match auth.get::<Option<String>>("workstation")? {
                Some(value) if !value.is_empty() => value,
                _ => std::env::var("COMPUTERNAME")
                    .or_else(|_| std::env::var("HOSTNAME"))
                    .unwrap_or_default(),
            };
            http::Auth::Ntlm {
                username,
                password,
                domain,
                workstation,
            }
        }
        _ => {
            return Err(mlua::Error::RuntimeError(format!(
                "{tool} 的 auth.scheme 不认识：{scheme}（支持 basic / bearer / digest / ntlm）"
            )));
        }
    };
    Ok(Some(auth))
}

/// `http_get` / `http_post` / `http_request` / MCP 共用的参数检查：**响应时间限制必给**
///（不然不知道该等到什么时候，宁可不发），而且不能超过脚本清单里声明的最长等候时间
///（规则一：开销得声明清楚）。
///
/// 返回「时限 + 发请求那个脚本的清单」：回调属于发请求那个脚本，限额与 `on_error` 都按它的清单来
///（这些 API 只能在处理函数里调，那会儿清单必然在）。
#[allow(clippy::too_many_arguments)]
fn enqueue_mcp(
    requests: &Rc<Requests>,
    channel: &Rc<RefCell<Option<mpsc::Sender<McpRequest>>>>,
    manifest: &Rc<RefCell<Option<Rc<Manifest>>>>,
    tool_name: &str,
    server: String,
    pending_tool: String,
    action: RequestAction,
    timeout_ms: u64,
    callback: Function,
) -> mlua::Result<u64> {
    let (timeout, manifest) = check_timeout(tool_name, timeout_ms, manifest)?;
    let Some(channel) = channel.borrow().clone() else {
        return Err(mlua::Error::RuntimeError(
            "这次运行没有接 MCP Client（没有 mcp.toml）".to_owned(),
        ));
    };
    let label = format!("{server}/{pending_tool}");
    let id = start_request(
        requests,
        Pending {
            label,
            kind: PendingKind::Mcp {
                server,
                tool: pending_tool,
            },
            deadline: Instant::now() + timeout,
            callback,
            manifest,
        },
    );
    if let Err(error) = channel.send(McpRequest { id, action }) {
        cancel_request(requests, id);
        return Err(mlua::Error::RuntimeError(format!(
            "MCP 代理不可用：{error}"
        )));
    }
    Ok(id)
}

fn check_timeout(
    tool: &str,
    timeout_ms: u64,
    manifest: &Rc<RefCell<Option<Rc<Manifest>>>>,
) -> mlua::Result<(Duration, Rc<Manifest>)> {
    if timeout_ms == 0 {
        return Err(mlua::Error::RuntimeError(format!(
            "{tool} 的 timeout_ms 必须是响应时间限制（毫秒，> 0）"
        )));
    }
    let Some(manifest) = manifest.borrow().clone() else {
        return Err(mlua::Error::RuntimeError(format!(
            "{tool} 只能在处理函数里调（那会儿清单已经在了）"
        )));
    };
    let allowed = manifest.timeout.as_millis() as u64;
    if timeout_ms > allowed {
        return Err(mlua::Error::RuntimeError(format!(
            "{tool} 的响应时间限制 {timeout_ms} 毫秒超过了清单里的 timeout（{allowed} 毫秒）"
        )));
    }
    Ok((Duration::from_millis(timeout_ms), manifest))
}

/// 挂上一次异步请求，返回它的请求号（工作线程回来时按这个号找回调）。
fn next_request_id(requests: &Rc<Requests>) -> u64 {
    let id = requests.next_request.get().wrapping_add(1);
    requests.next_request.set(id);
    id
}

fn start_request(requests: &Rc<Requests>, pending: Pending) -> u64 {
    let id = next_request_id(requests);
    requests.pending.borrow_mut().insert(id, pending);
    id
}

/// 请求送不进代理线程时把它从挂着的那张表里撤掉，免得永远占着 `has_pending_requests`。
fn cancel_request(requests: &Rc<Requests>, id: u64) {
    requests.pending.borrow_mut().remove(&id);
}

fn http_payload(lua: &Lua, url: &str, outcome: http::Outcome) -> mlua::Result<Table> {
    let payload = lua.create_table()?;
    payload.set("url", url)?;
    match outcome.error {
        Some(error) => payload.set("error", error)?,
        None => {
            payload.set("status", outcome.status.unwrap_or(0))?;
            let headers = lua.create_table()?;
            for (name, value) in outcome.headers {
                headers.set(name, value)?;
            }
            payload.set("headers", headers)?;
            payload.set("body", lua.create_string(outcome.body.as_slice())?)?;
        }
    }
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 建一个空的临时脚本目录；同名目录先清掉。
    fn script_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cloudime-script-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// `cloudime.caret()` 只是置标记，Server 取一次就清。
    #[test]
    fn caret_requests_are_taken_once() {
        let runtime = Runtime::none();
        assert!(!runtime.take_caret_request(), "一开始没有请求");
        runtime.lua().load("cloudime.caret()").exec().unwrap();
        assert!(runtime.take_caret_request(), "脚本请求过");
        assert!(!runtime.take_caret_request(), "取过就清");
    }

    /// `install_path` 只认安装目录里的文件：存在的给绝对路径，越界的报错，不存在的给 nil。
    #[test]
    fn install_paths_stay_inside_the_install_directory() {
        let dir = script_dir("install-path");
        let images = dir.join("Images");
        std::fs::create_dir_all(&images).unwrap();
        std::fs::write(images.join("icon.svg"), "<svg/>").unwrap();
        let outside = std::env::temp_dir().join("cloudime-script-install-outside.txt");
        std::fs::write(&outside, "x").unwrap();

        let runtime = Runtime::none();
        runtime.set_install_dir(dir.clone());
        let root: String = runtime
            .lua()
            .load("return cloudime.install_dir()")
            .eval()
            .unwrap();
        assert_eq!(Path::new(&root), dir.as_path());
        let found: Option<String> = runtime
            .lua()
            .load(r#"return cloudime.install_path("Images/icon.svg")"#)
            .eval()
            .unwrap();
        let found = PathBuf::from(found.expect("安装目录里的文件该找得到"));
        assert_eq!(found.file_name().unwrap(), "icon.svg");
        assert!(found.is_absolute());

        let missing: Option<String> = runtime
            .lua()
            .load(r#"return cloudime.install_path("Images/missing.svg")"#)
            .eval()
            .unwrap();
        assert!(missing.is_none());
        assert!(
            runtime
                .lua()
                .load(r#"return cloudime.install_path("../cloudime-script-install-outside.txt")"#)
                .eval::<Option<String>>()
                .is_err(),
            "跑出安装目录该报错"
        );
        let _ = std::fs::remove_file(outside);
    }

    #[test]
    fn v_mode_register_collects_static_candidates() {
        let install = script_dir("v-mode");
        let scripts = install.join("Scripts");
        write_script(
            &scripts,
            "unit.lua",
            r#"
local ok = cloudime.v_mode.register("unit", {
    { text = "米", display = "米 (m)", priority = 10 },
    { text = "千米", priority = 5 },
})
assert(ok, "注册应成功")
"#,
        );
        let runtime = Runtime::load(&scripts, &[]);
        let entries = runtime.v_mode_entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].prefix, "unit");
        assert_eq!(entries[0].candidates.len(), 2);
        assert_eq!(entries[0].candidates[0].text, "米");
        assert_eq!(entries[0].candidates[0].display.as_deref(), Some("米 (m)"));
        assert_eq!(entries[0].candidates[0].priority, 10);
        assert_eq!(entries[0].candidates[1].text, "千米");
        assert_eq!(entries[0].candidates[1].display, None);
        let _ = std::fs::remove_dir_all(install);
    }

    #[test]
    fn v_mode_register_rejects_invalid_prefixes_and_duplicates() {
        let install = script_dir("v-mode-invalid");
        let scripts = install.join("Scripts");
        write_script(
            &scripts,
            "bad.lua",
            r#"
first = cloudime.v_mode.register("unit", { { text = "米" } })
duplicate = cloudime.v_mode.register("unit", { { text = "千米" } })
upper = cloudime.v_mode.register("Unit", { { text = "米" } })
empty = cloudime.v_mode.register("", { { text = "米" } })
reserved = cloudime.v_mode.register("rq", { { text = "米" } })
bad_text = cloudime.v_mode.register("line", { { text = "米\n" } })
"#,
        );
        let runtime = Runtime::load(&scripts, &[]);
        assert_eq!(runtime.v_mode_entries().len(), 1);
        let globals = runtime.lua().globals();
        assert!(globals.get::<bool>("first").unwrap());
        for name in ["duplicate", "upper", "empty", "reserved", "bad_text"] {
            assert!(!globals.get::<bool>(name).unwrap(), "{name} 应被拒绝");
        }
        let late: bool = runtime
            .lua()
            .load(r#"return cloudime.v_mode.register("late", { { text = "米" } })"#)
            .eval()
            .unwrap();
        assert!(!late, "运行期不能再注册");
        let _ = std::fs::remove_dir_all(install);
    }

    #[test]
    fn v_mode_entries_are_removed_when_the_script_is_invalid() {
        let install = script_dir("v-mode-broken");
        let scripts = install.join("Scripts");
        write_raw_script(
            &scripts,
            "boom.lua",
            &format!(
                "{MANIFEST}\
cloudime.v_mode.register('unit', {{ {{ text = '米' }} }})\n\
error('boom')\n"
            ),
        );
        let runtime = Runtime::load(&scripts, &[]);
        assert!(runtime.v_mode_entries().is_empty(), "无效脚本的注册要撤回");
        let _ = std::fs::remove_dir_all(install);
    }

    #[test]
    fn a_later_script_cannot_take_an_existing_v_mode_prefix() {
        let install = script_dir("v-mode-conflict");
        let scripts = install.join("Scripts");
        write_script(
            &scripts,
            "a.lua",
            r#"assert(cloudime.v_mode.register("unit", { { text = "米" } }))"#,
        );
        write_script(
            &scripts,
            "b.lua",
            r#"second = cloudime.v_mode.register("unit", { { text = "千米" } })"#,
        );
        let runtime = Runtime::load(&scripts, &[]);
        assert_eq!(runtime.v_mode_entries().len(), 1);
        assert_eq!(runtime.v_mode_entries()[0].candidates[0].text, "米");
        assert!(!runtime.lua().globals().get::<bool>("second").unwrap());
        let _ = std::fs::remove_dir_all(install);
    }

    /// `shared_path` / `layout_path` / `dll_path` 只认**当前脚本文件夹**的对应子目录；
    /// `saved_path` 会建该脚本的可写目录。
    #[test]
    fn script_subdirectory_paths_and_saved_data_are_scoped() {
        let install = script_dir("script-paths");
        let scripts = install.join("Scripts");
        let folder = scripts.join("demo");
        for (kind, file) in [
            ("shared", "helpers.lua"),
            ("layouts", "main.json"),
            ("dlls", "helper.dll"),
        ] {
            let base = folder.join(kind);
            std::fs::create_dir_all(&base).unwrap();
            std::fs::write(base.join(file), "x").unwrap();
        }
        write_raw_script(
            &scripts,
            "demo.lua",
            &format!(
                "{MANIFEST}\
                 got_shared = cloudime.shared_path('helpers.lua')\n\
                 got_layout = cloudime.layout_path('main.json')\n\
                 got_dll = cloudime.dll_path('helper.dll')\n\
                 got_saved = cloudime.saved_path('test_saved/data.txt')\n\
                 local ok, err = pcall(function() return cloudime.saved_path('../outside.txt') end)\n\
                 saved_error = tostring(err)\n"
            ),
        );
        let runtime = Runtime::load(&scripts, &[]);
        let folder = folder.canonicalize().unwrap();
        for (global, file) in [
            ("got_shared", "helpers.lua"),
            ("got_layout", "main.json"),
            ("got_dll", "helper.dll"),
        ] {
            let found: String = runtime.lua().globals().get(global).unwrap();
            assert!(Path::new(&found).is_absolute());
            assert_eq!(Path::new(&found).file_name().unwrap(), file);
            assert!(
                Path::new(&found).starts_with(&folder),
                "{global} 应锁在当前脚本文件夹里"
            );
        }
        let saved: String = runtime.lua().globals().get("got_saved").unwrap();
        let saved = PathBuf::from(saved);
        assert_eq!(saved.file_name().unwrap(), "data.txt");
        assert!(
            saved.parent().unwrap().is_dir(),
            "saved_path 要把子目录建出来"
        );
        let saved_root = folder.join("saved").canonicalize().unwrap();
        assert!(
            saved.starts_with(&saved_root),
            "数据只能落在当前脚本的 saved 目录下"
        );
        let error: String = runtime.lua().globals().get("saved_error").unwrap();
        assert!(error.contains("相对路径"), "{error}");
        let _ = std::fs::remove_dir_all(install);
    }

    /// 一个合法清单：测试脚本都用它（`write_script` 自动加在最前面）。
    /// **不写 `name`** —— 于是脚本名取文件夹名，`scripts()` 的断言还能一眼看出是哪个脚本。
    const MANIFEST: &str = "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'a', 'b' }, budget = 1000000, timeout = 10000, \
                             sync = false, handover = 'callback', on_error = false }\n";

    /// 写一个脚本文件（自动在最前面补一份合法清单）。脚本放进 `<dir>/<文件名去后缀>/` 文件夹。
    fn write_script(dir: &Path, name: &str, source: &str) {
        write_raw_script(dir, name, &format!("{MANIFEST}{source}"));
    }

    /// 写一个**原样**的脚本文件（自己带清单，或者故意不带 —— 测「判无效」用）。
    fn write_raw_script(dir: &Path, name: &str, source: &str) {
        let stem = Path::new(name)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.to_owned());
        let folder = dir.join(stem);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(name), source).unwrap();
    }

    /// 载荷：一个空表 + 可选的 `vk`；不给 `vk` 时用测试清单里声明的那个键（`0x41` = `a`，
    /// 修饰键全没按 —— 与清单的 `combination_modifiers = 'none'` 对上）。
    fn payload(runtime: &Runtime, vk: Option<u32>) -> Table {
        let payload = runtime.lua().create_table().unwrap();
        payload.set("vk", vk.unwrap_or(0x41)).unwrap();
        payload
    }

    /// 一个**没有** `vk` 的载荷（正常派发一定带 `vk`，这条测的是「缺了就当没命中」）。
    fn payload_without_vk(runtime: &Runtime) -> Table {
        runtime.lua().create_table().unwrap()
    }

    #[test]
    fn the_standard_library_is_available() {
        // 定调：给脚本完整的标准库（io / os / package 都在），脚本是用户自己的本机程序。
        let runtime = Runtime::none();
        for name in ["io", "os", "string", "table", "math", "package"] {
            let is_table: bool = runtime
                .lua()
                .load(format!("type({name}) == 'table'"))
                .eval()
                .unwrap();
            assert!(is_table, "{name} 不在");
        }
    }

    #[test]
    fn scripts_register_handlers_and_receive_events() {
        let dir = script_dir("handlers");
        write_script(
            &dir,
            "counter.lua",
            "hits = 0\n\
             cloudime.on('key', function(event)\n\
                 hits = hits + 1\n\
                 if event.vk == 65 then hits = hits + 10 end\n\
                 return {}\n\
             end)\n\
             cloudime.on('key', function() hits = hits + 100 return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert_eq!(runtime.scripts().to_vec(), ["counter"]);

        // 没人登记的事件：一个都不调。
        assert_eq!(
            runtime
                .dispatch("mode", payload(&runtime, None), None)
                .len(),
            0
        );
        assert_eq!(runtime.lua().globals().get::<i64>("hits").unwrap(), 0);

        // 登记过的：两个处理函数都收到，收到的载荷就是派发出去的那张表。
        assert_eq!(
            runtime
                .dispatch("key", payload(&runtime, Some(65)), None)
                .len(),
            2
        );
        assert_eq!(runtime.lua().globals().get::<i64>("hits").unwrap(), 111);
        assert_eq!(
            runtime
                .dispatch("key", payload(&runtime, Some(66)), None)
                .len(),
            2
        );
        assert_eq!(runtime.lua().globals().get::<i64>("hits").unwrap(), 212);
    }

    /// 处理函数返回的表按登记顺序原样递回来（约定之外的东西跳过）。
    #[test]
    fn handler_return_values_come_back_in_order() {
        let dir = script_dir("returns");
        write_script(
            &dir,
            "answer.lua",
            "cloudime.on('key', function() return { commit = '一' } end)\n\
             cloudime.on('key', function() return nil end)\n\
             cloudime.on('key', function() return 42 end)\n\
             cloudime.on('key', function() return { commit = '二', passthrough = true } end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        let responses = runtime.dispatch("key", payload(&runtime, None), None);
        assert_eq!(responses.len(), 2);
        assert_eq!(responses[0].get::<String>("commit").unwrap(), "一");
        assert_eq!(responses[1].get::<String>("commit").unwrap(), "二");
        assert!(responses[1].get::<bool>("passthrough").unwrap());
    }

    /// 每次运行分配不同实例编号；窗口请求带实例归属，事件可按实例过滤。
    #[test]
    fn script_instances_have_unique_ids_and_own_their_windows() {
        let dir = script_dir("instances");
        write_script(
            &dir,
            "first.lua",
            "cloudime.on('key', function() return { notice = 'first' } end)\n\
             cloudime.on('startup', function()\n\
                 cloudime.window.create{ name = '窗口' }\n\
             end)\n",
        );
        write_script(
            &dir,
            "second.lua",
            "cloudime.on('key', function() return { notice = 'second' } end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        let infos = runtime.script_infos();
        assert_eq!(infos.len(), 2);
        let first = infos[0].instance_id;
        let second = infos[1].instance_id;
        assert_ne!(first, second);

        let first_only = runtime.dispatch_to_instance(first, "key", payload(&runtime, None), None);
        assert_eq!(first_only.len(), 1);
        assert_eq!(first_only[0].get::<String>("notice").unwrap(), "first");
        let second_only =
            runtime.dispatch_to_instance(second, "key", payload(&runtime, None), None);
        assert_eq!(second_only.len(), 1);
        assert_eq!(second_only[0].get::<String>("notice").unwrap(), "second");

        let empty = runtime.lua().create_table().unwrap();
        runtime.dispatch_to_instance(first, "startup", empty, None);
        let requests = runtime.take_window_requests();
        assert_eq!(requests.len(), 1);
        match &requests[0] {
            window::Request::Create(_, spec) => {
                assert_eq!(spec.script_instance, first);
            }
            _ => panic!("应该先建窗口"),
        }
    }

    /// 后台脚本可以指定工人线程预先分配的实例编号。
    #[test]
    fn load_file_uses_the_provided_instance_id() {
        let dir = script_dir("assigned-instance");
        write_script(
            &dir,
            "worker.lua",
            "cloudime.on('startup', function()\n\
                 cloudime.window.create{ name = '后台窗口' }\n\
             end)\n",
        );
        let instance = ScriptInstanceId::from_raw(0x5EED);
        let runtime = Runtime::load_file_instance(&dir.join("worker").join("worker.lua"), instance);
        assert_eq!(runtime.script_infos()[0].instance_id, instance);
        let empty = runtime.lua().create_table().unwrap();
        runtime.dispatch("startup", empty, None);
        let requests = runtime.take_window_requests();
        match requests.first() {
            Some(window::Request::Create(_, spec)) => {
                assert_eq!(spec.script_instance, instance);
            }
            _ => panic!("后台脚本应该带窗口请求"),
        }
    }

    #[test]
    fn a_broken_script_is_skipped_without_stopping_the_others() {
        let dir = script_dir("broken");
        write_script(&dir, "a-broken.lua", "error('加载期就炸')\n");
        write_script(&dir, "b-fine.lua", "loaded = 1\n");
        let runtime = Runtime::load(&dir, &[]);
        // 只有后面那个进了脚本表，前面那个跳过了
        assert_eq!(runtime.scripts().to_vec(), ["b-fine"]);
        assert_eq!(runtime.lua().globals().get::<i64>("loaded").unwrap(), 1);
    }

    #[test]
    fn a_handler_that_throws_does_not_stop_the_others() {
        let dir = script_dir("handler-throws");
        write_script(
            &dir,
            "boom.lua",
            "cloudime.on('key', function() error('派发期炸') end)\n",
        );
        write_script(
            &dir,
            "fine.lua",
            "cloudime.on('key', function() seen = (seen or 0) + 1 return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        // 炸掉的脚本从运行时移除，同一 Lua 状态里后面的脚本照常返回动作
        assert_eq!(
            runtime.dispatch("key", payload(&runtime, None), None).len(),
            1
        );
        let failures = runtime.take_failures();
        assert_eq!(failures.len(), 1, "应记录一条运行期异常");
        assert_eq!(failures[0].id, "boom");
        assert_eq!(failures[0].event, "key");
        assert!(
            failures[0].message.contains("派发期炸"),
            "{}",
            failures[0].message
        );
        assert_eq!(runtime.scripts().to_vec(), ["fine"]);
        assert_eq!(runtime.lua().globals().get::<i64>("seen").unwrap(), 1);
        // 下一次只在 surviving 的脚本上派发，异常脚本不再参与
        assert_eq!(
            runtime.dispatch("key", payload(&runtime, None), None).len(),
            1
        );
        assert_eq!(runtime.lua().globals().get::<i64>("seen").unwrap(), 2);
        assert!(runtime.take_failures().is_empty());
    }

    #[test]
    fn a_missing_directory_loads_nothing() {
        let dir = std::env::temp_dir().join("cloudime-script-does-not-exist");
        let _ = std::fs::remove_dir_all(&dir);
        let runtime = Runtime::load(&dir, &[]);
        assert!(runtime.scripts().is_empty());
        assert_eq!(
            runtime.dispatch("key", payload(&runtime, None), None).len(),
            0
        );
    }

    #[test]
    fn only_lua_files_are_loaded() {
        let dir = script_dir("only-lua");
        write_script(&dir, "keep.lua", "kept = 1\n");
        write_script(&dir, "notes.txt", "不是脚本\n");
        let runtime = Runtime::load(&dir, &[]);
        assert_eq!(runtime.scripts().to_vec(), ["keep"]);
    }

    /// 派发方能先问「有没有人关心这类事件」，也不用拼载荷；`cloudime.context` 是每次都刷新的光标前文。
    #[test]
    fn handlers_can_be_queried_and_context_is_visible() {
        let dir = script_dir("context");
        write_script(
            &dir,
            "read.lua",
            "cloudime.on('key', function() seen = cloudime.context return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert!(runtime.has_handlers("key"));
        assert!(!runtime.has_handlers("candidates"));

        // 一次都没派发过时是空串，不是 nil：脚本不用先判断
        let cloudime: Table = runtime.lua().globals().get("cloudime").unwrap();
        assert_eq!(cloudime.get::<String>("context").unwrap(), "");

        runtime.set_context("已经输入的");
        runtime.dispatch("key", payload(&runtime, None), None);
        assert_eq!(
            runtime.lua().globals().get::<String>("seen").unwrap(),
            "已经输入的"
        );
    }

    /// 一次只回一次的最小本机 HTTP 服务（回环，不联网），`times` 次请求后关掉。
    fn one_shot_server(body: &'static str, times: usize) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for _ in 0..times {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut request = [0u8; 512];
                let _ = std::io::Read::read(&mut stream, &mut request);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = std::io::Write::write_all(&mut stream, response.as_bytes());
            }
        });
        format!("http://{address}/")
    }

    /// HTTP 结果在下次 `poll_requests` 时交给回调（第二个参数是那一刻的候选）；
    /// **超过脚本给的时间限制才回来的收信一律丢掉**。
    #[test]
    fn http_results_reach_the_callback_and_late_ones_are_dropped() {
        let dir = script_dir("http");
        let address = one_shot_server("你好，脚本", 2);
        write_script(
            &dir,
            "fetch.lua",
            &format!(
                "cloudime.on('startup', function()\n\
                     cloudime.http_get([[{address}]], 5000, function(result, list)\n\
                         got = result.status .. '/' .. result.body\n\
                         return {{}}\n\
                     end)\n\
                     cloudime.http_get([[{address}]], 1, function()\n\
                         late = 'called'\n\
                     end)\n\
                 end)\n"
            ),
        );
        let runtime = Runtime::load(&dir, &[]);
        let payload = runtime.lua().create_table().unwrap();
        runtime.dispatch("startup", payload, None);

        // 先等一会儿再收：时限 1ms 的那个早过期了
        std::thread::sleep(Duration::from_millis(200));
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let candidates = runtime.lua().create_table().unwrap();
            if !runtime.poll_requests(candidates).is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            runtime.lua().globals().get::<String>("got").unwrap(),
            "200/你好，脚本"
        );
        assert!(
            runtime
                .lua()
                .globals()
                .get::<Option<String>>("late")
                .unwrap()
                .is_none(),
            "超时的结果不该调回调"
        );
    }

    /// MCP 调用必须显式 `start`；结果回来后链尾自动关掉 Lua 拉起的 sidecar。
    #[test]
    fn mcp_start_call_and_chain_cleanup() {
        let dir = script_dir("mcp");
        write_script(
            &dir,
            "mcp.lua",
            "cloudime.on('startup', function()\n\
                 names = table.concat(cloudime.mcp.servers(), ',')\n\
                 cloudime.mcp.start('search', 5000, function(started)\n\
                     start_flag = started.started\n\
                     owned = started.client_owned\n\
                     cloudime.mcp.call('search', 'find', { q = '云朵' }, 5000, function(result)\n\
                         answer = result.content[1].text\n\
                         hits = result.structured.hits\n\
                         return {}\n\
                     end)\n\
                 end)\n\
             end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        let (requests, incoming) = mpsc::channel();
        let results = runtime.attach_mcp(
            vec![ServerSummary {
                name: "search".to_owned(),
                allowed_tools: vec!["find".to_owned()],
            }],
            requests,
        );
        let payload = runtime.lua().create_table().unwrap();
        runtime.dispatch("startup", payload, None);

        let start = incoming.recv_timeout(Duration::from_secs(1)).unwrap();
        match start.action {
            RequestAction::StartServer { server } => assert_eq!(server, "search"),
            other => panic!("应为 StartServer：{other:?}"),
        }
        results
            .send((
                start.id,
                ResponseBody::Started {
                    server: "search".to_owned(),
                    client_owned: true,
                },
            ))
            .unwrap();

        let candidates = runtime.lua().create_table().unwrap();
        assert!(runtime.poll_requests(candidates).is_empty());
        assert!(runtime.lua().globals().get::<bool>("start_flag").unwrap());
        assert!(runtime.lua().globals().get::<bool>("owned").unwrap());

        let call = incoming.recv_timeout(Duration::from_secs(1)).unwrap();
        match call.action {
            RequestAction::Call {
                server,
                tool,
                arguments,
                ..
            } => {
                assert_eq!(server, "search");
                assert_eq!(tool, "find");
                assert_eq!(arguments.get("q"), Some(&serde_json::json!("云朵")));
            }
            other => panic!("应为 Call：{other:?}"),
        }

        results
            .send((
                call.id,
                ResponseBody::Call(cloudime_mcp_client::CallOutcome {
                    content: vec![serde_json::json!({ "type": "text", "text": "找到" })],
                    structured: Some(serde_json::json!({ "hits": 3 })),
                    is_error: false,
                    error: None,
                }),
            ))
            .unwrap();

        let candidates = runtime.lua().create_table().unwrap();
        assert_eq!(runtime.poll_requests(candidates).len(), 1);
        assert_eq!(
            runtime.lua().globals().get::<String>("names").unwrap(),
            "search"
        );
        assert_eq!(
            runtime.lua().globals().get::<String>("answer").unwrap(),
            "找到"
        );
        assert_eq!(runtime.lua().globals().get::<i64>("hits").unwrap(), 3);
        assert!(!runtime.has_pending_requests());

        // 链尾：sidecar 是 Lua 拉起的，最后一个回调结束后收到 Shutdown。
        let shutdown = incoming.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(
            matches!(shutdown.action, RequestAction::Shutdown),
            "{:?}",
            shutdown.action
        );
    }

    /// 响应时间限制**必给**：不给 / 给 0 报错（脚本那边看得见），请求不发。
    #[test]
    fn http_get_requires_a_timeout() {
        let runtime = Runtime::none();
        let error = runtime
            .lua()
            .load("cloudime.http_get('http://127.0.0.1:1/', 0, function() end)")
            .exec()
            .unwrap_err()
            .to_string();
        assert!(error.contains("响应时间限制"), "{error}");
        assert!(!runtime.has_pending_requests());
    }

    /// 回一次固定内容的本机服务，并且把收到的整个请求记下来（验 POST 的体到没到）。
    fn one_shot_server_capturing(
        body: &'static str,
    ) -> (String, std::sync::Arc<std::sync::Mutex<String>>) {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let recorder = seen.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            // 先把请求头读掉，再按 Content-Length 读体（POST 的体就在后面）
            let mut head = [0u8; 2048];
            let read = std::io::Read::read(&mut stream, &mut head).unwrap_or(0);
            let bytes = &head[..read];
            let text = String::from_utf8_lossy(bytes);
            let length: usize = text
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|value| value.trim().parse().unwrap_or(0))
                })
                .unwrap_or(0);
            // 请求头结束的位置（查的是 ASCII 那一段，偏移与字节一一对应；找不到就当整段都读完了）
            let header_end = text
                .find("\r\n\r\n")
                .map(|at| at + 4)
                .unwrap_or(read)
                .min(read);
            let mut rest = bytes[header_end..].to_vec();
            while rest.len() < length {
                let mut buffer = [0u8; 512];
                match std::io::Read::read(&mut stream, &mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => rest.extend_from_slice(&buffer[..count]),
                }
            }
            *recorder.lock().unwrap() = format!("{text}\n{}", String::from_utf8_lossy(&rest));
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = std::io::Write::write_all(&mut stream, response.as_bytes());
        });
        (format!("http://{address}/"), seen)
    }

    /// `http_post`：options 里必须给时限、表头名字不合法当场报错、真发一次时体和表头都到得了服务端。
    #[test]
    fn http_post_needs_options_and_delivers_the_result() {
        // 1) options 里没给 timeout_ms：报错、请求不发
        let runtime = Runtime::none();
        let error = runtime
            .lua()
            .load("cloudime.http_post('http://127.0.0.1:1/', '{}', {}, function() end)")
            .exec()
            .unwrap_err()
            .to_string();
        assert!(error.contains("timeout_ms"), "{error}");

        // 2) 表头名字不合法：当场报错（不给后台线程 panic 的机会）
        let error = runtime
            .lua()
            .load(
                "cloudime.http_post('http://127.0.0.1:1/', '{}', { timeout_ms = 1000, \
                 headers = { ['坏 名字'] = 'x' } }, function() end)",
            )
            .exec()
            .unwrap_err()
            .to_string();
        assert!(error.contains("表头名字不合法"), "{error}");
        assert!(!runtime.has_pending_requests());

        // 3) 真发一次（打本机那个一次性服务，不联网）：POST 体与表头到得了服务端，结果经回调回来
        let (address, seen) = one_shot_server_capturing("pong");
        let dir = script_dir("http-post");
        write_script(
            &dir,
            "post.lua",
            &format!(
                "local address = [[{address}]]\n\
                 local body = [[{body}]]\n\
                 cloudime.on('startup', function()\n\
                     cloudime.http_post(address, body, {{ timeout_ms = 5000, headers = {{ ['Content-Type'] = 'application/json' }} }}, function(result, list)\n\
                         got = tostring(result.status) .. '/' .. result.body\n\
                         return {{ notice = got }}\n\
                     end)\n\
                 end)\n",
                address = address,
                body = r#"{"a":1}"#,
            ),
        );
        let runtime = Runtime::load(&dir, &[]);
        let payload = runtime.lua().create_table().unwrap();
        runtime.dispatch("startup", payload, None);
        assert!(runtime.has_pending_requests());

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut responses = Vec::new();
        while Instant::now() < deadline {
            let candidates = runtime.lua().create_table().unwrap();
            responses = runtime.poll_requests(candidates);
            if !responses.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(responses.len(), 1, "回调返回的动作表要带回来");
        assert_eq!(
            runtime.lua().globals().get::<String>("got").unwrap(),
            "200/pong"
        );
        assert!(!runtime.has_pending_requests(), "收过一次就不再挂着");

        let request = seen.lock().unwrap().clone();
        assert!(request.starts_with("POST "), "{request}");
        assert!(
            request.contains("content-type: application/json"),
            "{request}"
        );
        assert!(request.contains(r#"{"a":1}"#), "POST 体要发出去：{request}");
    }

    /// 随包的 `Scripts/examples/md5/md5.lua`（用户脚本拿它算签名）：拿 RFC 1321 的向量与小牛翻译文档里的例子回归。
    /// 这份文件随包发布、用户直接 `dofile` 它 —— 写错了签名就全错，所以放在这儿当用例。
    #[test]
    fn the_shipped_lua_md5_matches_the_known_vectors() {
        let dir = script_dir("md5-lib");
        // 装到用户机器上时它在脚本文件夹的 `shared\`；这里指仓库里的示例文件。
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../Scripts/examples/md5/md5.lua"
        );
        // 80 位数字（RFC 1321 的向量之一，跨 55 / 56 / 64 字节的填充边界）
        const DIGITS: &str =
            "12345678901234567890123456789012345678901234567890123456789012345678901234567890";
        // 小牛翻译文档里那一组参数拼出来的签名串
        const SIGNED: &str = "apikey=a3a5c0e35bd5382fd85e9efb30c6d218&appId=YcW1740708102939&from=zh&srcText=欢迎使用我们的翻译系统。&timestamp=1689564909&to=en";
        write_script(
            &dir,
            "check.lua",
            &format!(
                "local md5 = dofile([[{path}]]).hex\n\
                 cloudime.on('startup', function()\n\
                     empty = md5('')\n\
                     abc = md5('abc')\n\
                     digest = md5('message digest')\n\
                     digits = md5('{DIGITS}')\n\
                     niu = md5('{SIGNED}')\n\
                 end)\n"
            ),
        );
        let runtime = Runtime::load(&dir, &[]);
        let payload = runtime.lua().create_table().unwrap();
        runtime.dispatch("startup", payload, None);
        let got = |name: &str| runtime.lua().globals().get::<String>(name).unwrap();

        assert_eq!(got("empty"), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(got("abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(got("digest"), "f96b697d7cb7938d525a2f31aaf161d0");
        assert_eq!(got("digits"), "57edf4a22be3c955ac49da2e2107b67a");
        // 与文档标着「最终的传参」的那个 authStr 一致（也是我们 Rust 侧那份实现算出来的值）
        assert_eq!(got("niu"), "3b116d5dc2eb50b0de4ff043b4bddd1d");
    }

    /// `cloudime.candidate.redraw()`：置一次「请求重画」标记，取一次就清（Server 据此重算这一屏）。
    #[test]
    fn redraw_requests_are_taken_once() {
        let dir = script_dir("redraw");
        write_script(
            &dir,
            "ask.lua",
            "cloudime.on('startup', function()\n\
                 cloudime.candidate.redraw()\n\
                 cloudime.candidate.redraw()\n\
             end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert!(!runtime.take_redraw_request(), "还没派发，不该有请求");

        let payload = runtime.lua().create_table().unwrap();
        runtime.dispatch("startup", payload, None);
        assert!(runtime.take_redraw_request(), "脚本要过重画");
        assert!(!runtime.take_redraw_request(), "取过一次就清");
    }

    /// `cloudime.candidate.set_*`：三项记下来（取一次就清）、越界夹取、`nil` 是恢复默认。
    #[test]
    fn candidate_size_requests_are_collected() {
        let dir = script_dir("candidate-size");
        write_script(
            &dir,
            "ask.lua",
            "cloudime.on('startup', function()\n\
                 cloudime.candidate.set_min_width(320)\n\
                 cloudime.candidate.set_page_size(99)\n\
                 cloudime.candidate.set_scale(0.1)\n\
             end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        let payload = runtime.lua().create_table().unwrap();
        runtime.dispatch("startup", payload, None);
        let request = runtime.take_size_request();
        assert_eq!(request.min_width, Some(Some(320.0)));
        assert_eq!(request.page_size, Some(Some(9)), "99 该夹到上界 9");
        assert!(
            request.scale.unwrap().unwrap() > 0.5,
            "0.1 该夹到下界（1.2^-3 左右）"
        );
        assert!(runtime.take_size_request().is_empty(), "取过一次就清");

        // 不带参数（`nil`）= 恢复默认
        let dir = script_dir("candidate-size-reset");
        write_script(
            &dir,
            "ask.lua",
            "cloudime.on('startup', function()\n\
                 cloudime.candidate.set_min_width()\n\
                 cloudime.candidate.set_page_size()\n\
                 cloudime.candidate.set_scale()\n\
             end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        let payload = runtime.lua().create_table().unwrap();
        runtime.dispatch("startup", payload, None);
        let request = runtime.take_size_request();
        assert_eq!(request.min_width, Some(None));
        assert_eq!(request.page_size, Some(None));
        assert_eq!(request.scale, Some(None));
    }

    /// `cloudime.ui.measure` / `measure_tip`：调 Server 装进来的量尺，返回 `{ width, height }`；
    /// 字体名不认识、或这次运行没装量尺，都报错。
    #[test]
    fn ui_measure_uses_the_installed_ruler() {
        let dir = script_dir("ui-measure");
        write_script(
            &dir,
            "ask.lua",
            "cloudime.on('startup', function()\n\
                 local box = cloudime.ui.measure('hello')\n\
                 got = box.width .. 'x' .. box.height\n\
                 tip_font = tostring(cloudime.ui.measure_tip('译文').width)\n\
                 local ok, err = pcall(function() cloudime.ui.measure('x', 'nope') end)\n\
                 bad_font = tostring(err)\n\
             end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        // 装一个假量尺：每个字符 10 点宽、20 点高；顺便记下都用到了哪个字体
        let seen: Rc<RefCell<Vec<(String, MeasureFont)>>> = Rc::new(RefCell::new(Vec::new()));
        let recorder = seen.clone();
        runtime.set_measure(Rc::new(move |text: &str, font: MeasureFont| {
            recorder.borrow_mut().push((text.to_owned(), font));
            Some((text.chars().count() as f32 * 10.0, 20.0))
        }));
        let payload = runtime.lua().create_table().unwrap();
        runtime.dispatch("startup", payload, None);

        assert_eq!(
            runtime.lua().globals().get::<String>("got").unwrap(),
            "50x20"
        );
        assert_eq!(
            runtime.lua().globals().get::<String>("tip_font").unwrap(),
            "20"
        );
        assert!(
            seen.borrow()
                .contains(&("译文".to_owned(), MeasureFont::Translate)),
            "measure_tip 该用「翻译 Tip / 在线那一行」的字体"
        );
        assert!(
            runtime
                .lua()
                .globals()
                .get::<String>("bad_font")
                .unwrap()
                .contains("字体名不认识")
        );

        // 没装量尺（比如没走渲染器）：报「量不了」
        let bare = Runtime::none();
        let error = bare
            .lua()
            .load("cloudime.ui.measure('x')")
            .exec()
            .unwrap_err()
            .to_string();
        assert!(error.contains("量不了"), "{error}");
    }

    /// `cloudime.get_time()`：一张本地时间的表，字段齐全、取值在合理范围内。
    #[test]
    fn get_time_reports_the_local_clock() {
        let runtime = Runtime::none();
        let lua = runtime.lua();
        let (year, month, day, hour, minute, second, weekday, unix): (
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
        ) = lua
            .load(
                "local t = cloudime.get_time()\n\
                 return t.year, t.month, t.day, t.hour, t.minute, t.second, t.weekday, t.unix",
            )
            .eval()
            .unwrap();
        // 不写死时间：只校验形状与范围（什么时候跑都成立）
        assert!((2020..2100).contains(&year), "year={year}");
        assert!((1..=12).contains(&month), "month={month}");
        assert!((1..=31).contains(&day), "day={day}");
        assert!((0..=23).contains(&hour), "hour={hour}");
        assert!((0..=59).contains(&minute), "minute={minute}");
        assert!((0..=60).contains(&second), "second={second}");
        assert!((1..=7).contains(&weekday), "weekday={weekday}");
        // Unix 秒：晚于 2020-01-01
        assert!(unix > 1_577_836_800, "unix={unix}");
    }

    /// `cloudime.apply_theme`：留一个请求给 Server，取一次就清；`false` 是「去掉这次设的主题」。
    #[test]
    fn apply_theme_leaves_one_request_for_the_host() {
        let runtime = Runtime::none();
        let lua = runtime.lua();
        assert!(runtime.take_theme_request().is_none(), "还没调过就没有请求");
        lua.load("cloudime.apply_theme('Panic.json')")
            .exec()
            .unwrap();
        assert_eq!(
            runtime.take_theme_request(),
            Some(Some("Panic.json".to_owned()))
        );
        assert!(runtime.take_theme_request().is_none(), "取过就清");
        // `false` = 回配置里的主题
        lua.load("cloudime.apply_theme(false)").exec().unwrap();
        assert_eq!(runtime.take_theme_request(), Some(None));
        // 类型不对当场报错（别静默什么都不做）
        let error = lua
            .load("cloudime.apply_theme(42)")
            .exec()
            .unwrap_err()
            .to_string();
        assert!(error.contains("apply_theme"), "{error}");
    }

    /// `combination_key` + `keys`：解析成虚拟键码、汇总出 `wanted_keys`；`needs_context = true`
    /// 才让 DLL 在按键前现读光标前文（`wants_surrounding_text`）。
    #[test]
    fn combination_keys_are_collected_for_the_dll() {
        let dir = script_dir("keys-trigger");
        write_raw_script(
            &dir,
            "auto-number.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'Enter', 'tab' }, needs_context = true, \
             budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('key', function(event) return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert_eq!(runtime.wanted_keys(), vec![0x09, 0x0D], "键名 → 虚拟键码");
        assert!(
            runtime.wants_surrounding_text(),
            "声明了 needs_context 就要现读光标前文"
        );
        assert!(runtime.has_handlers("key"));

        // 键名不认识 → 判无效
        let dir = script_dir("keys-bad");
        write_raw_script(
            &dir,
            "bad.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'nope' }, \
             budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert!(runtime.scripts().is_empty(), "键名不认识应该判无效");
        assert!(runtime.wanted_keys().is_empty());

        // 没声明 needs_context 的脚本不读前文
        assert!(!Runtime::none().wants_surrounding_text());
    }

    /// 组合键脚本只收清单声明的那一组（修饰键 + 键）：组句里 Server 会派发**所有**按键，
    /// 别的键不该打扰它。
    #[test]
    fn a_combination_trigger_only_receives_its_own_keys() {
        let dir = script_dir("key-filter");
        write_raw_script(
            &dir,
            "only-enter.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'enter' }, \
             budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('key', function() return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);

        // Enter 派得到（`payload` 的第一个参数就是 `vk`）
        assert_eq!(
            runtime
                .dispatch("key", payload(&runtime, Some(0x0D)), None)
                .len(),
            1
        );
        // 别的键（组句里 Server 也会派发）派不到
        assert_eq!(
            runtime
                .dispatch("key", payload(&runtime, Some(0x41)), None)
                .len(),
            0
        );
        // 载荷里没有 `vk` 的更派不到（正常派发一定有）
        assert_eq!(
            runtime
                .dispatch("key", payload_without_vk(&runtime), None)
                .len(),
            0
        );
    }

    /// `system_hotkey = true`：必须是带修饰键的组合键，进 `system_hotkeys()`（给 Server 注册系统热键），
    /// 不再走 TSF 的 `wanted_keys` / `combination_hotkeys` / `combination_key_masks`。
    #[test]
    fn system_hotkeys_are_collected_separately_from_tsf_combos() {
        let dir = script_dir("system-hotkey-valid");
        write_raw_script(
            &dir,
            "normal.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl+alt', keys = { 'n' }, \
             budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('key', function() return {} end)\n",
        );
        write_raw_script(
            &dir,
            "system.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl+shift', keys = { 'J', 'k' }, \
             system_hotkey = true, budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('key', function() return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert_eq!(runtime.scripts().len(), 2);
        let infos = runtime.script_infos();
        let normal = infos.iter().find(|info| info.id == "normal").unwrap();
        let system = infos.iter().find(|info| info.id == "system").unwrap();
        assert!(!normal.system_hotkey, "缺省 false");
        assert!(system.system_hotkey);
        assert_eq!(
            runtime.system_hotkeys(),
            vec![(0b0101, 0x4A), (0b0101, 0x4B)],
            "ctrl+shift + J/K"
        );
        assert_eq!(
            runtime.combination_hotkeys(),
            vec![(0b0011, 0x4E)],
            "系统热键不再交给 TSF 保留键"
        );
        assert_eq!(
            runtime.combination_key_masks(),
            1u16 << 0b0011,
            "系统热键的修饰键集合不再发给 DLL"
        );
        assert_eq!(
            runtime.wanted_keys(),
            vec![0x4E],
            "系统热键不进 TSF 按键位图"
        );
    }

    /// `system_hotkey` 写错（触发条件不是组合键、裸键、类型不对）都判无效。
    #[test]
    fn system_hotkey_requires_a_modifier_combination() {
        for source in [
            "cloudime.script{ api = 2, trigger_condition = 'manual', system_hotkey = true, \
             budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', \
             keys = { 'a' }, system_hotkey = true, budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl', \
             keys = { 'a' }, system_hotkey = 'yes', budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n",
        ] {
            let dir = script_dir("system-hotkey-invalid");
            write_raw_script(&dir, "bad.lua", source);
            let runtime = Runtime::load(&dir, &[]);
            assert!(runtime.scripts().is_empty(), "应该判无效：{source}");
            assert!(runtime.system_hotkeys().is_empty());
        }
    }

    /// `cloudime.foreground_app`：走 Server 装的接口；没装时报错。
    #[test]
    fn foreground_app_goes_through_the_host() {
        let runtime = Runtime::none();
        let error = runtime
            .lua()
            .load("cloudime.foreground_app()")
            .exec()
            .unwrap_err()
            .to_string();
        assert!(error.contains("foreground_app"), "{error}");

        let app: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        runtime.set_app_hook({
            let app = app.clone();
            Rc::new(move || app.borrow().clone())
        });
        // 没聚焦任何程序 → nil
        assert!(
            runtime
                .lua()
                .load("return cloudime.foreground_app() == nil")
                .eval::<bool>()
                .unwrap()
        );
        *app.borrow_mut() = Some("notepad.exe".to_owned());
        assert_eq!(
            runtime
                .lua()
                .load("return cloudime.foreground_app()")
                .eval::<String>()
                .unwrap(),
            "notepad.exe"
        );
    }

    /// `cloudime.get_curr_config`：走 Server 装的接口；没装时报错。
    #[test]
    fn get_curr_config_goes_through_the_host() {
        let runtime = Runtime::none();
        let error = runtime
            .lua()
            .load("cloudime.get_curr_config()")
            .exec()
            .unwrap_err()
            .to_string();
        assert!(error.contains("get_curr_config"), "{error}");

        runtime.set_config_hook(Rc::new(|lua| {
            let table = lua.create_table()?;
            table.set("候选数", 7)?;
            Ok(table)
        }));
        let count: i64 = runtime
            .lua()
            .load("return cloudime.get_curr_config()['候选数']")
            .eval()
            .unwrap();
        assert_eq!(count, 7);
    }

    /// `cloudime.clipboard.settext` / `gettext` / `clear`：走 Server 装的三条路；没装接口报错。
    #[test]
    fn clipboard_goes_through_the_host() {
        let runtime = Runtime::none();
        let slot: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
        let setter = slot.clone();
        runtime.set_clipboard(
            Rc::new(move |text: &str| {
                *setter.borrow_mut() = text.to_owned();
                Ok(())
            }),
            {
                let slot = slot.clone();
                Rc::new(move || Ok((!slot.borrow().is_empty()).then(|| slot.borrow().clone())))
            },
            {
                let slot = slot.clone();
                Rc::new(move || {
                    slot.borrow_mut().clear();
                    Ok(())
                })
            },
        );
        let lua = runtime.lua();
        lua.load("cloudime.clipboard.settext('云朵 abc')")
            .exec()
            .unwrap();
        assert_eq!(*slot.borrow(), "云朵 abc");
        assert_eq!(
            lua.load("return cloudime.clipboard.gettext()")
                .eval::<String>()
                .unwrap(),
            "云朵 abc"
        );
        lua.load("cloudime.clipboard.clear()").exec().unwrap();
        assert!(slot.borrow().is_empty());
        // 剪贴板里没有文本 → nil
        assert!(
            lua.load("return cloudime.clipboard.gettext() == nil")
                .eval::<bool>()
                .unwrap()
        );

        // 没装接口（比如没走 Server）：报错
        let bare = Runtime::none();
        for call in ["cloudime.clipboard.gettext()", "cloudime.clipboard.clear()"] {
            let error = bare.lua().load(call).exec().unwrap_err().to_string();
            assert!(error.contains("用不了"), "{call}：{error}");
        }
    }

    /// `cloudime.window.save_file_dialog`：建实例、传入缺省路径 / 过滤器，同步调用钩子，
    /// 返回路径或 `nil`（取消）；不装钩子报错。
    #[test]
    fn save_file_dialog_calls_the_hook_and_returns_its_value() {
        let runtime = Runtime::none();
        let seen = Rc::new(RefCell::new(None));
        runtime.set_save_file_dialog_hook(Rc::new({
            let seen = seen.clone();
            move |request| {
                *seen.borrow_mut() = Some(request.clone());
                Ok(Some(r"C:\saved\cloudime_261226203500.txt".to_owned()))
            }
        }));
        let path: String = runtime
            .lua()
            .load(
                r#"
                local dialog = cloudime.window.save_file_dialog{
                    title = "快速存储",
                    default_name = "cloudime_261226203500.txt",
                    default_dir = [[C:\saved]],
                    default_extension = "txt",
                    filters = {
                        { label = "文本文件", extensions = { "txt" } },
                        { label = "所有文件", extensions = { ".*" } },
                    },
                }
                dialog.title = "另存为"
                return dialog:show()
                "#,
            )
            .eval()
            .expect("另存为对话框调用");
        assert_eq!(path, r"C:\saved\cloudime_261226203500.txt");
        let request = seen.borrow().clone().expect("钩子收到请求");
        assert_eq!(request.owner, None);
        assert_eq!(request.title, "另存为");
        assert_eq!(
            request.default_name.as_deref(),
            Some("cloudime_261226203500.txt")
        );
        assert_eq!(request.default_dir.as_deref(), Some(r"C:\saved"));
        assert_eq!(request.default_extension.as_deref(), Some("txt"));
        assert_eq!(request.filters.len(), 2);
        assert_eq!(request.filters[0].label, "文本文件");
        assert_eq!(request.filters[0].extensions, ["txt"]);

        // 取消时返回 nil。
        runtime.set_save_file_dialog_hook(Rc::new(|_| Ok(None)));
        assert!(
            runtime
                .lua()
                .load("return cloudime.window.save_file_dialog{}:show() == nil")
                .eval::<bool>()
                .unwrap()
        );
        // 没装钩子报错。
        let bare = Runtime::none();
        let error = bare
            .lua()
            .load("cloudime.window.save_file_dialog{}:show()")
            .exec()
            .unwrap_err()
            .to_string();
        assert!(error.contains("需要 UI 线程"), "{error}");
    }

    /// `cloudime.keyboard.press`：把组合键交给 Server；没装接口报错。
    #[test]
    fn keyboard_presses_go_through_the_host() {
        let runtime = Runtime::none();
        let seen: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let recorder = seen.clone();
        runtime.set_keyboard(Rc::new(move |chord| {
            recorder.borrow_mut().push(chord.to_owned());
            Ok(())
        }));
        runtime
            .lua()
            .load("cloudime.keyboard.press('ctrl+c')")
            .exec()
            .unwrap();
        assert_eq!(*seen.borrow(), ["ctrl+c"]);

        let bare = Runtime::none();
        let error = bare
            .lua()
            .load("cloudime.keyboard.press('ctrl+c')")
            .exec()
            .unwrap_err()
            .to_string();
        assert!(error.contains("用不了"), "{error}");
    }

    /// `cloudime.text.all` / `before`：问 Server 要快照；没装接口报错、这一拍拿不到给 `nil`。
    #[test]
    fn text_all_and_before_ask_the_host() {
        let runtime = Runtime::none();
        let seen: Rc<RefCell<Vec<(TextRange, u64)>>> = Rc::new(RefCell::new(Vec::new()));
        let recorder = seen.clone();
        runtime.set_text_hook(Rc::new(move |range, limit| {
            recorder.borrow_mut().push((range, limit));
            match range {
                TextRange::All => Some(("整篇".to_owned(), true)),
                TextRange::Before => None,
                TextRange::After => Some(("之后".to_owned(), false)),
            }
        }));
        let lua = runtime.lua();

        let all = lua
            .load("local box = cloudime.text.all()\nreturn box.text .. '|' .. tostring(box.truncated)")
            .eval::<String>()
            .unwrap();
        assert_eq!(all, "整篇|true");
        assert_eq!(
            seen.borrow()[0],
            (TextRange::All, u64::MAX),
            "缺省上限是 2^64-1"
        );

        assert!(
            lua.load("return cloudime.text.before(20) == nil")
                .eval::<bool>()
                .unwrap(),
            "拿不到该给 nil"
        );
        assert_eq!(seen.borrow()[1], (TextRange::Before, 20));

        let after = lua
            .load("local box = cloudime.text.after()\nreturn box.text .. '|' .. tostring(box.truncated)")
            .eval::<String>()
            .unwrap();
        assert_eq!(after, "之后|false");
        assert_eq!(seen.borrow()[2], (TextRange::After, u64::MAX));

        // 没装接口（比如没走 Server）：报错
        let bare = Runtime::none();
        let error = bare
            .lua()
            .load("cloudime.text.all()")
            .exec()
            .unwrap_err()
            .to_string();
        assert!(error.contains("拿不到文本"), "{error}");
    }

    /// `cloudime.ui.truncate`：补「…」与折行两种模式，都按点宽（这里用假量尺：每个字 10 点）。
    #[test]
    fn ui_truncate_ellipsizes_or_wraps() {
        let runtime = Runtime::none();
        runtime.set_measure(Rc::new(|text: &str, _font: MeasureFont| {
            Some((text.chars().count() as f32 * 10.0, 20.0))
        }));
        let lua = runtime.lua();

        // 放得下：原样给回来
        let fits = lua
            .load("return cloudime.ui.truncate('abc', 50).text")
            .eval::<String>()
            .unwrap();
        assert_eq!(fits, "abc");

        // 放不下：从尾部去字补「…」（10 点一个字，50 点正好放 "abcd…"）
        let cut = lua
            .load(
                "local box = cloudime.ui.truncate('abcdefgh', 50)\n\
                 return box.text .. '|' .. box.lines .. '|' .. tostring(box.truncated)",
            )
            .eval::<String>()
            .unwrap();
        assert_eq!(cut, "abcd…|1|true");

        // 折行：一行 3 个字、最多 2 行，剩下的在末行补「…」
        let wrapped = lua
            .load(
                "local box = cloudime.ui.truncate('abcdefghij', 30, { mode = 'wrap', max_lines = 2 })\n\
                 return box.text .. '|' .. box.lines .. '|' .. tostring(box.truncated)",
            )
            .eval::<String>()
            .unwrap();
        assert_eq!(wrapped, "abc\nde…|2|true");

        // mode / 字体名写错：当场报错，脚本自己看得出来
        let bad_mode = lua
            .load("return cloudime.ui.truncate('x', 50, { mode = 'nope' })")
            .eval::<mlua::Value>()
            .unwrap_err()
            .to_string();
        assert!(bad_mode.contains("mode 不认识"), "{bad_mode}");
        let bad_font = lua
            .load("return cloudime.ui.truncate('x', 50, { font = 'nope' })")
            .eval::<mlua::Value>()
            .unwrap_err()
            .to_string();
        assert!(bad_font.contains("字体名不认识"), "{bad_font}");
    }

    /// `cloudime.candidate.width()`：读到 Server 刷进来的候选窗宽度（点）；没刷过就是 `nil`。
    #[test]
    fn candidate_width_reports_the_viewport() {
        let runtime = Runtime::none();
        let lua = runtime.lua();
        assert!(
            lua.load("return cloudime.candidate.width() == nil")
                .eval::<bool>()
                .unwrap(),
            "没刷过该给 nil"
        );

        assert!(
            lua.load("return cloudime.candidate.height() == nil")
                .eval::<bool>()
                .unwrap(),
            "没刷过该给 nil"
        );

        runtime.set_viewport(Some((312.0, 140.0)));
        assert_eq!(
            lua.load("return cloudime.candidate.width()")
                .eval::<f32>()
                .unwrap(),
            312.0
        );
        assert_eq!(
            lua.load("return cloudime.candidate.height()")
                .eval::<f32>()
                .unwrap(),
            140.0
        );
    }

    /// `cloudime.candidate.is_showing()` 与 `highlight.get_text()` 读 Server 装的 hook；
    /// `highlight.set_text()` 记一次请求（取一次就清），`nil` / 不带参数是恢复默认显示。
    #[test]
    fn candidate_showing_and_highlight_text_go_through_the_host() {
        let runtime = Runtime::none();
        let lua = runtime.lua();
        assert!(
            !lua.load("return cloudime.candidate.is_showing()")
                .eval::<bool>()
                .unwrap()
        );
        assert!(
            lua.load("return cloudime.candidate.highlight.get_text() == nil")
                .eval::<bool>()
                .unwrap()
        );

        let showing = Rc::new(Cell::new(true));
        let showing_hook = showing.clone();
        runtime.set_candidate_showing_hook(Rc::new(move || showing_hook.get()));
        let highlight = Rc::new(RefCell::new(Some("云朵".to_owned())));
        let highlight_hook = highlight.clone();
        runtime.set_candidate_highlight_hook(Rc::new(move || highlight_hook.borrow().clone()));

        assert!(
            lua.load("return cloudime.candidate.is_showing()")
                .eval::<bool>()
                .unwrap()
        );
        assert_eq!(
            lua.load("return cloudime.candidate.highlight.get_text()")
                .eval::<String>()
                .unwrap(),
            "云朵"
        );
        *highlight.borrow_mut() = None;
        assert!(
            lua.load("return cloudime.candidate.highlight.get_text() == nil")
                .eval::<bool>()
                .unwrap()
        );
        showing.set(false);
        assert!(
            !lua.load("return cloudime.candidate.is_showing()")
                .eval::<bool>()
                .unwrap()
        );

        assert!(runtime.take_highlight_text_request().is_none());
        lua.load("cloudime.candidate.highlight.set_text('译①')")
            .exec()
            .unwrap();
        assert_eq!(
            runtime.take_highlight_text_request(),
            Some(Some("译①".to_owned()))
        );
        assert!(
            runtime.take_highlight_text_request().is_none(),
            "取过一次就清"
        );

        lua.load("cloudime.candidate.highlight.set_text()")
            .exec()
            .unwrap();
        assert_eq!(runtime.take_highlight_text_request(), Some(None));
        lua.load("cloudime.candidate.highlight.set_text(nil)")
            .exec()
            .unwrap();
        assert_eq!(runtime.take_highlight_text_request(), Some(None));

        let error = lua
            .load("cloudime.candidate.highlight.set_text(42)")
            .exec()
            .unwrap_err()
            .to_string();
        assert!(error.contains("set_text"), "{error}");

        // `cloudime.candidate.cancel(keep_input)`：缺省 / nil / false 是取消，true 是保留已选文本。
        assert!(runtime.take_cancel_request().is_none());
        lua.load("cloudime.candidate.cancel()").exec().unwrap();
        assert_eq!(runtime.take_cancel_request(), Some(false));
        assert!(runtime.take_cancel_request().is_none(), "取过一次就清");
        lua.load("cloudime.candidate.cancel(true)").exec().unwrap();
        assert_eq!(runtime.take_cancel_request(), Some(true));
        lua.load("cloudime.candidate.cancel(false)").exec().unwrap();
        assert_eq!(runtime.take_cancel_request(), Some(false));
        lua.load("cloudime.candidate.cancel(nil)").exec().unwrap();
        assert_eq!(runtime.take_cancel_request(), Some(false));
        let error = lua
            .load("cloudime.candidate.cancel('yes')")
            .exec()
            .unwrap_err()
            .to_string();
        assert!(error.contains("cancel"), "{error}");
    }

    /// 指令预算：处理函数里死循环被中止，脚本整体销毁并登记异常，其他脚本照常。
    /// 这一道闸防的是「脚本把整条工人线程堵死 → 所有应用都打不了字」。
    #[test]
    fn a_runaway_handler_is_aborted() {
        let dir = script_dir("runaway");
        write_script(
            &dir,
            "loop.lua",
            "cloudime.on('key', function() while true do end end)\n\
             cloudime.on('key', function() fine = 'ok' return {} end)\n",
        );
        write_script(
            &dir,
            "other.lua",
            "cloudime.on('key', function() return { notice = 'other' } end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        let responses = runtime.dispatch("key", payload(&runtime, None), None);
        // 出错的脚本被销毁，它后面的处理函数不再执行；另一个脚本照常返回
        assert_eq!(responses.len(), 1);
        assert_eq!(responses[0].get::<String>("notice").unwrap(), "other");
        assert_eq!(
            runtime
                .lua()
                .globals()
                .get::<Option<String>>("fine")
                .unwrap(),
            None
        );
        assert_eq!(runtime.scripts().to_vec(), ["other"]);
        let failures = runtime.take_failures();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].id, "loop");
    }

    /// 会退掉 Server 或堵死线程的那几样被换掉了：`os.exit` 不退、`os.execute` 只启动、
    /// `io.popen` 报错，脚本摘不掉预算钩子。
    #[test]
    fn the_dangerous_stdlib_entries_are_replaced() {
        let runtime = Runtime::none();
        // os.exit 被换掉：真让它执行，这个测试进程就没了
        runtime.lua().load("os.exit(0)").exec().unwrap();
        assert!(runtime.lua().load("after = 1").exec().is_ok());
        assert_eq!(runtime.lua().globals().get::<i64>("after").unwrap(), 1);

        // io.popen 直接报错，并指向 http_get
        let error = runtime
            .lua()
            .load("io.popen('curl example.com')")
            .exec()
            .unwrap_err()
            .to_string();
        assert!(error.contains("http_get"), "{error}");

        // 摘不掉钩子：`debug` 库根本没开（mlua 的 `Lua::new()` 只开安全子集），
        // 脚本连 `debug.sethook` 都没有。钩子本身由 `a_runaway_handler_is_aborted` 行为验证。
        let no_debug: bool = runtime.lua().load("debug == nil").eval().unwrap();
        assert!(no_debug, "debug 库不该开着（脚本因此摘不掉预算钩子）");

        // 不给协程：`create` / `wrap` 直接报错，脚本没法绕过预算（见 `docs/design/script.md`）
        for snippet in [
            "coroutine.create(function() end)",
            "coroutine.wrap(function() end)",
        ] {
            let error = runtime.lua().load(snippet).exec().unwrap_err().to_string();
            assert!(error.contains("协程"), "{snippet} → {error}");
        }

        // 标准输入关掉：`io.read()` 不会去等输入（Server 由控制台启动时那会堵住工人线程）
        let no_stdin: bool = runtime.lua().load("io.stdin == nil").eval().unwrap();
        assert!(no_stdin, "io.stdin 该关掉");
    }

    /// 没有清单 = 无效：脚本不加载、处理函数也不注册。
    #[test]
    fn a_script_without_a_manifest_is_invalid() {
        let dir = script_dir("no-manifest");
        write_raw_script(
            &dir,
            "bare.lua",
            "cloudime.on('key', function() ran = true end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert!(runtime.scripts().is_empty(), "缺清单该判无效");
        assert_eq!(
            runtime.dispatch("key", payload(&runtime, None), None).len(),
            0
        );
        assert!(
            runtime
                .lua()
                .globals()
                .get::<Option<bool>>("ran")
                .unwrap()
                .is_none()
        );
    }

    /// 清单字段不合法 = 无效：`sync` 与 `handover` 必须一致。
    #[test]
    fn a_mismatched_manifest_is_invalid() {
        let dir = script_dir("mismatch");
        write_raw_script(
            &dir,
            "bad.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'a' }, timeout = 100, sync = true, handover = 'callback', on_error = false }\n\
             cloudime.on('key', function() ran = true end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert!(
            runtime.scripts().is_empty(),
            "sync 与 handover 对不上该判无效"
        );
        assert_eq!(
            runtime.dispatch("key", payload(&runtime, None), None).len(),
            0
        );
    }

    /// `apps`：只有清单里列到的应用才跑（大小写不敏感）；给 `None`（`startup` / HTTP 回调）不过滤。
    #[test]
    fn a_script_only_runs_in_the_apps_it_declares() {
        let dir = script_dir("apps");
        write_raw_script(
            &dir,
            "notepad.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'a' }, timeout = 100, apps = { 'NotePad.EXE' }, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('key', function() return {} end)\n\
             cloudime.on('startup', function() return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert_eq!(
            runtime
                .dispatch("key", payload(&runtime, None), Some("notepad.exe"))
                .len(),
            1
        );
        assert_eq!(
            runtime
                .dispatch("key", payload(&runtime, None), Some("other.exe"))
                .len(),
            0
        );
        assert_eq!(
            runtime
                .dispatch("startup", payload(&runtime, None), None)
                .len(),
            1
        );
    }

    /// `priority`：大的排在后面，于是合并时盖住前面的。
    #[test]
    fn priority_decides_the_dispatch_order() {
        let dir = script_dir("priority");
        write_raw_script(
            &dir,
            "a.lua",
            "cloudime.script{ name = 'a', api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'a' }, timeout = 100, priority = 10, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('key', function() return { notice = 'a' } end)\n",
        );
        write_raw_script(
            &dir,
            "b.lua",
            "cloudime.script{ name = 'b', api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'a' }, timeout = 100, priority = 1, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('key', function() return { notice = 'b' } end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        let responses = runtime.dispatch("key", payload(&runtime, None), None);
        assert_eq!(responses.len(), 2);
        // 小的（priority = 1 的 b）在前，大的（10 的 a）在后 —— 调用方按顺序合并，后面的赢
        assert_eq!(responses[0].get::<String>("notice").unwrap(), "b");
        assert_eq!(responses[1].get::<String>("notice").unwrap(), "a");
    }

    /// 出错时先调清单里的 `on_error(event, message)`。
    #[test]
    fn the_error_callback_is_called() {
        let dir = script_dir("on-error");
        write_raw_script(
            &dir,
            "careful.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'a' }, timeout = 100, sync = true, handover = 'return', \
             on_error = function(event, message) seen = event .. '/' .. message end }\n\
             cloudime.on('key', function() error('故意炸') end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        runtime.dispatch("key", payload(&runtime, None), None);
        let seen = runtime.lua().globals().get::<String>("seen").unwrap();
        assert!(seen.starts_with("key/"), "{seen}");
        assert!(seen.contains("故意炸"), "{seen}");
        let failures = runtime.take_failures();
        assert_eq!(failures.len(), 1);
        assert!(failures[0].message.contains("故意炸"));
        assert!(
            runtime.scripts().is_empty(),
            "运行期异常后脚本应从运行时销毁"
        );
    }

    /// 运行期异常销毁脚本时，它的 V 模式候选、定时器与元数据一起撤回，别的脚本保留。
    #[test]
    fn a_failed_script_is_removed_with_its_v_mode_and_timers() {
        let dir = script_dir("failure-cleanup");
        write_raw_script(
            &dir,
            "bad.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'a' }, \
             needs_context = true, timeout = 100, sync = true, handover = 'return', on_error = false }\n\
             cloudime.v_mode.register('bad', { { text = '坏' } })\n\
             cloudime.every(1, function() return {} end)\n\
             cloudime.on('key', function() error('清理我') end)\n",
        );
        write_raw_script(
            &dir,
            "fine.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'a' }, \
             timeout = 100, sync = true, handover = 'return', on_error = false }\n\
             cloudime.v_mode.register('fine', { { text = '好' } })\n\
             cloudime.on('key', function() return { notice = 'fine' } end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert!(runtime.wants_surrounding_text());
        assert_eq!(runtime.v_mode_entries().len(), 2);
        let responses = runtime.dispatch("key", payload(&runtime, None), None);
        assert_eq!(responses.len(), 1);
        assert_eq!(responses[0].get::<String>("notice").unwrap(), "fine");
        assert_eq!(runtime.scripts().to_vec(), ["fine"]);
        assert!(!runtime.wants_surrounding_text());
        assert!(!runtime.has_timers());
        assert!(!runtime.has_pending_requests());
        let entries = runtime.v_mode_entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].prefix, "fine");
        assert_eq!(runtime.take_failures().len(), 1);
    }

    /// 清单里的 `budget` 把限额收窄：小预算的脚本照样会被中止（全局上限拦不住它）。
    #[test]
    fn the_manifest_budget_narrows_the_limit() {
        let dir = script_dir("budget");
        write_raw_script(
            &dir,
            "greedy.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'a' }, budget = 1000, timeout = 2000, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('key', function() local n = 0 for _ = 1, 100000 do n = n + 1 end end)\n\
             cloudime.on('key', function() return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        let responses = runtime.dispatch("key", payload(&runtime, None), None);
        // 预算超限触发运行期异常：脚本整体销毁，第二个处理函数不再执行
        assert!(responses.is_empty());
        let failures = runtime.take_failures();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].id, "greedy");
        assert!(runtime.scripts().is_empty());
    }

    /// 模板与禁用的脚本都不加载：`template.lua` 按文件名跳过，`disabled` 里的按**文件夹名**跳过
    ///（大小写不敏感）。
    #[test]
    fn template_and_disabled_scripts_are_skipped() {
        let dir = script_dir("disabled");
        write_script(
            &dir,
            "keep.lua",
            "cloudime.on('key', function() return {} end)\n",
        );
        write_script(
            &dir,
            "off.lua",
            "cloudime.on('key', function() return {} end)\n",
        );
        // 模板：内容合法（带清单）但按文件名跳过
        std::fs::write(
            dir.join(crate::TEMPLATE_FILE),
            format!("{MANIFEST}cloudime.on('key', function() return {{}} end)\n"),
        )
        .unwrap();

        // 旧配置里的 `off.lua` 也要能禁用 `off` 文件夹（升级前的禁用名单存的是文件名）。
        let runtime = Runtime::load(&dir, &["OFF.LUA".to_owned()]);
        assert_eq!(runtime.scripts().to_vec(), ["keep"]);
        assert_eq!(
            runtime.dispatch("key", payload(&runtime, None), None).len(),
            1
        );
    }

    /// `cloudime` 表只读：脚本改它（加字段 / 换函数）直接报错。
    #[test]
    fn the_cloudime_table_is_read_only() {
        let runtime = Runtime::none();
        for snippet in ["cloudime.whatever = 1", "cloudime.log = function() end"] {
            let error = runtime.lua().load(snippet).exec().unwrap_err().to_string();
            assert!(error.contains("不许改 cloudime"), "{snippet} → {error}");
        }
    }

    /// 惰性扫描规则与加载一致：空目录 / 根部模板与平铺 `.lua` / 空文件夹 / 多个入口 / 已禁用都不算脚本。
    #[test]
    fn has_scripts_matches_load_rules_without_creating_lua() {
        let dir = script_dir("has-scripts");
        assert!(!has_scripts(&dir, &[]), "空目录没有脚本");

        std::fs::write(
            dir.join(crate::TEMPLATE_FILE),
            format!("{MANIFEST}cloudime.on('key', function() return {{}} end)\n"),
        )
        .unwrap();
        std::fs::write(dir.join("old.lua"), "x = 1\n").unwrap();
        assert!(!has_scripts(&dir, &[]), "根部模板与旧平铺脚本不加载");

        std::fs::create_dir_all(dir.join("empty")).unwrap();
        assert!(!has_scripts(&dir, &[]), "文件夹里没有入口");

        let multiple = dir.join("multiple");
        std::fs::create_dir_all(&multiple).unwrap();
        std::fs::write(multiple.join("a.lua"), "x = 1\n").unwrap();
        std::fs::write(multiple.join("b.lua"), "x = 2\n").unwrap();
        assert!(!has_scripts(&dir, &[]), "根部多个 .lua 不加载");

        write_script(
            &dir,
            "off.lua",
            "cloudime.on('key', function() return {} end)\n",
        );
        assert!(
            !has_scripts(&dir, &["OFF.LUA".to_owned()]),
            "禁用的文件夹跳过"
        );
        assert!(has_scripts(&dir, &[]), "有合法入口文件夹才算有脚本");
        assert!(
            !has_scripts_excluding(&dir, &[], &["OFF".to_owned()]),
            "排除的文件夹不算进主运行时"
        );
        assert!(has_scripts_excluding(&dir, &[], &["other".to_owned()]));
    }

    /// 探针只读清单：脚本清单之后的代码不能在探针里执行，且分类字段（trigger / priority / i_mode）正确。
    #[test]
    fn probe_scripts_reads_manifest_without_running_script_body() {
        let dir = script_dir("probe");
        let marker = dir.join("body-ran.txt");
        write_raw_script(
            &dir,
            "auto.lua",
            &format!(
                "cloudime.script{{ api = 2, trigger_condition = 'focus_app', apps = {{ 'notepad.exe' }}, \
                 priority = 7, timeout = 100, sync = true, handover = 'return', on_error = false }}\n\
                 local file = io.open([[{}]], 'w')\n\
                 if file then file:write('ran') file:close() end\n",
                marker.display()
            ),
        );
        write_raw_script(
            &dir,
            "manual.lua",
            "cloudime.script{ api = 2, trigger_condition = 'manual', timeout = 100, \
             sync = true, handover = 'return', on_error = false }\n",
        );

        let scripts = probe_scripts(&dir, &[]);
        assert_eq!(scripts.len(), 2);
        let auto = scripts
            .iter()
            .find(|entry| entry.info.id == "auto")
            .unwrap();
        assert_eq!(auto.info.trigger, TriggerCondition::FocusApp);
        assert_eq!(auto.info.priority, 7);
        assert!(auto.info.is_auto_trigger());
        assert!(!auto.info.i_mode);
        let manual = scripts
            .iter()
            .find(|entry| entry.info.id == "manual")
            .unwrap();
        assert_eq!(manual.info.trigger, TriggerCondition::Manual);
        assert!(!manual.info.is_auto_trigger());
        assert!(manual.info.i_mode);
        assert!(
            !marker.exists(),
            "探针在清单声明处就中止，不应执行清单之后的脚本体"
        );

        let loaded = Runtime::load_excluding(&dir, &[], &["auto".to_owned()]);
        assert_eq!(loaded.scripts().to_vec(), ["manual"]);
    }

    /// 一个脚本判无效时，撤掉的只是**它自己**登记的函数 —— 前一个脚本的不能跟着被撤。
    #[test]
    fn an_invalid_script_does_not_retract_the_previous_script() {
        let dir = script_dir("retract");
        write_script(
            &dir,
            "a-good.lua",
            "cloudime.on('key', function() return {} end)\n",
        );
        write_raw_script(
            &dir,
            "b-bad.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'a' }, timeout = 100, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('key', function() return {} end)\n\
             error('加载到一半就炸')\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert_eq!(runtime.scripts().to_vec(), ["a-good"]);
        // a-good 的处理函数还在（b-bad 自己那个被撤掉了）
        assert_eq!(
            runtime.dispatch("key", payload(&runtime, None), None).len(),
            1
        );
    }

    /// `http_get` 的响应时间限制不能超过清单里声明的最长等候时间（规则一：开销得声明清楚）。
    #[test]
    fn http_get_cannot_wait_longer_than_the_manifest_allows() {
        let dir = script_dir("http-too-long");
        write_raw_script(
            &dir,
            "greedy.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'a' }, timeout = 100, sync = false, handover = 'callback', on_error = false }\n\
             cloudime.on('startup', function()\n\
                 cloudime.http_get('http://127.0.0.1:1/', 5000, function() end)\n\
             end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        let payload = runtime.lua().create_table().unwrap();
        runtime.dispatch("startup", payload, None);
        // 请求没发出去（`http_get` 报错了），所以没有挂着的请求
        assert!(!runtime.has_pending_requests());
    }

    /// UI 层的 `text_changed` 事件先刷新脚本侧文本缓存，再进脚本处理函数。
    #[test]
    fn text_changed_events_update_the_runtime_cache() {
        let runtime = Runtime::none();
        let payload = runtime.lua().create_table().unwrap();
        payload.set("id", 7).unwrap();
        payload.set("action", "text_changed").unwrap();
        payload.set("control", "search").unwrap();
        payload.set("text", "hello").unwrap();
        runtime.dispatch("window", payload, None);
        assert_eq!(
            runtime
                .window_texts
                .borrow()
                .get(&(7, "search".to_owned()))
                .map(String::as_str),
            Some("hello")
        );
    }

    /// `cloudime.window.*`：脚本只产出请求（窗口在 UI 线程上建），句柄上的方法按调用顺序排队，
    /// `take_window_requests` 取一次就清；AppLayout 窗口按创建 / 布局 / 显示 / 辅助 / 关闭顺序排队。
    #[test]
    fn window_requests_are_queued_in_order_and_taken_once() {
        let dir = script_dir("window-api");
        let layout = dir.join("app.json");
        std::fs::write(
            &layout,
            r##"{
                "version": 2,
                "window": { "title": "面板", "size": [200, 80] },
                "page": { "layout": { "direction": "column" }, "children": [] }
            }"##,
        )
        .unwrap();
        let path = layout.to_string_lossy();
        write_script(
            &dir,
            "win.lua",
            &format!(
                "local win = cloudime.window.create{{ name = \"面板\", layout = [[{path}]], interactive = true }}\n\
                 win:show{{ x = 10, y = 20 }}\n\
                 local aux = cloudime.window.create_auxiliary{{ owner = win, modal = true, center = true, layout = [[{path}]] }}\n\
                 aux:show()\n\
                 aux:focus(true)\n\
                 win:hide()\n\
                 win:close()\n"
            ),
        );
        let runtime = Runtime::load(&dir, &[]);
        assert!(runtime.has_window_requests());
        let requests = runtime.take_window_requests();
        assert!(!runtime.has_window_requests(), "取了就清");
        assert_eq!(
            requests.len(),
            9,
            "建 / 布局 / 显示 / 建辅助 / 布局 / 显示 / 焦点 / 收起 / 关"
        );
        match &requests[0] {
            window::Request::Create(id, spec) => {
                assert_eq!(*id, 1);
                assert_eq!(spec.name, "面板");
                assert_eq!((spec.width, spec.height), (200.0, 80.0));
                assert!(spec.interactive);
            }
            other => panic!("第一条该是建独立窗口：{other:?}"),
        }
        match &requests[1] {
            window::Request::LoadLayout(id, spec) => {
                assert_eq!(*id, 1);
                assert_eq!(spec.path, PathBuf::from(&*path));
            }
            other => panic!("第二条该是加载布局：{other:?}"),
        }
        assert!(matches!(
            &requests[2],
            window::Request::Show(1, Some((10.0, 20.0)))
        ));
        match &requests[3] {
            window::Request::CreateAuxiliary(id, spec) => {
                assert_eq!(*id, 2);
                assert_eq!(spec.owner, 1, "owner 读的是句柄上的 id");
                assert!(spec.modal, "modal = true 要透传");
                assert!(spec.center, "center = true 要透传");
                assert_eq!((spec.width, spec.height), (Some(200.0), Some(80.0)));
            }
            other => panic!("第四条该是建辅助窗口：{other:?}"),
        }
        assert!(matches!(&requests[4], window::Request::LoadLayout(2, _)));
        assert!(matches!(&requests[5], window::Request::Show(2, None)));
        assert!(matches!(&requests[6], window::Request::Focus(2)));
        assert!(matches!(&requests[7], window::Request::Hide(1)));
        assert!(matches!(&requests[8], window::Request::Close(1)));
    }

    /// 装好宿主 API 之后再换窗口编号分配器也生效（worker 加载脚本后才装共享分配器）。
    /// `win:basket(name)`：同步方法经钩子转到 UI 线程，返回值 / 异常原样回到 Lua。
    #[test]
    fn basket_handle_methods_round_trip_through_the_hook() {
        let dir = script_dir("window-basket");
        write_script(
            &dir,
            "basket.lua",
            "local win = cloudime.window.create{ name = '篮子', width = 200, height = 120, interactive = true }\n\
             cloudime.on('startup', function()\n\
                 local basket = win:basket('drop')\n\
                 local files = basket:files()\n\
                 basket_files = #files\n\
                 basket_id = files[1].id\n\
                 basket_path = files[1].path\n\
                 basket_pick_up = basket:picked()\n\
                 basket:pick_up(files[1].id)\n\
                 basket_text = basket:read_file('text')\n\
                 basket_binary = basket:read_file('binary')\n\
                 local stream = basket:read_file('stream')\n\
                 basket_stream_read = stream:read(2)\n\
                 stream:write('XY')\n\
                 basket_stream_position = stream:position()\n\
                 basket_stream_bytes = stream:bytes()\n\
                 basket:save_file('text', 'changed')\n\
                 basket:save_file('binary', string.char(0, 255))\n\
                 basket:save_file('stream', stream)\n\
                 basket:clone_to_file(files[1].id, 'C:\\\\tmp\\\\copy.txt')\n\
                 basket:reload(files[1].id)\n\
                 local ok, message = pcall(function() basket:synchronize(files[1].id) end)\n\
                 basket_sync_ok = ok\n\
                 basket_sync_message = tostring(message)\n\
                 basket:discard(files[1].id, true)\n\
                 basket:clear(true)\n\
                 return {}\n\
             end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let recorded = seen.clone();
        runtime.set_basket_hook(Rc::new(move |request| {
            recorded.borrow_mut().push(request.clone());
            Ok(match &request.method {
                window::BasketMethod::Files => {
                    window::BasketResult::Files(vec![window::BasketFileInfo {
                        id: "file-1".to_owned(),
                        path: PathBuf::from(r"C:\tmp\a.txt"),
                        name: "a.txt".to_owned(),
                    }])
                }
                window::BasketMethod::Picked => {
                    window::BasketResult::Picked(Some("file-1".to_owned()))
                }
                window::BasketMethod::ReadFile {
                    mode: window::BasketIoMode::Text,
                } => window::BasketResult::Data(window::BasketData::Text("hello".to_owned())),
                window::BasketMethod::ReadFile {
                    mode: window::BasketIoMode::Binary,
                } => window::BasketResult::Data(window::BasketData::Binary(vec![0, 1, 255])),
                window::BasketMethod::ReadFile {
                    mode: window::BasketIoMode::Stream,
                } => window::BasketResult::Data(window::BasketData::Stream(b"hello".to_vec())),
                window::BasketMethod::Synchronize { .. } => {
                    return Err(r"文件未找到：C:\tmp\a.txt".to_owned());
                }
                _ => window::BasketResult::Unit,
            })
        }));
        let payload = runtime.lua().create_table().unwrap();
        runtime.dispatch("startup", payload, None);

        let globals = runtime.lua().globals();
        assert_eq!(globals.get::<i64>("basket_files").unwrap(), 1);
        assert_eq!(globals.get::<String>("basket_id").unwrap(), "file-1");
        assert_eq!(
            globals.get::<String>("basket_path").unwrap(),
            r"C:\tmp\a.txt"
        );
        assert_eq!(globals.get::<String>("basket_pick_up").unwrap(), "file-1");
        assert_eq!(globals.get::<String>("basket_text").unwrap(), "hello");
        assert_eq!(
            globals
                .get::<mlua::LuaString>("basket_binary")
                .unwrap()
                .as_bytes()
                .as_ref(),
            &[0u8, 1, 255]
        );
        assert_eq!(globals.get::<String>("basket_stream_read").unwrap(), "he");
        assert_eq!(globals.get::<i64>("basket_stream_position").unwrap(), 4);
        assert_eq!(
            globals.get::<String>("basket_stream_bytes").unwrap(),
            "heXYo"
        );
        assert!(!globals.get::<bool>("basket_sync_ok").unwrap());
        assert!(
            globals
                .get::<String>("basket_sync_message")
                .unwrap()
                .contains("文件未找到")
        );

        let methods: Vec<String> = seen
            .borrow()
            .iter()
            .map(|request| match &request.method {
                window::BasketMethod::Files => "files".to_owned(),
                window::BasketMethod::Picked => "picked".to_owned(),
                window::BasketMethod::Discard { .. } => "discard".to_owned(),
                window::BasketMethod::Reload { .. } => "reload".to_owned(),
                window::BasketMethod::Clear { .. } => "clear".to_owned(),
                window::BasketMethod::CloneToFile { .. } => "clone_to_file".to_owned(),
                window::BasketMethod::PickUp { .. } => "pick_up".to_owned(),
                window::BasketMethod::ReadFile { mode } => {
                    format!("read_file:{}", mode.as_str())
                }
                window::BasketMethod::SaveFile { mode, .. } => {
                    format!("save_file:{}", mode.as_str())
                }
                window::BasketMethod::Synchronize { .. } => "synchronize".to_owned(),
            })
            .collect();
        assert_eq!(
            methods,
            [
                "files",
                "picked",
                "pick_up",
                "read_file:text",
                "read_file:binary",
                "read_file:stream",
                "save_file:text",
                "save_file:binary",
                "save_file:stream",
                "clone_to_file",
                "reload",
                "synchronize",
                "discard",
                "clear",
            ]
        );
    }

    #[test]
    fn window_ids_use_the_replaced_allocator() {
        let dir = script_dir("window-ids-allocator");
        write_script(
            &dir,
            "win.lua",
            "cloudime.on('key', function()\n\
                 local win = cloudime.window.create{ name = '面板', width = 120, height = 60 }\n\
                 cloudime.window.create_auxiliary{ owner = win, width = 80, height = 40 }\n\
                 return {}\n\
             end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        let next = Rc::new(Cell::new(0x4000_0000u32));
        runtime.set_window_id_allocator({
            let next = next.clone();
            move || {
                let id = next.get();
                next.set(id + 1);
                id
            }
        });
        runtime.dispatch("key", payload(&runtime, None), None);
        let requests = runtime.take_window_requests();
        assert!(matches!(
            &requests[0],
            window::Request::Create(0x4000_0000, _)
        ));
        assert!(matches!(
            &requests[1],
            window::Request::CreateAuxiliary(0x4000_0001, _)
        ));
    }

    /// 辅助窗口也能直接挂 AppLayout 文件。
    #[test]
    fn an_auxiliary_window_can_load_an_app_layout() {
        let dir = script_dir("aux-app-layout");
        let layout = dir.join("panel.json");
        std::fs::write(
            &layout,
            r##"{
                "version": 2,
                "window": {
                    "title": "附注",
                    "size": [180, 90],
                    "title_bar": false,
                    "show_close": false,
                    "show_maximize": false,
                    "show_minimize": false,
                    "allow_resize": false
                },
                "page": {
                    "layout": { "direction": "column" },
                    "children": [ { "type": "label", "text": "{{text}}" } ]
                }
            }"##,
        )
        .unwrap();
        let path = layout.to_string_lossy();
        write_script(
            &dir,
            "panel.lua",
            &format!(
                "local win = cloudime.window.create{{ name = \"宿主\", width = 200, height = 100 }}\n\
                 local aux = cloudime.window.create_auxiliary{{ owner = win, layout = [[{path}]], data = {{ text = \"附注\" }} }}\n\
                 aux:show()\n"
            ),
        );
        let runtime = Runtime::load(&dir, &[]);
        let requests = runtime.take_window_requests();
        assert_eq!(requests.len(), 4, "建宿主 / 建辅助 / 布局 / 显示");
        match &requests[1] {
            window::Request::CreateAuxiliary(id, spec) => {
                assert_eq!(*id, 2);
                assert_eq!(spec.owner, 1);
                assert_eq!((spec.width, spec.height), (Some(180.0), Some(90.0)));
            }
            other => panic!("第二条该是建辅助窗口：{other:?}"),
        }
        match &requests[2] {
            window::Request::LoadLayout(2, layout) => {
                assert_eq!(layout.path, PathBuf::from(&*path));
                assert_eq!(layout.data["text"], "附注");
            }
            other => panic!("第三条该是加载辅助窗口布局：{other:?}"),
        }
        assert!(matches!(&requests[3], window::Request::Show(2, None)));
    }

    /// `cloudime.window.message_dialog`：建实例、改属性，再同步调用 UI 钩子并返回结果。
    #[test]
    fn message_dialog_calls_the_hook_and_returns_its_value() {
        use std::cell::RefCell;
        use std::rc::Rc;

        let dir = script_dir("message-dialog-hook");
        let runtime = Runtime::load(&dir, &[]);
        let seen = Rc::new(RefCell::new(None));
        runtime.set_message_dialog_hook(Rc::new({
            let seen = seen.clone();
            move |request| {
                *seen.borrow_mut() = Some(request.clone());
                1
            }
        }));
        let value: u8 = runtime
            .lua()
            .load(
                r##"
                local dialog = cloudime.window.message_dialog{
                    owner = 3,
                    title = "标题",
                    text = "第一行\n第二行",
                    icon = "info",
                    buttons = { "是", "否", "取消" },
                }
                dialog.text_color = "#123456"
                dialog.text_size = 15
                return dialog:show()
                "##,
            )
            .eval()
            .expect("消息对话框调用");
        assert_eq!(value, 1);
        let request = seen.borrow().clone().expect("钩子收到请求");
        assert_eq!(request.owner, 3);
        assert_eq!(request.title, "标题");
        assert_eq!(request.text, "第一行\n第二行");
        assert_eq!(request.icon, "info");
        assert_eq!(request.buttons, ["是", "否", "取消"]);
        assert_eq!(
            request.style.text_color,
            Some(cloud_ui_render::Color::rgb(0x12, 0x34, 0x56))
        );
        assert_eq!(request.style.text_size, Some(15.0));
    }

    /// `cloudime.window.text_input_dialog`：建实例、改属性，再同步调用 UI 钩子并返回字符串。
    #[test]
    fn text_input_dialog_calls_the_hook_and_returns_its_value() {
        use std::cell::RefCell;
        use std::rc::Rc;

        let dir = script_dir("text-input-dialog-hook");
        let runtime = Runtime::load(&dir, &[]);
        let seen = Rc::new(RefCell::new(None));
        runtime.set_text_input_dialog_hook(Rc::new({
            let seen = seen.clone();
            move |request| {
                *seen.borrow_mut() = Some(request.clone());
                "改过的文本".to_owned()
            }
        }));
        let value: String = runtime
            .lua()
            .load(
                r##"
                local dialog = cloudime.window.text_input_dialog{
                    owner = 3,
                    title = "改名",
                    text = "输入新名字：",
                    allow_multiline = true,
                    default_text = "旧名字",
                }
                dialog.button_background = "#112233"
                return dialog:show()
                "##,
            )
            .eval()
            .expect("文本输入对话框调用");
        assert_eq!(value, "改过的文本");
        let request = seen.borrow().clone().expect("钩子收到请求");
        assert_eq!(request.owner, 3);
        assert_eq!(request.title, "改名");
        assert_eq!(request.text, "输入新名字：");
        assert!(request.allow_multiline);
        assert_eq!(request.default_text, "旧名字");
        assert_eq!(
            request.style.button_background,
            Some(cloud_ui_render::Color::rgb(0x11, 0x22, 0x33))
        );
    }

    /// 对话框属性只在 `show` 之前有效：之后赋值报 Lua 错误，`show` 也不能重来。
    #[test]
    fn dialog_properties_are_locked_after_show() {
        use std::rc::Rc;

        let dir = script_dir("dialog-properties-locked");
        let runtime = Runtime::load(&dir, &[]);
        runtime.set_message_dialog_hook(Rc::new(|_| 0));

        let error = runtime
            .lua()
            .load(
                r##"
                local dialog = cloudime.window.message_dialog{
                    owner = 3,
                    buttons = { "好" },
                }
                dialog:show()
                dialog.text_color = "#FFFFFF"
                "##,
            )
            .exec()
            .expect_err("show 之后改属性应该报错");
        assert!(
            error.to_string().contains("已经 show 过"),
            "错误信息：{error}"
        );

        let error = runtime
            .lua()
            .load(
                r#"
                local dialog = cloudime.window.message_dialog{
                    owner = 3,
                    buttons = { "好" },
                }
                dialog:show()
                dialog:show()
                "#,
            )
            .exec()
            .expect_err("重复 show 应该报错");
        assert!(
            error.to_string().contains("不能再 show"),
            "错误信息：{error}"
        );
    }

    /// `win:load_layout(path)`：运行中换 AppLayout，句柄尺寸跟着文件更新。
    #[test]
    fn load_layout_replaces_the_window_content() {
        let dir = script_dir("window-load-layout");
        let layout = dir.join("ui.json");
        std::fs::write(
            &layout,
            r##"{
                "version": 2,
                "window": { "title": "布局", "size": [180, 70] },
                "page": { "layout": { "direction": "column" }, "children": [] }
            }"##,
        )
        .unwrap();
        let path = layout.to_string_lossy();
        write_script(
            &dir,
            "load.lua",
            &format!(
                "local win = cloudime.window.create{{ name = \"布局\", width = 100, height = 50 }}\n\
                 win:load_layout([[{path}]])\n\
                 after_width = win.width\n\
                 after_height = win.height\n"
            ),
        );
        let runtime = Runtime::load(&dir, &[]);
        let requests = runtime.take_window_requests();
        assert_eq!(requests.len(), 2, "建 / 加载布局");
        match &requests[0] {
            window::Request::Create(id, spec) => {
                assert_eq!(*id, 1);
                assert_eq!((spec.width, spec.height), (100.0, 50.0));
            }
            other => panic!("第一条该是建独立窗口：{other:?}"),
        }
        match &requests[1] {
            window::Request::LoadLayout(id, spec) => {
                assert_eq!(*id, 1);
                assert_eq!(spec.path, PathBuf::from(&*path));
            }
            other => panic!("第二条该是加载布局：{other:?}"),
        }
        let globals = runtime.lua().globals();
        assert_eq!(globals.get::<f32>("after_width").unwrap(), 180.0);
        assert_eq!(globals.get::<f32>("after_height").unwrap(), 70.0);
    }

    /// `create{ layout = path }`：AppLayout 布局直接成为初始布局，尺寸取布局文件。
    #[test]
    fn a_window_can_be_created_from_a_json_layout() {
        let dir = script_dir("window-layout");
        let layout = dir.join("ui.json");
        std::fs::write(
            &layout,
            r##"{
                "version": 2,
                "window": { "title": "布局", "size": [260, 90] },
                "page": {
                    "layout": { "direction": "column" },
                    "children": [ { "type": "label", "text": "内容" } ]
                }
            }"##,
        )
        .unwrap();
        let path = layout.to_string_lossy();
        write_script(
            &dir,
            "layout.lua",
            &format!(
                "local win = cloudime.window.create{{ name = \"布局\", layout = [[{path}]] }}\n\
                 win:show{{ x = 1, y = 2 }}\n"
            ),
        );
        let runtime = Runtime::load(&dir, &[]);
        let requests = runtime.take_window_requests();
        assert_eq!(requests.len(), 3, "建 / 布局 / 显示");
        match &requests[0] {
            window::Request::Create(id, spec) => {
                assert_eq!(*id, 1);
                assert_eq!((spec.width, spec.height), (260.0, 90.0));
            }
            other => panic!("第一条该是建独立窗口：{other:?}"),
        }
        match &requests[1] {
            window::Request::LoadLayout(id, spec) => {
                assert_eq!(*id, 1);
                assert_eq!(spec.path, PathBuf::from(&*path));
            }
            other => panic!("第二条该是加载布局：{other:?}"),
        }
        assert!(matches!(
            &requests[2],
            window::Request::Show(1, Some((1.0, 2.0)))
        ));
    }

    /// `create{ layout = path, width = …, height = … }`：显式尺寸覆盖布局文件里的默认 `window.size`。
    #[test]
    fn explicit_window_size_overrides_layout_default() {
        let dir = script_dir("window-layout-size");
        let layout = dir.join("ui.json");
        std::fs::write(
            &layout,
            r##"{
                "version": 2,
                "window": { "title": "布局", "size": [260, 90] },
                "page": {
                    "layout": { "direction": "column" },
                    "children": [ { "type": "label", "text": "内容" } ]
                }
            }"##,
        )
        .unwrap();
        let path = layout.to_string_lossy();
        write_script(
            &dir,
            "layout-size.lua",
            &format!(
                "local win = cloudime.window.create{{\n\
                     name = \"布局\", layout = [[{path}]], width = 720, height = 480,\n\
                 }}\n\
                 got_width = win.width\n\
                 got_height = win.height\n"
            ),
        );
        let runtime = Runtime::load(&dir, &[]);
        let requests = runtime.take_window_requests();
        match &requests[0] {
            window::Request::Create(_, spec) => {
                assert_eq!((spec.width, spec.height), (720.0, 480.0));
            }
            other => panic!("第一条该是建独立窗口：{other:?}"),
        }
        let globals = runtime.lua().globals();
        assert_eq!(globals.get::<f32>("got_width").unwrap(), 720.0);
        assert_eq!(globals.get::<f32>("got_height").unwrap(), 480.0);
    }

    /// AppLayout 窗口：`create` 只送布局路径 + 数据，解析与 `{{...}}` 绑定在宿主线程。
    #[test]
    fn an_app_layout_window_sends_layout_and_data_to_the_host() {
        let dir = script_dir("window-app-layout");
        let layout = dir.join("app.json");
        std::fs::write(
            &layout,
            r##"{
                "version": 2,
                "window": {
                    "title": "应用布局",
                    "size": [320, 200],
                    "title_bar": true,
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": true
                },
                "page": {
                    "layout": { "direction": "column", "gap": 8, "padding": 12 },
                    "children": [
                        { "type": "label", "text": "{{name}}" },
                        { "type": "text_edit", "name": "title", "text": "{{title}}" }
                    ]
                }
            }"##,
        )
        .unwrap();
        let path = layout.to_string_lossy();
        write_script(
            &dir,
            "app.lua",
            &format!(
                "local win = cloudime.window.create{{\n\
                     name = \"脚本名\", layout = [[{path}]],\n\
                     data = {{ name = \"甲\", title = \"标题\" }},\n\
                 }}\n\
                 win:set_data{{ name = \"乙\", title = \"新标题\" }}\n\
                 win:show{{ x = 1, y = 2 }}\n\
                 win:set_scroll(\"rows\", 24)\n\
                 win:set_list_items(\"rows\", {{ \"一\", \"二\" }})\n\
                 win:set_text(\"title\", \"脚本写入\")\n\
                 got_text = win:get_text(\"title\")\n\
                 after_width = win.width\n\
                 after_height = win.height\n"
            ),
        );
        let runtime = Runtime::load(&dir, &[]);
        let requests = runtime.take_window_requests();
        assert_eq!(
            requests.len(),
            7,
            "建 / 布局 / 数据 / 显示 / 滚动 / 列表 / 文本"
        );
        match &requests[0] {
            window::Request::Create(id, spec) => {
                assert_eq!(*id, 1);
                assert_eq!((spec.width, spec.height), (320.0, 200.0));
                assert_eq!(spec.name, "脚本名");
            }
            other => panic!("第一条该是建独立窗口：{other:?}"),
        }
        match &requests[1] {
            window::Request::LoadLayout(id, layout) => {
                assert_eq!(*id, 1);
                assert_eq!(layout.path, PathBuf::from(&*path));
                assert_eq!(layout.data["name"], "甲");
            }
            other => panic!("第二条该是加载 AppLayout：{other:?}"),
        }
        match &requests[2] {
            window::Request::SetData(id, data) => {
                assert_eq!(*id, 1);
                assert_eq!(data["name"], "乙");
                assert_eq!(data["title"], "新标题");
            }
            other => panic!("第三条该是换数据：{other:?}"),
        }
        assert!(matches!(
            &requests[3],
            window::Request::Show(1, Some((1.0, 2.0)))
        ));
        match &requests[4] {
            window::Request::SetScroll { id, name, offset } => {
                assert_eq!(*id, 1);
                assert_eq!(name, "rows");
                assert_eq!(*offset, 24.0);
            }
            other => panic!("第五条该是滚动：{other:?}"),
        }
        match &requests[5] {
            window::Request::SetListItems { id, name, items } => {
                assert_eq!(*id, 1);
                assert_eq!(name, "rows");
                assert_eq!(items, &["一".to_owned(), "二".to_owned()]);
            }
            other => panic!("第六条该是换列表：{other:?}"),
        }
        match &requests[6] {
            window::Request::SetText { id, name, text } => {
                assert_eq!(*id, 1);
                assert_eq!(name, "title");
                assert_eq!(text, "脚本写入");
            }
            other => panic!("第七条该是设文本：{other:?}"),
        }
        let globals = runtime.lua().globals();
        assert_eq!(globals.get::<String>("got_text").unwrap(), "脚本写入");
        assert_eq!(globals.get::<f32>("after_width").unwrap(), 320.0);
        assert_eq!(globals.get::<f32>("after_height").unwrap(), 200.0);
    }

    /// 旧 v1 布局在 `load_layout` 时明确报错：这个脚本判无效，别的照常。
    #[test]
    fn a_legacy_layout_invalidates_only_that_script() {
        let dir = script_dir("window-broken");
        let legacy = dir.join("old.json");
        std::fs::write(&legacy, r#"{ "width": 10, "height": 10, "controls": [] }"#).unwrap();
        let path = legacy.to_string_lossy();
        write_script(
            &dir,
            "broken.lua",
            &format!(
                "local win = cloudime.window.create{{}}\n\
                 win:load_layout([[{path}]])\n"
            ),
        );
        write_script(&dir, "fine.lua", "loaded = 1\n");
        let runtime = Runtime::load(&dir, &[]);
        assert_eq!(runtime.scripts().to_vec(), ["fine"]);
    }

    /// `time_range`：同一天 / 跨夜两套时间段，左闭右开；窗口开始那天跨夜算昨天。
    #[test]
    fn time_ranges_cover_same_day_and_overnight() {
        let day = TimeRange {
            from: 8 * 60,
            to: 18 * 60,
        };
        assert!(day.contains(8 * 60));
        assert!(day.contains(17 * 60 + 59));
        assert!(!day.contains(18 * 60), "右端开");
        assert!(!day.contains(7 * 60 + 59));

        let night = TimeRange {
            from: 20 * 60,
            to: 6 * 60,
        };
        assert!(night.contains(20 * 60));
        assert!(night.contains(23 * 60 + 59));
        assert!(night.contains(0));
        assert!(night.contains(5 * 60 + 59));
        assert!(!night.contains(6 * 60), "右端开");
        assert!(!night.contains(19 * 60 + 59));

        let date = jiff::civil::date(2026, 10, 17);
        assert_eq!(night.window_start(date, 21 * 60), Some((2026, 10, 17)));
        assert_eq!(
            night.window_start(date, 3 * 60),
            Some((2026, 10, 16)),
            "凌晨算昨晚开的窗口"
        );
        assert_eq!(night.window_start(date, 12 * 60), None);
    }

    /// `candidate_context`：候选窗出现时，拼音串（忽略分隔符 / 大小写）相等才派。
    #[test]
    fn candidate_context_needs_the_declared_pinyin() {
        let dir = script_dir("candidate-pinyin");
        write_raw_script(
            &dir,
            "pinyin.lua",
            "cloudime.script{ api = 2, trigger_condition = 'candidate_context', candidate_pinyin = 'Ni Hao', \
             budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('candidates', function() return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        let with_pinyin = |text: &str| {
            let payload = runtime.lua().create_table().unwrap();
            payload.set("pinyin", text).unwrap();
            payload
        };
        assert_eq!(
            runtime
                .dispatch("candidates", with_pinyin("ni'hao"), None)
                .len(),
            1
        );
        assert_eq!(
            runtime
                .dispatch("candidates", with_pinyin("NIHAO"), None)
                .len(),
            1
        );
        assert_eq!(
            runtime
                .dispatch("candidates", with_pinyin("nihaoa"), None)
                .len(),
            0
        );
        let empty = runtime.lua().create_table().unwrap();
        assert_eq!(runtime.dispatch("candidates", empty, None).len(), 0);
    }

    /// `focus_app`：光标切进清单里的程序才派 `focus`；别的程序不派。
    #[test]
    fn focus_app_matches_the_declared_programs() {
        let dir = script_dir("focus-app");
        write_raw_script(
            &dir,
            "focus.lua",
            "cloudime.script{ api = 2, trigger_condition = 'focus_app', apps = { 'NotePad.EXE' }, \
             budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('focus', function(event) return { notice = event.app } end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        let payload = runtime.lua().create_table().unwrap();
        payload.set("app", "notepad.exe").unwrap();
        let responses = runtime.dispatch("focus", payload, Some("notepad.exe"));
        assert_eq!(responses.len(), 1);
        assert_eq!(responses[0].get::<String>("notice").unwrap(), "notepad.exe");
        let payload = runtime.lua().create_table().unwrap();
        payload.set("app", "other.exe").unwrap();
        assert_eq!(
            runtime.dispatch("focus", payload, Some("other.exe")).len(),
            0
        );
    }

    /// `show_in_i_mode` 只对手动触发脚本生效：`manual` 恒进 i 模式；
    /// 带修饰键的组合键脚本看字段；单键 / 时间 / 候选 / 焦点这类自动脚本一律不进。
    #[test]
    fn show_in_i_mode_only_applies_to_manual_trigger_scripts() {
        let dir = script_dir("show-in-i-mode");
        let base = "cloudime.script{ api = 2, name = '脚本', timeout = 100, sync = true, handover = 'return', on_error = false, ";
        write_raw_script(
            &dir,
            "combo.lua",
            &format!(
                "{base}trigger_condition = 'combination_key', combination_modifiers = 'ctrl+alt', keys = {{ 'y' }}, show_in_i_mode = true }}\n\
                 cloudime.on('key', function() return {{}} end)\n"
            ),
        );
        write_raw_script(
            &dir,
            "combo-off.lua",
            &format!(
                "{base}trigger_condition = 'combination_key', combination_modifiers = 'ctrl+alt', keys = {{ 'y' }} }}\n\
                 cloudime.on('key', function() return {{}} end)\n"
            ),
        );
        write_raw_script(
            &dir,
            "auto.lua",
            &format!(
                "{base}trigger_condition = 'combination_key', combination_modifiers = 'none', keys = {{ 'enter' }}, show_in_i_mode = true }}\n\
                 cloudime.on('key', function() return {{}} end)\n"
            ),
        );
        write_raw_script(
            &dir,
            "manual.lua",
            &format!(
                "{base}trigger_condition = 'manual' }}\n\
                 cloudime.on('manual', function() return {{}} end)\n"
            ),
        );
        let runtime = Runtime::load(&dir, &[]);
        let i_mode = |id: &str| {
            runtime
                .script_infos()
                .iter()
                .find(|info| info.id == id)
                .unwrap_or_else(|| panic!("{id} 没加载"))
                .i_mode
        };
        assert!(i_mode("combo"), "组合键脚本写了 show_in_i_mode 要进 i 模式");
        assert!(!i_mode("combo-off"), "缺省 false");
        assert!(!i_mode("auto"), "自动触发脚本即使写了也不进");
        assert!(i_mode("manual"), "manual 脚本本来就进 i 模式");
    }

    /// `manual`（i 模式预留）：不自动派发任何事件，但 `startup` 照旧。
    #[test]
    fn a_manual_trigger_never_fires_on_its_own() {
        let dir = script_dir("manual");
        write_raw_script(
            &dir,
            "manual.lua",
            "cloudime.script{ api = 2, trigger_condition = 'manual', budget = 1000000, timeout = 10000, \
             sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('key', function() return {} end)\n\
             cloudime.on('startup', function() return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert_eq!(
            runtime
                .dispatch("key", payload(&runtime, Some(0x41)), None)
                .len(),
            0
        );
        assert_eq!(
            runtime
                .dispatch("startup", payload(&runtime, None), None)
                .len(),
            1
        );
        assert!(!runtime.time_due());
    }

    /// 组合键的修饰键要**精确**对上：声明 `ctrl` 的脚本收不到 `ctrl+shift` 那一拍。
    #[test]
    fn a_combination_requires_the_exact_modifiers() {
        let dir = script_dir("combo-mask");
        write_raw_script(
            &dir,
            "ctrl-a.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl', keys = { 'a' }, \
             budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('key', function() return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        let press = |ctrl: bool, shift: bool| {
            let payload = runtime.lua().create_table().unwrap();
            payload.set("vk", 0x41).unwrap();
            payload.set("ctrl", ctrl).unwrap();
            payload.set("shift", shift).unwrap();
            payload
        };
        assert_eq!(runtime.dispatch("key", press(true, false), None).len(), 1);
        assert_eq!(
            runtime.dispatch("key", press(true, true), None).len(),
            0,
            "多按一个 Shift 就是另一套"
        );
        assert_eq!(runtime.dispatch("key", press(false, false), None).len(), 0);
        assert_eq!(
            runtime.combination_key_masks(),
            1u16 << 0b0001,
            "ctrl 那一套要告诉 DLL"
        );
    }

    /// 四个修饰键（含 Win）的任意非空组合都认：顺序、大小写随意；`win+ctrl` / `win+alt` /
    /// `win+ctrl+alt` / `win+ctrl+shift` / `win+ctrl+alt+shift` 等都有效，派发仍精确匹配。
    #[test]
    fn every_modifier_combination_including_win_is_accepted() {
        for (text, mask) in [
            ("ctrl", 0b0001u8),
            ("alt", 0b0010),
            ("ctrl+alt", 0b0011),
            ("shift", 0b0100),
            ("ctrl+shift", 0b0101),
            ("alt+shift", 0b0110),
            ("ctrl+alt+shift", 0b0111),
            ("win", 0b1000),
            ("win+ctrl", 0b1001),
            ("win+alt", 0b1010),
            ("alt+WIN+ctrl", 0b1011),
            ("win+shift", 0b1100),
            ("win+ctrl+shift", 0b1101),
            ("win+alt+shift", 0b1110),
            ("SHIFT+win+alt+ctrl", 0b1111),
        ] {
            let dir = script_dir(&format!("combo-modifiers-{mask:04b}"));
            write_raw_script(
                &dir,
                "combo.lua",
                &format!(
                    "cloudime.script{{ api = 2, trigger_condition = 'combination_key', combination_modifiers = '{text}', keys = {{ 'a' }}, \
                     budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }}\n\
                     cloudime.on('key', function() return {{}} end)\n"
                ),
            );
            let runtime = Runtime::load(&dir, &[]);
            assert_eq!(runtime.scripts().len(), 1, "{text} 应有效");
            assert_eq!(
                runtime.combination_key_masks(),
                1u16 << mask,
                "{text} 的修饰键位图"
            );
            assert_eq!(
                runtime.combination_hotkeys(),
                vec![(mask, 0x41)],
                "{text} 的 TSF 组合热键"
            );
            let press = |ctrl: bool, alt: bool, shift: bool, win: bool| {
                let payload = runtime.lua().create_table().unwrap();
                payload.set("vk", 0x41).unwrap();
                payload.set("ctrl", ctrl).unwrap();
                payload.set("alt", alt).unwrap();
                payload.set("shift", shift).unwrap();
                payload.set("win", win).unwrap();
                payload
            };
            let matching = press(
                mask & 0b0001 != 0,
                mask & 0b0010 != 0,
                mask & 0b0100 != 0,
                mask & 0b1000 != 0,
            );
            assert_eq!(runtime.dispatch("key", matching, None).len(), 1, "{text}");
            let wrong = press(
                mask & 0b0001 == 0,
                mask & 0b0010 != 0,
                mask & 0b0100 != 0,
                mask & 0b1000 != 0,
            );
            assert_eq!(
                runtime.dispatch("key", wrong, None).len(),
                0,
                "{text} 多 / 少一个修饰键不算"
            );
        }

        // 系统级热键也接受带 Win 的组合
        let dir = script_dir("combo-modifiers-win-system");
        write_raw_script(
            &dir,
            "system.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'win+ctrl+alt', keys = { 'j' }, \
             system_hotkey = true, budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('key', function() return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert_eq!(runtime.system_hotkeys(), vec![(0b1011, 0x4A)]);

        // 未知修饰键 / 重复 / 空串仍判无效
        for bad in ["ctrl+meta", "ctrl+ctrl", "none+ctrl", ""] {
            let dir = script_dir("combo-modifiers-invalid");
            write_raw_script(
                &dir,
                "bad.lua",
                &format!(
                    "cloudime.script{{ api = 2, trigger_condition = 'combination_key', combination_modifiers = '{bad}', keys = {{ 'a' }}, \
                     budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }}\n\
                     cloudime.on('key', function() return {{}} end)\n"
                ),
            );
            let runtime = Runtime::load(&dir, &[]);
            assert!(runtime.scripts().is_empty(), "{bad:?} 应判无效");
        }
    }

    /// 新触发条件的必填项：缺了 / 旧 API 版本 / 旧的触发名，一律判无效。
    #[test]
    fn the_new_triggers_require_their_fields() {
        for source in [
            "cloudime.script{ api = 2, trigger_condition = 'time_range', timeout = 100, sync = true, handover = 'return', on_error = false }\n",
            "cloudime.script{ api = 2, trigger_condition = 'candidate_context', timeout = 100, sync = true, handover = 'return', on_error = false }\n",
            "cloudime.script{ api = 2, trigger_condition = 'focus_app', timeout = 100, sync = true, handover = 'return', on_error = false }\n",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', timeout = 100, sync = true, handover = 'return', on_error = false }\n",
            "cloudime.script{ api = 2, trigger_condition = 'sys_time', trigger_time = '08:00', timeout = 100, sync = true, handover = 'return', on_error = false }\n",
            "cloudime.script{ api = 1, trigger_condition = 'manual', timeout = 100, sync = true, handover = 'return', on_error = false }\n",
        ] {
            let dir = script_dir("trigger-required");
            write_raw_script(&dir, "bad.lua", source);
            let runtime = Runtime::load(&dir, &[]);
            assert!(runtime.scripts().is_empty(), "应判无效：{source}");
        }
    }

    /// 输入法自己占用的组合键（含预留给 v/u/i 模式的 `Ctrl+Alt+V/U/I`）：函数判得出来，
    /// 清单里声明它的脚本判无效；换成没占用的组合就有效。
    #[test]
    fn the_imes_own_combos_cannot_be_bound_by_scripts() {
        for (mask, vk) in [
            (0b0001, 0x0D), // Ctrl+Enter
            (0b0001, 0xC0), // Ctrl+`
            (0b0001, 0xBF), // Ctrl+/（以词定字模式）
            (0b0001, 0x31), // Ctrl+1
            (0b0001, 0x61), // Ctrl+小键盘 1
            (0b0100, 0xC0), // Shift+`
            (0b0011, 0x20), // Ctrl+Alt+Space
            (0b0011, 0xBC), // Ctrl+Alt+,
            (0b0011, 0x56), // Ctrl+Alt+V
            (0b0011, 0x55), // Ctrl+Alt+U
            (0b0011, 0x49), // Ctrl+Alt+I
            (0b0111, 0x56), // Ctrl+Alt+Shift+V 也保留
        ] {
            assert!(is_reserved_combination(mask, vk), "{mask:#06b}/{vk:#x}");
        }
        for (mask, vk) in [
            (0b0000, 0x0D), // 光 Enter
            (0b0011, 0x57), // Ctrl+Alt+W 可以用
            (0b0101, 0x56), // Ctrl+Shift+V 可以用
            (0b0010, 0x56), // Alt+V
            (0b0001, 0x56), // Ctrl+V
        ] {
            assert!(!is_reserved_combination(mask, vk), "{mask:#06b}/{vk:#x}");
        }

        // 清单里写 Ctrl+Alt+V → 判无效
        let dir = script_dir("reserved-combo");
        write_raw_script(
            &dir,
            "bad.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl+alt', keys = { 'v' }, \
             budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('key', function() return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert!(runtime.scripts().is_empty(), "Ctrl+Alt+V 预留给 v 模式");

        // 换成 Ctrl+Alt+W 就有效
        let dir = script_dir("reserved-combo-ok");
        write_raw_script(
            &dir,
            "good.lua",
            "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl+alt', keys = { 'w' }, \
             budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
             cloudime.on('key', function() return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert_eq!(runtime.scripts().to_vec(), ["good"]);
    }

    /// `cloudime.every`：加载期登记，到点后由工人循环调；回调按登记它的清单执行。
    #[test]
    fn periodic_callbacks_fire_after_their_interval() {
        let dir = script_dir("every");
        write_raw_script(
            &dir,
            "every.lua",
            "cloudime.script{ api = 2, trigger_condition = 'manual', budget = 1000000, timeout = 10000, \
             sync = true, handover = 'return', on_error = false }\n\
             TICKS = 0\n\
             cloudime.every(10, function() TICKS = TICKS + 1 return {} end)\n",
        );
        let runtime = Runtime::load(&dir, &[]);
        assert!(!runtime.timers_due(), "刚登记还不到点");
        std::thread::sleep(Duration::from_millis(20));
        assert!(runtime.timers_due());
        assert_eq!(runtime.run_due_timers().len(), 1);
        assert_eq!(
            runtime.lua().globals().get::<i64>("TICKS").unwrap(),
            1,
            "回调应被调用一次"
        );
        assert!(!runtime.timers_due(), "跑完要排到下一个间隔");
    }
}
