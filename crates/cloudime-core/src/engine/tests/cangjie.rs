//! 仓颉五代：多码字符、自动组句与上屏后的自动造词。

use super::*;

const TABLE: &str = "\
abcd\t日\t1
efgh\t月\t1
efgi\t月\t1
ijkl\t山\t1
";

fn engine() -> Engine {
    let options = crate::shape::TableOptions {
        z_modes: true,
        wildcard: false,
        candidate_dedup: false,
        cangjie: true,
        cangjie_sentence: true,
        alphabet: crate::shape::CodeAlphabet::default(),
        ..crate::shape::TableOptions::default()
    };
    let (table, problems) = crate::shape::Table::parse_with_options(TABLE, 5, options);
    assert!(problems.is_empty(), "{problems:?}");
    let mut engine = Engine::new(Dictionary::parse("开放\tkai fang\t10\n").unwrap())
        .with_learner(Box::new(WordLearner::default()));
    engine.set_shape(Some(table));
    engine
}

fn texts(engine: &Engine) -> Vec<String> {
    engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .map(|candidate| candidate.text)
        .collect()
}

#[test]
fn extended_characters_are_hidden_until_enabled() {
    let options = crate::shape::TableOptions {
        z_modes: false,
        wildcard: false,
        candidate_dedup: false,
        cangjie: true,
        cangjie_sentence: true,
        ..crate::shape::TableOptions::default()
    };
    let (table, problems) =
        crate::shape::Table::parse_with_options("efgh\t𠀀\t1\nefgi\t月\t1\n", 5, options);
    assert!(problems.is_empty(), "{problems:?}");
    let mut engine = Engine::new(Dictionary::default());
    engine.set_shape(Some(table));
    engine.set_input("efg");
    assert_eq!(texts(&engine), ["月"], "缺省只显示基本区字符");

    engine.set_shape_include_extended(true);
    assert_eq!(texts(&engine), ["𠀀", "月"], "开启后包含扩展区字符");
}

#[test]
fn simplified_and_traditional_settings_switch_output_characters() {
    let options = crate::shape::TableOptions {
        z_modes: false,
        wildcard: false,
        candidate_dedup: false,
        cangjie: true,
        cangjie_sentence: true,
        ..crate::shape::TableOptions::default()
    };
    let (table, problems) = crate::shape::Table::parse_with_options(
        "shike\t髮\t1\nnonhe\t發\t1\nwmgi\t国\t1\nwirm\t國\t1\n",
        5,
        options,
    );
    assert!(problems.is_empty(), "{problems:?}");
    let mut engine = Engine::new(Dictionary::default());
    engine.set_shape(Some(table));

    engine.set_input("shike");
    assert_eq!(texts(&engine), ["发"], "简体模式转成简体");
    engine.set_input("wirm");
    assert_eq!(texts(&engine), ["国"], "繁体字码也输出简体");

    engine.set_traditional_mode(true);
    engine.set_input("shike");
    assert_eq!(texts(&engine), ["髮"], "繁体模式保留码表原有繁体字形");
    engine.set_input("wmgi");
    assert_eq!(texts(&engine), ["國"], "繁体模式把简体候选转成繁体");
    let candidate = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(engine.commit(&candidate).as_deref(), Some("國"));
}

#[test]
fn same_character_keeps_every_cangjie_code() {
    let mut engine = engine();
    engine.set_input("ef");
    assert_eq!(texts(&engine), ["月", "月"]);
}

#[test]
fn simplified_conversion_does_not_merge_multiple_codes_of_one_character() {
    let options = crate::shape::TableOptions {
        z_modes: false,
        wildcard: false,
        candidate_dedup: false,
        cangjie: true,
        cangjie_sentence: true,
        ..crate::shape::TableOptions::default()
    };
    let (table, problems) =
        crate::shape::Table::parse_with_options("shike\t髮\t1\nshikk\t髮\t1\n", 5, options);
    assert!(problems.is_empty(), "{problems:?}");
    let mut engine = Engine::new(Dictionary::default());
    engine.set_shape(Some(table));
    engine.set_input("shik");
    let hits = texts(&engine);
    assert_eq!(hits, ["发", "发"]);
}

#[test]
fn long_input_falls_back_to_cangjie_sentences() {
    let mut engine = engine();
    engine.set_input("abcdijkl");
    let query = engine.query().unwrap();
    assert_eq!(query.candidates.items[0].text, "日山");
    let learned = engine.commit(&query.candidates.items[0]).unwrap();
    assert_eq!(learned, "日山");
    assert!(engine.composition().is_empty());
}

