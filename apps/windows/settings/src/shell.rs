//! 打开目录 / 文档的小工具：调试页与输入页共用。

use std::path::Path;

/// 在资源管理器里打开目录或网址。
pub(crate) fn open_with_explorer(target: &str) {
    if let Err(error) = std::process::Command::new("explorer").arg(target).spawn() {
        crate::log::warn(format!("打开 {target} 失败：{error}"));
    }
}

/// 用系统默认程序打开文档；没有默认打开方式时退回记事本。
pub(crate) fn open_document(path: &Path) {
    if has_open_association(path) {
        open_with_explorer(&path.to_string_lossy());
    } else if let Err(error) = std::process::Command::new("notepad.exe").arg(path).spawn() {
        crate::log::warn(format!("用记事本打开 {} 失败：{error}", path.display()));
    }
}

/// 这个文件类型在系统里有没有「默认打开方式」。
fn has_open_association(path: &Path) -> bool {
    use windows::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW};
    use windows::core::PCWSTR;

    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
        return false;
    };
    let extension: Vec<u16> = extension.encode_utf16().chain([0]).collect();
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
    queried.is_ok() && size > 1
}
