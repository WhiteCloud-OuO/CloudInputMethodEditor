//! 组句 preedit：把 Server 回的拼音行经 TSF 组句（[`ITfComposition`]）显示在文档光标处。
//! 只放最朴素的一行拼音；富样式的拼音行在候选窗口里另画。所有写操作都在异步读写编辑会话里做（理由见 `edit_session`）。

mod shared;
mod sink;

use std::mem::ManuallyDrop;
use std::rc::Rc;
use std::time::Instant;

use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE, VK_LWIN, VK_MENU, VK_RWIN,
    VK_SHIFT,
};
use windows::Win32::UI::TextServices::{
    INSERT_TEXT_AT_SELECTION_FLAGS, ITfComposition, ITfCompositionSink, ITfContext,
    ITfContextComposition, ITfInsertAtSelection, ITfRange, ITfRangeACP, TF_AE_END, TF_ANCHOR_END,
    TF_ANCHOR_START, TF_DEFAULT_SELECTION, TF_IAS_QUERYONLY, TF_SELECTION, TF_SELECTIONSTYLE,
};
use windows::core::{Interface, Result};

use cloudime_platform::protocol::{Frame, PreeditKind, ScreenRect};

pub(crate) use self::shared::Shared;

/// 空 UTF-16 文本给 TSF / 宿主回调用的有效非空指针。
///
/// `&[]` 的切片指针是 Rust 的对齐悬空指针（u16 为地址 `0x2`）：有的宿主在
/// `ITextStoreACP::InsertTextAtSelection` / `SetText` 里即使 `cch == 0` 也会先读 `pchText`，
/// 读地址 `0x2` 会直接访问冲突崩溃（三角洲行动实测）。用静态数组的零长度切片保证指针可读。
fn empty_utf16() -> &'static [u16] {
    static EMPTY: [u16; 1] = [0];
    &EMPTY[..0]
}
use self::sink::CompositionSink;
use super::edit::{
    InputContext, candidate_anchor, composition_ended, composition_started, immersive_window,
    input_context, inside_host, measured_candidate,
};
use super::service::SharedClient;

/// 内联要显示的拼音行（跳过被纠错划掉的原字母）；空串表示没有组句内容。
///
/// 以词定字模式期间 Server 会把 `preedit` 置空、只保留候选：这里返回空串，`apply` 会调
/// `end_composition` 收掉目标窗口的行内拼音；帧本身仍非空，组句状态（`set_composing`）与候选窗口保留。
pub(crate) fn preedit_string(frame: &Frame) -> String {
    frame
        .preedit
        .iter()
        .filter(|segment| segment.kind != PreeditKind::Corrected)
        .map(|segment| segment.text.as_str())
        .collect()
}

/// 这一帧该写进应用文档的行内拼音；`preedit_mode` 不含行内时为空串。
fn inline_preedit(frame: &Frame) -> String {
    if frame.preedit_mode.inline() {
        preedit_string(frame)
    } else {
        String::new()
    }
}

/// 轮询拿到新帧时，比较行内拼音是否变了；变了返回要补写的新拼音串。
pub(crate) fn poll_preedit_change(previous: &Frame, next: &Frame) -> Option<String> {
    let before = inline_preedit(previous);
    let after = inline_preedit(next);
    (before != after).then_some(after)
}

/// 一次组句更新的内容（上屏文本 + 拼音行 + 光标 / 删字）。
#[derive(Debug, Default, Clone)]
pub(crate) struct Update {
    /// 本次要落定上屏的文本。
    pub commit: Option<String>,

    /// 本次组句拼音行；空串表示收起组句。
    pub preedit: String,

    /// 上屏后把光标再挪几个字符（成对补全：负数是停到括号中间，正数是跳过已经补好的右半边）。
    pub caret_shift: i16,

    /// 上屏前先删掉光标前几个字符（符号映射的两键规则把上一个键的输出换掉）。
    pub delete_before: u16,

    /// 上屏前先删掉光标后几个字符（U 模式 Delete）。
    pub delete_after: u16,

    /// 这一拍是 Chromium 宿主的成对补全：在按键上下文里同步提交，跳过读前文 / 报光标这些
    /// 额外操作，只做插入 + 落光标。
    pub sync_pair: bool,

    /// 这一拍的宿主是 Word（`_WwG`）：Word 会把编辑会话里的文本更新排到注入的输入后面，
    /// 光标改走 TSF `SetSelection`，不能注入方向键。
    pub caret_by_tsf: bool,
}

impl Update {
    /// 没有上屏文本、没有拼音行、也不用动光标 / 删字：这一拍什么都不用做。
    pub(crate) fn is_empty(&self) -> bool {
        self.commit.is_none()
            && self.preedit.is_empty()
            && self.caret_shift == 0
            && self.delete_before == 0
            && self.delete_after == 0
    }
}

