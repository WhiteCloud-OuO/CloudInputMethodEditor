//! 篮子里的单个文件：占用句柄、内存缓冲、三种读写方式与错误类型。
//!
//! 文件被放进篮子时用 `CreateFileW` 以「读写权限 + 只允许别人读」的共享方式打开并一直持有
//! 句柄：其它程序仍可只读打开，但不能写入或删除 / 移动它，直到 [`super::Basket::discard`] /
//! [`super::Basket::clear`]（或篮子自身被丢弃）释放句柄。

use std::fmt;
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_LOCK_VIOLATION, ERROR_PATH_NOT_FOUND,
    ERROR_SHARING_VIOLATION, GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle, OPEN_EXISTING,
};
use windows::core::{Error as WindowsError, PCWSTR};

/// 读写文件时的三种形式：数据流 / 纯文本 / 二进制。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BasketIoMode {
    /// 数据流：读写一个带游标的字节流 [`BasketStream`]。
    Stream,

    /// 纯文本：UTF-8 字符串。
    Text,

    /// 二进制：原始字节数组。
    Binary,
}

impl BasketIoMode {
    /// 脚本 / 配置里常见的字符串写法：`stream` / `text` / `binary`。
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "stream" => Some(Self::Stream),
            "text" => Some(Self::Text),
            "binary" => Some(Self::Binary),
            _ => None,
        }
    }

    /// 规范名称。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stream => "stream",
            Self::Text => "text",
            Self::Binary => "binary",
        }
    }
}

impl fmt::Display for BasketIoMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// 篮子里的文件数据流：在内存里的字节缓冲上实现 `Read + Write + Seek`，
/// 位置由游标维护，写完要调用 [`Basket::save_file`](super::Basket::save_file) 才进入文件的内存缓冲。
#[derive(Debug, Clone, Default)]
pub struct BasketStream {
    cursor: Cursor<Vec<u8>>,
}

impl BasketStream {
    /// 用一段字节建流，游标在开头。
    pub fn new(data: impl Into<Vec<u8>>) -> Self {
        Self {
            cursor: Cursor::new(data.into()),
        }
    }

    /// 用文本的 UTF-8 字节建流。
    pub fn from_text(text: impl AsRef<str>) -> Self {
        Self::new(text.as_ref().as_bytes().to_vec())
    }

    /// 当前缓冲的全部字节（不包含游标位置）。
    pub fn as_bytes(&self) -> &[u8] {
        self.cursor.get_ref()
    }

    /// 当前字节长度。
    pub fn len(&self) -> usize {
        self.cursor.get_ref().len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.cursor.get_ref().is_empty()
    }

    /// 当前游标位置。
    pub fn position(&self) -> u64 {
        self.cursor.position()
    }

    /// 设置游标位置（可以超过末尾，之后的写入会补齐中间字节）。
    pub fn set_position(&mut self, position: u64) {
        self.cursor.set_position(position);
    }

    /// 取回整段缓冲，丢弃游标。
    pub fn into_bytes(self) -> Vec<u8> {
        self.cursor.into_inner()
    }
}

impl Read for BasketStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.cursor.read(buffer)
    }
}

impl Write for BasketStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.cursor.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.cursor.flush()
    }
}

impl Seek for BasketStream {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.cursor.seek(position)
    }
}

/// 一次 `read_file` 返回的数据，或传给 `save_file` 的数据。
#[derive(Debug, Clone)]
pub enum BasketFileData {
    /// 数据流。
    Stream(BasketStream),

    /// 纯文本（UTF-8）。
    Text(String),

    /// 二进制字节。
    Binary(Vec<u8>),
}

impl BasketFileData {
    /// 这份数据属于哪一种读写形式。
    pub fn mode(&self) -> BasketIoMode {
        match self {
            Self::Stream(_) => BasketIoMode::Stream,
            Self::Text(_) => BasketIoMode::Text,
            Self::Binary(_) => BasketIoMode::Binary,
        }
    }

