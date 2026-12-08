//! 其它窗口的定位参照：按句柄 / 进程 ID / 进程名找到目标窗口，再按对齐点摆放当前窗口。
//!
//! 三种移动方式：
//!
//! - 绝对位置：[`crate::WindowId::set_position`] / [`crate::Context::set_position`]；
//! - 相对位移：[`crate::WindowId::move_by`] / [`crate::Context::move_by`]；
//! - 锚定其它窗口：[`crate::WindowId::set_position_relative_to`] /
//!   [`crate::Context::set_position_relative_to`]，目标用 [`WindowTarget`] 描述。
//!
//! 坐标都是物理像素、相对虚拟桌面；`offset` 在对齐点之上再平移。

use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, FALSE, HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetWindow, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindow, IsWindowVisible, WINDOWPLACEMENT,
};
use windows::core::{BOOL, PWSTR};

/// 目标窗口的**可见界面**矩形（物理像素，不含系统阴影 / 不可见缩放边框）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl WindowRect {
    pub fn width(self) -> i32 {
        self.right - self.left
    }

    pub fn height(self) -> i32 {
        self.bottom - self.top
    }
}

/// 锚定目标窗口的方式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowTarget {
    /// 原生窗口句柄（`HWND` 数值）。
    Handle(isize),

    /// 进程 ID；取该进程第一个可见、无 owner 的顶层窗口。
    ProcessId(u32),

    /// 可执行文件名，不区分大小写、可省略 `.exe`，也可以写完整路径；
    /// 取该进程第一个可见、无 owner 的顶层窗口。
    ProcessName(String),
}

impl WindowTarget {
    /// 目标窗口的可见界面外框；窗口不存在或进程没有可见顶层窗口时返回 `None`。
    ///
    /// 外部窗口用 DWM 可见边界（排除系统阴影 / 不可见缩放边框）；本进程的 CloudUI
    /// 窗口再扣掉自绘阴影白边。最小化的窗口返回它的正常位置，不是图标坐标。
    pub fn rect(&self) -> Option<WindowRect> {
        match self {
            Self::Handle(raw) => {
                let hwnd = HWND(*raw as *mut _);
                if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                    return None;
                }
                interface_rect(hwnd)
            }
            Self::ProcessId(pid) => find_window(Search {
                pid: Some(*pid),
                name: None,
                found: None,
            })
            .and_then(interface_rect),
            Self::ProcessName(name) => find_window(Search {
                pid: None,
                name: Some(process_base_name(name).to_owned()),
                found: None,
            })
            .and_then(interface_rect),
        }
    }
}

/// 当前窗口的哪个角 / 中心对齐到目标窗口的同一个点。
///
/// 两边都按可见界面（客户区）计算，不含阴影白边。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnchorPoint {
    /// 左上角对齐目标左上角；`offset` 向右下为正。
    #[default]
    TopLeft,

    /// 右上角对齐目标右上角。
    TopRight,

    /// 左下角对齐目标左下角。
    BottomLeft,

    /// 右下角对齐目标右下角。
    BottomRight,

    /// 中心对齐目标中心。
    Center,
}

/// 目标矩形 + 自身尺寸 + 对齐点 → 自身外框左上角。
pub(crate) fn anchored_position(
    target: WindowRect,
    own_size: (i32, i32),
    anchor: AnchorPoint,
    offset: (i32, i32),
) -> (i32, i32) {
    let (width, height) = own_size;
    let (x, y) = match anchor {
        AnchorPoint::TopLeft => (target.left, target.top),
        AnchorPoint::TopRight => (target.right - width, target.top),
        AnchorPoint::BottomLeft => (target.left, target.bottom - height),
        AnchorPoint::BottomRight => (target.right - width, target.bottom - height),
        AnchorPoint::Center => (
            (target.left + target.right - width) / 2,
            (target.top + target.bottom - height) / 2,
        ),
    };
    (x + offset.0, y + offset.1)
}

/// 目标窗口的可见界面外框：先取可见边界，再扣掉本进程 CloudUI 窗口的自绘阴影。
fn interface_rect(hwnd: HWND) -> Option<WindowRect> {
    let rect = base_rect(hwnd)?;
    let margin = crate::app::cloud_window_margin(hwnd).unwrap_or(0);
    Some(WindowRect {
        left: rect.left + margin,
        top: rect.top + margin,
        right: rect.right - margin,
        bottom: rect.bottom - margin,
    })
}

