//! 可下载释义表：索引、下载、校验与安装。
//!
//! 数据文件来自青简词库仓库的 Release；云朵仓库只放一个小索引
//!（`assets/glossary/index.json`）。安装后是 `.qj`，翻译 Tip 的
//! `cloudime-translate::Glossary` 直接打开。

mod error;
mod fetch;
mod index;
mod install;

pub use error::Error;
pub use fetch::{fetch_index, index_urls, load_cached_index, save_cached_index};
pub use index::{Entry, Index, builtin_index};
pub use install::{Installed, install, installed_version, is_installed, remove};