/// 在编辑会话回调（持写锁 `ec`）里调：先落定 `commit`，再按 `preedit` 起 / 改 / 收组句，最后把光标位置报给 Server。
/// 新起一段组句时顺手判输入框私密不私密（变了就告诉 Server）、把光标前的文字送给 Server（本地整句模型的前文）。
pub(crate) fn apply(
    shared: &Rc<Shared>,
    engine: &SharedClient,
    context: &ITfContext,
    ec: u32,
    update: &Update,
) -> Result<()> {
    // 先读输入框状态、再上屏。上屏会把组句收掉（`has_composition()` 变 false），而有的宿主（Windows 11
    // 记事本实测）给 IME 的是**按选区 / 组句圈起来的局部上下文**——整篇读不到、上屏那一刻只剩刚上屏
    // 那一段、起组句那一拍甚至是空的 `0..0`（详见 `docs/notes/crate-notes.md`「读输入框文本」的坑）。
    // 读放在上屏之前，至少和「起组句时读」的语义一致。
    // 一段组句里只问一次。行内模式看组句刚起；`preedit = window` 模式应用里根本没有组句，
    // 得另用一个标记，否则每敲一键都要重读一遍光标前文、重报一次私密状态。
    let report_input = !update.sync_pair && !shared.has_composition() && !shared.context_reported();
    if report_input {
        shared.set_context_reported(true);
    }
    let context_started = Instant::now();
    let input = report_input.then(|| input_context(context, ec, super::service::want_document()));
    let context_us = context_started.elapsed().as_micros();
    shared.reset_anchor_retry();

    match update.commit.as_deref() {
        Some(text) => commit_text(
            shared,
            context,
            ec,
            text,
            update.caret_shift,
            update.delete_before,
            update.caret_by_tsf,
        )?,
        // 没有要上屏的文本：先按 Server 要求删光标前字符（u 模式 Backspace），再挪补全光标。
        None if update.delete_before > 0 => {
            // 组句范围会挡住“删光标前一个字”，先结束组句，删完再按 preedit 重建。
            if shared.composition().is_some() {
                end_composition(shared, context, ec)?;
            }
            delete_before_caret(shared, context, ec, update.delete_before)?;
            if update.caret_shift != 0 {
                shift_caret(shared, context, ec, update.caret_shift)?;
            }
        }
        None if update.delete_after > 0 => {
            if shared.composition().is_some() {
                end_composition(shared, context, ec)?;
            }
            delete_after_caret(shared, context, ec, update.delete_after)?;
            if update.caret_shift != 0 {
                shift_caret(shared, context, ec, update.caret_shift)?;
            }
        }
        None if update.caret_shift != 0 => shift_caret(shared, context, ec, update.caret_shift)?,
        None => {}
    }
    // 段首种子：组句文字还没写进文档时先量一次插入点，作为本段的初始锚点。
    // Firefox 的文本存区在组句刚建立、文字刚插入的那一拍对 `GetTextExt` 返回 `TF_E_NOLAYOUT`，
    // 此时插入点还没落进改动区，可以正常量到。
    let host = immersive_window(context);
    if update.commit.is_none()
        && update.caret_shift == 0
        && update.delete_before == 0
        && update.delete_after == 0
        && !update.preedit.is_empty()
        && !shared.has_composition()
        && let Some(rect) = measured_candidate(context, ec, None)
            .filter(|rect| host.is_none_or(|host| inside_host(host, *rect)))
    {
        super::log::log(&format!(
            "候选锚点：种子 l={} t={} r={} b={}",
            rect.left, rect.top, rect.right, rect.bottom
        ));
        shared.set_anchor(Some(rect));
    }
    let preedit = &update.preedit;
    if preedit.is_empty() {
        end_composition(shared, context, ec)?;
    } else {
        update_preedit(shared, context, ec, preedit)?;
    }
    let mut surround_us = 0u128;
    if let Some(InputContext {
        private,
        before,
        document,
        id,
    }) = input
    {
        report_privacy(engine, private);
        // 哪怕读不到前文也送一条空的：带上当前 `ITfContext`，Server 据此识别换了输入框并清掉
        // 上一处的本地光标前文（新开的空白记事本不能沿用上一窗口末尾的英文判断）。
        let started = Instant::now();
        report_surrounding(engine, before.unwrap_or_default(), document, id);
        surround_us = started.elapsed().as_micros();
    }
    let caret_started = Instant::now();
    if !update.sync_pair {
        report_caret(shared, engine, context, ec);
    }
    let caret_us = caret_started.elapsed().as_micros();
    crate::com::log::timing(format_args!(
        "时序 context_us={context_us} surround_us={surround_us} caret_us={caret_us} report_input={report_input}"
    ));
    Ok(())
}

/// 告诉 Server 输入框私密与否（客户端只在变了时真发）；引擎正被别处借着（罕见）就算了，下段组句再报。
pub(crate) fn report_privacy(engine: &SharedClient, private: bool) {
    if let Ok(mut guard) = engine.try_borrow_mut()
        && let Some(client) = guard.as_mut()
        && let Err(error) = client.set_private(private)
    {
        super::log::log(&format!("报私密状态失败: {error}"));
    }
}

