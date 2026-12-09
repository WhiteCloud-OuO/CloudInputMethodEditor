//! 系统文件对话框：打开 / 另存直接调 `IFileOpenDialog` / `IFileSaveDialog`，不再依赖 rfd。
//!
//! 取消与失败分开返回：用户按取消是正常路径，不应该弹错误框；只有 COM / Shell 出错才给原因。
//! owner 用设置窗口自己的 `HWND`，对话框跟着窗口居中、不会跑到别的显示器。

use std::path::PathBuf;

use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
    FOS_PATHMUSTEXIST, FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog,
    IFileSaveDialog, IShellItem, SIGDN_FILESYSPATH,
};
use windows::core::{HRESULT, HSTRING, PCWSTR, Result};

/// 一次对话框的结果。
pub(crate) enum Outcome {
    /// 选中的路径；打开对话框可能多选，另存只有一个。
    Selected(Vec<PathBuf>),
    /// 用户按取消 / 关掉对话框。
    Cancelled,
    /// 对话框没弹出来或取路径失败。
    Failed(String),
}

/// 一个过滤器：界面上的名字 + 扩展名列表（`db` / `.db` 都行）。
struct Filter {
    label: String,
    spec: String,
}

impl Filter {
    fn new(label: impl Into<String>, extensions: &[&str]) -> Self {
        let spec = if extensions.is_empty() {
            "*.*".to_owned()
        } else {
            extensions
                .iter()
                .map(|extension| format!("*.{}", extension.trim_start_matches('.')))
                .collect::<Vec<_>>()
                .join(";")
        };
        Self {
            label: label.into(),
            spec,
        }
    }
}

/// 「打开文件」对话框。
pub(crate) struct OpenFile {
    title: String,
    filters: Vec<Filter>,
    multiple: bool,
}

impl OpenFile {
    pub(crate) fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            filters: Vec::new(),
            multiple: false,
        }
    }

    pub(crate) fn filter(mut self, label: impl Into<String>, extensions: &[&str]) -> Self {
        self.filters.push(Filter::new(label, extensions));
        self
    }

    pub(crate) fn multiple(mut self) -> Self {
        self.multiple = true;
        self
    }

    pub(crate) fn show(self, owner: HWND) -> Outcome {
        let _com = match Com::init() {
            Ok(com) => com,
            Err(error) => return Outcome::Failed(format!("初始化 COM 失败：{error}")),
        };
        let dialog: IFileOpenDialog =
            match unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL) } {
                Ok(dialog) => dialog,
                Err(error) => return Outcome::Failed(format!("创建打开对话框失败：{error}")),
            };
        if let Err(error) = configure(&dialog, &self.title, &self.filters) {
            return Outcome::Failed(format!("设置对话框选项失败：{error}"));
        }
        let mut options = unsafe { dialog.GetOptions() }.unwrap_or_default();
        options |= FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST;
        if self.multiple {
            options |= FOS_ALLOWMULTISELECT;
        }
        if let Err(error) = unsafe { dialog.SetOptions(options) } {
            return Outcome::Failed(format!("设置对话框选项失败：{error}"));
        }
        match unsafe { dialog.Show(Some(owner)) } {
            Ok(()) => {}
            Err(error) if is_cancel(&error) => return Outcome::Cancelled,
            Err(error) => return Outcome::Failed(format!("打开对话框失败：{error}")),
        }
        let results = match unsafe { dialog.GetResults() } {
            Ok(results) => results,
            Err(error) => return Outcome::Failed(format!("读取选择结果失败：{error}")),
        };
        let count = match unsafe { results.GetCount() } {
            Ok(count) => count,
            Err(error) => return Outcome::Failed(format!("读取选择结果失败：{error}")),
        };
        let mut paths = Vec::with_capacity(count as usize);
        for index in 0..count {
            let item = match unsafe { results.GetItemAt(index) } {
                Ok(item) => item,
                Err(error) => return Outcome::Failed(format!("读取选择结果失败：{error}")),
            };
            match item_path(&item) {
                Ok(Some(path)) => paths.push(path),
                Ok(None) => {}
                Err(error) => return Outcome::Failed(format!("读取文件路径失败：{error}")),
            }
        }
        Outcome::Selected(paths)
    }
}

