//! 连不上 Server 时自己拉起它。
//!
//! Server 只在登录时由「启动」文件夹的快捷方式拉起（Explorer 走 `ShellExecute`，见 `cloudime.iss`），
//! 中途挂了（崩溃 / 被杀 / 装完没重启）以前 DLL 只能静默吞键到下次登录。这里在连接失败后起一次与
//! DLL 同目录的 `cloudime-server.exe`：用 `ShellExecuteW` 而不是 `CreateProcess`——`uiAccess=true`
//! 的 exe 用 `CreateProcess` 拉不起来（报 740），ShellExecute 等同双击，两种构建都行。
//!
//! 两道闸门防重复启动：进程内的冷却时间（同一应用连敲只试一次），与跨进程的命名互斥体
//! （多个应用同时发现 Server 不在，只起一个）。找不到 exe / 起失败记日志返回 `false`，调用方退回原来的退避重连。
//!
//! 另一道门是宿主的完整性级别：输入法会被加载进登录界面（LogonUI）、UAC 的 consent.exe 这类
//! 以 SYSTEM 跑在安全桌面上的进程，也会进 AppContainer 的商店应用（Low）。在这些宿主里
//! `ShellExecute` 要么起出一个 SYSTEM 权限、挂在安全桌面上的 Server，要么干脆起不来——
//! 只在用户桌面应用（Medium 及以上、低于 SYSTEM）里拉，其余照旧退避重连。
//! 不能只认 Medium：关掉 UAC（`EnableLUA=0`）的机器上所有进程都是 High，只认 Medium 会让那些
//! 机器上 Server 一挂就再也拉不起来。
//!
//! 安装 / 卸载程序运行期间也不拉：它刚结束 Server 要替换 exe，这时拉起会占住文件（错误代码 5），
//! 安装程序持有命名互斥体 [`INSTALLER_MUTEX`]（见 `cloudime.iss`），装完它自己起新 Server。

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HANDLE,
};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenIntegrityLevel,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, OpenMutexW, OpenProcessToken, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

use crate::com::log::log;
use crate::com::module_path;

/// 同一进程内两次尝试拉起 Server 的最短间隔：连接失败每个键都会走到这里，别把应用砸出一串 Server。
const LAUNCH_COOLDOWN: Duration = Duration::from_secs(5);

/// 跨进程互斥体：多个应用的 DLL 同时发现 Server 不在时只起一个（第二个起来的抢不到管道会自己退出）。
const LAUNCH_MUTEX: windows::core::PCWSTR = w!("Local\\CloudIMEServerLaunch");

/// 安装 / 卸载程序运行期间持有的互斥体，名字与 `cloudime.iss` 的 `HoldInstallerMutex` 一致。
const INSTALLER_MUTEX: windows::core::PCWSTR = w!("Global\\CloudIMEInstaller");

/// 用户桌面应用的完整性级别下限：Medium（UAC 未提升的用户进程，RID 0x2000）。
/// 低一档的 Low 是 AppContainer / 浏览器沙箱，那里 ShellExecute 起不出正常 Server，不拉。
const MIN_DESKTOP_INTEGRITY_RID: u32 = 0x2000;

/// SYSTEM（RID 0x4000）及更高的受保护级别：登录界面、UAC 的 consent.exe 都在安全桌面上以 SYSTEM 跑，
/// 在这些宿主里起出来的 Server 会挂在安全桌面上，不拉。
const SYSTEM_INTEGRITY_RID: u32 = 0x4000;

/// 上次尝试拉起的时间；本进程内所有文本服务实例共用。
static LAST_LAUNCH: Mutex<Option<Instant>> = Mutex::new(None);

/// 连不上 Server 时拉起它。已请求启动返回 `true`（下一键就该连上），没试 / 失败返回 `false`。
pub(super) fn launch_server() -> bool {
    if !cooldown_passed() {
        return false;
    }
    if !host_is_user_desktop_app() {
        log("宿主进程不是用户桌面应用（完整性级别低于 Medium 或达到 SYSTEM），不拉起 Server");
        return false;
    }
    if installer_running() {
        log("安装程序正在运行，不拉起 Server");
        return false;
    }
    let Some(exe) = server_exe() else {
        log("找不到 Server（InstallDir 注册表项与 DLL 同目录都没有 cloudime-server.exe），不拉起");
        return false;
    };
    let Some(_mutex) = launch_mutex() else {
        // 别的进程正在起：不重复起，退回退避重连
        return false;
    };
    let file = HSTRING::from(exe.as_os_str());
    let workdir = exe
        .parent()
        .map(|dir| HSTRING::from(dir.as_os_str()))
        .unwrap_or_default();
    // 起完就返回：Server 一百多毫秒就监听管道，阻塞在应用 UI 线程上会被 TSF 看门狗切走输入法。
    let code = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR(workdir.as_ptr()),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW 返回值 > 32 才算成功。
    if (code.0 as isize) > 32 {
        log("已请求启动 cloudime-server");
        true
    } else {
        log(&format!(
            "启动 cloudime-server 失败，返回值 {}",
            code.0 as isize
        ));
        false
    }
}