/// 把光标前文（和 Server 请过的整篇快照）送给 Server；引擎正被别处借着（罕见）就算了，
/// Server 退回会话历史 / 下一段组句再读。
pub(crate) fn report_surrounding(
    engine: &SharedClient,
    before: String,
    document: Option<cloudime_platform::protocol::DocumentText>,
    context: u64,
) {
    let chars = before.chars().count();
    let document_chars = document.as_ref().map_or(0, |doc| doc.text.chars().count());
    if let Ok(mut guard) = engine.try_borrow_mut()
        && let Some(client) = guard.as_mut()
    {
        match client.surrounding(before, document, context) {
            Ok(()) => super::log::log(&format!("送光标前文 {chars} 字、整篇 {document_chars} 字")),
            Err(error) => super::log::log(&format!("送光标前文失败: {error}")),
        }
    }
}

/// 组句进行中才报位置；组句已收 Server 会按空帧 / `Commit` 自行收窗口。
fn report_caret(shared: &Shared, engine: &SharedClient, context: &ITfContext, ec: u32) {
    let range = match shared.composition() {
        Some(composition) => match unsafe { composition.GetRange() } {
            Ok(range) => Some(range),
            Err(_) => return,
        },
        // 「只在候选窗口」模式应用里不放行内拼音：没有组句范围可量，量插入点。
        None if shared.composing() => None,
        None => return,
    };
    // 量不到光标时沿用本段先前锚点 / 系统 IME 小窗 / 上次位置；量到的矩形先过形状判据，
    // 没量到可信矩形时交给轮询隔拍补量。都没有且小窗没出现时先不报位置（轮询稍后补报）。
    let anchor = candidate_anchor(context, ec, range.as_ref(), shared.anchor());
    shared.set_anchor_retry(anchor.retry);
    let Some(rect) = anchor.rect else {
        return;
    };
    if !anchor.retry {
        shared.set_anchor(Some(rect));
    }
    // 引擎正被别处借着（罕见）就跳过这拍，Server 保持上次位置。
    position_candidates_now(shared, engine, context, rect);
}

/// 把候选窗摆到 `rect`：z-band 宿主 / 名单内程序由本进程画，其余报给 Server。
pub(crate) fn position_candidates_now(
    shared: &Shared,
    engine: &SharedClient,
    context: &ITfContext,
    rect: ScreenRect,
) {
    crate::com::log::timing(format_args!(
        "时序 caret_rect l={} t={} r={} b={}",
        rect.left, rect.top, rect.right, rect.bottom
    ));
    let host = super::edit::view_window(context).unwrap_or_default();
    let frame = shared.with_ui_frame(Frame::clone);
    let in_process = shared.sync_in_process_candidates(rect, host, &frame);
    if let Ok(mut guard) = engine.try_borrow_mut()
        && let Some(client) = guard.as_mut()
    {
        if in_process {
            // 已经自己画了：让 Server 收起它那扇，免得在别的层上再闪一扇。
            let _ = client.hide_candidates();
        } else if let Err(error) = client.position_candidates(rect) {
            super::log::log(&format!("上报候选窗口位置失败: {error}"));
        }
    }
}

/// 有组句就把组句范围替换成 `text` 再结束组句，否则在选区插入；`caret_shift` / `delete_before` 见 [`apply`]。
fn commit_text(
    shared: &Shared,
    context: &ITfContext,
    ec: u32,
    text: &str,
    caret_shift: i16,
    delete_before: u16,
    caret_by_tsf: bool,
) -> Result<()> {
    let utf16: Vec<u16> = text.encode_utf16().collect();
    match shared.composition() {
        Some(composition) => {
            let range = unsafe { composition.GetRange()? };
            unsafe { range.SetText(ec, 0, &utf16)? };
            settle_caret(
                shared,
                context,
                ec,
                &range,
                utf16.len(),
                caret_shift,
                caret_by_tsf,
            );
            unsafe { composition.EndComposition(ec)? };
            shared.set_composition(None);
        }
        None => {
            let deleted = if delete_before > 0 {
                delete_before_caret(shared, context, ec, delete_before)?
            } else {
                DeleteBefore::Range
            };
            // 宿主把 TSF 上下文收成 `0..0`（Windows 11 记事本等），范围删不动、已经补发了退格键：
            // 替换文本也得跟着走 `SendInput`，排在退格之后。否则 TSF 先插新符号、应用再处理退格，
            // 删掉的是刚插入的新符号，原来那个标点反而留着（真机踩过）。
            if deleted == DeleteBefore::Injected {
                if !inject_text(text, caret_shift) {
                    super::log::log("补发替换文本失败：退格已送出，文本没上屏");
                }
                composition_ended(context);
                return Ok(());
            }
            let insert: ITfInsertAtSelection = context.cast()?;
            // 标志不能用 NOQUERY：它不回传 range，windows-rs 会把 NULL 当失败。
            let range = unsafe {
                insert.InsertTextAtSelection(ec, INSERT_TEXT_AT_SELECTION_FLAGS(0), &utf16)?
            };
            // 不移光标的话下一次插入又落在原处，字会从右往左堆。
            settle_caret(
                shared,
                context,
                ec,
                &range,
                utf16.len(),
                caret_shift,
                caret_by_tsf,
            );
        }
    }
    composition_ended(context);
    Ok(())
}

