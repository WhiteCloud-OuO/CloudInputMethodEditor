//! TSF 文本存储：让微软拼音等 TSF 输入法拿到自绘编辑框的光标矩形。
//!
//! 自绘编辑框本身不是真正的文本控件，TSF 输入法只看得到 [`ITextStoreACP`](windows::Win32::UI::TextServices::ITextStoreACP)。
//! 这里维护一份「应用程序 ↔ 文本存储」的镜像：
//!
//! - 每帧由持有焦点的自绘编辑框调 [`sync`] 把文本 / 选区写进镜像；
//! - 输入法通过文本存储读写时改镜像，并推 [`StoreEvent`] 给窗口层，再由窗口层写回编辑框；
//! - [`set_caret_rect`] 记录自绘光标的屏幕矩形，文本存储的 `GetTextExt` 直接返回它，
//!   候选窗因此能贴在插入点下方。

#![allow(dead_code)]

pub(crate) mod text_store;
pub(crate) mod tsf;

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::RECT;
use windows::Win32::UI::TextServices::TS_TEXTCHANGE;

/// 文本存储侧收到的修改；偏移都是 UTF-8 字节偏移（转发给编辑核心用）。
pub(crate) enum StoreEvent {
    /// 文本被整段 / 区间改写。
    Edited {
        name: Option<String>,
        text: String,
        anchor: usize,
        caret: usize,
    },
    /// 只移动了选区。
    Selection {
        name: Option<String>,
        anchor: usize,
        caret: usize,
    },
}

/// 应用与文本存储之间的镜像；`anchor` / `caret` 是 UTF-8 字节偏移。
#[derive(Debug, Default)]
struct Mirror {
    name: Option<String>,
    text: String,
    anchor: usize,
    caret: usize,
    /// 输入法改过、应用还没消费；此时不拿旧的编辑框内容覆盖存储。
    pending: bool,
}

/// 窗口内容坐标（逻辑点）→ 屏幕像素的换算参数。
#[derive(Clone, Copy)]
struct Transform {
    scale: f32,
    margin: i32,
    origin_x: i32,
    origin_y: i32,
}

/// 按显示文本 byte 偏移取光标矩形（内容坐标，逻辑点）：`(x, y, 行高)`。
pub(crate) type RectProvider = Box<dyn Fn(usize) -> Option<(f32, f32, f32)>>;

thread_local! {
    static MIRROR: RefCell<Mirror> = const { RefCell::new(Mirror {
        name: None,
        text: String::new(),
        anchor: 0,
        caret: 0,
        pending: false,
    }) };
    static EVENTS: RefCell<Vec<StoreEvent>> = const { RefCell::new(Vec::new()) };
    /// 自绘光标的屏幕矩形；`GetTextExt` 直接返回它。
    static CARET: Cell<RECT> = const { Cell::new(RECT { left: 0, top: 0, right: 0, bottom: 0 }) };
    /// 焦点编辑框的「任意位置 → 光标矩形」查询。
    static RECT_AT: RefCell<Option<RectProvider>> = const { RefCell::new(None) };
    static TRANSFORM: Cell<Transform> = const { Cell::new(Transform {
        scale: 1.0,
        margin: 0,
        origin_x: 0,
        origin_y: 0,
    }) };
    /// 对话框等自绘输入正在占用文本存储：主窗口这一帧不要同步 / 收事件。
    static BLOCKED: Cell<bool> = const { Cell::new(false) };
}

/// 对话框输入打开时调用；主窗口的 IME / 文本存储同步暂停。
pub(crate) fn set_blocked(blocked: bool) {
    BLOCKED.with(|flag| flag.set(blocked));
}

pub(crate) fn is_blocked() -> bool {
    BLOCKED.with(Cell::get)
}

/// 由窗口层在定位 IME 时写入屏幕坐标的光标矩形。
pub(crate) fn set_caret_rect(rect: RECT) {
    CARET.with(|caret| caret.set(rect));
}

/// `GetTextExt` 读取的光标矩形。
pub(crate) fn caret_rect() -> RECT {
    CARET.with(Cell::get)
}

/// 焦点编辑框提供的「任意 byte 位置 → 光标矩形」查询；窗口层每帧更新。
pub(crate) fn set_rect_provider(provider: Option<RectProvider>) {
    RECT_AT.with(|slot| *slot.borrow_mut() = provider);
}

/// 窗口层每帧更新内容坐标到屏幕像素的换算。
pub(crate) fn set_transform(scale: f32, margin: i32, origin: (i32, i32)) {
    TRANSFORM.with(|transform| {
        transform.set(Transform {
            scale,
            margin,
            origin_x: origin.0,
            origin_y: origin.1,
        })
    });
}

