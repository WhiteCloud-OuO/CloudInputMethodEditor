//! 脚本的 `cloudime.window.save_file_dialog`：在脚本窗口宿主线程上弹系统 `IFileSaveDialog`。
//!
//! 与设置程序里的 `file_dialog.rs` 一样直调 Win32 对话框：取消是正常路径返回 `Ok(None)`，
//! COM / Shell 出错才给失败原因。`default_dir` 用 `SetFolder` 落到脚本自己的 `saved` 目录，
//! `default_name` / `default_extension` 跟脚本给的一致；没有 owner 窗口也能弹（快速存储这类
//! 不建独立窗口的脚本直接用）。

use cloudime_script::SaveFileDialogRequest;
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, IBindCtx,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FileSaveDialog, IFileDialog,
    IFileSaveDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::{HRESULT, HSTRING, PCWSTR, Result};

/// 弹「另存为」对话框；用户取消返回 `Ok(None)`，选中返回本地文件路径，失败返回原因。
pub(super) fn show_save_file(
    request: &SaveFileDialogRequest,
    owner: Option<HWND>,
) -> std::result::Result<Option<String>, String> {
    let _com = match Com::init() {
        Ok(com) => com,
        Err(error) => return Err(format!("初始化 COM 失败：{error}")),
    };
    let dialog: IFileSaveDialog =
        match unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL) } {
            Ok(dialog) => dialog,
            Err(error) => return Err(format!("创建另存对话框失败：{error}")),
        };
    if let Err(error) = configure(&dialog, &request.title, &request.filters) {
        return Err(format!("设置对话框选项失败：{error}"));
    }
    let mut options = unsafe { dialog.GetOptions() }.unwrap_or_default();
    options |= FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_OVERWRITEPROMPT;
    if let Err(error) = unsafe { dialog.SetOptions(options) } {
        return Err(format!("设置对话框选项失败：{error}"));
    }
    if let Some(dir) = request
        .default_dir
        .as_deref()
        .filter(|dir| !dir.trim().is_empty())
    {
        // `cloudime.saved_path` / `canonicalize` 给的是 `\\?\C:\…` 扩展路径，Shell 解析不认这个前缀。
        let shell_dir = shell_path(dir);
        let path = HSTRING::from(shell_dir.as_str());
        let folder: Result<IShellItem> =
            unsafe { SHCreateItemFromParsingName(&path, None::<&IBindCtx>) };
        match folder {
            Ok(folder) => {
                if let Err(error) = unsafe { dialog.SetFolder(&folder) } {
                    return Err(format!("设置默认目录失败：{error}"));
                }
            }
            Err(error) => return Err(format!("默认目录无效（{dir}）：{error}")),
        }
    }
    if let Some(name) = request
        .default_name
        .as_deref()
        .filter(|name| !name.is_empty())
    {
        let name = HSTRING::from(name);
        if let Err(error) = unsafe { dialog.SetFileName(&name) } {
            return Err(format!("设置默认文件名失败：{error}"));
        }
    }
    if let Some(extension) = request
        .default_extension
        .as_deref()
        .filter(|extension| !extension.is_empty())
    {
        let extension = HSTRING::from(extension);
        if let Err(error) = unsafe { dialog.SetDefaultExtension(&extension) } {
            return Err(format!("设置默认扩展名失败：{error}"));
        }
    }
    match unsafe { dialog.Show(owner) } {
        Ok(()) => {}
        Err(error) if is_cancel(&error) => return Ok(None),
        Err(error) => return Err(format!("另存对话框失败：{error}")),
    }
    let item = match unsafe { dialog.GetResult() } {
        Ok(item) => item,
        Err(error) => return Err(format!("读取保存路径失败：{error}")),
    };
    match item_path(&item) {
        Ok(Some(path)) => Ok(Some(path.to_string_lossy().into_owned())),
        Ok(None) => Err("对话框没有返回本地文件路径".to_owned()),
        Err(error) => Err(format!("读取保存路径失败：{error}")),
    }
}

