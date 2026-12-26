//! `--imm` 模式：普通 Win32 EDIT 控件走系统 IMM32→TSF 兼容层（CUAS），
//! 验证老宿主收到的 `IMN_*` 通知与 `ImmGetCandidateListW` 候选内容。

use std::cell::Cell;
use std::mem::size_of;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::Ime::{
    CANDIDATELIST, GCS_COMPSTR, HIMC, IMN_CHANGECANDIDATE, IMN_CLOSECANDIDATE, IMN_OPENCANDIDATE,
    ISC_SHOWUIALL, ImmGetCandidateListW, ImmGetCompositionStringW, ImmGetContext,
    ImmReleaseContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, SetFocus, VIRTUAL_KEY, VK_BACK, VK_ESCAPE,
    VK_RETURN, VK_SHIFT, VkKeyScanW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, ES_AUTOHSCROLL, GWLP_WNDPROC, GetMessageW, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, KillTimer, MSG, PostQuitMessage, RegisterClassW, SW_SHOW,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, ShowWindow, TranslateMessage,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_DESTROY, WM_IME_NOTIFY, WM_IME_SETCONTEXT,
    WM_IME_STARTCOMPOSITION, WM_SETFOCUS, WM_TIMER, WNDCLASSW, WNDPROC, WS_BORDER, WS_CHILD,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

const CLASS_NAME: PCWSTR = w!("CloudIMEImmHost");
const AUTO_TIMER: usize = 1;
const AUTO_DONE_TIMER: usize = 3;

thread_local! {
    static EDIT_HWND: Cell<isize> = const { Cell::new(0) };
    static OLD_EDIT_PROC: Cell<isize> = const { Cell::new(0) };
    static TEXT_SEQUENCE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    static CANDIDATE_CALLS: Cell<u32> = const { Cell::new(0) };
}

fn key_input(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_VSC) } as u16;
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                ..Default::default()
            },
        },
    }
}

fn send_key(vk: VIRTUAL_KEY) {
    unsafe {
        SendInput(
            &[key_input(vk, false), key_input(vk, true)],
            size_of::<INPUT>() as i32,
        );
    }
}

fn send_key_with_shift(vk: VIRTUAL_KEY, shift: bool) {
    if !shift {
        send_key(vk);
        return;
    }
    unsafe {
        SendInput(
            &[
                key_input(VK_SHIFT, false),
                key_input(vk, false),
                key_input(vk, true),
                key_input(VK_SHIFT, true),
            ],
            size_of::<INPUT>() as i32,
        );
    }
}

fn type_text(text: &str) {
    for ch in text.chars() {
        match ch {
            '\n' | '\r' => send_key(VK_RETURN),
            '\u{8}' => send_key(VK_BACK),
            '\u{1b}' => send_key(VK_ESCAPE),
            _ => {
                let scan = unsafe { VkKeyScanW(ch as u16) };
                if scan == -1 {
                    println!("[imm-auto] 字符 {ch:?} 不在当前键盘布局里，跳过");
                    continue;
                }
                let code = scan as u16;
                let vk = VIRTUAL_KEY(code & 0xFF);
                let shift = (code >> 8) & 1 != 0;
                send_key_with_shift(vk, shift);
            }
        }
        std::thread::sleep(Duration::from_millis(90));
    }
}

fn dump_candidates(hwnd: HWND, notify: u32) {
    let himc: HIMC = unsafe { ImmGetContext(hwnd) };
    if himc.is_invalid() {
        println!("[imm] IMN notify=0x{notify:X} 但 ImmGetContext 为空");
        return;
    }
    let calls = CANDIDATE_CALLS.with(|calls| {
        calls.set(calls.get() + 1);
        calls.get()
    });
    let size = unsafe { ImmGetCandidateListW(himc, 0, None, 0) };
    let mut composition = String::new();
    let comp_len = unsafe { ImmGetCompositionStringW(himc, GCS_COMPSTR, None, 0) };
    if comp_len > 0 {
        let mut buf = vec![0u16; (comp_len / 2) as usize];
        let got = unsafe {
            ImmGetCompositionStringW(
                himc,
                GCS_COMPSTR,
                Some(buf.as_mut_ptr().cast()),
                comp_len as u32,
            )
        };
        if got > 0 {
            composition = String::from_utf16_lossy(&buf[..(got / 2) as usize]);
        }
    }
    if size == 0 {
        println!(
            "[imm] IMN notify=0x{notify:X} call#{calls} 候选列表为空 composition={composition:?}"
        );
        let _ = unsafe { ImmReleaseContext(hwnd, himc) };
        return;
    }
    let mut words = vec![0u32; (size as usize).div_ceil(4)];
    let copied = unsafe {
        ImmGetCandidateListW(
            himc,
            0,
            Some(words.as_mut_ptr().cast::<CANDIDATELIST>()),
            size,
        )
    };
    let _ = unsafe { ImmReleaseContext(hwnd, himc) };
    if copied == 0 {
        println!(
            "[imm] IMN notify=0x{notify:X} call#{calls} ImmGetCandidateListW 复制失败 size={size}"
        );
        return;
    }
    let base = words.as_ptr().cast::<u8>();
    let (count, selection, page_start, page_size) = unsafe {
        let list = &*words.as_ptr().cast::<CANDIDATELIST>();
        (
            list.dwCount,
            list.dwSelection,
            list.dwPageStart,
            list.dwPageSize,
        )
    };
    let offsets = words.as_ptr().cast::<u8>().wrapping_add(24).cast::<u32>();
    let mut items = Vec::new();
    for index in 0..count {
        let offset = unsafe { *offsets.add(index as usize) } as usize;
        if offset >= size as usize {
            items.push(format!("<越界 offset={offset}>"));
            continue;
        }
        let text = unsafe {
            let ptr = base.add(offset).cast::<u16>();
            let max_units = (size as usize - offset) / 2;
            let mut len = 0usize;
            while len < max_units && *ptr.add(len) != 0 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
        };
        items.push(text);
    }
    println!(
        "[imm] IMN notify=0x{notify:X} call#{calls} count={count} selection={selection} page={page_start}+{page_size} composition={composition:?} items={items:?}"
    );
}

unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let old = OLD_EDIT_PROC.with(Cell::get);
    let old_proc: WNDPROC = if old == 0 {
        None
    } else {
        Some(unsafe {
            std::mem::transmute::<
                isize,
                unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
            >(old)
        })
    };
    match msg {
        WM_IME_SETCONTEXT => {
            // 老宿主清掉 IME 界面位：不弹系统自带的组合 / 候选窗，只收 IMN_* 通知。
            let cleared = (lparam.0 as usize & !(ISC_SHOWUIALL as usize)) as isize;
            println!(
                "[imm] WM_IME_SETCONTEXT lparam=0x{:X} -> 0x{cleared:X} wparam={}",
                lparam.0, wparam.0
            );
            return match old_proc {
                Some(proc) => unsafe {
                    CallWindowProcW(Some(proc), hwnd, msg, wparam, LPARAM(cleared))
                },
                None => unsafe { DefWindowProcW(hwnd, msg, wparam, LPARAM(cleared)) },
            };
        }
        WM_IME_NOTIFY => match wparam.0 as u32 {
            IMN_OPENCANDIDATE => {
                println!("[imm] IMN_OPENCANDIDATE");
                dump_candidates(hwnd, IMN_OPENCANDIDATE);
            }
            IMN_CHANGECANDIDATE => {
                println!("[imm] IMN_CHANGECANDIDATE");
                dump_candidates(hwnd, IMN_CHANGECANDIDATE);
            }
            IMN_CLOSECANDIDATE => {
                println!("[imm] IMN_CLOSECANDIDATE");
                dump_candidates(hwnd, IMN_CLOSECANDIDATE);
            }
            notify => println!(
                "[imm] WM_IME_NOTIFY notify=0x{notify:X} lparam={}",
                lparam.0
            ),
        },
        WM_IME_STARTCOMPOSITION => println!("[imm] WM_IME_STARTCOMPOSITION"),
        _ => {}
    }
    match old_proc {
        Some(proc) => unsafe { CallWindowProcW(Some(proc), hwnd, msg, wparam, lparam) },
        None => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SETFOCUS => {
            let edit = EDIT_HWND.with(Cell::get);
            if edit != 0 {
                let _ = unsafe { SetFocus(Some(HWND(edit as *mut core::ffi::c_void))) };
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == AUTO_TIMER => {
            let _ = unsafe { KillTimer(Some(hwnd), AUTO_TIMER) };
            let custom = TEXT_SEQUENCE.with(|sequence| sequence.borrow().clone());
            if let Some(text) = custom {
                println!("[imm-auto] 输入 {text:?}");
                type_text(&text);
            } else {
                println!("[imm-auto] 输入 nihao + 空格（EDIT 经 CUAS IMN 查看候选）");
                type_text("nihao ");
            }
            unsafe { SetTimer(Some(hwnd), AUTO_DONE_TIMER, 1500, None) };
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == AUTO_DONE_TIMER => {
            let _ = unsafe { KillTimer(Some(hwnd), AUTO_DONE_TIMER) };
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn edit_text(edit: HWND) -> String {
    let length = unsafe { GetWindowTextLengthW(edit) };
    let mut buffer = vec![0u16; usize::try_from(length).unwrap_or(0) + 1];
    let copied = unsafe { GetWindowTextW(edit, &mut buffer) };
    String::from_utf16_lossy(&buffer[..usize::try_from(copied).unwrap_or(0)])
}

/// 跑 `--imm` 测试宿主；`auto` / `text` 与 UI-less 模式同义。
pub fn run(auto: bool, text: Option<String>) {
    TEXT_SEQUENCE.with(|sequence| *sequence.borrow_mut() = text);
    let hinstance = unsafe { GetModuleHandleW(None) }.expect("GetModuleHandleW");
    let class = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: hinstance.into(),
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    unsafe { RegisterClassW(&class) };
    let main = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS_NAME,
            w!("CloudIME IMM32 Host — 点这里再打字"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            720,
            220,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    }
    .expect("CreateWindowExW main");
    let edit = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            12,
            12,
            680,
            150,
            Some(main),
            None,
            Some(hinstance.into()),
            None,
        )
    }
    .expect("CreateWindowExW edit");
    EDIT_HWND.with(|hwnd| hwnd.set(edit.0 as isize));
    let old = unsafe { GetWindowLongPtrW(edit, GWLP_WNDPROC) };
    OLD_EDIT_PROC.with(|proc| proc.set(old));
    unsafe {
        SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as usize as isize);
        let _ = ShowWindow(main, SW_SHOW);
        let _ = SetForegroundWindow(main);
        let _ = SetFocus(Some(edit));
    }
    if auto {
        unsafe { SetTimer(Some(main), AUTO_TIMER, 1200, None) };
    } else {
        println!("[imm] 点一下输入框，然后用云朵输入法打字；关闭窗口退出。");
    }
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        let _ = unsafe { TranslateMessage(&msg) };
        unsafe { DispatchMessageW(&msg) };
    }
    println!("[imm] EDIT 文本: {:?}", edit_text(edit));
    let _ = unsafe { DestroyWindow(main) };
}
