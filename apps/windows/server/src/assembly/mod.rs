//! 装配 Engine：Server 里唯一知道具体 Learner / 词表类型的地方。

mod language_model;
mod spec;

use std::path::Path;
use std::time::Instant;

use cloudime_core::Engine;
use cloudime_dictionary::DictDb;
use cloudime_learning::{FrequencyLearner, InputLog, UsageStats, VocabularyBook};

use crate::error::ServerError;

pub use self::language_model::LanguageModelFiles;
pub use self::spec::{AssemblySpec, NameFiles};

pub fn assemble(spec: &AssemblySpec) -> Result<Engine, ServerError> {
    let started = Instant::now();
    let data = if spec.load_rare {
        DictDb::from_path(&spec.dict)?
    } else {
        DictDb::from_path_without_rare(&spec.dict)?
    };
    let dictionary = data.chinese;
    let rare = data.rare;
    let english = data.english;
    let learner = match &spec.user_dir {
        Some(dir) => load_learner(
            dir,
            spec.user_word_bank.as_deref(),
            spec.shape_words.as_deref(),
        ),
        None => FrequencyLearner::default(),
    };
    tracing::info!(
        entries = dictionary.len(),
        rare = rare.len(),
        english = english.len(),
        learned = learner.len(),
        dictionary_ms = started.elapsed().as_millis(),
        "词库与学习数据已加载"
    );
    let mut engine = Engine::new(dictionary).with_learner(Box::new(learner));
    if let Some(path) = &spec.plates {
        match cloudime_plate::PlateTable::open(path) {
            Ok(table) => {
                tracing::info!(
                    path = %path.display(),
                    entries = table.len(),
                    "车牌对照表已加载"
                );
                engine.set_plates(table);
            }
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "车牌对照表读不出来，@ 车牌候选不可用")
            }
        }
    }
    if let Some(path) = &spec.typos {
        match std::fs::read_to_string(path) {
            Ok(source) => {
                let typos = cloudime_core::english::Typos::parse(&source);
                tracing::info!(
                    path = %path.display(),
                    entries = typos.len(),
                    "英文误拼表已加载"
                );
                engine = engine.with_typos(typos);
            }
            Err(error) => tracing::warn!(
                %error,
                path = %path.display(),
                "英文误拼表读不出来，英文纠错不可用"
            ),
        }
    }
    if let Some(path) = &spec.proofreading {
        match std::fs::read_to_string(path) {
            Ok(source) => {
                let corrections = cloudime_core::correction::SyllableCorrections::parse(&source);
                tracing::info!(
                    path = %path.display(),
                    entries = corrections.len(),
                    "中文音节纠错表已加载"
                );
                engine.set_syllable_corrections(corrections);
            }
            Err(error) => tracing::warn!(
                %error,
                path = %path.display(),
                "中文音节纠错表读不出来，不做音节纠错"
            ),
        }
    }
    if !rare.is_empty() {
        tracing::info!(
            words = rare.len(),
            "稀有词库已随 Dict.db 加载（是否参与查询由 [word_bank] rare_items 决定）"
        );
        engine = engine.with_rare(rare);
    }
    if let Some(files) = &spec.names {
        match read_name_tables(files) {
            Ok(tables) => {
                tracing::info!(
                    surnames = tables.surname_count(),
                    names = tables.name_count(),
                    "姓氏 / 名字表已加载"
                );
                engine.set_name_tables(tables);
            }
            Err(error) => tracing::warn!(
                %error,
                surnames = %files.surnames.display(),
                names = %files.names.display(),
                "取名数据读不出来，V 模式 # 取名不可用"
            ),
        }
    }
    if let Some(dir) = &spec.user_dir {
        engine = engine
            .with_usage_meter(Box::new(UsageStats::open(dir.join("usage.tsv"))))
            .with_vocabulary_tracker(Box::new(VocabularyBook::open(dir.join("user-vocab.tsv"))));
        if spec.input_log {
            let path = dir.join("input-log.jsonl");
            tracing::info!(path = %path.display(), "输入日志开着");
            engine = engine.with_input_logger(Box::new(InputLog::open(path)));
        }
    }
    engine.set_extra_dictionaries(
        spec.word_bank
            .as_ref()
            .map(|bank| bank.load_except(Some(&spec.dict)))
            .unwrap_or_default(),
    );
    if !english.is_empty() {
        tracing::info!(words = english.len(), "英文词表已随 Dict.db 加载");
        engine = engine.with_english(english);
    }
    if let Some(files) = &spec.language_model {
        let started = Instant::now();
        match files.load() {
            Ok(model) => {
                tracing::info!(
                    words = model.word_count(),
                    bigrams = model.bigram_count(),
                    load_ms = started.elapsed().as_millis(),
                    "语言模型已加载"
                );
                engine = engine.with_language_model(Box::new(model));
            }
            Err(error) => {
                tracing::error!(
                    %error,
                    path = %files.path().display(),
                    "语言模型加载失败，退化成一元词频整句"
                );
            }
        }
    }
    Ok(engine)
}