/// 标题 / 过滤器是 IFileDialog 共用的设置。
fn configure(
    dialog: &IFileDialog,
    title: &str,
    filters: &[cloudime_script::FileDialogFilter],
) -> Result<()> {
    if !title.is_empty() {
        let title = HSTRING::from(title);
        unsafe { dialog.SetTitle(&title)? };
    }
    if !filters.is_empty() {
        let names: Vec<HSTRING> = filters
            .iter()
            .map(|filter| HSTRING::from(filter.label.as_str()))
            .collect();
        let specs: Vec<HSTRING> = filters
            .iter()
            .map(|filter| HSTRING::from(filter_spec(&filter.extensions)))
            .collect();
        let types: Vec<COMDLG_FILTERSPEC> = names
            .iter()
            .zip(&specs)
            .map(|(name, spec)| COMDLG_FILTERSPEC {
                pszName: PCWSTR(name.as_ptr()),
                pszSpec: PCWSTR(spec.as_ptr()),
            })
            .collect();
        unsafe { dialog.SetFileTypes(&types)? };
    }
    Ok(())
}

/// Shell 的 `SHCreateItemFromParsingName` 不认 `\\?\` 扩展路径前缀：去掉 `\\?\`，
/// `\\?\UNC\server\share` 还原成 `\\server\share`。
fn shell_path(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        path.to_owned()
    }
}

/// 扩展名列表 → `*.txt;*.md`；空列表或含 `*` 时给 `*.*`。
fn filter_spec(extensions: &[String]) -> String {
    if extensions.is_empty() {
        return "*.*".to_owned();
    }
    extensions
        .iter()
        .map(|extension| {
            let trimmed = extension.trim().trim_start_matches('.');
            if trimmed.is_empty() || trimmed == "*" {
                "*.*".to_owned()
            } else {
                format!("*.{trimmed}")
            }
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// 取 Shell 项的本地文件系统路径；不是本地文件（例如「此电脑」）时返回 `Ok(None)`。
fn item_path(item: &IShellItem) -> Result<Option<std::path::PathBuf>> {
    let wide = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH)? };
    let text = unsafe { wide.to_string() };
    unsafe { CoTaskMemFree(Some(wide.0.cast())) };
    Ok(text.ok().map(std::path::PathBuf::from))
}

/// 取消是正常路径，不弹错误框。
fn is_cancel(error: &windows::core::Error) -> bool {
    error.code() == HRESULT::from_win32(ERROR_CANCELLED.0)
}

/// 对话框线程需要 COM；已经在别的套间里初始化过时直接沿用。
struct Com(bool);

impl Com {
    fn init() -> Result<Self> {
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if result.is_ok() {
            Ok(Self(true))
        } else if result == RPC_E_CHANGED_MODE {
            Ok(Self(false))
        } else {
            Err(windows::core::Error::from_hresult(result))
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_code_is_recognised() {
        let cancel = windows::core::Error::from_hresult(HRESULT::from_win32(ERROR_CANCELLED.0));
        assert!(is_cancel(&cancel));
        let other = windows::core::Error::from_hresult(HRESULT::from_win32(5));
        assert!(!is_cancel(&other));
    }

    #[test]
    fn shell_path_strips_verbatim_prefix() {
        assert_eq!(shell_path(r"\\?\C:\Saved"), r"C:\Saved");
        assert_eq!(
            shell_path(r"\\?\UNC\server\share\saved"),
            r"\\server\share\saved"
        );
        assert_eq!(shell_path(r"C:\Saved"), r"C:\Saved");
    }

    #[test]
    fn filter_spec_builds_semicolon_list() {
        assert_eq!(filter_spec(&[]), "*.*");
        assert_eq!(filter_spec(&["txt".to_owned()]), "*.txt");
        assert_eq!(
            filter_spec(&[".txt".to_owned(), "md".to_owned()]),
            "*.txt;*.md"
        );
        assert_eq!(filter_spec(&["*".to_owned()]), "*.*");
        assert_eq!(filter_spec(&[".*".to_owned()]), "*.*");
    }
}