fn quick_table(source: &str) -> crate::shape::Table {
    let options = crate::shape::TableOptions {
        alphabet: crate::shape::CodeAlphabet::new("abcdefghijklmnopqrstuvwxyz';").unwrap(),
        z_modes: true,
        wildcard: false,
        candidate_dedup: true,
        cangjie: true,
        cangjie_quick: true,
        cangjie_sentence: true,
        ..crate::shape::TableOptions::default()
    };
    let (table, problems) = crate::shape::Table::parse_with_options(source, 10, options);
    assert!(problems.is_empty(), "{problems:?}");
    table
}

fn quick_engine(source: &str) -> Engine {
    let mut engine =
        Engine::new(Dictionary::default()).with_learner(Box::new(WordLearner::default()));
    engine.set_shape(Some(quick_table(source)));
    engine
}

#[test]
fn quick_phrase_encoder_joins_per_character_codes() {
    let table = quick_table("a\t日\t1\nb\t月\t1\nl\t中\t1\nwi\t国\t1\n");
    assert_eq!(table.encode_cangjie_phrase("中国"), ["l'wi", "lwi"]);
    assert_eq!(table.encode_cangjie_phrase("日月"), ["a'b", "ab"]);
    assert_eq!(table.encode_cangjie_phrase("月日"), ["b'a", "ba"]);
}

#[test]
fn quick_query_respects_single_code_delimiters() {
    let mut engine = quick_engine(
        "a\t日\t100\nb\t月\t100\nl\t中\t100\nwi\t国\t100\nab\t明\t90\n\
         a'b\t日月\t50\nab\t日月\t50\nl'wi\t中国\t80\nlwi\t中国\t80\n",
    );
    engine.set_input("l;wi");
    assert_eq!(texts(&engine)[0], "中国");
    engine.set_input("l'wi");
    assert_eq!(texts(&engine)[0], "中国");
    engine.set_input("lwi");
    assert_eq!(texts(&engine)[0], "中国");
    engine.set_input("l;");
    assert_eq!(texts(&engine)[0], "中");
    engine.set_input("a;b");
    assert_eq!(texts(&engine), ["日月"], "显式分隔符不能跨过单码字匹配到明");
    engine.set_input("ab");
    assert_eq!(texts(&engine)[0], "明");
    assert!(texts(&engine).contains(&"日月".to_owned()));
}

#[test]
fn quick_sentence_fallback_uses_delimiters_and_learns_both_variants() {
    let mut engine = quick_engine("a\t日\t100\nb\t月\t100\nl\t中\t100\nwi\t国\t100\n");
    engine.set_input("a;b");
    assert_eq!(texts(&engine)[0], "日月");
    engine.set_input("l;wi");
    assert_eq!(texts(&engine)[0], "中国");
    let candidate = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(engine.commit(&candidate).as_deref(), Some("中国"));
    let words = engine.learner().shape_words().expect("形码用户词");
    assert_eq!(words.weight_of("l'wi", "中国"), Some(1000));
    assert_eq!(words.weight_of("lwi", "中国"), Some(1000));

    engine.set_input("lwi");
    assert_eq!(texts(&engine)[0], "中国");
    assert_eq!(
        texts(&engine).iter().filter(|text| *text == "中国").count(),
        1
    );
}

#[test]
fn quick_mode_keeps_basic_filter_and_traditional_glyph() {
    let mut engine = quick_engine("se\t髮\t100\nse\t𠀀\t100\nwm\t国\t100\n");
    engine.set_input("se");
    assert_eq!(texts(&engine), ["发"], "简体模式转简体并过滤扩展区");
    engine.set_shape_include_extended(true);
    assert_eq!(texts(&engine), ["发", "𠀀"], "开启扩展区后包含扩展字符");
    engine.set_shape_include_extended(false);
    engine.set_traditional_mode(true);
    engine.set_input("se");
    assert_eq!(texts(&engine), ["髮"], "繁体模式保留码表原字形");
}

#[test]
fn cangjie_does_not_combine_codes_on_separator() {
    let mut engine = quick_engine("a\t日\t100\nb\t月\t100\nab\t明\t100\n");
    engine.set_input("ab");
    assert_eq!(
        engine.shape_combine(crate::shape::ShapeCombine::Semicolon),
        None
    );
}