/// 落光标。成对补全（`caret_shift` 不为 0）分两条路：
///
/// - **Word**（[`Update::caret_by_tsf`]）：它在异步编辑会话里会把文本更新排到注入的输入后面，
///   立刻注入方向键会排在文本前面（真机：光标停在符号左边，接着输入的字符落到括号外），
///   所以在会话里用 `move_selection` 直接把选区放到两个符号之间。
/// - **其余宿主**：交给应用自己的方向键。Chromium / Electron 的 TSF 实现会接受 `SetSelection`
///   却不动 DOM 插入点（Edge / OpenCode 实测返回成功、光标仍停在末尾），记事本则会把选区改回去。
///   Shift / Ctrl / Alt 还按着时延后到抬起，否则 `Shift + 9` 打 `(` 会变成 `Shift + Left` 选中。
///
/// 注入不了（AppContainer / UIPI 拦下来）再退回 TSF 位移。普通上屏（`caret_shift == 0`）只走 TSF。
fn settle_caret(
    shared: &Shared,
    context: &ITfContext,
    ec: u32,
    range: &ITfRange,
    text_chars: usize,
    caret_shift: i16,
    caret_by_tsf: bool,
) {
    if caret_shift != 0 {
        if caret_by_tsf && move_selection(context, ec, range, text_chars, caret_shift).is_ok() {
            super::log::log(&format!("成对补全: TSF 选区已设到中间 shift={caret_shift}"));
            return;
        }
        if nudge_caret_by_key(shared, i32::from(caret_shift), true) {
            return;
        }
        if move_selection(context, ec, range, text_chars, caret_shift).is_ok() {
            return;
        }
    }
    place_caret(context, ec, range, text_chars, caret_shift);
}

/// 挪光标；挪不动只记日志——文本已经写进去了，不该因为落点算不准把这一键整体当失败。
fn place_caret(
    context: &ITfContext,
    ec: u32,
    range: &ITfRange,
    text_chars: usize,
    caret_shift: i16,
) {
    if let Err(error) = move_selection(context, ec, range, text_chars, caret_shift) {
        super::log::log(&format!("挪光标失败: {error}"));
    }
}

/// 注入 `steps` 个方向键（负左、正右），让**应用自己**挪光标。返回是否注入成功。
///
/// 在编辑会话里调：注入的输入先排进应用的消息队列，会话返回后应用才处理，那时文本已经落好了。
/// AppContainer（商店应用）里 `SendInput` 会被拒，返回不够数，调用方退回 TSF 位移并记日志。
///
/// 修饰键还按着时先记进 `Shared`，等抬起再发：`Shift + 9` 打 `(` 时立刻发 `VK_LEFT` 会被
/// 宿主看成 `Shift + Left`（选中），光标落不到两个符号中间。
fn nudge_caret_by_key(shared: &Shared, steps: i32, defer: bool) -> bool {
    if steps == 0 {
        return true;
    }
    if defer && modifiers_held() {
        shared.defer_caret_shift(steps as i16);
        super::log::log(&format!("方向键延后到修饰键抬起 shift={steps}"));
        return true;
    }
    let sent = send_caret_keys(steps);
    if sent && steps < 0 {
        shared.note_injected_left(steps.unsigned_abs());
    }
    sent
}

/// 修饰键抬起后执行延后的方向键；由按键 sink 的抬起回调调用。
pub(crate) fn flush_pending_caret_shift(shared: &Shared) {
    if !shared.has_pending_caret_shift() || modifiers_held() {
        return;
    }
    let steps = shared.take_pending_caret_shift();
    let sent = send_caret_keys(i32::from(steps));
    if sent && steps < 0 {
        shared.note_injected_left(steps.unsigned_abs().into());
    }
    if !sent {
        super::log::log(&format!("延后的方向键没送进，光标留在末尾 shift={steps}"));
    }
}

/// 一次 `SendInput` 发完所有方向键（分多次发会被真实输入从中间穿插）。
fn send_caret_keys(steps: i32) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
        VK_LEFT, VK_RIGHT,
    };
    if steps == 0 {
        return true;
    }
    let key = if steps < 0 { VK_LEFT } else { VK_RIGHT };
    let input = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let mut inputs = Vec::new();
    for _ in 0..steps.unsigned_abs() {
        inputs.push(input(KEYBD_EVENT_FLAGS(0)));
        inputs.push(input(KEYEVENTF_KEYUP));
    }
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    let ok = sent == inputs.len() as u32;
    if !ok {
        super::log::log(&format!(
            "注入方向键挪光标失败（只送进 {sent} 个输入），退回 TSF 位移"
        ));
    }
    ok
}

/// Shift / Ctrl / Alt / Win 有没有按着。注入方向键前查一次，按着就延后。
fn modifiers_held() -> bool {
    [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
        .into_iter()
        .any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0)
}

