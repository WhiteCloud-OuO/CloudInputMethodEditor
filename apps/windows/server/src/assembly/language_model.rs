use std::io::Read;
use std::path::{Path, PathBuf};

use cloudime_lm::{BigramModel, LmError};

/// 语言模型的数据文件：`lm.qj` 优先，没有就用两张 TSV。
pub enum LanguageModelFiles {
    Packed(PathBuf),

    Tsv { unigram: PathBuf, bigram: PathBuf },
}

impl LanguageModelFiles {
    /// 数据文件路径（`Tsv` 报一元表那张，日志用）。
    pub(super) fn path(&self) -> &Path {
        match self {
            Self::Packed(path) => path,
            Self::Tsv { unigram, .. } => unigram,
        }
    }

    pub fn find(dir: &Path) -> Option<Self> {
        let packed = dir.join("lm.qj");
        if packed.is_file() {
            return Some(Self::Packed(packed));
        }
        let unigram = dir.join("lm-unigram.tsv");
        let bigram = dir.join("lm-bigram.tsv");
        (unigram.is_file() && bigram.is_file()).then_some(Self::Tsv { unigram, bigram })
    }

    pub(super) fn load(&self) -> Result<BigramModel, LmError> {
        match self {
            Self::Packed(path) => BigramModel::from_path(path),
            Self::Tsv { unigram, bigram } => BigramModel::from_paths(unigram, bigram),
        }
    }

    /// 后台把 `lm.qj` 顺序读一遍只填系统文件缓存，**不把页面留在进程工作集**：
    /// 映射仍按需触页，但查询时缺页命中缓存而不是冷盘 / 首次扫描。TSV 加载时已经读过，不用预热。
    pub fn warm_cache_in_background(&self) {
        let Self::Packed(path) = self else {
            return;
        };
        let path = path.clone();
        let spawned = std::thread::Builder::new()
            .name("lm-cache-warm".into())
            .spawn(move || {
                #[cfg(windows)]
                unsafe {
                    use windows::Win32::System::Threading::{
                        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
                    };
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
                }
                match warm_file_cache(&path) {
                    Ok(bytes) => tracing::debug!(
                        path = %path.display(),
                        bytes,
                        "语言模型文件缓存预热完成"
                    ),
                    Err(error) => tracing::debug!(
                        %error,
                        path = %path.display(),
                        "语言模型文件缓存预热失败，按需触页照旧"
                    ),
                }
            });
        if let Err(error) = spawned {
            tracing::debug!(%error, "起不了语言模型缓存预热线程，按需触页照旧");
        }
    }
}

/// 顺序读完整个文件：读进临时缓冲区就丢掉，只为触发系统文件缓存，不保留在进程堆 / 工作集里。
fn warm_file_cache(path: &Path) -> std::io::Result<u64> {
    let mut file = std::fs::File::open(path)?;
    let mut buffer = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(total);
        }
        total += read as u64;
    }
}
