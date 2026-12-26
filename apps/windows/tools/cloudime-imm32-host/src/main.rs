//! 手动测试宿主：Win32 EDIT 控件（`TS_SS_TRANSITORY`）经系统 IMM32→TSF 兼容层接入云朵输入法。
//! 窗口里单行 / 多行两个旧式输入框都可以直接打字；底部只读框显示 `IMN_*` 与 `ImmGetCandidateListW` 结果。

#[cfg(not(windows))]
fn main() {
    eprintln!("cloudime-imm32-host 只在 Windows 上运行");
}

#[cfg(windows)]
fn main() {
    host::run();
}

#[cfg(windows)]
mod host {
    use std::cell::{Cell, RefCell};

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Controls::EM_SETSEL;
    use windows::Win32::UI::Input::Ime::{
        CANDIDATELIST, GCS_COMPSTR, HIMC, IMN_CHANGECANDIDATE, IMN_CLOSECANDIDATE,
        IMN_OPENCANDIDATE, ISC_SHOWUIALL, ImmGetCandidateListW, ImmGetCompositionStringW,
        ImmGetContext, ImmReleaseContext,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows::Win32::UI::WindowsAndMessaging::{
        CW_USEDEFAULT, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow,
        DispatchMessageW, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, ES_READONLY, ES_WANTRETURN,
        GWLP_WNDPROC, GetMessageW, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW,
        KillTimer, MSG, PostQuitMessage, RegisterClassW, SW_SHOW, SetForegroundWindow, SetTimer,
        SetWindowLongPtrW, SetWindowTextW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE,
        WINDOW_STYLE, WM_DESTROY, WM_IME_NOTIFY, WM_IME_SETCONTEXT, WM_IME_STARTCOMPOSITION,
        WM_SETFOCUS, WM_TIMER, WNDCLASSW, WNDPROC, WS_BORDER, WS_CHILD, WS_OVERLAPPEDWINDOW,
        WS_VISIBLE, WS_VSCROLL,
    };
    use windows::core::{PCWSTR, w};

    const CLASS_NAME: PCWSTR = w!("CloudIMEImm32Host");
    const FOCUS_TIMER: usize = 1;

    thread_local! {
        static SINGLE_EDIT: Cell<isize> = const { Cell::new(0) };
        static MULTI_EDIT: Cell<isize> = const { Cell::new(0) };
        static LOG_EDIT: Cell<isize> = const { Cell::new(0) };
        static OLD_EDIT_PROC: Cell<isize> = const { Cell::new(0) };
        static LOG_TEXT: RefCell<String> = const { RefCell::new(String::new()) };
        static CANDIDATE_CALLS: Cell<u32> = const { Cell::new(0) };
    }

    fn hwnd_from_cell(cell: &'static std::thread::LocalKey<Cell<isize>>) -> Option<HWND> {
        cell.with(|value| {
            let raw = value.get();
            (raw != 0).then_some(HWND(raw as *mut core::ffi::c_void))
        })
    }

    fn append_log(line: &str) {
        println!("{line}");
        LOG_TEXT.with(|log| {
            let mut log = log.borrow_mut();
            if log.len() > 24_000 {
                log.clear();
            }
            log.push_str(line);
            log.push_str("\r\n");
            if let Some(hwnd) = hwnd_from_cell(&LOG_EDIT) {
                let wide: Vec<u16> = log.encode_utf16().collect();
                unsafe {
                    let _ = SetWindowTextW(hwnd, windows::core::PCWSTR(wide.as_ptr()));
                    // 只读日志框滚到末尾。
                    let _ = windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                        hwnd,
                        EM_SETSEL,
                        Some(WPARAM(wide.len())),
                        Some(LPARAM(wide.len() as isize)),
                    );
                }
            }
        });
    }