/// 任意文本位置（byte）的光标屏幕矩形；输入法用它给候选窗定位（组合起点）。
pub(crate) fn rect_at_screen(byte: usize) -> Option<RECT> {
    let (x, y, height) = RECT_AT.with(|slot| slot.borrow().as_ref().and_then(|f| f(byte)))?;
    let transform = TRANSFORM.with(Cell::get);
    let left = transform.origin_x + transform.margin + (x * transform.scale).round() as i32;
    let top =
        transform.origin_y + transform.margin + ((y + height) * transform.scale).round() as i32;
    let caret_height = (height * transform.scale).round().max(1.0) as i32;
    Some(RECT {
        left,
        top,
        right: left + 1,
        bottom: top + caret_height,
    })
}

/// 每帧同步焦点编辑框的文本与选区；返回是否写入了镜像。
///
/// 输入法刚改过、应用还没处理时保持存储里的内容，避免把组合串覆盖回去。
pub(crate) fn sync(name: &str, text: &str, anchor: usize, caret: usize) -> bool {
    MIRROR.with(|mirror| {
        let mut mirror = mirror.borrow_mut();
        if mirror.name.as_deref() != Some(name) {
            mirror.name = Some(name.to_owned());
            mirror.pending = false;
            debug_log(|| format!("文本存储焦点：{name}"));
        }
        if mirror.pending && mirror.text != text {
            return false;
        }
        mirror.pending = false;
        if mirror.text != text {
            mirror.text.clear();
            mirror.text.push_str(text);
        }
        mirror.anchor = anchor;
        mirror.caret = caret;
        true
    })
}

/// 强制把镜像拉回编辑框内容（输入法写入被类型校验拒绝时用），并清掉 `pending`。
pub(crate) fn sync_force(name: &str, text: &str, anchor: usize, caret: usize) {
    MIRROR.with(|mirror| {
        let mut mirror = mirror.borrow_mut();
        mirror.name = Some(name.to_owned());
        mirror.text.clear();
        mirror.text.push_str(text);
        mirror.anchor = anchor;
        mirror.caret = caret;
        mirror.pending = false;
    });
}

/// 没有自绘编辑框持有焦点时调用；只在焦点确实是 `name` 时清空，避免销毁旧宿主时
/// 把另一个已聚焦宿主的镜像一起清掉。
pub(crate) fn clear_focus_for(name: &str) {
    MIRROR.with(|mirror| {
        let mut mirror = mirror.borrow_mut();
        if mirror.name.as_deref() != Some(name) {
            return;
        }
        mirror.name = None;
        mirror.pending = false;
        debug_log(|| format!("文本存储焦点：清空（{name}）"));
    });
    RECT_AT.with(|slot| *slot.borrow_mut() = None);
}

/// 没有自绘编辑框持有焦点时调用。
pub(crate) fn clear_focus() {
    MIRROR.with(|mirror| {
        let mut mirror = mirror.borrow_mut();
        if mirror.name.take().is_some() {
            debug_log(|| "文本存储焦点：清空".to_owned());
        }
        mirror.pending = false;
    });
    RECT_AT.with(|slot| *slot.borrow_mut() = None);
}

/// 取出输入法对文本存储做过的修改。
pub(crate) fn take_events() -> Vec<StoreEvent> {
    EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut()))
}

/// 只取属于 `name` 的修改，其它控件的事件留在队列里，避免被别的宿主吞掉。
pub(crate) fn take_events_for(name: &str) -> Vec<StoreEvent> {
    EVENTS.with(|events| {
        let mut events = events.borrow_mut();
        let mut mine = Vec::new();
        let mut rest = Vec::with_capacity(events.len());
        for event in events.drain(..) {
            let owner = match &event {
                StoreEvent::Edited { name, .. } | StoreEvent::Selection { name, .. } => {
                    name.as_deref()
                }
            };
            if owner == Some(name) {
                mine.push(event);
            } else {
                rest.push(event);
            }
        }
        *events = rest;
        mine
    })
}

/// 文本存储读到的镜像快照。
pub(crate) struct Snapshot {
    pub text: String,
    pub anchor: usize,
    pub caret: usize,
}

/// 读当前镜像。
pub(crate) fn snapshot() -> Snapshot {
    MIRROR.with(|mirror| {
        let mirror = mirror.borrow();
        Snapshot {
            text: mirror.text.clone(),
            anchor: mirror.anchor,
            caret: mirror.caret,
        }
    })
}