    /// 统一转成字节（纯文本取 UTF-8 字节，流取整个缓冲）。
    pub fn into_bytes(self) -> Vec<u8> {
        match self {
            Self::Stream(stream) => stream.into_bytes(),
            Self::Text(text) => text.into_bytes(),
            Self::Binary(bytes) => bytes,
        }
    }

    /// 按指定形式把字节包装成数据；纯文本形式要求合法 UTF-8。
    pub fn from_bytes(mode: BasketIoMode, bytes: Vec<u8>) -> Result<Self, BasketError> {
        match mode {
            BasketIoMode::Stream => Ok(Self::Stream(BasketStream::new(bytes))),
            BasketIoMode::Text => String::from_utf8(bytes)
                .map(Self::Text)
                .map_err(|_| BasketError::InvalidUtf8),
            BasketIoMode::Binary => Ok(Self::Binary(bytes)),
        }
    }
}

/// 篮子里一个文件的信息快照：唯一标识符、路径与文件名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BasketFileInfo {
    /// 文件在篮子里的唯一标识符（字符串）。
    pub id: String,

    /// 文件的绝对路径 / 拖入时的路径。
    pub path: PathBuf,

    /// 文件名（不含目录）。
    pub name: String,
}

/// 文件被拒绝进入篮子时的警告（目前只在文件被其它程序占用时产出）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BasketWarning {
    /// 被忽略的文件路径。
    pub path: PathBuf,

    /// 给人的说明。
    pub message: String,
}

/// 篮子文件操作可能返回的异常。
#[derive(Debug)]
pub enum BasketError {
    /// 找不到指定名字的篮子（`AppLayout` 便捷方法用）。
    UnknownBasket(String),

    /// 篮子里没有这个标识符的文件。
    UnknownFile(String),

    /// `read_file` / `save_file` 之前没有先 `pick_up`。
    NoPickedFile,

    /// 篮子被禁用（`max_capacity == 0`）。
    Disabled,

    /// 篮子已满。
    Full,

    /// 文件不符合篮子过滤器。
    FilterRejected(PathBuf),

    /// 拖入的不是普通文件。
    NotAFile(PathBuf),

    /// 文件已被其它程序占用（共享冲突）。
    Occupied(PathBuf),

    /// 文件在文件系统里被删除或移动了（同步前核对路径身份失败）。
    FileNotFound(PathBuf),

    /// 副本目标必须是绝对路径。
    NotAbsolute(PathBuf),

    /// 读写形式与传入的数据种类不一致。
    ModeMismatch {
        expected: BasketIoMode,
        actual: BasketIoMode,
    },

    /// 以纯文本读取时不是合法 UTF-8。
    InvalidUtf8,

    /// 其它文件系统错误。
    Io {
        /// 出错的文件路径（能确定时）。
        path: Option<PathBuf>,
        /// 错误说明。
        message: String,
    },
}

impl BasketError {
    fn io(path: &Path, error: impl fmt::Display) -> Self {
        Self::Io {
            path: Some(path.to_path_buf()),
            message: error.to_string(),
        }
    }
}

