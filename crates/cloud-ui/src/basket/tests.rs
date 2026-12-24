use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::*;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "cloud-ui-basket-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("建临时目录");
        Self { path }
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path.join(name);
        std::fs::write(&path, bytes).expect("写临时文件");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn drop_one(basket: &mut Basket, path: &Path) -> BasketFileInfo {
    let result = basket.drop_files(&[path.to_path_buf()]);
    assert!(
        result.warnings.is_empty(),
        "不该有警告：{:?}",
        result.warnings
    );
    assert_eq!(result.accepted.len(), 1, "应该收下一个文件");
    result.accepted[0].clone()
}

#[test]
fn drop_files_respects_capacity_and_filter() {
    let dir = TempDir::new("filter");
    let txt = dir.file("a.txt", b"alpha");
    let bin = dir.file("b.bin", b"beta");
    let md = dir.file("c.md", b"gamma");
    let mut basket = Basket::new(2, vec!["*.TXT".to_owned(), ".md".to_owned()]);

    let result = basket.drop_files(&[
        bin.clone(),
        txt.clone(),
        md.clone(),
        dir.file("d.txt", b"delta"),
    ]);
    assert!(result.warnings.is_empty());
    let names: Vec<_> = result
        .accepted
        .iter()
        .map(|file| file.name.as_str())
        .collect();
    assert_eq!(names, ["a.txt", "c.md"], "按扩展名过滤，容量满后停下");
    assert_ne!(result.accepted[0].id, result.accepted[1].id);
    assert_eq!(basket.len(), 2);
    assert_eq!(basket.files(), result.accepted);
    basket.clear(false).unwrap();
}

#[test]
fn disabled_basket_ignores_drops() {
    let dir = TempDir::new("disabled");
    let file = dir.file("a.txt", b"a");
    let mut basket = Basket::new(0, Vec::new());
    assert!(basket.is_disabled());
    let result = basket.drop_files(&[file]);
    assert!(result.accepted.is_empty());
    assert!(result.warnings.is_empty());
}

#[test]
fn occupied_file_is_ignored_with_warning() {
    let dir = TempDir::new("occupied");
    let file = dir.file("lock.txt", b"locked");
    let _holder = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&file)
        .expect("占住文件");
    let mut basket = Basket::new(2, Vec::new());
    let result = basket.drop_files(std::slice::from_ref(&file));
    assert!(result.accepted.is_empty());
    assert_eq!(result.warnings.len(), 1);
    assert_eq!(result.warnings[0].path, file);
    assert!(result.warnings[0].message.contains("占用"));
}

#[test]
fn read_write_modes_and_three_forms() {
    let dir = TempDir::new("io");
    let path = dir.file("a.txt", "你好".as_bytes());
    let mut basket = Basket::new(1, Vec::new());
    let info = drop_one(&mut basket, &path);

    assert!(matches!(
        basket.read_file(BasketIoMode::Text),
        Err(BasketError::NoPickedFile)
    ));
    basket.pick_up(&info.id).unwrap();

    match basket.read_file(BasketIoMode::Text).unwrap() {
        BasketFileData::Text(text) => assert_eq!(text, "你好"),
        other => panic!("应该是文本：{other:?}"),
    }
    match basket.read_file(BasketIoMode::Binary).unwrap() {
        BasketFileData::Binary(bytes) => assert_eq!(bytes, "你好".as_bytes()),
        other => panic!("应该是二进制：{other:?}"),
    }
    match basket.read_file(BasketIoMode::Stream).unwrap() {
        BasketFileData::Stream(mut stream) => {
            let mut text = String::new();
            stream.read_to_string(&mut text).unwrap();
            assert_eq!(text, "你好");
            stream.write_all(b"!").unwrap();
            assert_eq!(stream.as_bytes(), "你好!".as_bytes());
        }
        other => panic!("应该是数据流：{other:?}"),
    }

    // 保存只改内存，不落盘。
    basket
        .save_file(
            BasketIoMode::Text,
            BasketFileData::Text("changed".to_owned()),
        )
        .unwrap();
    match basket.read_file(BasketIoMode::Text).unwrap() {
        BasketFileData::Text(text) => assert_eq!(text, "changed"),
        other => panic!("应该是文本：{other:?}"),
    }
    assert_eq!(std::fs::read(&path).unwrap(), "你好".as_bytes());

    // 保存数据种类必须与模式一致。
    assert!(matches!(
        basket.save_file(BasketIoMode::Binary, BasketFileData::Text("x".to_owned())),
        Err(BasketError::ModeMismatch { .. })
    ));

    // reload 取消内存更改，回到磁盘内容。
    basket.reload(&info.id).unwrap();
    match basket.read_file(BasketIoMode::Text).unwrap() {
        BasketFileData::Text(text) => assert_eq!(text, "你好"),
        other => panic!("应该是文本：{other:?}"),
    }

    // 数据流写入再 synchronize 才落盘。
    let mut stream = BasketStream::new(Vec::new());
    stream.write_all(b"\x00\x01bin").unwrap();
    stream.seek(SeekFrom::Start(0)).unwrap();
    basket
        .save_file(BasketIoMode::Stream, BasketFileData::Stream(stream))
        .unwrap();
    basket.synchronize(&info.id).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"\x00\x01bin");
    basket.discard(&info.id, false).unwrap();
}

