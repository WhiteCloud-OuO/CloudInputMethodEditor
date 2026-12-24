//! 云朵输入法 CLI：Phase 1 的测试工具。
//!
//! 输入拼音，打印候选和各阶段耗时；输入序号上屏并记入用户词频。
//! 不依赖任何平台 API，是 Core 的第一个「壳」。

mod args;
mod display;
mod error;
mod eval;
mod logging;
mod repl;
mod replay;
mod rescoring;
mod tuning;

use std::time::Instant;

use clap::Parser;
use cloudime_core::{Engine, FuzzyRules};
use cloudime_dictionary::{Dictionary, WordList};
use cloudime_learning::FrequencyLearner;
use cloudime_lm::BigramModel;
use cloudime_platform::Config;

use crate::args::Args;
use crate::error::CliError;

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), CliError> {
    let args = Args::parse();
    let _log_guard = logging::init()?;

    let started = Instant::now();
    let mut engine = build_engine(&args)?;
    tracing::info!(total_ms = started.elapsed().as_millis(), "Engine 就绪");
    engine.set_english_mode(args.english_mode);
    tuning::apply(&mut engine, &args.tune)?;
    if let Some(path) = &args.replay {
        let report = replay::run(&mut engine, path, args.misses)?;
        print!("{report}");
        return Ok(());
    }
    if let Some(path) = &args.eval_english_typos {
        let report = eval::english_typos::run(&mut engine, path, args.misses)?;
        print!("{report}");
        return Ok(());
    }
    if !args.eval_text.is_empty() {
        let report = eval::run(
            &mut engine,
            &args.eval_text,
            args.eval_save.as_deref(),
            args.misses,
        )?;
        print!("{report}");
        return Ok(());
    }
    if args.inputs.is_empty() {
        repl::run(&mut engine, args.limit)?;
    } else {
        for input in &args.inputs {
            println!("> {input}");
            if args.typing {
                display::show_typing(&mut engine, input);
            } else {
                display::show(&mut engine, input, args.limit);
            }
        }
    }
    engine.learner_mut().flush();
    Ok(())
}