/// 补发一个真正给应用的退格 / 删除键，并让按键回调放行它。
///
/// 有些宿主（Windows 11 记事本的 TSF 上下文）在符号上屏后把插入点留在 `0..0` 的局部上下文里，往回、往前
/// 都拉不开范围；这时只能让应用自己删。注入的键排在编辑会话之后，等文本落定才被处理。
fn inject_key(shared: &Shared, key: VIRTUAL_KEY) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    };
    let input = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let inputs = [input(KEYBD_EVENT_FLAGS(0)), input(KEYEVENTF_KEYUP)];
    shared.mark_injected_key(key.0);
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent == inputs.len() as u32 {
        true
    } else {
        shared.clear_injected_key();
        super::log::log(&format!(
            "补发按键 vk={} 失败（只送进 {sent} 个输入）",
            key.0
        ));
        false
    }
}

/// 原子补发一组编辑键（如空对退格的 `VK_BACK + VK_DELETE`）。
///
/// 发之前先抬起还按着的 Shift，免得快敲 `（` 紧接退格时把 `VK_DELETE` 变成 `Shift + Delete`（剪切），
/// 发完再恢复；发送失败时撤掉注入标记，让调用方退回单删左半边。
pub(crate) fn inject_edit_keys(shared: &Shared, keys: &[(VIRTUAL_KEY, bool)]) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
        KEYEVENTF_KEYUP, SendInput, VK_LSHIFT, VK_RSHIFT,
    };
    let held: Vec<VIRTUAL_KEY> = [VK_LSHIFT, VK_RSHIFT]
        .into_iter()
        .filter(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0)
        .collect();
    let input = |key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let mut inputs = Vec::new();
    inputs.extend(held.iter().map(|key| input(*key, KEYEVENTF_KEYUP)));
    for &(key, extended) in keys {
        let base = if extended {
            KEYEVENTF_EXTENDEDKEY
        } else {
            KEYBD_EVENT_FLAGS(0)
        };
        inputs.push(input(key, base));
        inputs.push(input(key, base | KEYEVENTF_KEYUP));
    }
    inputs.extend(held.iter().map(|key| input(*key, KEYBD_EVENT_FLAGS(0))));
    if let Some(&(vk, _)) = keys.iter().find(|(vk, _)| *vk == VK_BACK) {
        shared.mark_injected_key(vk.0);
    }
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent == inputs.len() as u32 {
        true
    } else {
        shared.clear_injected_key();
        super::log::log(&format!(
            "补发编辑键失败（只送进 {sent} / {} 个输入）",
            inputs.len()
        ));
        false
    }
}

/// 把替换文本补发给应用，排在刚才补发的退格键之后（同一个消息队列里按顺序处理）。
///
/// 只在 TSF 范围删不动、`delete_before_caret` 已经走 `SendInput` 退格时用：这时不能在编辑会话里
/// 用 TSF 插文本，否则应用先看到新符号、再处理退格，删掉的是新符号。
fn inject_text(text: &str, caret_shift: i16) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
        KEYEVENTF_UNICODE, SendInput, VK_LEFT, VK_RIGHT,
    };
    // 注入 Unicode 字符时 wVk 必须是 0，字符放 wScan；每个字符一按一放。UTF-16 代理对按两个单元发。
    let mut inputs = Vec::with_capacity(
        text.encode_utf16().count() * 2 + caret_shift.unsigned_abs() as usize * 2,
    );
    for unit in text.encode_utf16() {
        for flags in [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP] {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: unit,
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            });
        }
    }
    // 成对补全 / 跳过右半边要挪的光标：应用按顺序先收到文本，再收到方向键。
    if caret_shift != 0 {
        let key = if caret_shift < 0 { VK_LEFT } else { VK_RIGHT };
        for _ in 0..caret_shift.unsigned_abs() {
            for flags in [KEYBD_EVENT_FLAGS(0), KEYEVENTF_KEYUP] {
                inputs.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: key,
                            dwFlags: flags,
                            ..Default::default()
                        },
                    },
                });
            }
        }
    }
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    let ok = sent == inputs.len() as u32;
    if !ok {
        super::log::log(&format!(
            "补发替换文本失败（只送进 {sent} / {} 个输入）",
            inputs.len()
        ));
    }
    ok
}

/// 光标前删字实际是怎么完成的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeleteBefore {
    /// TSF 范围 / ACP 直接删掉了。
    Range,
    /// 范围删不动，已经补发退格键，交给应用按顺序处理。
    Injected,
    /// 两条路都失败，什么也没删。
    Failed,
}

