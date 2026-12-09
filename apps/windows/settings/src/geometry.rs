//! 设置窗口的位置 / 尺寸记忆：`%LOCALAPPDATA%\CloudIME\settings-window.json`（本机状态）。
//!
//! 和旧 WinUI 版本用同一份「本机状态」位置：旧文件是 `.toml`（x / y 为外框、width / height 为客户区 DIP），
//! 迁移后改用 `.json`，x / y 改成 CloudUI 的**客户区（不含阴影白边）左上角**物理像素，尺寸仍是 DIP。
//! 旧 `.toml` 不再读取，首次启动按 `app.json` 的默认尺寸居中，用户拖一次就会记到新文件。
//!
//! 位置恢复沿用 `cloud_ui::placement::restore`：坐标不在任何显示器上（换屏 / 拔副屏）就回到居中。
//! 尺寸只做上限 / 下限检查；超出工作区时由窗口自己夹到屏幕内。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// 客户区尺寸的合理范围（DIP）。
const MIN_SIZE: (f32, f32) = (240.0, 180.0);
const MAX_SIZE: f32 = 20000.0;

/// 位置（物理像素）的合理上限：正常虚拟桌面远小于此。
const MAX_POSITION: i32 = 32768;

/// 上次的窗口几何。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct Geometry {
    /// 客户区（不含阴影白边）左上角，物理像素。
    pub(crate) x: i32,
    /// 客户区左上角纵坐标，物理像素。
    pub(crate) y: i32,
    /// 客户区宽度（DIP）。
    pub(crate) width: f32,
    /// 客户区高度（DIP）。
    pub(crate) height: f32,
}

/// 几何文件；拿不到 LOCALAPPDATA 时返回 `None`，记忆功能静默失效。
pub(crate) fn path() -> Option<PathBuf> {
    cloudime_platform::dirs::settings_window_path().map(|path| path.with_extension("json"))
}

/// 启动时恢复位置：文件不存在、内容坏了、坐标不在显示器上都返回 `None`。
pub(crate) fn restore_position() -> Option<(i32, i32)> {
    cloud_ui::placement::restore(&path()?)
}

impl Geometry {
    /// 读上次的几何；数据离奇（负数、过大、非有限）就当没记录。
    pub(crate) fn load() -> Option<Self> {
        let source = std::fs::read_to_string(path()?).ok()?;
        let geometry: Self = serde_json::from_str(&source).ok()?;
        geometry.sane().then_some(geometry)
    }

    fn sane(self) -> bool {
        let size_ok = |value: f32, min: f32| value.is_finite() && value >= min && value <= MAX_SIZE;
        size_ok(self.width, MIN_SIZE.0)
            && size_ok(self.height, MIN_SIZE.1)
            && self.x.abs() <= MAX_POSITION
            && self.y.abs() <= MAX_POSITION
    }

    /// 写回几何；失败只记日志，不影响关闭。
    pub(crate) fn save(self) {
        let Some(path) = path() else {
            return;
        };
        let Ok(text) = serde_json::to_string_pretty(&self) else {
            return;
        };
        if let Err(error) = cloudime_core::storage::write_atomic_str(&path, &text) {
            crate::log::warn(format!("写窗口几何失败：{error}"));
        }
    }
}