impl fmt::Display for BasketError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownBasket(name) => write!(formatter, "找不到名为「{name}」的篮子"),
            Self::UnknownFile(id) => write!(formatter, "篮子里没有标识符为「{id}」的文件"),
            Self::NoPickedFile => formatter.write_str("还没有拿出文件，请先调用 pick_up"),
            Self::Disabled => formatter.write_str("篮子已禁用（max_capacity = 0）"),
            Self::Full => formatter.write_str("篮子已满"),
            Self::FilterRejected(path) => {
                write!(formatter, "文件不符合篮子过滤器：{}", path.display())
            }
            Self::NotAFile(path) => write!(formatter, "不是普通文件：{}", path.display()),
            Self::Occupied(path) => write!(formatter, "文件正被其它程序占用：{}", path.display()),
            Self::FileNotFound(path) => write!(formatter, "文件未找到：{}", path.display()),
            Self::NotAbsolute(path) => {
                write!(formatter, "副本目标必须是绝对路径：{}", path.display())
            }
            Self::ModeMismatch { expected, actual } => {
                write!(
                    formatter,
                    "读写形式不匹配：需要 {expected}，给的是 {actual}"
                )
            }
            Self::InvalidUtf8 => formatter.write_str("文件内容不是合法的 UTF-8 文本"),
            Self::Io {
                path: Some(path),
                message,
            } => write!(formatter, "{}：{message}", path.display()),
            Self::Io {
                path: None,
                message,
            } => formatter.write_str(message),
        }
    }
}

impl std::error::Error for BasketError {}

/// 文件身份（卷序列号 + 文件索引），用于同步前确认路径还指向原来那个文件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    volume: u32,
    index_high: u32,
    index_low: u32,
}

impl FileIdentity {
    fn from_handle(handle: HANDLE) -> Result<Self, WindowsError> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(handle, &mut info) }?;
        Ok(Self {
            volume: info.dwVolumeSerialNumber,
            index_high: info.nFileIndexHigh,
            index_low: info.nFileIndexLow,
        })
    }
}

pub(super) struct BasketFile {
    pub(super) id: String,
    pub(super) path: PathBuf,
    pub(super) name: String,
    handle: File,
    identity: FileIdentity,
    memory: Option<Vec<u8>>,
    dirty: bool,
}

