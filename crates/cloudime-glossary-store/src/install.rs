//! 下载、校验与安装 `.qjz`。

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use cloudime_format::{Container, Kind};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Entry;
use crate::fetch::client;

/// `.qjz` 最大 64 MB；释义表目前最大不到 8 MB。
const MAX_QJZ_BYTES: u64 = 64 * 1024 * 1024;

/// 解压后最大 256 MB。
const MAX_UNPACKED_BYTES: u64 = 256 * 1024 * 1024;

/// 就算压缩包很小，也允许解到这个量。
const MIN_UNPACKED_BYTES: u64 = 64 * 1024 * 1024;

/// 压缩比上限，挡住压缩炸弹。
const MAX_UNPACKED_RATIO: u64 = 64;

/// 一次安装的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// 安装的是哪一条。
    pub entry: Entry,

    /// 安装后的 `.qj`。
    pub path: PathBuf,

    /// 版本边车。
    pub version_path: PathBuf,
}

/// 下载并安装一条释义表；取消时删除临时文件，不动旧文件。
pub fn install(entry: &Entry, dir: &Path, cancel: &AtomicBool) -> Result<Installed, crate::Error> {
    entry.validate()?;
    std::fs::create_dir_all(dir)?;
    let work = dir.join(format!(".download-{}", entry.id));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    let archive = work.join("archive.qjz");
    let result = download_archive(entry, &archive, cancel)
        .and_then(|()| install_archive(entry, &archive, dir, cancel));
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn download_archive(
    entry: &Entry,
    archive: &Path,
    cancel: &AtomicBool,
) -> Result<(), crate::Error> {
    let client = client()?;
    let mut last = None;
    for url in &entry.urls {
        if cancel.load(Ordering::Relaxed) {
            return Err(crate::Error::Cancelled);
        }
        match download_one(&client, url, entry, archive, cancel) {
            Ok(()) => return Ok(()),
            Err(crate::Error::Cancelled) => return Err(crate::Error::Cancelled),
            Err(error) => {
                tracing::warn!(url, %error, "释义表下载失败，换下一个地址");
                let _ = std::fs::remove_file(archive);
                last = Some(error);
            }
        }
    }
    Err(last.unwrap_or_else(|| crate::Error::Invalid("释义表没有下载地址".to_owned())))
}

fn download_one(
    client: &reqwest::blocking::Client,
    url: &str,
    entry: &Entry,
    archive: &Path,
    cancel: &AtomicBool,
) -> Result<(), crate::Error> {
    let mut response = client.get(url).send()?.error_for_status()?;
    if response
        .content_length()
        .is_some_and(|length| length > MAX_QJZ_BYTES)
    {
        return Err(crate::Error::Invalid("释义表压缩包太大".to_owned()));
    }
    let mut file = File::create(archive)?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(crate::Error::Cancelled);
        }
        let read = response.read(&mut buffer).map_err(crate::Error::Io)?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        if total > MAX_QJZ_BYTES {
            return Err(crate::Error::Invalid("释义表压缩包太大".to_owned()));
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read])?;
    }
    file.flush()?;
    drop(file);
    if total != entry.bytes {
        return Err(crate::Error::Checksum(format!(
            "{}：大小不符（下载 {total}，索引 {}）",
            entry.id, entry.bytes
        )));
    }
    let actual = hex(&hasher.finalize());
    if actual != entry.sha256.to_ascii_lowercase() {
        return Err(crate::Error::Checksum(format!(
            "{}：SHA-256 不符",
            entry.id
        )));
    }
    Ok(())
}

