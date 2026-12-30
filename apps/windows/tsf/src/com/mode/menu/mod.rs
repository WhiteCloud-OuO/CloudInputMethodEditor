//! 任务栏「中 / 英」图标的右键菜单：自绘分层弹出窗，样式与悬浮工具栏的工具弹出菜单一致。
//!
//! 固定几项：灰显标题「云朵输入法」、「设置」「查看帮助手册」「重启输入法服务」；中 / 英切换不在这里。
//! 菜单在宿主进程里用 GDI 画到分层窗口上（DLL 不链渲染库）：圆角白面板 + 柔和阴影，候选项字号
//! 跟着 Server 下发的 [`CandidateStyle`]；鼠标悬停时高亮条按 150ms cubic ease-out 滑动，
//! 方向键 / 回车 / Esc 与点击外部靠菜单期间临时安装的全局钩子处理。

mod paint;
mod window;

use std::path::{Path, PathBuf};
use std::process::Command;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::{
    ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

use cloudime_platform::protocol::{CandidateStyle, IndicatorCommand};

use crate::com::log::log;
use crate::com::module_path;
use crate::com::service::install_dir;

/// 菜单里点中后要执行的动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Settings,
    Tutorial,
    Restart,
}

/// 一行菜单项：`action = None` 是灰显、不可选的标题。
pub(super) struct Item {
    pub(super) label: &'static str,
    pub(super) action: Option<Action>,
}

/// 托盘菜单的固定内容（顺序即绘制 / 键盘导航顺序）。
pub(super) const ITEMS: &[Item] = &[
    Item {
        label: "云朵输入法",
        action: None,
    },
    Item {
        label: "设置",
        action: Some(Action::Settings),
    },
    Item {
        label: "查看帮助手册",
        action: Some(Action::Tutorial),
    },
    Item {
        label: "重启输入法服务",
        action: Some(Action::Restart),
    },
];

/// 在 `point`（屏幕坐标）弹出菜单，阻塞到用户点了某项或点别处 / Esc 关掉。
/// 返回选中项要交给 Server 的命令；选「查看帮助手册」就地打开手册并返回 `None`。
pub(crate) fn track(owner: HWND, point: POINT, style: &CandidateStyle) -> Option<IndicatorCommand> {
    let action = window::run(owner, point, style)?;
    match action {
        Action::Settings => Some(IndicatorCommand::OpenSettings),
        Action::Restart => Some(IndicatorCommand::RestartServer),
        Action::Tutorial => {
            open_tutorial();
            None
        }
    }
}

/// 用系统默认程序打开随包的使用手册（安装目录 `assets\documents\tutorial.md`）。
///
/// 就地打开、不走 Server：那得给协议加一个 `IndicatorCommand` 变体，还要升协议版本、重装 DLL
/// （见 `docs/notes/crate-notes.md` 的协议一节）。打不开只记日志，绝不影响输入法。
fn open_tutorial() {
    let Some(module) = module_path().ok() else {
        log("拿不到 DLL 路径，打不开使用手册");
        return;
    };
    let path = tutorial_path(Path::new(&module.to_string()));
    // 没有默认打开方式（`.md` 在很多机器上就没关联）：直接用记事本，
    // 别让 Windows 先弹一个「你要如何打开这个文件？」。
    if !has_open_association(&path) {
        match Command::new("notepad.exe").arg(&path).spawn() {
            Ok(_) => log("系统没有 .md 的默认打开方式，已用记事本打开使用手册"),
            Err(error) => log(&format!("用记事本打开使用手册失败：{error}")),
        }
        return;
    }
    let file = HSTRING::from(path.as_os_str());
    let workdir = path
        .parent()
        .map(|dir| HSTRING::from(dir.as_os_str()))
        .unwrap_or_default();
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
    // ShellExecuteW 返回值 > 32 才算成功；文件不在时是个小错误码（不会弹对话框）。
    if (code.0 as isize) > 32 {
        log("已打开使用手册");
    } else {
        log(&format!("打开使用手册失败，返回值 {}", code.0 as isize));
    }
}

/// 这个文件类型在系统里有没有「默认打开方式」。问 shell 要关联程序的可执行文件路径，
/// 只问长度（`pszout` 给 null 时它把需要的大小写进 `size`）；没关联时是 0。
fn has_open_association(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
        return false;
    };
    let extension = HSTRING::from(format!(".{extension}"));
    let mut size = 0u32;
    let queried = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            PCWSTR(extension.as_ptr()),
            PCWSTR::null(),
            None,
            &mut size,
        )
    };
    // 「要给多大缓冲」是 S_FALSE，也算成功；真没关联时 size 为 0
    queried.is_ok() && size > 1
}

/// 随包文档路径：`<安装目录>\assets\documents\tutorial.md`。
/// 完整安装时 DLL 在系统目录，先按安装器写的 `InstallDir` 找；开发时退回 DLL 同目录。
fn tutorial_path(module: &Path) -> PathBuf {
    let root = install_dir().unwrap_or_else(|| {
        module
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf()
    });
    tutorial_path_under(&root)
}

fn tutorial_path_under(root: &Path) -> PathBuf {
    root.join("assets").join("documents").join("tutorial.md")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{has_open_association, tutorial_path_under};

    #[test]
    fn tutorial_lives_under_assets_documents() {
        assert_eq!(
            tutorial_path_under(Path::new(r"C:\Program Files\CloudIME")),
            Path::new(r"C:\Program Files\CloudIME\assets\documents\tutorial.md")
        );
    }

    #[test]
    fn open_association_is_detected_only_for_known_types() {
        // `.txt` 在 Windows 上一定有默认打开方式（记事本）；没有扩展名的路径一律当成「没关联」。
        // 这两条都不假设 `.md` 有没有关联——那正好是我们要兼容的情况。
        assert!(has_open_association(Path::new(r"C:\Windows\win.ini")));
        assert!(has_open_association(Path::new(
            r"C:\Windows\notepad.exe.txt"
        )));
        assert!(!has_open_association(Path::new(r"C:\Windows")));
        assert!(!has_open_association(Path::new(
            r"C:\Windows\System32\drivers\etc\hosts"
        )));
    }
}