/// 组装 Engine：这是 Core 之外唯一知道具体 Learner 类型的地方。
fn build_engine(args: &Args) -> Result<Engine, CliError> {
    let dict_path = args
        .dict
        .clone()
        .unwrap_or_else(|| args::default_data_file("dict.tsv"));

    let started = Instant::now();
    let dictionary = Dictionary::from_path(&dict_path)?;
    let dict_load = started.elapsed();
    let english_path = args.english.clone().or_else(|| {
        let path = args::default_data_file("english.tsv");
        path.is_file().then_some(path)
    });
    let started = Instant::now();
    let english = english_path.as_ref().map(WordList::from_path).transpose()?;
    let english_load = started.elapsed();
    let typos_path = args.english_typos.clone().or_else(|| {
        let path = std::path::PathBuf::from("data/generated/english-typos.tsv");
        path.is_file().then_some(path)
    });
    let typos = typos_path
        .as_ref()
        .map(|path| {
            std::fs::read_to_string(path)
                .map(|source| cloudime_core::english::Typos::parse(&source))
        })
        .transpose()?;
    let english_correction = match args.english_correction.as_str() {
        "off" => cloudime_core::english::EnglishCorrection::Off,
        "basic" => cloudime_core::english::EnglishCorrection::Basic,
        "strong" => cloudime_core::english::EnglishCorrection::Strong,
        other => {
            return Err(CliError::Invalid(format!(
                "unknown --english-correction: {other}"
            )));
        }
    };
    let learner = match &args.user_dict {
        Some(path) => FrequencyLearner::from_path(path)?,
        None => FrequencyLearner::default(),
    };
    tracing::info!(
        dict = %dict_path.display(),
        entries = dictionary.len(),
        english = english.as_ref().map_or(0, WordList::len),
        learned = learner.len(),
        dict_ms = dict_load.as_millis(),
        english_ms = english_load.as_millis(),
        "加载完成"
    );
    let mut engine = Engine::new(dictionary).with_learner(Box::new(learner));
    if !args.extra_dict.is_empty() {
        let mut extras = Vec::new();
        for path in &args.extra_dict {
            let dictionary = Dictionary::from_path(path)?;
            tracing::info!(path = %path.display(), entries = dictionary.len(), "附加词库已加载");
            extras.push(dictionary);
        }
        engine.set_extra_dictionaries(extras);
    }
    if let Some(words) = english {
        engine = engine.with_english(words);
    }
    let has_typos = typos.is_some();
    if let Some(typos) = typos {
        tracing::info!(pairs = typos.len(), "英文误拼表已加载");
        engine = engine.with_typos(typos);
    }
    engine.set_english_correction(english_correction);
    if english_correction != cloudime_core::english::EnglishCorrection::Off && !has_typos {
        tracing::warn!("英文纠错开着，但没加载英文误拼表；纠错实际按关闭处理");
    }
    // 语言模型可选：没有就退化成一元词频整句；打包过的 lm.qj 优先
    let packed = std::path::PathBuf::from("data/generated/lm.qj");
    let unigram = std::path::PathBuf::from("data/generated/lm-unigram.tsv");
    let bigram = std::path::PathBuf::from("data/generated/lm-bigram.tsv");
    if packed.is_file() || (unigram.is_file() && bigram.is_file()) {
        let started = Instant::now();
        let model = if packed.is_file() {
            BigramModel::from_path(&packed)?
        } else {
            BigramModel::from_paths(&unigram, &bigram)?
        };
        tracing::info!(
            words = model.word_count(),
            bigrams = model.bigram_count(),
            load_ms = started.elapsed().as_millis(),
            "语言模型已加载"
        );
        engine = engine.with_language_model(Box::new(model));
    }
    if let Some(dir) = &args.neural {
        let started = Instant::now();
        let scorer = cloudime_neural::CharScorer::load(dir)?;
        tracing::info!(
            load_ms = started.elapsed().as_millis(),
            weight = args.neural_weight.unwrap_or(cloudime_core::NEURAL_WEIGHT),
            "神经重打分已启用"
        );
        engine = if args.neural_async {
            engine.with_async_sentence_scorer(
                Box::new(scorer),
                args.neural_weight,
                args.neural_margin,
                args.neural_context,
            )
        } else {
            engine.with_sentence_scorer(
                Box::new(scorer),
                args.neural_weight,
                args.neural_margin,
                args.neural_context,
            )
        };
    }
    let config_path = args
        .config
        .clone()
        .unwrap_or_else(args::default_config_file);
    let mut config = Config::load(&config_path)?;
    if !args.fuzzy.is_empty() {
        let mut rules = FuzzyRules::default();
        for name in &args.fuzzy {
            if name == "all" {
                rules = FuzzyRules::ALL;
            } else if !rules.enable(name) {
                tracing::warn!(name, "不认识的模糊音规则，忽略");
            }
        }
        config.input.mo_hu_yin_list = cloudime_platform::fuzzy_bits(&rules);
    }
    let fuzzy = config.input.fuzzy_rules();
    if fuzzy.any() {
        tracing::info!(rules = ?fuzzy, "模糊音已启用");
    }
    engine.set_traditional_mode(
        config.input.simp_trad_chinese_chars_toggle == cloudime_platform::SimpTrad::Traditional,
    );
    engine.set_fuzzy(fuzzy);
    engine.set_use_jian_pin(config.input.use_jian_pin);
    // 双键拼音：与 Server 同一条路（`--scheme` 之类的开关以后再说）
    engine.set_shuangpin(
        (config.input.input_schemes == cloudime_platform::InputScheme::DualKeyPinyin)
            .then(cloudime_platform::input_schemes::current_table)
            .flatten(),
    );
    engine.set_auxiliary_codes(
        (config.input.input_schemes == cloudime_platform::InputScheme::DualKeyPinyin)
            .then(cloudime_platform::input_schemes::current_auxiliary_boxed)
            .flatten(),
    );
    engine.set_auxiliary_mode(cloudime_platform::input_schemes::current_auxiliary_mode());
    engine.set_show_raw_input(config.input.show_raw_input);
    // 双键拼音自己的「中英混合输入」（`use_input_scheme.cfg` 的 `mixture_input`，不进 `config.toml`）
    engine.set_shuangpin_mixture_input(cloudime_platform::input_schemes::mixture_input());
    // 形码输入：同 Server，码表读不出来就退回全键拼音
    engine.set_shape(
        (config.input.input_schemes == cloudime_platform::InputScheme::ShapeCode)
            .then(cloudime_platform::input_schemes::current_shape_table)
            .flatten(),
    );
    engine.set_shape_mixture_input(
        config.input.input_schemes == cloudime_platform::InputScheme::ShapeCode
            && cloudime_platform::input_schemes::current_shape_options().mixture_input,
    );
    engine.set_shape_remaining_codes(
        config.input.input_schemes == cloudime_platform::InputScheme::ShapeCode
            && cloudime_platform::input_schemes::current_shape_options().remaining_codes,
    );
    let shape_options = cloudime_platform::input_schemes::current_shape_options();
    engine.set_shape_include_extended(
        config.input.input_schemes == cloudime_platform::InputScheme::ShapeCode
            && shape_options.extended_chars,
    );
    engine.set_shape_z_auto_learn(
        config.input.input_schemes == cloudime_platform::InputScheme::ShapeCode
            && shape_options.z_auto_learn,
        shape_options.z_auto_learn_weight,
    );
    engine.set_mixture_input(config.input.mixture_input);
    engine.set_punctuation_mapping(config.input.punctuation_mapping());
    engine.set_half_wide_after_digit(config.input.use_half_wide_punctuation_marks_after_digital);
    engine.set_association_counts(config.candidate.association_counts());
    Ok(engine)
}
