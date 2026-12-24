//! 篮子（basket）动态控件的内核：文件占用、唯一标识符、内存缓冲与三种读写方式。
//!
//! 外观、命中与拖放事件在 `view::basket` 与 `app_layout` 里；这里只管文件本身：
//! - 拖入的普通文件用独占写共享方式占用（其它程序只读），直到 `discard` / `clear`；
//! - 每个文件有唯一标识符（字符串），内部用 `HashMap` 登记；
//! - `read_file` / `save_file` 之前要先 `pick_up`；
//! - `save_file` 只改内存，`synchronize` / `discard(true)` 才写进文件系统；
//! - 同步前核对文件系统路径仍在且还是原文件，否则抛 [`BasketError::FileNotFound`]。

mod file;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

use file::BasketFile;
pub use file::{
    BasketError, BasketFileData, BasketFileInfo, BasketIoMode, BasketStream, BasketWarning,
};

/// 一次拖放文件进篮子的结果：成功收下的文件与被忽略时产生的警告。
#[derive(Debug, Default)]
pub struct BasketDropResult {
    /// 成功放进去的文件（按拖入顺序）。
    pub accepted: Vec<BasketFileInfo>,

    /// 被忽略文件的警告（例如文件已被其它程序占用）。
    pub warnings: Vec<BasketWarning>,
}

/// 一个篮子控件持有的文件集合与配置。
pub struct Basket {
    max_capacity: u16,
    filter: Vec<String>,
    files: HashMap<String, BasketFile>,
    order: Vec<String>,
    picked: Option<String>,
    next_id: u64,
}

impl fmt::Debug for Basket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Basket")
            .field("max_capacity", &self.max_capacity)
            .field("filter", &self.filter)
            .field("files", &self.order)
            .field("picked", &self.picked)
            .finish_non_exhaustive()
    }
}

impl Basket {
    /// 建一个空篮子；`max_capacity` 缺省 1，`0` = 禁用（不接收拖入）。
    pub fn new(max_capacity: u16, filter: Vec<String>) -> Self {
        Self {
            max_capacity,
            filter: normalize_filter(filter),
            files: HashMap::new(),
            order: Vec::new(),
            picked: None,
            next_id: 0,
        }
    }

    /// 最大文件数；`0` 表示禁用。
    pub fn max_capacity(&self) -> u16 {
        self.max_capacity
    }

    /// 修改最大文件数（`0` = 禁用）；只影响之后新拖入的文件，已在篮子里的文件不受影响。
    pub fn set_max_capacity(&mut self, max_capacity: u16) {
        self.max_capacity = max_capacity;
    }

    /// 文件过滤器的规范化列表（小写扩展名，不含点 / `*.` 前缀）。
    pub fn filter(&self) -> &[String] {
        &self.filter
    }

    /// 替换文件过滤器；空列表 = 接受任何文件。
    pub fn set_filter(&mut self, filter: Vec<String>) {
        self.filter = normalize_filter(filter);
    }

    /// 篮子是否被禁用（`max_capacity == 0`）。
    pub fn is_disabled(&self) -> bool {
        self.max_capacity == 0
    }

    /// 当前文件数。
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// 当前是否为空。
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// 篮子里所有文件的快照（按拖入顺序）。
    pub fn files(&self) -> Vec<BasketFileInfo> {
        self.order
            .iter()
            .filter_map(|id| self.files.get(id))
            .map(BasketFile::info)
            .collect()
    }

    /// 当前拿出的文件标识符。
    pub fn picked(&self) -> Option<&str> {
        self.picked.as_deref()
    }

    /// 文件是否在篮子里。
    pub fn contains(&self, id: &str) -> bool {
        self.files.contains_key(id)
    }

    /// 接收一批被拖入的文件：先按容量与过滤器筛，再逐个尝试占用。
    ///
    /// 被其它程序占用的文件会被忽略并在结果里带一条警告；不符合过滤器、篮子已满 / 禁用、
    /// 不是普通文件或其它打开失败的文件直接跳过。
    pub fn drop_files(&mut self, paths: &[PathBuf]) -> BasketDropResult {
        let mut result = BasketDropResult::default();
        if self.max_capacity == 0 {
            return result;
        }
        for path in paths {
            if self.files.len() >= usize::from(self.max_capacity) {
                break;
            }
            if !self.accepts_path(path) {
                continue;
            }
            let id = self.allocate_id();
            match BasketFile::open(id.clone(), path) {
                Ok(file) => {
                    let info = file.info();
                    self.order.push(id.clone());
                    self.files.insert(id, file);
                    result.accepted.push(info);
                }
                Err(BasketError::Occupied(path)) => result.warnings.push(BasketWarning {
                    path,
                    message: "文件正被其它程序占用，已跳过".to_owned(),
                }),
                Err(_) => {}
            }
        }
        result
    }

