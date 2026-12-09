//! 设置程序的配置读写：统一 `config.toml` 路径与失败日志。
//!
//! 页面只调用这里的 `load` / `set_value`；Server 在运行期间按 mtime 热加载，不需要额外通知。

use std::path::PathBuf;

use cloudime_platform::Config;

/// `%APPDATA%\CloudIME\config.toml`；取不到 `APPDATA` 退回工作目录。
pub(crate) fn path() -> PathBuf {
    cloudime_platform::dirs::config_path().unwrap_or_else(|| PathBuf::from("config.toml"))
}

/// 读配置；读不出来就退回缺省值，并记一条日志。
pub(crate) fn load() -> Config {
    match Config::load(&path()) {
        Ok(config) => config,
        Err(error) => {
            crate::log::warn(format!("读取 config.toml 失败：{error}"));
            Config::default()
        }
    }
}

/// 写一个配置值（保留注释）；失败返回给页面显示。
pub(crate) fn set_value(
    section: &str,
    key: &str,
    value: impl Into<toml_edit::Value>,
) -> Result<(), String> {
    Config::set_value(&path(), section, key, value).map_err(|error| {
        crate::log::warn(format!("保存 [{section}] {key} 失败：{error}"));
        format!("保存失败：{error}")
    })
}

/// 写一个字符串数组（保留注释）。
pub(crate) fn set_array(section: &str, key: &str, values: &[String]) -> Result<(), String> {
    Config::set_array(&path(), section, key, values).map_err(|error| {
        crate::log::warn(format!("保存 [{section}] {key} 失败：{error}"));
        format!("保存失败：{error}")
    })
}