    fn dump_candidates(hwnd: HWND, notify: u32) {
        let himc: HIMC = unsafe { ImmGetContext(hwnd) };
        if himc.is_invalid() {
            append_log(&format!("[IME] 通知 0x{notify:X}：ImmGetContext 为空"));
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
            append_log(&format!(
                "[IME] 通知 0x{notify:X} 第{calls}次取候选：空 composition={composition:?}"
            ));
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
            append_log(&format!(
                "[IME] 通知 0x{notify:X} 第{calls}次取候选：复制失败 size={size}"
            ));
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
                items.push(format!("<越界 {offset}>"));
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
        let name = match notify {
            IMN_OPENCANDIDATE => "OPEN",
            IMN_CHANGECANDIDATE => "CHANGE",
            IMN_CLOSECANDIDATE => "CLOSE",
            _ => "NOTIFY",
        };
        append_log(&format!(
            "[IME] {name} 第{calls}次取候选：count={count} selection={selection} page={page_start}+{page_size} composition={composition:?} items={items:?}"
        ));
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
                // 旧式宿主清空 IME 系统 UI 位，只保留 IMN_* 通知。
                let cleared = (lparam.0 as usize & !(ISC_SHOWUIALL as usize)) as isize;
                return match old_proc {
                    Some(proc) => unsafe {
                        CallWindowProcW(Some(proc), hwnd, msg, wparam, LPARAM(cleared))
                    },
                    None => unsafe { DefWindowProcW(hwnd, msg, wparam, LPARAM(cleared)) },
                };
            }
            WM_IME_NOTIFY => match wparam.0 as u32 {
                IMN_OPENCANDIDATE | IMN_CHANGECANDIDATE | IMN_CLOSECANDIDATE => {
                    dump_candidates(hwnd, wparam.0 as u32);
                }
                _ => {}
            },
            WM_IME_STARTCOMPOSITION => append_log("[IME] 开始组句"),
            _ => {}
        }
        match old_proc {
            Some(proc) => unsafe { CallWindowProcW(Some(proc), hwnd, msg, wparam, lparam) },
            None => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_SETFOCUS => {
                if let Some(edit) = hwnd_from_cell(&SINGLE_EDIT) {
                    let _ = unsafe { SetFocus(Some(edit)) };
                }
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == FOCUS_TIMER => {
                let _ = unsafe { KillTimer(Some(hwnd), FOCUS_TIMER) };
                if let Some(edit) = hwnd_from_cell(&SINGLE_EDIT) {
                    let _ = unsafe { SetFocus(Some(edit)) };
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn text_of(hwnd: HWND) -> String {
        let length = unsafe { GetWindowTextLengthW(hwnd) };
        let mut buffer = vec![0u16; usize::try_from(length).unwrap_or(0) + 1];
        let copied = unsafe { GetWindowTextW(hwnd, &mut buffer) };
        String::from_utf16_lossy(&buffer[..usize::try_from(copied).unwrap_or(0)])
    }

    fn create_control(
        parent: HWND,
        class: PCWSTR,
        text: PCWSTR,
        style: WINDOW_STYLE,
        bounds: [i32; 4],
        hinstance: windows::Win32::Foundation::HINSTANCE,
    ) -> HWND {
        let [x, y, width, height] = bounds;
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                text,
                style,
                x,
                y,
                width,
                height,
                Some(parent),
                None,
                Some(hinstance),
                None,
            )
        }
        .expect("创建子控件失败")
    }

    pub fn run() {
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
                w!("云朵输入法 IMM32 测试程序"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                860,
                520,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
        }
        .expect("创建主窗口失败");

        let label_style = WINDOW_STYLE(0);
        create_control(
            main,
            w!("STATIC"),
            w!("单行 EDIT（旧式 Win32 输入框，TS_SS_TRANSITORY）：点这里后用云朵输入法打字"),
            label_style,
            [20, 18, 810, 22],
            hinstance.into(),
        );
        let single = create_control(
            main,
            w!("EDIT"),
            w!(""),
            WS_CHILD
                | WS_VISIBLE
                | WS_BORDER
                | WINDOW_STYLE(ES_AUTOHSCROLL as u32)
                | WINDOW_STYLE(0x0001), // WS_TABSTOP
            [20, 44, 810, 30],
            hinstance.into(),
        );
        create_control(
            main,
            w!("STATIC"),
            w!("多行 EDIT：换行、长拼音、候选窗口跟随光标"),
            label_style,
            [20, 90, 810, 22],
            hinstance.into(),
        );
        let multi = create_control(
            main,
            w!("EDIT"),
            w!(""),
            WS_CHILD
                | WS_VISIBLE
                | WS_BORDER
                | WS_VSCROLL
                | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32),
            [20, 116, 810, 150],
            hinstance.into(),
        );
        create_control(
            main,
            w!("STATIC"),
            w!("IMM32 事件日志（IMN_* / ImmGetCandidateListW）："),
            label_style,
            [20, 280, 810, 22],
            hinstance.into(),
        );
        let log = create_control(
            main,
            w!("EDIT"),
            w!(""),
            WS_CHILD
                | WS_VISIBLE
                | WS_BORDER
                | WS_VSCROLL
                | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY) as u32),
            [20, 306, 810, 160],
            hinstance.into(),
        );

        SINGLE_EDIT.with(|cell| cell.set(single.0 as isize));
        MULTI_EDIT.with(|cell| cell.set(multi.0 as isize));
        LOG_EDIT.with(|cell| cell.set(log.0 as isize));

        let old = unsafe { GetWindowLongPtrW(single, GWLP_WNDPROC) };
        OLD_EDIT_PROC.with(|proc| proc.set(old));
        for edit in [single, multi] {
            unsafe {
                SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as usize as isize);
            }
        }

        unsafe {
            let _ = ShowWindow(main, SW_SHOW);
            let _ = SetForegroundWindow(main);
            let _ = SetFocus(Some(single));
            SetTimer(Some(main), FOCUS_TIMER, 350, None);
        }
        append_log("[说明] 已启动。两个输入框都是传统 Win32 EDIT 控件，经 IMM32→TSF 兼容层接入。");
        append_log(
            "[说明] 请在单行 / 多行输入框里直接敲拼音；这里只读显示 IMN 通知和 ImmGetCandidateListW 读到的候选。",
        );

        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            let _ = unsafe { TranslateMessage(&msg) };
            unsafe { DispatchMessageW(&msg) };
        }
        println!("单行 EDIT 内容: {:?}", text_of(single));
        println!("多行 EDIT 内容: {:?}", text_of(multi));
        let _ = unsafe { DestroyWindow(main) };
    }
}