    /// 丢弃一个文件并释放占用；`save_changes == true` 时先把内存里的更改同步到文件系统。
    pub fn discard(&mut self, id: &str, save_changes: bool) -> Result<(), BasketError> {
        if save_changes {
            self.file_mut(id)?.synchronize()?;
        } else {
            self.file_mut(id)?;
        }
        self.files.remove(id);
        self.order.retain(|item| item != id);
        if self.picked.as_deref() == Some(id) {
            self.picked = None;
        }
        Ok(())
    }

    /// 取消该文件在内存里的更改并重新从文件系统加载。
    pub fn reload(&mut self, id: &str) -> Result<(), BasketError> {
        self.file_mut(id)?.reload()
    }

    /// 清除篮子里的全部文件；`save_changes == true` 时先逐个保存，任何一个保存失败就保留全部文件并返回错误。
    pub fn clear(&mut self, save_changes: bool) -> Result<(), BasketError> {
        if save_changes {
            for id in &self.order {
                if let Some(file) = self.files.get_mut(id) {
                    file.synchronize()?;
                }
            }
        }
        self.files.clear();
        self.order.clear();
        self.picked = None;
        Ok(())
    }

    /// 把文件按当前逻辑内容复制一份到 `destination`（必须是绝对路径）；不改变篮子里的文件与占用。
    pub fn clone_to_file(&mut self, id: &str, destination: &Path) -> Result<(), BasketError> {
        self.file_mut(id)?.clone_to_file(destination)
    }

    /// 拿出（选中）一个文件，供之后的 `read_file` / `save_file` 使用。
    pub fn pick_up(&mut self, id: &str) -> Result<(), BasketError> {
        if !self.files.contains_key(id) {
            return Err(BasketError::UnknownFile(id.to_owned()));
        }
        self.picked = Some(id.to_owned());
        Ok(())
    }

    /// 读取当前拿出文件，按 `mode` 返回数据流 / 纯文本 / 二进制。
    pub fn read_file(&mut self, mode: BasketIoMode) -> Result<BasketFileData, BasketError> {
        let id = self.picked.clone().ok_or(BasketError::NoPickedFile)?;
        self.file_mut(&id)?.read_data(mode)
    }

    /// 把数据写进当前拿出文件的内存缓冲，不立即落盘；`mode` 必须与 `data` 的种类一致。
    pub fn save_file(
        &mut self,
        mode: BasketIoMode,
        data: BasketFileData,
    ) -> Result<(), BasketError> {
        let actual = data.mode();
        if actual != mode {
            return Err(BasketError::ModeMismatch {
                expected: mode,
                actual,
            });
        }
        let id = self.picked.clone().ok_or(BasketError::NoPickedFile)?;
        self.file_mut(&id)?.write_memory(data.into_bytes());
        Ok(())
    }

    /// 把该文件写在内存里的更改同步到文件系统；同步前核对路径仍在且还是原文件。
    pub fn synchronize(&mut self, id: &str) -> Result<(), BasketError> {
        self.file_mut(id)?.synchronize()
    }

    fn file_mut(&mut self, id: &str) -> Result<&mut BasketFile, BasketError> {
        self.files
            .get_mut(id)
            .ok_or_else(|| BasketError::UnknownFile(id.to_owned()))
    }

    fn allocate_id(&mut self) -> String {
        loop {
            self.next_id = self.next_id.saturating_add(1);
            let id = format!("file-{}", self.next_id);
            if !self.files.contains_key(&id) {
                return id;
            }
        }
    }

    fn accepts_path(&self, path: &Path) -> bool {
        if self.filter.is_empty() || self.filter.iter().any(|item| item == "*") {
            return true;
        }
        let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
            return false;
        };
        let extension = extension
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase();
        self.filter.iter().any(|item| item == &extension)
    }
}

fn normalize_filter(filter: Vec<String>) -> Vec<String> {
    filter
        .into_iter()
        .map(|entry| {
            let entry = entry.trim().to_ascii_lowercase();
            if entry == "*" {
                return entry;
            }
            entry
                .trim_start_matches("*.")
                .trim_start_matches('.')
                .to_owned()
        })
        .filter(|entry| !entry.is_empty())
        .collect()
}