/// 删掉光标前 `count` 个字符（符号映射的两键规则把上一个键的输出换掉，`~=` → `≈`）。
///
/// 真机上发现：TSF 只在「收成哪一端就挪哪一端」时才真正拉开范围。原来的写法收成**末尾**再
/// `ShiftStart`，范围不动，于是两键规则只上屏后一个符号、前一个留在原地（`！≠`）。
/// 改成收成**起点**再 `ShiftStart`（与 `surrounding.rs` 往左读前文同款），真拉开了才 `SetText`；
/// 拉不开再按 ACP 位置直接圈 `[光标-count, 光标]`；宿主上下文太窄（Windows 11 记事本在符号上屏后只剩
/// `0..0`）就补发一个退格键给应用自己删。调用方拿到 [`DeleteBefore::Injected`] 时，替换文本也必须
/// 走 `SendInput` 排在退格之后。
fn delete_before_caret(
    shared: &Shared,
    context: &ITfContext,
    ec: u32,
    count: u16,
) -> Result<DeleteBefore> {
    let mut selections = [TF_SELECTION::default()];
    let mut fetched = 0;
    unsafe { context.GetSelection(ec, TF_DEFAULT_SELECTION, &mut selections, &mut fetched)? };
    let count = i32::from(count);
    for selection in selections {
        let Some(selected) = ManuallyDrop::into_inner(selection.range) else {
            continue;
        };
        // 用 `GetSelection` 给的**原始**范围去挪：`surrounding.rs` 往左读前文一直这么用、一直好用；
        // 之前先 `Clone` 再挪，真机上 `ShiftStart` 报告「挪了 0」，怎么都不动。
        let by_acp = unsafe { selected.Clone()? };
        // 选区可能是反向的 / 停在组句起点；先收成结束端（真正的光标处）再往左删。
        if unsafe { selected.Collapse(ec, TF_ANCHOR_END) }.is_err() {
            continue;
        }
        if pull_start_back(&selected, ec, count) {
            return Ok(DeleteBefore::Range);
        }
        if delete_by_acp(&by_acp, ec, count) {
            super::log::log(&format!("删光标前 {count} 个字符：按 ACP 位置圈"));
            return Ok(DeleteBefore::Range);
        }
        if inject_key(shared, VK_BACK) {
            super::log::log(&format!(
                "删光标前 {count} 个字符：TSF 范围动不了，补发退格键"
            ));
            return Ok(DeleteBefore::Injected);
        }
        super::log::log(&format!("删光标前 {count} 个字符失败：范围拉不开"));
        break;
    }
    Ok(DeleteBefore::Failed)
}

/// 收成**起点**再把起点往回挪 `count` 格（`surrounding.rs` 往左读前文同款），真挪动了就删掉整段。
///
/// 判据用 `ShiftStart` 回报的 `pchSkipped`，和读前文一致；**不要**去问 `IsEmpty`——那个在部分宿主上会
/// 直接失败，把本来挪动了的范围误判成没挪动（真机踩过）。
fn pull_start_back(range: &ITfRange, ec: u32, count: i32) -> bool {
    if unsafe { range.Collapse(ec, TF_ANCHOR_START) }.is_err() {
        return false;
    }
    let mut shifted = 0;
    if unsafe { range.ShiftStart(ec, -count, &mut shifted, std::ptr::null()) }.is_err() {
        return false;
    }
    let deleted = shifted > 0 && unsafe { range.SetText(ec, 0, empty_utf16()) }.is_ok();
    super::log::log(&format!(
        "删光标前 {count} 个字符：收成起点 + ShiftStart 挪了 {shifted}"
    ));
    deleted
}

/// 按 ACP 位置圈出 `[光标-count, 光标]` 并删掉；范围不支持 ACP 或位置越界时返回 `false`。
fn delete_by_acp(caret: &ITfRange, ec: u32, count: i32) -> bool {
    let Ok(acp) = caret.cast::<ITfRangeACP>() else {
        return false;
    };
    let (mut anchor, mut extent) = (0i32, 0i32);
    if unsafe { acp.GetExtent(&mut anchor, &mut extent) }.is_err() {
        return false;
    }
    let Some(start) = anchor
        .checked_add(extent)
        .and_then(|end| end.checked_sub(count))
        .filter(|start| *start >= 0)
    else {
        return false;
    };
    // 空范围上 SetText 本来就什么都不删，不必先用 IsEmpty 挡一道（那个在部分宿主上会失败）
    unsafe { acp.SetExtent(start, count) }.is_ok()
        && unsafe { acp.SetText(ec, 0, empty_utf16()) }.is_ok()
}

/// 光标后删除：选区 / 组句范围先收成结束端，再往后扩 `count` 个字符。
fn delete_after_caret(shared: &Shared, context: &ITfContext, ec: u32, count: u16) -> Result<()> {
    let mut selections = [TF_SELECTION::default()];
    let mut fetched = 0;
    unsafe { context.GetSelection(ec, TF_DEFAULT_SELECTION, &mut selections, &mut fetched)? };
    let count = i32::from(count);
    for selection in selections {
        let Some(selected) = ManuallyDrop::into_inner(selection.range) else {
            continue;
        };
        let by_acp = unsafe { selected.Clone()? };
        if pull_end_forward(&selected, ec, count) {
            return Ok(());
        }
        if delete_by_acp_after(&by_acp, ec, count) {
            return Ok(());
        }
        if inject_key(shared, VK_DELETE) {
            super::log::log(&format!(
                "删光标后 {count} 个字符：TSF 范围动不了，补发删除键"
            ));
            return Ok(());
        }
        break;
    }
    Ok(())
}