/// 读两份取名 TSV；失败只让 `#` 取名不可用，不影响 Server 启动。
fn read_name_tables(files: &NameFiles) -> Result<cloudime_core::name::NameTables, String> {
    let surnames = std::fs::read_to_string(&files.surnames)
        .map_err(|error| format!("{}: {error}", files.surnames.display()))?;
    let names = std::fs::read_to_string(&files.names)
        .map_err(|error| format!("{}: {error}", files.names.display()))?;
    cloudime_core::name::NameTables::from_tsv(&surnames, &names).map_err(|error| error.to_string())
}

/// 读不了就退回只在内存里学，不拿空表覆盖用户文件。
/// `bank` 是 `[word_bank] user_file` 解析出来的自造词库路径；没给就退回与词频文件同目录。
/// `shape` 是当前形码方案的学习用户词文件；没给（非形码 / 旧布局）就退回同目录的 `user-shape-words.tsv`。
fn load_learner(dir: &Path, bank: Option<&Path>, shape: Option<&Path>) -> FrequencyLearner {
    let path = dir.join("user.tsv");
    let loaded = FrequencyLearner::from_path_with_banks(&path, bank, shape);
    match loaded {
        Ok(learner) => learner,
        Err(error) => {
            tracing::error!(path = %path.display(), %error, "学习数据读取失败，本次只在内存里学习");
            FrequencyLearner::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 语言模型读不出来就地降级，装配照样成功；只有主词库坏了才留给外层回落样例词库。
    #[test]
    fn optional_data_files_degrade_instead_of_failing() {
        let dir = std::env::temp_dir().join(format!("cloudime-assembly-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let unreadable = [0xff, 0xfe, 0xff, 0xff];
        let language_model = dir.join("lm.qj");
        std::fs::write(&language_model, unreadable).unwrap();
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../assets/sample/dict.tsv");

        let degraded = AssemblySpec {
            language_model: Some(LanguageModelFiles::Packed(language_model)),
            typos: Some(dir.join("missing-typos.tsv")),
            ..AssemblySpec::new(sample)
        };
        assert!(assemble(&degraded).is_ok());

        // 主词库没得降级，报错交给 assemble_with_fallback 换样例词库
        let broken_dict = dir.join("dict.qj");
        std::fs::write(&broken_dict, unreadable).unwrap();
        assert!(assemble(&AssemblySpec::new(broken_dict)).is_err());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_present_typos_file_is_loaded() {
        let dir = std::env::temp_dir().join(format!("cloudime-typos-asm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let typos = dir.join("english-typos.tsv");
        std::fs::write(&typos, "helo\thello\nadress\taddress\n").unwrap();
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../assets/sample/dict.tsv");
        let spec = AssemblySpec {
            typos: Some(typos),
            ..AssemblySpec::new(sample)
        };
        let engine = assemble(&spec).unwrap();
        assert_eq!(engine.typo_count(), Some(2));
        std::fs::remove_dir_all(&dir).ok();
    }
}