impl BasketFile {
    /// 以「占用」方式打开并登记一个文件：本进程可读写，其它程序只读。
    pub(super) fn open(id: String, path: &Path) -> Result<Self, BasketError> {
        let metadata = std::fs::metadata(path).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                BasketError::FileNotFound(path.to_path_buf())
            } else {
                BasketError::io(path, error)
            }
        })?;
        if !metadata.is_file() {
            return Err(BasketError::NotAFile(path.to_path_buf()));
        }
        let wide = wide_path(path);
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .map_err(|error| open_error(path, error))?;
        let identity = match FileIdentity::from_handle(handle) {
            Ok(identity) => identity,
            Err(error) => {
                let _ = unsafe { CloseHandle(handle) };
                return Err(BasketError::io(path, error));
            }
        };
        let handle = unsafe { File::from_raw_handle(handle.0) };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(Self {
            id,
            path: path.to_path_buf(),
            name,
            handle,
            identity,
            memory: None,
            dirty: false,
        })
    }

    pub(super) fn info(&self) -> BasketFileInfo {
        BasketFileInfo {
            id: self.id.clone(),
            path: self.path.clone(),
            name: self.name.clone(),
        }
    }

    /// 读文件前确保内存里有当前逻辑内容（磁盘原样，或 `save_file` 写过的内存）。
    pub(super) fn ensure_loaded(&mut self) -> Result<(), BasketError> {
        if self.memory.is_none() {
            let bytes = self.read_handle()?;
            self.memory = Some(bytes);
        }
        Ok(())
    }

    pub(super) fn bytes(&mut self) -> Result<&[u8], BasketError> {
        self.ensure_loaded()?;
        Ok(self.memory.as_deref().unwrap_or(&[]))
    }

    pub(super) fn read_data(&mut self, mode: BasketIoMode) -> Result<BasketFileData, BasketError> {
        let bytes = self.bytes()?.to_vec();
        BasketFileData::from_bytes(mode, bytes)
    }

    /// 只改内存缓冲，不落盘；等 `synchronize` / `discard(true)` 才写进文件系统。
    pub(super) fn write_memory(&mut self, bytes: Vec<u8>) {
        self.memory = Some(bytes);
        self.dirty = true;
    }

    /// 取消所有内存更改，重新从文件句柄读一遍。
    pub(super) fn reload(&mut self) -> Result<(), BasketError> {
        let bytes = self.read_handle()?;
        self.memory = Some(bytes);
        self.dirty = false;
        Ok(())
    }

    /// 同步到文件系统：先确认路径还指向原来那个文件（被删除 / 移动 / 替换则返回
    /// [`BasketError::FileNotFound`]），再把内存缓冲写回去。
    pub(super) fn synchronize(&mut self) -> Result<(), BasketError> {
        self.verify_path()?;
        if !self.dirty {
            return Ok(());
        }
        let bytes = self.memory.as_deref().unwrap_or(&[]).to_vec();
        self.write_handle(&bytes)?;
        self.dirty = false;
        Ok(())
    }

    pub(super) fn clone_to_file(&mut self, destination: &Path) -> Result<(), BasketError> {
        if !destination.is_absolute() {
            return Err(BasketError::NotAbsolute(destination.to_path_buf()));
        }
        let bytes = self.bytes()?.to_vec();
        std::fs::write(destination, bytes).map_err(|error| BasketError::io(destination, error))
    }

    fn read_handle(&mut self) -> Result<Vec<u8>, BasketError> {
        self.handle
            .seek(SeekFrom::Start(0))
            .map_err(|error| BasketError::io(&self.path, error))?;
        let mut bytes = Vec::new();
        self.handle
            .read_to_end(&mut bytes)
            .map_err(|error| BasketError::io(&self.path, error))?;
        Ok(bytes)
    }

    fn write_handle(&mut self, bytes: &[u8]) -> Result<(), BasketError> {
        self.handle
            .seek(SeekFrom::Start(0))
            .map_err(|error| BasketError::io(&self.path, error))?;
        self.handle
            .set_len(0)
            .map_err(|error| BasketError::io(&self.path, error))?;
        self.handle
            .write_all(bytes)
            .map_err(|error| BasketError::io(&self.path, error))?;
        self.handle
            .flush()
            .map_err(|error| BasketError::io(&self.path, error))?;
        self.handle
            .sync_all()
            .map_err(|error| BasketError::io(&self.path, error))?;
        Ok(())
    }

    /// 路径现在打开后是否仍是同一个文件：被删 / 移走 / 换成别的文件都算文件未找到。
    fn verify_path(&self) -> Result<(), BasketError> {
        let wide = wide_path(&self.path);
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .map_err(|error| {
            if is_not_found(&error) {
                BasketError::FileNotFound(self.path.clone())
            } else {
                BasketError::io(&self.path, error)
            }
        })?;
        let identity = FileIdentity::from_handle(handle);
        let _ = unsafe { CloseHandle(handle) };
        let identity = identity.map_err(|error| BasketError::io(&self.path, error))?;
        if identity != self.identity {
            return Err(BasketError::FileNotFound(self.path.clone()));
        }
        Ok(())
    }
}

impl fmt::Debug for BasketFile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BasketFile")
            .field("id", &self.id)
            .field("path", &self.path)
            .field("dirty", &self.dirty)
            .finish_non_exhaustive()
    }
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn win32_code(error: &WindowsError) -> u32 {
    error.code().0 as u32 & 0xFFFF
}

fn is_not_found(error: &WindowsError) -> bool {
    matches!(
        win32_code(error),
        code if code == ERROR_FILE_NOT_FOUND.0 || code == ERROR_PATH_NOT_FOUND.0
    )
}

fn is_occupied(error: &WindowsError) -> bool {
    matches!(
        win32_code(error),
        code if code == ERROR_SHARING_VIOLATION.0 || code == ERROR_LOCK_VIOLATION.0
    )
}

fn open_error(path: &Path, error: WindowsError) -> BasketError {
    if is_occupied(&error) {
        BasketError::Occupied(path.to_path_buf())
    } else if is_not_found(&error) {
        BasketError::FileNotFound(path.to_path_buf())
    } else {
        BasketError::io(path, error)
    }
}