fn pull_end_forward(range: &ITfRange, ec: u32, count: i32) -> bool {
    if unsafe { range.Collapse(ec, TF_ANCHOR_END) }.is_err() {
        return false;
    }
    let mut shifted = 0;
    if unsafe { range.ShiftEnd(ec, count, &mut shifted, std::ptr::null()) }.is_err() {
        return false;
    }
    let deleted = shifted > 0 && unsafe { range.SetText(ec, 0, empty_utf16()) }.is_ok();
    super::log::log(&format!(
        "删光标后 {count} 个字符：收成终点 + ShiftEnd 挪了 {shifted}"
    ));
    deleted
}

fn delete_by_acp_after(caret: &ITfRange, ec: u32, count: i32) -> bool {
    let Ok(acp) = caret.cast::<ITfRangeACP>() else {
        return false;
    };
    let (mut anchor, mut extent) = (0i32, 0i32);
    if unsafe { acp.GetExtent(&mut anchor, &mut extent) }.is_err() {
        return false;
    }
    let start = anchor.saturating_add(extent).max(0);
    unsafe { acp.SetExtent(start, count) }.is_ok()
        && unsafe { acp.SetText(ec, 0, empty_utf16()) }.is_ok()
}

fn update_preedit(shared: &Rc<Shared>, context: &ITfContext, ec: u32, preedit: &str) -> Result<()> {
    let composition = match shared.composition() {
        Some(composition) => composition,
        None => start_composition(shared, context, ec)?,
    };
    let utf16: Vec<u16> = preedit.encode_utf16().collect();
    let range = unsafe { composition.GetRange()? };
    unsafe { range.SetText(ec, 0, &utf16)? };
    super::display_attribute::mark(context, ec, &range);
    place_caret(context, ec, &range, utf16.len(), 0);
    Ok(())
}

/// 在当前选区处起一个空组句；组句 sink 交给框架持有。
fn start_composition(shared: &Rc<Shared>, context: &ITfContext, ec: u32) -> Result<ITfComposition> {
    let insert: ITfInsertAtSelection = context.cast()?;
    let range = unsafe { insert.InsertTextAtSelection(ec, TF_IAS_QUERYONLY, empty_utf16())? };
    let context_composition: ITfContextComposition = context.cast()?;
    let sink: ITfCompositionSink = CompositionSink::new(shared.clone()).into();
    let composition = unsafe { context_composition.StartComposition(ec, &range, &sink)? };
    shared.set_composition(Some(composition.clone()));
    composition_started(context);
    Ok(composition)
}

/// 清空组句文本再结束，避免残留拼音。
fn end_composition(shared: &Shared, context: &ITfContext, ec: u32) -> Result<()> {
    if let Some(composition) = shared.take_composition() {
        let range = unsafe { composition.GetRange()? };
        unsafe { range.SetText(ec, 0, empty_utf16())? };
        unsafe { composition.EndComposition(ec)? };
        composition_ended(context);
    }
    Ok(())
}

/// 把光标放到 `range` 覆盖文本里第 `text_chars + caret_shift` 个字符处（0 就是末尾，负数往回、正数往前）。
///
/// 从**开头**数、挪**起点**：TSF 只在「收成哪一端就挪哪一端」时才真正移动范围
/// （收成末尾再 `ShiftStart` 在真机上不动，成对补全的光标就留在末尾）。
fn move_selection(
    context: &ITfContext,
    ec: u32,
    range: &ITfRange,
    text_chars: usize,
    caret_shift: i16,
) -> Result<()> {
    let caret = unsafe { range.Clone()? };
    // 不用挪（0 就在末尾）：直接把范围收成**结束端**，别按字符数去数。
    // 数步数会在含 `\r\n` 的文本上差一格（有的宿主把 CRLF 当一步计，`ShiftStart` 少挪一位，
    // 上屏 `"\r\n2."` 后光标停在 `.` 之前 —— 自动序号下一次读回前文就少最后一个字符）。
    if caret_shift == 0 {
        unsafe { caret.Collapse(ec, TF_ANCHOR_END)? };
        return set_selection(context, ec, caret);
    }
    unsafe { caret.Collapse(ec, TF_ANCHOR_START)? };
    let steps = i64::try_from(text_chars)
        .unwrap_or(i64::MAX)
        .saturating_add(i64::from(caret_shift))
        .clamp(0, i64::from(i32::MAX));
    if steps > 0 {
        let mut shifted = 0;
        let steps = i32::try_from(steps).unwrap_or(i32::MAX);
        unsafe { caret.ShiftStart(ec, steps, &mut shifted, std::ptr::null())? };
    }
    // 挪完收成点：`ShiftStart` 动的是起点、末尾留在原处，范围可能反向
    unsafe { caret.Collapse(ec, TF_ANCHOR_START)? };
    set_selection(context, ec, caret)
}