/// 文本存储改文本：把 `start..end`（UTF-16）替换成 `inserted`。
pub(crate) fn edit(start: usize, end: usize, inserted: &[u16]) -> TS_TEXTCHANGE {
    MIRROR.with(|mirror| {
        let mut mirror = mirror.borrow_mut();
        let mut units: Vec<u16> = mirror.text.encode_utf16().collect();
        let len = units.len();
        let start = start.min(len);
        let end = end.max(start).min(len);
        units.splice(start..end, inserted.iter().copied());
        let text = String::from_utf16_lossy(&units);
        let caret = utf16_to_byte(&text, start + inserted.len());
        mirror.text = text;
        mirror.caret = caret;
        mirror.anchor = caret;
        mirror.pending = true;
        let change = TS_TEXTCHANGE {
            acpStart: start as i32,
            acpOldEnd: end as i32,
            acpNewEnd: (start + inserted.len()) as i32,
        };
        let event = StoreEvent::Edited {
            name: mirror.name.clone(),
            text: mirror.text.clone(),
            anchor: caret,
            caret,
        };
        drop(mirror);
        EVENTS.with(|events| events.borrow_mut().push(event));
        change
    })
}

/// 文本存储只改选区（UTF-16 偏移）。
pub(crate) fn set_selection(anchor: usize, caret: usize) {
    MIRROR.with(|mirror| {
        let mut mirror = mirror.borrow_mut();
        let text = mirror.text.clone();
        mirror.anchor = utf16_to_byte(&text, anchor);
        mirror.caret = utf16_to_byte(&text, caret);
        let event = StoreEvent::Selection {
            name: mirror.name.clone(),
            anchor: mirror.anchor,
            caret: mirror.caret,
        };
        drop(mirror);
        EVENTS.with(|events| events.borrow_mut().push(event));
    });
}

/// 调试开关：设置 `CLOUDUI_IME_DEBUG=1` 时把 IME 定位过程写到临时目录。
pub(crate) fn debug_log(message: impl FnOnce() -> String) {
    use std::io::Write;
    use std::sync::OnceLock;
    static ENABLED: OnceLock<bool> = OnceLock::new();
    if !*ENABLED.get_or_init(|| std::env::var_os("CLOUDUI_IME_DEBUG").is_some()) {
        return;
    }
    let path = std::env::temp_dir().join(format!("cloudui-ime.{}.log", std::process::id()));
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{}", message());
    }
}

/// UTF-16 码元偏移 → UTF-8 字节偏移（落在字符边界上）。
pub(crate) fn utf16_to_byte(text: &str, units: usize) -> usize {
    if units == 0 {
        return 0;
    }
    let mut seen = 0;
    for (byte, ch) in text.char_indices() {
        if seen >= units {
            return byte;
        }
        seen += ch.len_utf16();
        if seen > units {
            return byte;
        }
    }
    text.len()
}

/// UTF-8 字节偏移 → UTF-16 码元偏移。
pub(crate) fn byte_to_utf16(text: &str, byte: usize) -> usize {
    let mut byte = byte.min(text.len());
    while byte > 0 && !text.is_char_boundary(byte) {
        byte -= 1;
    }
    text[..byte].encode_utf16().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn offsets_roundtrip_for_cjk_and_emoji() {
        let text = "a云朵😀b";
        for (byte, _) in text.char_indices() {
            let units = byte_to_utf16(text, byte);
            assert_eq!(utf16_to_byte(text, units), byte);
        }
        assert_eq!(byte_to_utf16(text, text.len()), utf16(text).len());
    }

    #[test]
    fn store_edit_updates_mirror_and_emits_event() {
        clear_focus();
        sync("note", "abc", 3, 3);
        let caret_units = byte_to_utf16("abc", 3);
        let change = edit(caret_units, caret_units, &utf16("云"));
        assert_eq!(change.acpStart, 3);
        assert_eq!(change.acpNewEnd, 4);

        let events = take_events();
        match &events[0] {
            StoreEvent::Edited {
                name: Some(name),
                text,
                anchor,
                caret,
            } => {
                assert_eq!(name, "note");
                assert_eq!(text, "abc云");
                assert_eq!((*anchor, *caret), (6, 6));
            }
            _ => panic!("期望收到 Edited 事件"),
        }
        assert_eq!(snapshot().text, "abc云");
    }

    #[test]
    fn sync_keeps_ime_edit_until_app_applies() {
        clear_focus();
        sync("note", "abc", 3, 3);
        edit(3, 3, &utf16("云"));
        take_events();

        // 应用还没消费：旧的编辑框内容不能覆盖存储。
        assert!(!sync("note", "abc", 3, 3));
        assert_eq!(snapshot().text, "abc云");

        // 应用写回之后同步清掉 pending。
        assert!(sync("note", "abc云", 6, 6));
        assert_eq!(snapshot().text, "abc云");
    }

    #[test]
    fn selection_change_emits_event() {
        clear_focus();
        sync("note", "abc云", 3, 3);
        take_events();
        set_selection(0, 3);
        match &take_events()[0] {
            StoreEvent::Selection {
                name: Some(name),
                anchor,
                caret,
            } => {
                assert_eq!(name, "note");
                assert_eq!((*anchor, *caret), (0, 3));
            }
            _ => panic!("期望收到 Selection 事件"),
        }
    }
}