#[test]
fn discard_and_clear_save_only_when_requested() {
    let dir = TempDir::new("discard");
    let first = dir.file("a.txt", b"a");
    let second = dir.file("b.txt", b"b");
    let mut basket = Basket::new(2, Vec::new());
    let a = drop_one(&mut basket, &first);
    let b = drop_one(&mut basket, &second);
    basket.pick_up(&a.id).unwrap();
    basket
        .save_file(BasketIoMode::Text, BasketFileData::Text("A".to_owned()))
        .unwrap();

    // discard(false) 丢弃更改。
    basket.discard(&a.id, false).unwrap();
    assert_eq!(std::fs::read(&first).unwrap(), b"a");
    assert!(basket.picked().is_none());
    assert_eq!(basket.len(), 1);

    // clear(true) 保存剩余文件的更改。
    basket.pick_up(&b.id).unwrap();
    basket
        .save_file(BasketIoMode::Binary, BasketFileData::Binary(b"B".to_vec()))
        .unwrap();
    basket.clear(true).unwrap();
    assert!(basket.is_empty());
    assert_eq!(std::fs::read(&second).unwrap(), b"B");

    // 释放占用后其它程序可以写入。
    std::fs::write(&first, b"released").unwrap();
    std::fs::write(&second, b"released").unwrap();
}

#[test]
fn clone_to_file_uses_memory_content_and_requires_absolute_path() {
    let dir = TempDir::new("clone");
    let path = dir.file("source.txt", b"source");
    let mut basket = Basket::new(1, Vec::new());
    let info = drop_one(&mut basket, &path);
    basket.pick_up(&info.id).unwrap();
    basket
        .save_file(
            BasketIoMode::Text,
            BasketFileData::Text("modified".to_owned()),
        )
        .unwrap();

    let relative = PathBuf::from("relative-copy.txt");
    assert!(matches!(
        basket.clone_to_file(&info.id, &relative),
        Err(BasketError::NotAbsolute(_))
    ));
    let clone = dir.path.join("copy.txt");
    basket.clone_to_file(&info.id, &clone).unwrap();
    assert_eq!(std::fs::read_to_string(&clone).unwrap(), "modified");
    // 副本不受占用影响，可以随便写。
    std::fs::write(&clone, b"external").unwrap();
    basket.clear(false).unwrap();
    std::fs::write(&path, b"after").unwrap();
}

#[test]
fn synchronize_reports_missing_or_replaced_file() {
    let dir = TempDir::new("missing");
    let path = dir.file("source.txt", b"source");
    let other = dir.file("other.txt", b"other");
    let mut basket = Basket::new(1, Vec::new());
    let info = drop_one(&mut basket, &path);
    basket.pick_up(&info.id).unwrap();
    basket
        .save_file(
            BasketIoMode::Text,
            BasketFileData::Text("changed".to_owned()),
        )
        .unwrap();

    // 模拟路径被移动 / 替换成另一个文件：身份核对失败返回文件未找到。
    {
        let file = basket.files.get_mut(&info.id).unwrap();
        file.path = other.clone();
    }
    assert!(matches!(
        basket.synchronize(&info.id),
        Err(BasketError::FileNotFound(path)) if path == other
    ));

    // 路径已不存在也返回文件未找到。
    {
        let file = basket.files.get_mut(&info.id).unwrap();
        file.path = dir.path.join("gone.txt");
    }
    assert!(matches!(
        basket.synchronize(&info.id),
        Err(BasketError::FileNotFound(_))
    ));
    basket.clear(false).unwrap();
}

#[test]
fn readonly_external_reader_does_not_block_occupation() {
    let dir = TempDir::new("reader");
    let path = dir.file("source.txt", b"source");
    let _reader = File::open(&path).expect("只读句柄");
    let mut basket = Basket::new(1, Vec::new());
    let info = drop_one(&mut basket, &path);
    basket.clear(false).unwrap();
    assert!(basket.files.is_empty());
    assert!(!info.id.is_empty());
}