/// 没有要走文本的这一拍（成对补全跳过右半边）：把当前光标右移几个字符。
///
/// 先注入方向键（应用自己的光标逻辑永远可用，修饰键还按着时延后到抬起），注入不了再走 TSF：
/// 收成**末尾**再 `ShiftEnd`。
fn shift_caret(shared: &Shared, context: &ITfContext, ec: u32, caret_shift: i16) -> Result<()> {
    if nudge_caret_by_key(shared, i32::from(caret_shift), true) {
        return Ok(());
    }
    // GetSelection 给的 range 归调用方释放：借它当光标，挪好这一轮就放掉
    let mut selections = [TF_SELECTION::default()];
    let mut fetched = 0;
    unsafe { context.GetSelection(ec, TF_DEFAULT_SELECTION, &mut selections, &mut fetched)? };
    let mut moved = None;
    for selection in selections {
        let range = ManuallyDrop::into_inner(selection.range);
        if moved.is_none()
            && let Some(range) = range
        {
            let caret = unsafe { range.Clone()? };
            unsafe { caret.Collapse(ec, TF_ANCHOR_END)? };
            shift_collapsed(&caret, ec, caret_shift)?;
            moved = Some(caret);
        }
    }
    match moved {
        Some(caret) => set_selection(context, ec, caret),
        None => Ok(()),
    }
}

/// `range` 已经是「点」（光标）：左移收成**起点**再挪起点、右移收成**末尾**再挪末尾，挪完再收成那个点。
///
/// 必须同端：收成末尾再 `ShiftStart` 在真机上不动（成对补全的光标、两键规则的删字都踩过）；
/// 往左读前文的 `surrounding.rs` 用的就是「收成起点 + `ShiftStart`」，那条路一直是好的。
fn shift_collapsed(range: &ITfRange, ec: u32, shift: i16) -> Result<()> {
    if shift == 0 {
        return Ok(());
    }
    let mut shifted = 0;
    unsafe {
        if shift < 0 {
            range.Collapse(ec, TF_ANCHOR_START)?;
            range.ShiftStart(ec, i32::from(shift), &mut shifted, std::ptr::null())?;
            range.Collapse(ec, TF_ANCHOR_START)
        } else {
            range.Collapse(ec, TF_ANCHOR_END)?;
            range.ShiftEnd(ec, i32::from(shift), &mut shifted, std::ptr::null())?;
            range.Collapse(ec, TF_ANCHOR_END)
        }
    }
}

/// 把 `caret`（一个点）设成当前选区。
fn set_selection(context: &ITfContext, ec: u32, caret: ITfRange) -> Result<()> {
    let selection = TF_SELECTION {
        range: ManuallyDrop::new(Some(caret)),
        style: TF_SELECTIONSTYLE {
            ase: TF_AE_END,
            fInterimChar: false.into(),
        },
    };
    // SetSelection 不接管 range 的所有权，之后手动释放。
    let result = unsafe { context.SetSelection(ec, std::slice::from_ref(&selection)) };
    drop(ManuallyDrop::into_inner(selection.range));
    result
}

#[cfg(test)]
mod tests {
    use cloudime_core::{Candidate, CandidateKind, CandidateList};
    use cloudime_platform::PreeditMode;
    use cloudime_platform::protocol::{Frame, PreeditKind, PreeditSegment};

    use super::{poll_preedit_change, preedit_string};

    fn candidate(text: &str) -> Candidate {
        Candidate {
            text: text.to_owned(),
            display: None,
            kind: CandidateKind::Chinese,
            syllables: Vec::new(),
            reading: None,
            syllable_correction: None,
            auxiliary: None,
            auxiliary_typed: None,
        }
    }

    #[test]
    fn empty_utf16_has_a_readable_non_dangling_pointer() {
        let empty = super::empty_utf16();
        assert!(empty.is_empty());
        assert_ne!(
            empty.as_ptr() as usize,
            2,
            "空切片不能用 Rust 的对齐悬空指针"
        );
        assert_eq!(unsafe { *empty.as_ptr() }, 0);
    }

    #[test]
    fn empty_preedit_frame_hides_inline_preedit_but_keeps_candidates() {
        let word_locate = Frame {
            preedit: Vec::new(),
            candidates: CandidateList {
                items: vec![candidate("云")],
            },
            ..Frame::default()
        };
        assert!(preedit_string(&word_locate).is_empty());
        assert!(!word_locate.is_empty(), "候选仍在，不算组句结束");

        let normal = Frame {
            preedit: vec![PreeditSegment {
                text: "yun".to_owned(),
                kind: PreeditKind::Typed,
            }],
            ..word_locate
        };
        assert_eq!(preedit_string(&normal), "yun");
    }

    #[test]
    fn poll_frame_only_updates_inline_preedit_when_the_visible_pinyin_changes() {
        let frame = |text: &str, mode: PreeditMode| Frame {
            preedit: vec![PreeditSegment {
                text: text.to_owned(),
                kind: PreeditKind::Typed,
            }],
            preedit_mode: mode,
            ..Frame::default()
        };
        let before = frame("ni'hao", PreeditMode::Inline);
        assert_eq!(poll_preedit_change(&before, &before), None);
        let after = frame("ni hao", PreeditMode::Inline);
        assert_eq!(
            poll_preedit_change(&before, &after).as_deref(),
            Some("ni hao")
        );
        // 只在候选窗显示时，应用里没有行内拼音，帧怎么改都不该开编辑会话。
        let window_before = frame("ni'hao", PreeditMode::Window);
        let window_after = frame("ni hao", PreeditMode::Window);
        assert_eq!(poll_preedit_change(&window_before, &window_after), None);
    }
}
