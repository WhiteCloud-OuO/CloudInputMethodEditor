//! 前台窗口所属进程的 exe 名：系统级热键没有 TSF 会话，脚本载荷里的 `app` 靠它补齐。

/// 当前前台窗口的进程文件名（小写，如 `notepad.exe`）；拿不到返回 `None`。
#[cfg(windows)]
pub(super) fn foreground_app() -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    use windows::core::PWSTR;

    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        return None;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    // 自己进程的窗口（脚本窗口等）不算宿主应用，交回聚焦会话那份。
    if pid == 0 || pid == std::process::id() {
        return None;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 512];
    let mut size = buf.len() as u32;
    let named = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
    };
    let _ = unsafe { CloseHandle(process) };
    named.ok()?;
    let path = String::from_utf16_lossy(&buf[..size as usize]);
    Some(path.rsplit('\\').next().unwrap_or_default().to_lowercase())
}

/// 非 Windows（只在测试装配 Engine 用）没有前台窗口。
#[cfg(not(windows))]
pub(super) fn foreground_app() -> Option<String> {
    None
}