fn cangjie_pinyin_engine(source: &str, dictionary: &str, quick: bool) -> Engine {
    let table = if quick {
        quick_table(source)
    } else {
        let options = crate::shape::TableOptions {
            z_modes: true,
            wildcard: false,
            candidate_dedup: false,
            cangjie: true,
            cangjie_sentence: true,
            alphabet: crate::shape::CodeAlphabet::default(),
            ..crate::shape::TableOptions::default()
        };
        let (table, problems) = crate::shape::Table::parse_with_options(source, 5, options);
        assert!(problems.is_empty(), "{problems:?}");
        table
    };
    let mut engine = Engine::new(Dictionary::parse(dictionary).unwrap())
        .with_learner(Box::new(WordLearner::default()));
    engine.set_shape(Some(table));
    engine
}

#[test]
fn cangjie_z_mode_runs_pinyin_and_annotates_longest_code() {
    let mut engine = cangjie_pinyin_engine("abc\t日\t1\nabcd\t日\t10\n", "日\tri\t100\n", false);
    engine.set_input("zri");
    assert!(engine.shape_z_mode());
    assert_eq!(engine.shape_code_len(), None, "z 模式不算纯仓颉");
    let query = engine.query().unwrap();
    assert_eq!(query.marked_text(), "zri", "z 模式不插拼音分隔符");
    let candidate = query
        .candidates
        .items
        .iter()
        .find(|candidate| candidate.text == "日")
        .expect("拼音引擎出 日");
    assert_eq!(
        candidate.auxiliary.as_deref(),
        Some("abcd"),
        "右侧标仓颉最长完整码"
    );
    assert_eq!(engine.commit(candidate).as_deref(), Some("日"));
    assert!(engine.composition().is_empty(), "选完整段（含前导 z）");
}

#[test]
fn quick_cangjie_z_mode_annotates_quick_code() {
    let mut engine = cangjie_pinyin_engine("a\t日\t100\n", "日\tri\t100\n", true);
    engine.set_input("zri");
    assert!(engine.shape_z_mode());
    let query = engine.query().unwrap();
    let candidate = query
        .candidates
        .items
        .iter()
        .find(|candidate| candidate.text == "日")
        .expect("拼音引擎出 日");
    assert_eq!(candidate.auxiliary.as_deref(), Some("a"), "速成反查码");
    assert_eq!(engine.commit(candidate).as_deref(), Some("日"));
}

#[test]
fn cangjie_z_mode_auto_learn_uses_cangjie_phrase_codes() {
    let mut engine =
        cangjie_pinyin_engine("abc\t日\t1\ndef\t月\t1\n", "日月\tri yue\t100\n", false);
    engine.set_shape_z_auto_learn(true, 1234);
    engine.set_input("zriyue");
    let query = engine.query().unwrap();
    let candidate = query
        .candidates
        .items
        .iter()
        .find(|candidate| candidate.text == "日月")
        .cloned()
        .expect("拼音引擎出 日月");
    assert_eq!(engine.commit(&candidate).as_deref(), Some("日月"));
    let words = engine.learner().shape_words().expect("形码用户词");
    assert_eq!(words.weight_of("acdef", "日月"), Some(1234));
}

#[test]
fn quick_cangjie_z_mode_auto_learn_learns_both_quick_variants() {
    let mut engine = cangjie_pinyin_engine("a\t日\t100\nb\t月\t100\n", "日月\tri yue\t100\n", true);
    engine.set_shape_z_auto_learn(true, 1234);
    engine.set_input("zriyue");
    let query = engine.query().unwrap();
    let candidate = query
        .candidates
        .items
        .iter()
        .find(|candidate| candidate.text == "日月")
        .cloned()
        .expect("拼音引擎出 日月");
    assert_eq!(engine.commit(&candidate).as_deref(), Some("日月"));
    let words = engine.learner().shape_words().expect("形码用户词");
    assert_eq!(words.weight_of("a'b", "日月"), Some(1234));
    assert_eq!(words.weight_of("ab", "日月"), Some(1234));
}

#[test]
fn committed_sentence_is_encoded_as_a_user_word() {
    let mut engine = engine();
    engine.set_input("abcdijkl");
    let candidate = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(engine.commit(&candidate).as_deref(), Some("日山"));
    let words = engine.learner().shape_words().expect("形码用户词");
    assert_eq!(words.weight_of("adijl", "日山"), Some(1000));

    engine.set_input("adijl");
    let hits = texts(&engine);
    assert_eq!(hits[0], "日山");
    assert_eq!(hits.iter().filter(|text| *text == "日山").count(), 1);
}
