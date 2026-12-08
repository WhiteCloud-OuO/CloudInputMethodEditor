//! 窗口位置记忆：把上次可见界面（客户区，不含阴影白边）左上角存进调用方指定的小 JSON 文件。
//!
//! 文件内容只有 `{"x": 120, "y": 80}`，坐标是物理像素、相对虚拟桌面。
//! 读写都走普通文件 API，路径由应用决定（例如 `%LOCALAPPDATA%\应用名\window.json`）。
//!
//! 恢复时会检查坐标是否还落在某台显示器上：换了显示器布局、拔掉副屏之后，
//! 旧坐标会失效并退回 `None`，让窗口回到工作区居中。

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// 位置记忆文件里保存的坐标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct StoredPosition {
    x: i32,
    y: i32,
}

/// 读取记录的位置；文件不存在或内容损坏时返回 `None`。
pub fn load(path: &Path) -> Option<(i32, i32)> {
    let text = fs::read_to_string(path).ok()?;
    let stored: StoredPosition = serde_json::from_str(&text).ok()?;
    Some((stored.x, stored.y))
}

/// 读取位置并确认它仍在某台显示器上；启动时恢复窗口用。
pub fn restore(path: &Path) -> Option<(i32, i32)> {
    let position = load(path)?;
    crate::monitor::position_on_monitor(position).then_some(position)
}

/// 把位置写回文件；父目录不存在时自动创建。
pub fn save(path: &Path, position: (i32, i32)) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string(&StoredPosition {
        x: position.0,
        y: position.1,
    })
    .map_err(io::Error::other)?;
    fs::write(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "cloud-ui-placement-{}-{name}.json",
            std::process::id()
        ))
    }

    #[test]
    fn save_then_load_roundtrips() {
        let path = temp_path("roundtrip");
        save(&path, (-1200, 340)).unwrap();
        assert_eq!(load(&path), Some((-1200, 340)));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn save_creates_parent_directories() {
        let path = temp_path("nested").join("nested").join("window.json");
        save(&path, (12, 34)).unwrap();
        assert_eq!(load(&path), Some((12, 34)));
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn load_ignores_missing_or_broken_files() {
        let missing = temp_path("missing");
        let _ = fs::remove_file(&missing);
        assert_eq!(load(&missing), None);

        let broken = temp_path("broken");
        fs::write(&broken, "not json").unwrap();
        assert_eq!(load(&broken), None);
        let _ = fs::remove_file(&broken);
    }

    #[test]
    fn restore_rejects_positions_off_every_monitor() {
        let path = temp_path("offscreen");
        save(&path, (i32::MIN, i32::MIN)).unwrap();
        assert_eq!(restore(&path), None);
        let _ = fs::remove_file(&path);
    }
}
