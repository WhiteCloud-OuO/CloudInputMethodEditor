//! MCP Server 的读写管理实现：配置、词库、短语、翻译词典、形码、双键拼音与配置备份。

pub mod backup;
pub mod common;
pub mod config;
pub mod double_pinyin;
pub mod phrase;
pub mod shape_code;
pub mod translate;
pub mod word_bank;

#[cfg(test)]
mod tests;
