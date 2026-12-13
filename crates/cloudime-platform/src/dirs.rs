//! Windows 上用户目录的约定，Server / TSF DLL / 设置程序三处共用：
//!
//! - **数据** `%APPDATA%\CloudIME`：配置、密钥、学习数据、统计、输入日志（漫游目录，跟着账户走）。
//! - **日志** `%LOCALAPPDATA%\CloudIME\logs`：三个进程的运行日志都在这一个目录里，
//!   `server.<日期>.log` / `tsf.<日期>.log` / `settings.<日期>.log`，用户反馈问题时整个目录打包即可。
//!   放本机目录有两个原因：日志本来就是这台机器的东西，不该跟账户漫游；DLL 被加载进
//!   AppContainer 应用（任务栏搜索 / 设置）时写不了漫游目录，Server 启动时会给这个目录授权。
//! - **本机状态** `%LOCALAPPDATA%\CloudIME`：现在只有设置窗口的位置 / 尺寸
//!   （[`settings_window_path`]）——与日志同理，换机器不该带着走，删掉即回到默认。
//! - **缓存** `%LOCALAPPDATA%\CloudIME\cache`：模型优化后的计算图（[`cache_dir`]），删掉会重建。
//!
//! 只查环境变量、不碰系统 API（拿不到为 `None`）。

use std::path::PathBuf;

/// 用户数据目录 `%APPDATA%\CloudIME`。
pub fn user_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|base| PathBuf::from(base).join("CloudIME"))
}

/// 配置文件 `%APPDATA%\CloudIME\config.toml`。
pub fn config_path() -> Option<PathBuf> {
    user_dir().map(|dir| dir.join("config.toml"))
}

/// 运行日志目录 `%LOCALAPPDATA%\CloudIME\logs`，不负责创建。
pub fn log_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("CloudIME").join("logs"))
}

/// 设置窗口的位置 / 尺寸 `%LOCALAPPDATA%\CloudIME\settings-window.toml`，不负责创建。
/// 只有设置程序读写；删掉就回到缺省位置与尺寸（见设置程序 `panel::window`）。
pub fn settings_window_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| {
        PathBuf::from(base)
            .join("CloudIME")
            .join("settings-window.toml")
    })
}

/// 模型缓存目录 `%LOCALAPPDATA%\CloudIME\cache`，不负责创建。放本机目录：优化图与机器上的
/// `onnxruntime.dll` 版本绑定，换机器 / 换运行库都应重建，跟着账户漫游没有意义。
pub fn cache_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("CloudIME").join("cache"))
}

/// 用户下载的释义表目录 `%LOCALAPPDATA%\CloudIME\LocalDictionary`，不负责创建。
/// 放本机目录：释义表可以重新下载，不必跟着漫游配置走，也避免几门语言把漫游目录撑大。
pub fn local_dictionary_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join("CloudIME").join("LocalDictionary"))
}

/// 释义表索引缓存 `%LOCALAPPDATA%\CloudIME\cache\glossary-index.json`。
pub fn glossary_index_cache_path() -> Option<PathBuf> {
    cache_dir().map(|dir| dir.join("glossary-index.json"))
}

/// 用户释义表目录的快照（路径、修改时间、长度）：设置页下载 / 替换文件后，
/// Server 靠它发现并重装当前词典。目录不在就是空。
pub fn local_dictionary_snapshot() -> Vec<(PathBuf, Option<std::time::SystemTime>, u64)> {
    let Some(dir) = local_dictionary_dir() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<(PathBuf, Option<std::time::SystemTime>, u64)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            if !metadata.is_file() {
                return None;
            }
            Some((entry.path(), metadata.modified().ok(), metadata.len()))
        })
        .collect();
    files.sort();
    files
}
