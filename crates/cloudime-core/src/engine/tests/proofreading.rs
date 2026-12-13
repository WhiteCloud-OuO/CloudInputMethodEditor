//! 中文音节纠错表：按错误读音出正确词、候选标注、90% 临时权重与不学习。

use super::*;

const TSV: &str = "\
藤蔓\tteng wan\tteng man
恪守\tke shou\tge shou
参差\tcen ci\tcan cha
";

fn engine_with_rules() -> Engine {
    let dictionary =
        Dictionary::parse("藤蔓\tteng wan\t100\n恪守\tke shou\t100\n参差\tcen ci\t100\n").unwrap();
    let mut engine =
        Engine::new(dictionary).with_learner(Box::new(CountingLearner(HashMap::new())));
    engine.set_syllable_corrections(crate::correction::SyllableCorrections::parse(TSV));
    engine
}

#[test]
fn a_wrong_syllable_surfaces_the_right_word_with_its_correct_reading() {
    let mut engine = engine_with_rules();
    engine.set_input("tengman");
    let query = engine.query().unwrap();
    let candidate = query
        .candidates
        .items
        .iter()
        .find(|candidate| candidate.text == "藤蔓")
        .expect("藤蔓 应该出现在错误读音 tengman 的候选里");
    assert_eq!(
        candidate.syllables,
        ["teng", "man"],
        "上屏按用户实际敲的音节消耗"
    );
    assert_eq!(
        candidate.syllable_correction,
        Some(vec![crate::candidate::SyllableCorrectionMark {
            char_index: 1,
            pinyin: "wan".to_owned(),
        }])
    );
    let weight = query.weights.get("藤蔓").copied().unwrap();
    assert!(
        (weight - 90.0).abs() < 1e-9,
        "临时权重应为 100×90%：{weight}"
    );

    let mut engine = engine_with_rules();
    engine.set_input("geshou");
    let query = engine.query().unwrap();
    let candidate = query
        .candidates
        .items
        .iter()
        .find(|candidate| candidate.text == "恪守")
        .unwrap();
    assert_eq!(
        candidate.syllable_correction,
        Some(vec![crate::candidate::SyllableCorrectionMark {
            char_index: 0,
            pinyin: "ke".to_owned(),
        }])
    );
}

#[test]
fn a_multi_character_correction_marks_every_changed_character() {
    let mut engine = engine_with_rules();
    engine.set_input("cancha");
    let query = engine.query().unwrap();
    let candidate = query
        .candidates
        .items
        .iter()
        .find(|candidate| candidate.text == "参差")
        .unwrap();
    let marks = candidate.syllable_correction.as_ref().unwrap();
    assert_eq!(marks.len(), 2);
    assert_eq!((marks[0].char_index, marks[0].pinyin.as_str()), (0, "cen"));
    assert_eq!((marks[1].char_index, marks[1].pinyin.as_str()), (1, "ci"));
}

#[test]
fn committing_a_corrected_candidate_learns_nothing() {
    let mut engine = engine_with_rules();
    engine.set_input("tengman");
    let candidate = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .find(|candidate| candidate.text == "藤蔓")
        .unwrap();
    assert_eq!(engine.commit(&candidate).as_deref(), Some("藤蔓"));
    assert_eq!(engine.learner().weight("藤蔓"), 0, "不增加正确词的词频");
    assert_eq!(
        engine.learner().choice_weight("tengman", "藤蔓"),
        0,
        "也不记错误拼音下的选择次数"
    );
}

#[test]
fn a_wrong_reading_entry_in_the_dictionary_does_not_hide_the_correction() {
    let dictionary = Dictionary::parse("藤蔓\tteng wan\t100\n藤蔓\tteng man\t10\n").unwrap();
    let mut engine =
        Engine::new(dictionary).with_learner(Box::new(CountingLearner(HashMap::new())));
    engine.set_syllable_corrections(crate::correction::SyllableCorrections::parse(TSV));
    engine.set_input("tengman");
    let query = engine.query().unwrap();
    let candidate = query
        .candidates
        .items
        .iter()
        .find(|candidate| candidate.text == "藤蔓")
        .unwrap();
    assert!(candidate.syllable_correction.is_some());
    let weight = query.weights.get("藤蔓").copied().unwrap();
    assert!(
        (weight - 90.0).abs() < 1e-9,
        "90% 的纠正权重应盖过错误读音条目：{weight}"
    );
}

#[test]
fn the_right_reading_does_not_activate_the_correction() {
    let mut engine = engine_with_rules();
    engine.set_input("tengwan");
    let query = engine.query().unwrap();
    let candidate = query
        .candidates
        .items
        .iter()
        .find(|candidate| candidate.text == "藤蔓")
        .unwrap();
    assert!(candidate.syllable_correction.is_none());
    assert!((query.weights.get("藤蔓").copied().unwrap() - 100.0).abs() < 1e-9);
}