fn install_archive(
    entry: &Entry,
    archive: &Path,
    dir: &Path,
    cancel: &AtomicBool,
) -> Result<Installed, crate::Error> {
    if cancel.load(Ordering::Relaxed) {
        return Err(crate::Error::Cancelled);
    }
    let compressed = std::fs::metadata(archive)?.len();
    if compressed == 0 || compressed > MAX_QJZ_BYTES {
        return Err(crate::Error::Invalid("释义表压缩包大小不对".to_owned()));
    }
    let actual = hash_file(archive)?;
    if actual != entry.sha256.to_ascii_lowercase() {
        return Err(crate::Error::Checksum(format!(
            "{}：SHA-256 不符",
            entry.id
        )));
    }
    let limit = compressed
        .saturating_mul(MAX_UNPACKED_RATIO)
        .clamp(MIN_UNPACKED_BYTES, MAX_UNPACKED_BYTES);
    let part = dir.join(format!("{}.qj.part", entry.id));
    let result = unpack(archive, &part, limit).and_then(|()| {
        if cancel.load(Ordering::Relaxed) {
            return Err(crate::Error::Cancelled);
        }
        let target = dir.join(entry.file());
        drop(Container::open(&part, Kind::Glossary).map_err(|error| {
            crate::Error::Invalid(format!("{}：不是释义表：{error}", entry.id))
        })?);
        std::fs::rename(&part, &target).map_err(|error| {
            crate::Error::Invalid(format!(
                "{}：替换词典失败（可能正在使用，请重启输入法服务后再试）：{error}",
                entry.id
            ))
        })?;
        let version_path = dir.join(entry.version_file());
        if let Err(error) = write_version(&version_path, entry) {
            tracing::warn!(path = %version_path.display(), %error, "释义表版本边车写入失败");
        }
        Ok(Installed {
            entry: entry.clone(),
            path: target,
            version_path,
        })
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

fn unpack(archive: &Path, part: &Path, limit: u64) -> Result<(), crate::Error> {
    let decoder = GzDecoder::new(File::open(archive)?);
    let mut output = std::io::BufWriter::new(File::create(part)?);
    let written = std::io::copy(&mut decoder.take(limit + 1), &mut output)?;
    output.flush()?;
    drop(output);
    if written > limit {
        return Err(crate::Error::Invalid("释义表解压后太大".to_owned()));
    }
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
struct VersionFile {
    version: String,
    sha256: String,
}

fn write_version(path: &Path, entry: &Entry) -> Result<(), crate::Error> {
    let text = serde_json::to_string_pretty(&VersionFile {
        version: entry.version.clone(),
        sha256: entry.sha256.clone(),
    })?;
    std::fs::write(path, format!("{text}\n"))?;
    Ok(())
}

/// 文件在不在。
pub fn is_installed(dir: &Path, entry: &Entry) -> bool {
    dir.join(entry.file()).is_file()
}

/// 已安装的版本；文件不在为 `None`，文件在但版本读不出来也是 `None`。
pub fn installed_version(dir: &Path, entry: &Entry) -> Option<String> {
    let path = dir.join(entry.file());
    if !path.is_file() {
        return None;
    }
    if let Ok(text) = std::fs::read_to_string(dir.join(entry.version_file()))
        && let Ok(file) = serde_json::from_str::<VersionFile>(&text)
        && !file.version.trim().is_empty()
    {
        return Some(file.version);
    }
    let container = Container::open(&path, Kind::Glossary).ok()?;
    let version = container.metadata().version.trim();
    (!version.is_empty()).then(|| version.to_owned())
}

/// 删除安装的文件与版本边车；文件本来就不在也算成功。
pub fn remove(dir: &Path, entry: &Entry) -> Result<(), crate::Error> {
    for path in [dir.join(entry.file()), dir.join(entry.version_file())] {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn hash_file(path: &Path) -> Result<String, crate::Error> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use cloudime_format::{Metadata, Writer};
    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "cloudime-glossary-install-{name}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn make_qj(path: &Path, kind: Kind) {
        let metadata = Metadata {
            name: "测试释义表".to_owned(),
            version: "1.0.0".to_owned(),
            license: "GPL-3.0-or-later".to_owned(),
            ..Metadata::default()
        };
        Writer::new(kind, &metadata)
            .unwrap()
            .write_to(path)
            .unwrap();
    }

    fn qjz(source: &Path, target: &Path) -> Vec<u8> {
        let mut input = File::open(source).unwrap();
        let mut out = GzEncoder::new(Vec::new(), Compression::fast());
        std::io::copy(&mut input, &mut out).unwrap();
        let bytes = out.finish().unwrap();
        std::fs::write(target, &bytes).unwrap();
        bytes
    }

    fn entry(bytes: &[u8]) -> Entry {
        Entry {
            id: "glossary-de".to_owned(),
            name: "德语词典".to_owned(),
            language: "de".to_owned(),
            description: String::new(),
            version: "1.0.0".to_owned(),
            bytes: bytes.len() as u64,
            sha256: hex(&Sha256::digest(bytes)),
            urls: vec!["https://example.com/glossary-de.qjz".to_owned()],
            license: "GPL-3.0-or-later".to_owned(),
            author: "test".to_owned(),
            source: "https://example.com".to_owned(),
        }
    }

    #[test]
    fn installs_and_removes_a_glossary() {
        let tmp = TempDir::new("ok");
        let qj = tmp.0.join("source.qj");
        make_qj(&qj, Kind::Glossary);
        let archive = tmp.0.join("archive.qjz");
        let bytes = qjz(&qj, &archive);
        let entry = entry(&bytes);
        let installed = install_archive(&entry, &archive, &tmp.0, &AtomicBool::new(false)).unwrap();
        assert_eq!(
            std::fs::read(&installed.path).unwrap(),
            std::fs::read(&qj).unwrap()
        );
        assert!(installed.version_path.is_file());
        assert_eq!(installed_version(&tmp.0, &entry).as_deref(), Some("1.0.0"));
        remove(&tmp.0, &entry).unwrap();
        assert!(!installed.path.exists());
        assert!(!installed.version_path.exists());
    }

    #[test]
    fn a_bad_hash_keeps_the_old_glossary() {
        let tmp = TempDir::new("bad-hash");
        let qj = tmp.0.join("source.qj");
        make_qj(&qj, Kind::Glossary);
        let archive = tmp.0.join("archive.qjz");
        let bytes = qjz(&qj, &archive);
        let mut entry = entry(&bytes);
        entry.sha256 = "0".repeat(64);
        let target = tmp.0.join(entry.file());
        std::fs::write(&target, b"old").unwrap();
        assert!(install_archive(&entry, &archive, &tmp.0, &AtomicBool::new(false)).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
    }

    #[test]
    fn a_non_glossary_container_is_rejected() {
        let tmp = TempDir::new("wrong-kind");
        let qj = tmp.0.join("source.qj");
        make_qj(&qj, Kind::Dictionary);
        let archive = tmp.0.join("archive.qjz");
        let bytes = qjz(&qj, &archive);
        assert!(
            install_archive(&entry(&bytes), &archive, &tmp.0, &AtomicBool::new(false)).is_err()
        );
        assert!(!tmp.0.join("glossary-de.qj").exists());
    }

    #[test]
    fn cancellation_does_not_write_the_target() {
        let tmp = TempDir::new("cancel");
        let qj = tmp.0.join("source.qj");
        make_qj(&qj, Kind::Glossary);
        let archive = tmp.0.join("archive.qjz");
        let bytes = qjz(&qj, &archive);
        let cancel = AtomicBool::new(true);
        assert!(matches!(
            install_archive(&entry(&bytes), &archive, &tmp.0, &cancel),
            Err(crate::Error::Cancelled)
        ));
        assert!(!tmp.0.join("glossary-de.qj").exists());
    }
}
