//! 宿主分类与显示器几何：判断当前宿主是不是「Server 候选窗会被盖住」的系统界面进程，
//! 以及候选窗该按哪块屏的工作区摆位、按多大 DPI 出图。
//!
//! DLL 跑在宿主应用的 DPI 上下文里，这里量到的屏幕坐标就是宿主那一套；与 Server 侧
//! `ui/monitor.rs` 的做法一致。

use std::sync::OnceLock;

use windows::Win32::Foundation::{CloseHandle, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_FROM_FLAGS, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

/// 系统界面宿主的进程名白名单（小写）：开始屏幕 / 任务栏搜索 / Shell 浮层。
/// 这些宿主的 z-band 比普通顶层窗高，Server 的 uiAccess 分层窗盖不住。
const SHELL_PROCS: &[&str] = &[
    "startmenuexperiencehost.exe",
    "searchexperiencehost.exe",
    "searchhost.exe",
    "searchapp.exe",
    "searchui.exe",
    "shellhost.exe",
    "shellexperiencehost.exe",
    "textinputhost.exe",
    "applicationframehost.exe",
];

/// 宿主窗口是不是高 z-band 的系统界面进程。
///
/// 只按宿主窗口所属进程名对照 [`SHELL_PROCS`] 判断：普通桌面应用不该走进程内自绘（会丢掉主题皮肤）。
/// 绝大多数宿主窗口都属于当前进程，走 `OnceLock` 零锁缓存；跨进程窗口按需查一次。
pub(crate) fn immersive_host(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return immersive_self();
    }
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return false;
    };
    let name = process_name(process);
    let _ = unsafe { CloseHandle(process) };
    classify_name(&name)
}

/// 当前进程自己是不是系统界面进程。
///
/// 搜索 / 开始菜单的 TSF 服务跑在 `SearchApp.exe` 里，但 `GetActiveView().GetWnd()` 有时给的是
/// 另一个 Shell 进程的窗口；只看宿主窗口会漏掉这种情况，所以进程名也要算一份。
pub(crate) fn immersive_self() -> bool {
    static SELF_IMMERSIVE: OnceLock<bool> = OnceLock::new();
    *SELF_IMMERSIVE.get_or_init(|| classify_name(&process_name(unsafe { GetCurrentProcess() })))
}

/// 进程名（小写）是不是已知的沉浸式 Shell 进程。
pub(crate) fn classify_name(name: &str) -> bool {
    SHELL_PROCS.contains(&name)
}

fn process_name(process: windows::Win32::Foundation::HANDLE) -> String {
    let mut buf = [0u16; 512];
    let mut size = buf.len() as u32;
    let named = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
    }
    .is_ok();
    if !named {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..size as usize])
        .rsplit('\\')
        .next()
        .unwrap_or_default()
        .to_lowercase()
}

/// `point` 所在（最近）显示器的工作区；拿不到时给个大范围，至少别把窗口夹没。
pub(crate) fn work_area_near(point: POINT) -> RECT {
    work_area(point, MONITOR_DEFAULTTONEAREST)
}

fn work_area(point: POINT, flags: MONITOR_FROM_FLAGS) -> RECT {
    let mut info = MONITORINFO {
        cbSize: core::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let found = unsafe {
        let monitor = MonitorFromPoint(point, flags);
        GetMonitorInfoW(monitor, &mut info).as_bool()
    };
    if found {
        info.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: i32::MAX,
            bottom: i32::MAX,
        }
    }
}

/// `point` 所在（最近）显示器的有效 DPI；取不到为 `None`。
pub(crate) fn dpi_near(point: POINT) -> Option<u32> {
    let (mut x, mut y) = (0, 0);
    unsafe {
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y).ok()?;
    }
    Some(x.max(96))
}

#[cfg(test)]
mod tests {
    use super::{classify_name, immersive_host};
    use windows::Win32::Foundation::HWND;

    #[test]
    fn shell_process_names_are_immersive() {
        assert!(classify_name("startmenuexperiencehost.exe"));
        assert!(classify_name("searchhost.exe"));
        // Windows 10 的搜索界面进程名。
        assert!(classify_name("searchapp.exe"));
        assert!(classify_name("searchui.exe"));
        assert!(classify_name("textinputhost.exe"));
        assert!(classify_name("shellexperiencehost.exe"));
    }

    #[test]
    fn ordinary_process_names_are_not_immersive() {
        assert!(!classify_name("notepad.exe"));
        assert!(!classify_name(""));
        assert!(!immersive_host(HWND::default()));
    }
}
