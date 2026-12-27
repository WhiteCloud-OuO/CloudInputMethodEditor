//! 管理工具共用的参数校验与文件写出。

use std::path::{Component, Path, PathBuf};

/// 分页条数：缺省值与上限。
pub fn limit_of(limit: Option<usize>, default: usize, max: usize) -> usize {
    limit.unwrap_or(default).clamp(1, max)
}

/// 必填字符串参数。
pub fn required<'a>(value: Option<&'a str>, field: &str) -> Result<&'a str, String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("缺少参数 {field}"))
}

/// 单个文件名（不能带目录、盘符或 `..`）。
pub fn safe_file_name(value: &str, field: &str) -> Result<String, String> {
    let name = value.trim();
    if name.is_empty() {
        return Err(format!("{field} 不能为空"));
    }
    if name == "." || name == ".." || name.contains(['/', '\\', ':', '\0']) {
        return Err(format!("{field} 必须是单个文件名，不能带路径：{value}"));
    }
    Ok(name.to_owned())
}

/// 相对路径（只允许普通组件，如 `table.tsv` / `banks/foo.tsv`）。
pub fn relative_file(value: &str, field: &str) -> Result<PathBuf, String> {
    let text = value.trim().replace('\\', "/");
    if text.is_empty() {
        return Err(format!("{field} 不能为空"));
    }
    let path = Path::new(&text);
    if path.is_absolute() {
        return Err(format!("{field} 必须是相对路径：{value}"));
    }
    let mut relative = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => relative.push(part),
            _ => return Err(format!("{field} 不能包含 . 或 ..：{value}")),
        }
    }
    if relative.as_os_str().is_empty() {
        return Err(format!("{field} 不能为空"));
    }
    Ok(relative)
}

/// 原子写文本文件（先建目录）。
pub fn write_text(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("创建目录 {} 失败：{error}", parent.display()))?;
    }
    cloudime_core::storage::write_atomic_str(path, text)
        .map_err(|error| format!("写入 {} 失败：{error}", path.display()))
}