/// 「另存为」对话框；主题 / 日志页迁移后使用。
#[allow(dead_code)]
pub(crate) struct SaveFile {
    title: String,
    filters: Vec<Filter>,
    default_name: Option<String>,
    default_extension: Option<String>,
}

#[allow(dead_code)]
impl SaveFile {
    pub(crate) fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            filters: Vec::new(),
            default_name: None,
            default_extension: None,
        }
    }

    pub(crate) fn filter(mut self, label: impl Into<String>, extensions: &[&str]) -> Self {
        self.filters.push(Filter::new(label, extensions));
        self
    }

    pub(crate) fn default_name(mut self, name: impl Into<String>) -> Self {
        self.default_name = Some(name.into());
        self
    }

    pub(crate) fn default_extension(mut self, extension: impl Into<String>) -> Self {
        self.default_extension = Some(extension.into());
        self
    }

    pub(crate) fn show(self, owner: HWND) -> Outcome {
        let _com = match Com::init() {
            Ok(com) => com,
            Err(error) => return Outcome::Failed(format!("初始化 COM 失败：{error}")),
        };
        let dialog: IFileSaveDialog =
            match unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL) } {
                Ok(dialog) => dialog,
                Err(error) => return Outcome::Failed(format!("创建另存对话框失败：{error}")),
            };
        if let Err(error) = configure(&dialog, &self.title, &self.filters) {
            return Outcome::Failed(format!("设置对话框选项失败：{error}"));
        }
        let mut options = unsafe { dialog.GetOptions() }.unwrap_or_default();
        options |= FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_OVERWRITEPROMPT;
        if let Err(error) = unsafe { dialog.SetOptions(options) } {
            return Outcome::Failed(format!("设置对话框选项失败：{error}"));
        }
        if let Some(name) = &self.default_name {
            let name = HSTRING::from(name.as_str());
            if let Err(error) = unsafe { dialog.SetFileName(&name) } {
                return Outcome::Failed(format!("设置默认文件名失败：{error}"));
            }
        }
        if let Some(extension) = &self.default_extension {
            let extension = HSTRING::from(extension.as_str());
            if let Err(error) = unsafe { dialog.SetDefaultExtension(&extension) } {
                return Outcome::Failed(format!("设置默认扩展名失败：{error}"));
            }
        }
        match unsafe { dialog.Show(Some(owner)) } {
            Ok(()) => {}
            Err(error) if is_cancel(&error) => return Outcome::Cancelled,
            Err(error) => return Outcome::Failed(format!("另存对话框失败：{error}")),
        }
        let item = match unsafe { dialog.GetResult() } {
            Ok(item) => item,
            Err(error) => return Outcome::Failed(format!("读取保存路径失败：{error}")),
        };
        match item_path(&item) {
            Ok(Some(path)) => Outcome::Selected(vec![path]),
            Ok(None) => Outcome::Failed("对话框没有返回本地文件路径".to_owned()),
            Err(error) => Outcome::Failed(format!("读取保存路径失败：{error}")),
        }
    }
}

/// 标题 / 过滤器是两种对话框共用的。
fn configure(dialog: &IFileDialog, title: &str, filters: &[Filter]) -> Result<()> {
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
            .map(|filter| HSTRING::from(filter.spec.as_str()))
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

/// 取 Shell 项的本地文件系统路径；不是本地文件（例如「此电脑」）时返回 `Ok(None)`。
fn item_path(item: &IShellItem) -> Result<Option<PathBuf>> {
    let wide = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH)? };
    let text = unsafe { wide.to_string() };
    unsafe { CoTaskMemFree(Some(wide.0.cast())) };
    Ok(text.ok().map(PathBuf::from))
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
            // 线程已经在别的套间里初始化过；COM 能用，只是退出时不该由我们反初始化。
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
    fn filter_spec_builds_semicolon_list() {
        assert_eq!(Filter::new("词库", &["db"]).spec, "*.db");
        assert_eq!(
            Filter::new("所有支持的", &[".db", ".yaml"]).spec,
            "*.db;*.yaml"
        );
        assert_eq!(Filter::new("全部", &[]).spec, "*.*");
    }
}
