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
        z_modes: false,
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
