//! 系统剪贴板（Windows）：自绘文本编辑框的复制 / 剪切 / 粘贴。

use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;

/// 读取剪贴板文本；失败或空内容返回 `None`。
pub(crate) fn text(owner: HWND) -> Option<String> {
    const MAX_CHARS: usize = 1_048_576;
    unsafe {
        OpenClipboard(Some(owner)).ok()?;
        let text = GetClipboardData(CF_UNICODETEXT.0 as u32)
            .ok()
            .and_then(|handle| {
                let hglobal = HGLOBAL(handle.0);
                let pointer = GlobalLock(hglobal) as *const u16;
                if pointer.is_null() {
                    return None;
                }
                let mut length = 0;
                while length < MAX_CHARS && *pointer.add(length) != 0 {
                    length += 1;
                }
                let text = String::from_utf16_lossy(std::slice::from_raw_parts(pointer, length));
                let _ = GlobalUnlock(hglobal);
                Some(text)
            });
        let _ = CloseClipboard();
        text
    }
}

/// 写入剪贴板文本；返回是否成功。
pub(crate) fn set(owner: HWND, text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(Some(owner)).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let handle = match GlobalAlloc(GMEM_MOVEABLE, units.len() * 2) {
            Ok(handle) => handle,
            Err(_) => {
                let _ = CloseClipboard();
                return false;
            }
        };
        let pointer = GlobalLock(handle) as *mut u16;
        if pointer.is_null() {
            let _ = CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(units.as_ptr(), pointer, units.len());
        let _ = GlobalUnlock(handle);
        let result = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(handle.0)));
        let _ = CloseClipboard();
        result.is_ok()
    }
}