/// 系统层面的可见边界；最小化时用正常位置，其余优先用 DWM 可见边界。
fn base_rect(hwnd: HWND) -> Option<RECT> {
    if unsafe { IsIconic(hwnd) }.as_bool()
        && let Some(rect) = normal_placement_rect(hwnd)
    {
        return Some(rect);
    }
    let mut rect = RECT::default();
    let dwm = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if dwm.is_ok() {
        return Some(rect);
    }
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    Some(rect)
}

/// 最小化窗口的正常位置（外框）。
fn normal_placement_rect(hwnd: HWND) -> Option<RECT> {
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut placement) }.ok()?;
    Some(placement.rcNormalPosition)
}

/// 按进程 ID 或进程名查找顶层窗口。
struct Search {
    pid: Option<u32>,
    name: Option<String>,
    found: Option<HWND>,
}

impl Search {
    fn matches(&self, hwnd: HWND) -> bool {
        if !unsafe { IsWindowVisible(hwnd).as_bool() } {
            return false;
        }
        // 有 owner 的是弹出窗 / 工具窗，跳过。
        if unsafe { GetWindow(hwnd, GW_OWNER) }.is_ok() {
            return false;
        }
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 {
            return false;
        }
        if let Some(want) = self.pid {
            return pid == want;
        }
        let Some(want) = self.name.as_deref() else {
            return false;
        };
        process_name(pid).is_some_and(|name| same_process_name(&name, want))
    }
}

fn find_window(mut search: Search) -> Option<HWND> {
    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let search = unsafe { &mut *(lparam.0 as *mut Search) };
        if search.matches(hwnd) {
            search.found = Some(hwnd);
            return FALSE;
        }
        TRUE
    }

    unsafe {
        let _ = EnumWindows(Some(callback), LPARAM(&mut search as *mut Search as isize));
    }
    search.found
}

/// 进程可执行文件名（不含路径）；打不开进程时返回 `None`。
fn process_name(pid: u32) -> Option<String> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buffer = vec![0u16; 32_768];
    let mut length = buffer.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    }
    .is_ok();
    let _ = unsafe { CloseHandle(handle) };
    if !ok {
        return None;
    }
    let path = String::from_utf16_lossy(&buffer[..length as usize]);
    let name = Path::new(&path).file_name()?.to_string_lossy().into_owned();
    Some(name)
}

/// 取路径或文件名里的最后一段。
fn process_base_name(name: &str) -> &str {
    Path::new(name)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(name)
}

/// 比较两个进程文件名；忽略大小写与末尾 `.exe`。
fn same_process_name(candidate: &str, wanted: &str) -> bool {
    without_exe(process_base_name(candidate))
        .eq_ignore_ascii_case(without_exe(process_base_name(wanted)))
}

fn without_exe(name: &str) -> &str {
    let bytes = name.as_bytes();
    if bytes.len() > 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".exe") {
        &name[..name.len() - 4]
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: WindowRect = WindowRect {
        left: 100,
        top: 50,
        right: 300,
        bottom: 200,
    };

    #[test]
    fn corners_align_without_offset() {
        let own = (80, 40);
        assert_eq!(
            anchored_position(TARGET, own, AnchorPoint::TopLeft, (0, 0)),
            (100, 50)
        );
        assert_eq!(
            anchored_position(TARGET, own, AnchorPoint::TopRight, (0, 0)),
            (220, 50)
        );
        assert_eq!(
            anchored_position(TARGET, own, AnchorPoint::BottomLeft, (0, 0)),
            (100, 160)
        );
        assert_eq!(
            anchored_position(TARGET, own, AnchorPoint::BottomRight, (0, 0)),
            (220, 160)
        );
        assert_eq!(
            anchored_position(TARGET, own, AnchorPoint::Center, (0, 0)),
            (160, 105)
        );
    }

    #[test]
    fn offset_is_applied_after_alignment() {
        assert_eq!(
            anchored_position(TARGET, (80, 40), AnchorPoint::BottomRight, (12, -8)),
            (232, 152)
        );
    }

    #[test]
    fn process_names_ignore_case_path_and_exe_suffix() {
        assert!(same_process_name("cloudime.exe", "CloudIME"));
        assert!(same_process_name(
            r"C:\Program Files\CloudIME\cloudime-server.exe",
            "CloudIME-Server"
        ));
        assert!(!same_process_name("cloudime-server.exe", "cloudime.exe"));
        assert!(!same_process_name("cloudime.exe", "cloudime-ui.exe"));
    }

    #[test]
    fn window_rect_size_is_inclusive_of_both_edges() {
        assert_eq!(TARGET.width(), 200);
        assert_eq!(TARGET.height(), 150);
    }

    #[test]
    fn missing_handle_has_no_rect() {
        assert_eq!(WindowTarget::Handle(0).rect(), None);
    }
}
