//! 脚本窗口布局文件（JSON）：只做顶层检查并读取 CloudUI AppLayout 的窗口尺寸。
//!
//! 布局解析本身在 CloudUI 宿主线程上由 `AppLayout::load` 完成；脚本侧只读
//! `window.size`，好让 `win.width` / `win.height` 与布局文件保持一致。

use std::path::Path;

use serde_json::Value;

/// 布局文件最大字节数：控件描述是文本，4 MB 已经足够复杂面板。
const MAX_LAYOUT_BYTES: u64 = 4 * 1024 * 1024;

/// 读一份 CloudUI AppLayout JSON 的 `window.size`；不是 AppLayout 时明确报错。
pub(crate) fn app_size(path: &Path) -> mlua::Result<Option<(f32, f32)>> {
    let value = read_value(path)?;
    let Some(root) = value.as_object() else {
        return Err(error(path, "布局根必须是对象（顶层 window + page）"));
    };
    let is_app = root.get("window").is_some_and(Value::is_object) && root.contains_key("page");
    if !is_app {
        let legacy = root.get("version").and_then(Value::as_u64) == Some(2);
        return Err(error(
            path,
            if legacy {
                "旧 v2 页面树布局已退役，请改成 CloudUI AppLayout（顶层 window + page）"
            } else {
                "不是 CloudUI AppLayout（顶层要同时有 window 和 page）；旧 v1 元素表布局已退役"
            },
        ));
    }
    let size = root
        .get("window")
        .and_then(|window| window.get("size"))
        .and_then(Value::as_array)
        .filter(|size| size.len() == 2)
        .and_then(|size| Some((size[0].as_f64()?, size[1].as_f64()?)))
        .map(|(width, height)| (width as f32, height as f32))
        .filter(|(width, height)| *width > 0.0 && *height > 0.0);
    Ok(size)
}

fn error(path: &Path, message: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!("布局文件 {}：{message}", path.display()))
}

fn read_value(path: &Path) -> mlua::Result<Value> {
    let metadata = std::fs::metadata(path).map_err(|error| {
        mlua::Error::RuntimeError(format!("读不了布局文件 {}：{error}", path.display()))
    })?;
    if metadata.len() > MAX_LAYOUT_BYTES {
        return Err(mlua::Error::RuntimeError(format!(
            "布局文件 {} 太大（{} 字节，上限 {MAX_LAYOUT_BYTES}）",
            path.display(),
            metadata.len()
        )));
    }
    let text = std::fs::read_to_string(path).map_err(|error| {
        mlua::Error::RuntimeError(format!("读不了布局文件 {}：{error}", path.display()))
    })?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    serde_json::from_str(text).map_err(|error| {
        mlua::Error::RuntimeError(format!(
            "布局文件 {} 不是合法 JSON：{error}",
            path.display()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::app_size;
    use serde_json::json;

    fn temp_file(name: &str, value: &serde_json::Value) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("cloudime-script-layout-file");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        path
    }

    #[test]
    fn reads_the_window_size_from_an_app_layout() {
        let path = temp_file(
            "app.json",
            &json!({ "window": { "size": [320, 200] }, "page": { "type": "page" } }),
        );
        assert_eq!(app_size(&path).unwrap(), Some((320.0, 200.0)));
    }

    #[test]
    fn rejects_legacy_layouts() {
        let v1 = temp_file(
            "v1.json",
            &json!({ "width": 10, "height": 20, "controls": [] }),
        );
        assert!(app_size(&v1).unwrap_err().to_string().contains("v1"));
        let v2 = temp_file("v2.json", &json!({ "version": 2, "page": {} }));
        assert!(app_size(&v2).unwrap_err().to_string().contains("v2"));
    }
}