/// 进程内冷却：距上次尝试不到 [`LAUNCH_COOLDOWN`] 就不试。时间在尝试**之前**记，失败也冷却。
fn cooldown_passed() -> bool {
    let Ok(mut last) = LAST_LAUNCH.lock() else {
        return false;
    };
    if last.is_some_and(|at| at.elapsed() < LAUNCH_COOLDOWN) {
        return false;
    }
    *last = Some(Instant::now());
    true
}

/// 宿主进程是不是用户桌面应用（完整性级别 Medium 及以上、低于 SYSTEM）。
///
/// 读当前进程令牌的 `TokenIntegrityLevel`，SID 最后一个子授权值就是级别 RID。
/// 读不到一律当成「不是」：宁可不拉（退回退避重连，下次登录时由启动文件夹的快捷方式起），
/// 也不能在安全桌面上起出一个 SYSTEM 权限的 Server。
fn host_is_user_desktop_app() -> bool {
    let mut token = HANDLE::default();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let mut needed = 0u32;
    // 两段式：第一次只问要多少字节（总是报缓冲区不够，属正常）。
    unsafe {
        let _ = GetTokenInformation(token, TokenIntegrityLevel, None, 0, &mut needed);
    }
    let mut buffer = vec![0u8; needed as usize];
    let queried = needed > 0
        && unsafe {
            GetTokenInformation(
                token,
                TokenIntegrityLevel,
                Some(buffer.as_mut_ptr().cast()),
                needed,
                &mut needed,
            )
        }
        .is_ok();
    let _ = unsafe { CloseHandle(token) };
    if !queried {
        return false;
    }
    let label = unsafe {
        buffer
            .as_ptr()
            .cast::<TOKEN_MANDATORY_LABEL>()
            .read_unaligned()
    };
    let sid = label.Label.Sid;
    let count_ptr = unsafe { GetSidSubAuthorityCount(sid) };
    if count_ptr.is_null() {
        return false;
    }
    let count = unsafe { *count_ptr };
    if count == 0 {
        return false;
    }
    let rid_ptr = unsafe { GetSidSubAuthority(sid, u32::from(count) - 1) };
    if rid_ptr.is_null() {
        return false;
    }
    let rid = unsafe { *rid_ptr };
    (MIN_DESKTOP_INTEGRITY_RID..SYSTEM_INTEGRITY_RID).contains(&rid)
}

/// 安装程序的互斥体在不在。它由提升的安装程序建，普通应用打开会被拒（`ERROR_ACCESS_DENIED`），拒也说明存在。
fn installer_running() -> bool {
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, INSTALLER_MUTEX) } {
        Ok(handle) => {
            let _ = unsafe { CloseHandle(handle) };
            true
        }
        Err(error) => error.code() == ERROR_ACCESS_DENIED.to_hresult(),
    }
}

/// 跨进程互斥体；已被别的进程持有（对方正在起 Server）返回 `None`。
fn launch_mutex() -> Option<LaunchMutex> {
    let handle = unsafe { CreateMutexW(None, false, LAUNCH_MUTEX) }.ok()?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        let _ = unsafe { CloseHandle(handle) };
        return None;
    }
    Some(LaunchMutex(handle))
}

/// 持有互斥体的句柄，析构时关闭。
struct LaunchMutex(HANDLE);

impl Drop for LaunchMutex {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn server_exe() -> Option<PathBuf> {
    // 系统目录里的 DLL 旁边没有 exe：安装器在 `HKLM\Software\CloudIME\InstallDir` 写了安装目录。
    // 32 位 DLL 读的是 WOW6432Node，安装器两个视图都写。
    if let Some(dir) = install_dir() {
        let exe = dir.join("cloudime-server.exe");
        if exe.is_file() {
            return Some(exe);
        }
    }
    let module = module_path().ok()?;
    Some(server_exe_path(Path::new(&module.to_string())))
}

/// 安装目录；没装 / 读不到时为 `None`（开发时退回 DLL 同目录）。
pub(crate) fn install_dir() -> Option<PathBuf> {
    windows_registry::LOCAL_MACHINE
        .open(r"Software\CloudIME")
        .ok()
        .and_then(|key| key.get_string("InstallDir").ok())
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

/// 与 DLL 同目录的 `cloudime-server.exe`（安装器把两者装在同一目录）。
fn server_exe_path(module: &Path) -> PathBuf {
    module.with_file_name("cloudime-server.exe")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::server_exe_path;

    #[test]
    fn server_exe_sits_next_to_the_dll() {
        assert_eq!(
            server_exe_path(Path::new(
                r"D:\Program Files\CloudIME\cloudime_tsf-0.0.1-alpha.15-dev.dll"
            )),
            Path::new(r"D:\Program Files\CloudIME\cloudime-server.exe")
        );
    }
}
