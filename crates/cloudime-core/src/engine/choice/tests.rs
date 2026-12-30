//! 选词模型接线的测试：候选重排与按音节出字。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloudime_dictionary::Dictionary;

use super::*;

/// 假选词模型：每条都盖住整段，偏爱某个文本。
struct Prefers(&'static str);

impl ChoiceModel for Prefers {
    fn align(&self, _keys: &str, _syllables: &[String]) -> Option<Vec<u32>> {
        Some(vec![1])
    }

    fn letter_units(&self, _keys: &str) -> Vec<u32> {
        vec![1]
    }

    fn score(&self, _context: &str, _typed: &[u32], texts: &[&str]) -> Vec<f32> {
        texts
            .iter()
            .map(|t| if *t == self.0 { 100.0 } else { 0.0 })
            .collect()
    }
}

/// 假选词模型：按音节出字偏爱错字，让整句备选压过正确的词；`preferred` 非空时选词分偏向它。
struct WrongChars(&'static str);

impl ChoiceModel for WrongChars {
    fn align(&self, _keys: &str, _syllables: &[String]) -> Option<Vec<u32>> {
        Some(vec![1])
    }

    fn letter_units(&self, _keys: &str) -> Vec<u32> {
        vec![1]
    }

    fn score(&self, _context: &str, _typed: &[u32], texts: &[&str]) -> Vec<f32> {
        texts
            .iter()
            .map(|text| if *text == self.0 { 100.0 } else { 0.0 })
            .collect()
    }

    fn compose(&self, _context: &str, syllables: &[(&str, bool)]) -> Option<CharTable> {
        let chars = "不差查好毫里离厘";
        let index: HashMap<char, u32> = chars
            .chars()
            .enumerate()
            .map(|(i, c)| (c, i as u32))
            .collect();
        let value = |c: char| match c {
            '不' | '查' | '好' | '里' => 0.0,
            '差' => -3.0,
            '离' => -1.0,
            '厘' => -10.0,
            _ => -20.0,
        };
        let rows = syllables
            .iter()
            .map(|_| chars.chars().map(value).collect())
            .collect();
        Some(CharTable::new(Arc::new(index), rows))
    }
}

/// 假选词模型：选词分相同，按音节出字偏爱给定的字。
struct Composes(&'static [char]);

impl ChoiceModel for Composes {
    fn align(&self, keys: &str, syllables: &[String]) -> Option<Vec<u32>> {
        (syllables.concat() == keys).then(|| vec![1; syllables.len()])
    }

    fn letter_units(&self, _keys: &str) -> Vec<u32> {
        vec![1]
    }

    fn score(&self, _context: &str, _typed: &[u32], texts: &[&str]) -> Vec<f32> {
        vec![0.0; texts.len()]
    }

    fn compose(&self, _context: &str, syllables: &[(&str, bool)]) -> Option<CharTable> {
        let index: HashMap<char, u32> = "在再见剑"
            .chars()
            .enumerate()
            .map(|(i, c)| (c, i as u32))
            .collect();
        let rows = (0..syllables.len())
            .map(|_| {
                "在再见剑"
                    .chars()
                    .map(|c| if self.0.contains(&c) { 0.0 } else { -10.0 })
                    .collect()
            })
            .collect();
        Some(CharTable::new(Arc::new(index), rows))
    }
}

fn first_texts(engine: &Engine) -> Vec<String> {
    engine
        .query()
        .unwrap()
        .candidates
        .items
        .iter()
        .take(2)
        .map(|c| c.text.clone())
        .collect()
}

fn settle(engine: &mut Engine) {
    let started = Instant::now();
    while engine.rescoring_pending() {
        assert!(engine.request_rescoring());
        while !engine.poll_rescoring() {
            assert!(started.elapsed() < Duration::from_secs(5), "后台没回结果");
            std::thread::sleep(Duration::from_millis(5));
        }
        engine.query().unwrap();
    }
}

/// `zimuchaun` 这类既有一处编辑纠错读法、句末又撞上英文缩写（`un`）的输入：
/// 纠错比分 / 句末英文试探会跑十几种切分，不能因此把后台按音节出字队列塞满
/// （缓存只留 8 张表，塞满后会来回淘汰、反复重算，候选来回闪）。
#[test]
fn speculative_corrections_do_not_flood_char_tables() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingComposer(Arc<AtomicUsize>);

    impl ChoiceModel for CountingComposer {
        fn align(&self, _keys: &str, _syllables: &[String]) -> Option<Vec<u32>> {
            None
        }

        fn letter_units(&self, _keys: &str) -> Vec<u32> {
            Vec::new()
        }

        fn score(&self, _context: &str, _typed: &[u32], texts: &[&str]) -> Vec<f32> {
            vec![0.0; texts.len()]
        }

        fn compose(&self, _context: &str, _syllables: &[(&str, bool)]) -> Option<CharTable> {
            self.0.fetch_add(1, Ordering::Relaxed);
            None
        }
    }

    let dictionary = Dictionary::parse(
        "字母\tzi mu\t9000\n查\tcha\t5000\n察\tcha\t4000\n茶\tcha\t3000\n\
         串\tchuan\t9000\n床\tchuang\t5000\n\
         擦\tca\t100\n昏\thun\t100\n努\tnu\t100\n春\tchun\t100\n产\tchan\t100\n\
         村\tcun\t100\n顿\tdun\t100\n棍\tgun\t100\n军\tjun\t100\n困\tkun\t100\n\
         论\tlun\t100\n润\trun\t100\n孙\tsun\t100\n吞\ttun\t100\n勋\txun\t100\n\
         云\tyun\t100\n尊\tzun\t100\n",
    )
    .unwrap();
    let mut engine = Engine::new(dictionary)
        .with_english(cloudime_dictionary::WordList::parse("UN\tun\t4620\n").unwrap());
    engine.set_choice_model(Some(Arc::new(CountingComposer(Arc::new(
        AtomicUsize::new(0),
    )))));
    engine.set_sentence_delay(Duration::ZERO);
    for c in "zimuchaun".chars() {
        engine.push(c);
    }
    let _ = engine.query().unwrap();
    for _ in 0..8 {
        if !engine.rescoring_pending() {
            break;
        }
        assert!(engine.request_rescoring());
        while !engine.poll_rescoring() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = engine.query().unwrap();
    }
    assert!(
        !engine.rescoring_pending(),
        "试探性纠错转换不应把按音节出字队列反复塞满"
    );
}

#[test]
fn choice_waits_for_the_shell_then_moves_the_pick_up() {
    let mut engine =
        Engine::new(Dictionary::parse("开发\tkai fa\t9000\n开罚\tkai fa\t10\n").unwrap());
    engine.set_choice_model(Some(Arc::new(Prefers("开罚"))));
    for c in "kaifa".chars() {
        engine.push(c);
    }
    assert_eq!(first_texts(&engine), ["开发", "开罚"]);
    assert!(engine.rescoring_pending());
    settle(&mut engine);
    assert_eq!(first_texts(&engine), ["开罚", "开发"]);
    assert!(!engine.rescoring_pending());
}

#[test]
fn sentence_uses_the_char_table_once_it_arrives() {
    let mut engine = Engine::new(
        Dictionary::parse("在\tzai\t9000\n再\tzai\t100\n见\tjian\t9000\n剑\tjian\t50\n").unwrap(),
    );
    engine.set_choice_model(Some(Arc::new(Composes(&['再']))));
    for c in "zaijian".chars() {
        engine.push(c);
    }
    assert_eq!(first_texts(&engine)[0], "在见");
    settle(&mut engine);
    assert_eq!(first_texts(&engine)[0], "再见");
}

/// 四音节短语：整句候选会占满模型窗口，词候选排在第 4 位以后。
fn wrong_chars_engine(preferred: &'static str) -> Engine {
    let mut engine = Engine::new(
        Dictionary::parse(
            "不差毫厘\tbu cha hao li\t10\n\
             不\tbu\t10000\n\
             差\tcha\t10000\n\
             查\tcha\t10000\n\
             好\thao\t10000\n\
             毫\thao\t100\n\
             里\tli\t10000\n\
             离\tli\t10000\n\
             厘\tli\t100\n",
        )
        .unwrap(),
    );
    engine.set_choice_model(Some(Arc::new(WrongChars(preferred))));
    engine.set_choice_tier(ChoiceTier::Balanced);
    for c in "buchahaoli".chars() {
        engine.push(c);
    }
    let _ = engine.query();
    settle(&mut engine);
    engine
}

#[test]
fn fallback_only_covers_phrase_length_inputs() {
    assert!(!fallback_length(1));
    assert!(!fallback_length(2));
    assert!(!fallback_length(3));
    assert!(fallback_length(4));
    assert!(fallback_length(8));
    assert!(!fallback_length(9));
}

#[test]
fn a_short_input_keeps_the_correct_word_in_the_sentence_slots() {
    use crate::candidate::CandidateKind;

    let engine = wrong_chars_engine("");
    let query = engine.query().unwrap();
    let slots: Vec<&str> = query
        .candidates
        .items
        .iter()
        .take(crate::engine::SENTENCE_CANDIDATES)
        .map(|candidate| candidate.text.as_str())
        .collect();
    assert_ne!(slots[0], "不差毫厘", "这一例本来就该由整句候选排第一");
    assert!(
        slots.contains(&"不差毫厘"),
        "重排后正确的词应保在整句这几格里，实际 {slots:?}"
    );
    assert_eq!(
        query.candidates.items[crate::engine::SENTENCE_CANDIDATES - 1].kind,
        CandidateKind::Chinese,
        "保底的是词候选，不是整句"
    );
}

#[test]
fn a_phrase_word_outside_the_window_can_still_win() {
    let engine = wrong_chars_engine("不差毫厘");
    let query = engine.query().unwrap();
    assert_eq!(
        query.candidates.items[0].text, "不差毫厘",
        "词候选补进模型窗口后，模型分高就应该能排第一"
    );
}

#[test]
fn sentence_alternates_are_capped_before_the_list() {
    use crate::candidate::CandidateKind;

    let mut engine = Engine::new(
        Dictionary::parse("是\tshi\t1000\n时\tshi\t100\n事\tshi\t10\n十\tshi\t5\n").unwrap(),
    );
    engine.set_choice_model(Some(Arc::new(Prefers("是是时时"))));
    for c in "shishishishi".chars() {
        engine.push(c);
    }
    let query = engine.query().unwrap();
    let syllables = query
        .segmentations
        .first()
        .map_or(0, |segmentation| segmentation.syllables.len());
    let limit = crate::engine::query::sentence_display_limit(syllables);
    let sentences = query
        .candidates
        .items
        .iter()
        .filter(|candidate| candidate.kind == CandidateKind::Sentence)
        .count();
    assert!(sentences >= 2, "长输入应有多条整句备选");
    assert!(
        sentences <= limit,
        "整句备选只显示上限 {limit} 条，实际 {sentences}"
    );
}

fn candidate(text: &str, kind: crate::candidate::CandidateKind) -> crate::candidate::Candidate {
    crate::candidate::Candidate {
        text: text.to_owned(),
        display: None,
        kind,
        syllables: Vec::new(),
        reading: None,
        auxiliary: None,
        auxiliary_typed: None,
        syllable_correction: None,
    }
}

#[test]
fn a_short_input_keeps_its_best_word_in_front() {
    use crate::candidate::CandidateKind;

    let mut items = vec![
        candidate("不查好里", CandidateKind::Sentence),
        candidate("不查好离", CandidateKind::Sentence),
        candidate("不差好里", CandidateKind::Sentence),
        candidate("不差毫厘", CandidateKind::Chinese),
        candidate("不差", CandidateKind::Chinese),
    ];
    keep_word_candidate_near_top(&mut items, "不差毫厘");
    assert_eq!(
        items[crate::engine::SENTENCE_CANDIDATES - 1].text,
        "不差毫厘"
    );
    assert_eq!(items.len(), 5);
}

#[test]
fn a_word_already_in_the_first_three_is_not_moved() {
    use crate::candidate::CandidateKind;

    let mut items = vec![
        candidate("不差毫厘", CandidateKind::Chinese),
        candidate("不查好里", CandidateKind::Sentence),
        candidate("不查好离", CandidateKind::Sentence),
        candidate("不差好里", CandidateKind::Sentence),
    ];
    keep_word_candidate_near_top(&mut items, "不差毫厘");
    assert_eq!(items[0].text, "不差毫厘");
}

#[test]
fn altered_readings_get_a_fixed_cost_not_the_table() {
    use cloudime_dictionary::SyllablePattern;

    let index: HashMap<char, u32> = [('再', 0), ('在', 1)].into_iter().collect();
    let table = CharTable::new(Arc::new(index), vec![vec![0.0, -6.0]]);
    let typed = [SyllablePattern::complete("zai")];
    let reading = |s: &str| vec![s.to_owned()];
    assert_eq!(char_emission(&table, &typed, 0, "再", &reading("zai")), 0.0);
    assert_eq!(
        char_emission(&table, &typed, 0, "在", &reading("zai")),
        -6.0 * EMISSION_WEIGHT
    );
    assert_eq!(
        char_emission(&table, &typed, 0, "才", &reading("cai")),
        ALTERED_EMISSION * EMISSION_WEIGHT
    );
}

#[test]
fn altered_readings_follow_exact_initial_and_group_patterns() {
    use cloudime_dictionary::SyllablePattern;

    let index: HashMap<char, u32> = [('在', 0)].into_iter().collect();
    let table = CharTable::new(Arc::new(index), vec![vec![0.0]]);
    let reading = |s: &str| vec![s.to_owned()];

    let initial = [SyllablePattern::initial("z")];
    assert_eq!(
        char_emission(&table, &initial, 0, "在", &reading("zai")),
        0.0
    );
    assert_eq!(
        char_emission(&table, &initial, 0, "在", &reading("zhai")),
        ALTERED_EMISSION * EMISSION_WEIGHT,
        "简拼 `z` 不匹配 `zh`"
    );

    let group_members = vec!["en".to_owned(), "er".to_owned()];
    let group = [SyllablePattern::group("e", &group_members)];
    assert_eq!(char_emission(&table, &group, 0, "在", &reading("en")), 0.0);
    assert_eq!(
        char_emission(&table, &group, 0, "在", &reading("eng")),
        ALTERED_EMISSION * EMISSION_WEIGHT,
        "零声母组只认组内音节（不含 eng）"
    );
}

#[test]
fn compose_key_distinguishes_jian_pin_shapes() {
    use cloudime_dictionary::SyllablePattern;

    let prefix = compose_key("", &[SyllablePattern::prefix("z")]);
    let initial = compose_key("", &[SyllablePattern::initial("z")]);
    assert_ne!(prefix, initial);
    let group_members = vec!["en".to_owned(), "er".to_owned()];
    let group = compose_key("", &[SyllablePattern::group("e", &group_members)]);
    let plain = compose_key("", &[SyllablePattern::prefix("e")]);
    assert_ne!(plain, group);
}

/// 记下每次送进模型的候选条数；全打 0 分，不改顺序。
struct WindowProbe(Arc<Mutex<Vec<usize>>>);

impl ChoiceModel for WindowProbe {
    fn align(&self, _keys: &str, _syllables: &[String]) -> Option<Vec<u32>> {
        Some(vec![1])
    }

    fn letter_units(&self, _keys: &str) -> Vec<u32> {
        vec![1]
    }

    fn score(&self, _context: &str, _typed: &[u32], texts: &[&str]) -> Vec<f32> {
        self.0.lock().unwrap().push(texts.len());
        vec![0.0; texts.len()]
    }
}

#[test]
fn choice_tier_limits_how_many_candidates_the_model_scores() {
    const CHARS: [&str; 20] = [
        "是", "时", "十", "使", "事", "市", "世", "式", "士", "示", "石", "实", "识", "史", "始",
        "施", "师", "诗", "湿", "失",
    ];
    let dict: String = CHARS
        .iter()
        .enumerate()
        .map(|(index, ch)| format!("{ch}\tshi\t{}\n", 10_000 - index))
        .collect();
    let counts = Arc::new(Mutex::new(Vec::new()));
    let mut engine = Engine::new(Dictionary::parse(&dict).unwrap());
    engine.set_choice_model(Some(Arc::new(WindowProbe(counts.clone()))));
    for c in "shi".chars() {
        engine.push(c);
    }
    let total = engine.query().unwrap().candidates.items.len();
    assert!(total >= 9, "示例词库应至少有 9 条候选，实际 {total}");

    for (tier, expected) in [
        (ChoiceTier::Saver, total.min(5)),
        (ChoiceTier::Balanced, total.min(9)),
        (ChoiceTier::Accurate, total.min(WINDOW)),
    ] {
        counts.lock().unwrap().clear();
        engine.set_choice_tier(tier);
        let _ = engine.query();
        settle(&mut engine);
        let scored = counts.lock().unwrap().clone();
        assert_eq!(
            scored,
            vec![expected],
            "{tier:?} 应只把前 {expected} 条候选送给模型"
        );
    }
}

/// 假选词模型：按音节公共前缀对齐并给每个文本指定 logit；便于区分完整同音与末音节补全。
struct PrefixPrefers(Vec<(&'static str, f32)>);

impl ChoiceModel for PrefixPrefers {
    fn align(&self, keys: &str, syllables: &[String]) -> Option<Vec<u32>> {
        let mut rest = keys;
        let mut units = Vec::new();
        for syllable in syllables {
            let common = rest
                .bytes()
                .zip(syllable.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            if common == 0 {
                return None;
            }
            units.push(2 * common as u32 + u32::from(common == syllable.len()));
            rest = &rest[common..];
        }
        rest.is_empty().then_some(units)
    }

    fn letter_units(&self, _keys: &str) -> Vec<u32> {
        vec![1]
    }

    fn score(&self, _context: &str, _typed: &[u32], texts: &[&str]) -> Vec<f32> {
        texts
            .iter()
            .map(|text| {
                self.0
                    .iter()
                    .find_map(|(candidate, logit)| (text == candidate).then_some(*logit))
                    .unwrap_or(0.0)
            })
            .collect()
    }
}

/// 词频固定、不参与学习的假语言模型：给指定词一个比未知字更高的对数概率。
struct FixedLm(&'static [(&'static str, f64)]);

impl crate::sentence::LanguageModel for FixedLm {
    fn log_prob(&self, _previous: Option<&str>, word: &str) -> Option<f64> {
        self.0
            .iter()
            .find_map(|(candidate, value)| (*candidate == word).then_some(*value))
    }
}

/// 静态用户词库学习器：只提供用户词查询，用来复现「误学自造词蒸发真整句」。
struct StaticUserWords {
    words: Dictionary,
    names: Vec<&'static str>,
}

impl crate::engine::Learner for StaticUserWords {
    fn record(&mut self, _candidate: &crate::candidate::Candidate) {}

    fn weight(&self, _text: &str) -> u32 {
        0
    }

    fn rank_weight(&self, _text: &str) -> f64 {
        1.0
    }

    fn user_words(&self) -> Option<&Dictionary> {
        Some(&self.words)
    }

    fn has_user_word(&self, text: &str) -> bool {
        self.names.contains(&text)
    }

    fn is_user_word(&self, text: &str) -> bool {
        self.names.contains(&text)
    }
}

#[test]
fn sentence_display_limit_declines_with_syllable_count() {
    assert_eq!(crate::engine::query::sentence_display_limit(0), 1);
    assert_eq!(crate::engine::query::sentence_display_limit(2), 1);
    assert_eq!(crate::engine::query::sentence_display_limit(3), 3);
    assert_eq!(crate::engine::query::sentence_display_limit(4), 3);
    assert_eq!(crate::engine::query::sentence_display_limit(5), 2);
    assert_eq!(crate::engine::query::sentence_display_limit(7), 2);
}

#[test]
fn three_syllable_sentences_offer_alternates_and_rerank_with_choice_model() {
    use crate::candidate::CandidateKind;

    let dictionary = Dictionary::parse(
        "陈\tchen\t50000\n趁\tchen\t15000\n沉\tchen\t12000\n后台\thou tai\t60000\n",
    )
    .unwrap();
    let mut engine = Engine::new(dictionary);
    engine.set_input("chenhoutai");
    let sentences: Vec<String> = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .filter(|candidate| candidate.kind == CandidateKind::Sentence)
        .map(|candidate| candidate.text)
        .collect();
    assert!(
        sentences.len() >= 2,
        "3 音节应给出多条整句备选：{sentences:?}"
    );
    assert!(
        sentences.iter().any(|text| text == "陈后台"),
        "{sentences:?}"
    );
    assert!(
        sentences.iter().any(|text| text == "趁后台"),
        "{sentences:?}"
    );

    engine.set_choice_model(Some(Arc::new(Prefers("趁后台"))));
    let _ = engine.query().unwrap();
    settle(&mut engine);
    let top = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(top.text, "趁后台", "3 音节整句应进入知意重排");
}

#[test]
fn user_word_single_node_does_not_kill_real_sentence_alternates() {
    let dictionary = Dictionary::parse(
        "刚\tgang\t50000\n忘\twang\t40000\n说了\tshuo le\t60000\n钢网\tgang wang\t2000\n",
    )
    .unwrap();
    let user = Dictionary::parse("钢网说了\tgang wang shuo le\t1000000\n").unwrap();
    let mut engine = Engine::new(dictionary).with_learner(Box::new(StaticUserWords {
        words: user,
        names: vec!["钢网说了"],
    }));
    engine.set_input("gangwangshuole");
    let texts: Vec<String> = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .take(4)
        .map(|candidate| candidate.text)
        .collect();
    assert_eq!(texts[0], "钢网说了", "{texts:?}");
    assert!(
        texts.iter().take(2).any(|text| text == "刚忘说了"),
        "误学自造词不得蒸发真整句：{texts:?}"
    );

    engine.set_choice_model(Some(Arc::new(Prefers("刚忘说了"))));
    let _ = engine.query().unwrap();
    settle(&mut engine);
    let top = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(top.text, "刚忘说了");
}

#[test]
fn choice_requires_model_support_to_leave_the_leading_alignment() {
    let dictionary = "生僻\tsheng pi\t9000\n生坯\tsheng pi\t100\n生平\tsheng ping\t500\n";
    let lm = FixedLm(&[("生僻", -8.0), ("生坯", -8.0), ("生平", -1.0)]);
    for (input, logits, expected) in [
        ("shengpi", vec![("生平", 1.0), ("生坯", 2.0)], "生僻"),
        // 生平只比单个同音词略高，未超过首条读法的总概率。
        ("shengpi", vec![("生平", 0.2)], "生僻"),
        ("shengpi", vec![("生平", 10.0)], "生平"),
        ("shengpi", vec![("生坯", 10.0)], "生坯"),
    ] {
        let mut engine = Engine::new(Dictionary::parse(dictionary).unwrap())
            .with_language_model(Box::new(FixedLm(lm.0)));
        engine.set_choice_model(Some(Arc::new(PrefixPrefers(logits))));
        engine.set_input(input);
        assert_eq!(first_texts(&engine)[0], "生僻", "{input}");
        settle(&mut engine);
        assert_eq!(first_texts(&engine)[0], expected, "{input}");
    }
}

#[test]
fn whole_reading_competes_as_a_group_but_peers_keep_their_individual_scores() {
    let dictionary =
        Dictionary::parse("生僻\tsheng pi\t9000\n生皮\tsheng pi\t100\n生平\tsheng ping\t500\n")
            .unwrap();
    let lm = FixedLm(&[("生僻", -12.0), ("生皮", -12.0), ("生平", -12.0)]);
    let mut engine = Engine::new(dictionary).with_language_model(Box::new(FixedLm(lm.0)));
    engine.set_choice_model(Some(Arc::new(PrefixPrefers(vec![
        ("生皮", 1.0),
        ("生平", 4.5),
    ]))));
    engine.set_input("shengpi");
    assert_eq!(first_texts(&engine)[0], "生僻");
    settle(&mut engine);
    assert_eq!(
        first_texts(&engine)[0],
        "生僻",
        "同音词分摊概率后，补全词仍需同时赢过读法总概率与融合分"
    );
}

#[test]
fn choice_can_promote_words_with_an_incomplete_last_syllable() {
    for (input, initial, word, dictionary) in [
        (
            "niha",
            "你哈",
            "你好",
            "你哈\tni ha\t100\n你好\tni hao\t9000\n",
        ),
        (
            "kenen",
            "肯恩",
            "可能",
            "肯恩\tken en\t100\n可能\tke neng\t9000\n",
        ),
        (
            "canka",
            "餐卡",
            "参考",
            "餐卡\tcan ka\t100\n参考\tcan kao\t9000\n",
        ),
        (
            "gongka",
            "工卡",
            "公开",
            "工卡\tgong ka\t100\n公开\tgong kai\t9000\n",
        ),
        (
            "bunen",
            "不嫩",
            "不能",
            "不嫩\tbu nen\t100\n不能\tbu neng\t9000\n",
        ),
        (
            "meiyo",
            "没哟",
            "没有",
            "没哟\tmei yo\t100\n美哟\tmei yo\t10\n没有\tmei you\t9000\n",
        ),
    ] {
        let mut engine = Engine::new(Dictionary::parse(dictionary).unwrap());
        engine.set_choice_model(Some(Arc::new(PrefixPrefers(vec![(word, 10.0)]))));
        engine.set_input(input);
        assert_eq!(first_texts(&engine)[0], initial, "{input}");
        settle(&mut engine);
        assert_eq!(first_texts(&engine)[0], word, "{input}");
    }
}

#[test]
fn rerank_orders_runner_up_sentence_before_trimming() {
    let mut engine = Engine::new(
        Dictionary::parse(
            "我们\two men\t5000\n明天\tming tian\t5000\n三部\tsan bu\t9000\n散步\tsan bu\t500\n散布\tsan bu\t400\n",
        )
        .unwrap(),
    );
    engine.set_choice_model(Some(Arc::new(PrefixPrefers(vec![
        ("我们明天散步", 8.0),
        ("我们明天散布", 6.0),
        ("我们明天三部", -4.0),
    ]))));
    engine.set_input("womenmingtiansanbu");
    let _ = engine.query().unwrap();
    settle(&mut engine);
    let texts = first_texts(&engine);
    assert_eq!(texts[0], "我们明天散步", "{texts:?}");
    assert_eq!(texts[1], "我们明天散布", "{texts:?}");
}

#[test]
fn unlearned_word_with_context_relaxes_rank_prior_but_learned_word_keeps_it() {
    struct MildlyPrefers(&'static str, f32);
    impl ChoiceModel for MildlyPrefers {
        fn align(&self, keys: &str, syllables: &[String]) -> Option<Vec<u32>> {
            (syllables.concat() == keys).then(|| vec![1; syllables.len()])
        }
        fn letter_units(&self, _keys: &str) -> Vec<u32> {
            vec![1]
        }
        fn score(&self, _context: &str, _typed: &[u32], texts: &[&str]) -> Vec<f32> {
            texts
                .iter()
                .map(|text| if *text == self.0 { self.1 } else { 0.0 })
                .collect()
        }
    }
    struct Learned(&'static str);
    impl crate::engine::Learner for Learned {
        fn record(&mut self, _candidate: &crate::candidate::Candidate) {}
        fn weight(&self, text: &str) -> u32 {
            u32::from(text == self.0)
        }
    }
    let dictionary_text = "尝试\tchang shi\t9000\n常识\tchang shi\t1000\n";
    let mut engine = Engine::new(Dictionary::parse(dictionary_text).unwrap());
    engine.set_choice_model(Some(Arc::new(MildlyPrefers("常识", 2.0))));
    engine.set_input("changshi");
    settle(&mut engine);
    assert_eq!(first_texts(&engine)[0], "尝试", "无前文保持完整位置先验");

    engine.set_rescoring_context(Some("最基本的生活".to_owned()));
    engine.set_input("changshi");
    settle(&mut engine);
    assert_eq!(
        first_texts(&engine)[0],
        "常识",
        "有真实中文前文且首位未学过时放宽先验"
    );

    let mut learned = Engine::new(Dictionary::parse(dictionary_text).unwrap())
        .with_learner(Box::new(Learned("尝试")));
    learned.set_choice_model(Some(Arc::new(MildlyPrefers("常识", 2.0))));
    learned.set_rescoring_context(Some("最基本的生活".to_owned()));
    learned.set_input("changshi");
    settle(&mut learned);
    assert_eq!(first_texts(&learned)[0], "尝试", "已学词保持完整位置先验");
}

#[test]
fn corrected_candidate_aligns_with_corrected_pinyin_for_choice() {
    struct ExactPrefers(&'static str);
    impl ChoiceModel for ExactPrefers {
        fn align(&self, keys: &str, syllables: &[String]) -> Option<Vec<u32>> {
            (syllables.concat() == keys).then(|| vec![1; syllables.len()])
        }
        fn letter_units(&self, _keys: &str) -> Vec<u32> {
            vec![1]
        }
        fn score(&self, _context: &str, _typed: &[u32], texts: &[&str]) -> Vec<f32> {
            texts
                .iter()
                .map(|text| if *text == self.0 { 10.0 } else { 0.0 })
                .collect()
        }
    }
    let dictionary =
        Dictionary::parse("你好吗\tni hao ma\t5000\n拟好吗\tni hao ma\t1000\n").unwrap();
    let mut engine = Engine::new(dictionary);
    engine.set_choice_model(Some(Arc::new(ExactPrefers("拟好吗"))));
    engine.set_input("nihoama");
    let query = engine.query().unwrap();
    assert!(
        query
            .candidates
            .items
            .iter()
            .any(|candidate| candidate.text == "你好吗"),
        "纠错读法应带出 你好吗"
    );
    assert!(
        engine.rescoring_pending(),
        "纠正候选按纠正后的拼音对齐进选词模型"
    );
    settle(&mut engine);
    assert_eq!(first_texts(&engine)[0], "拟好吗");
}

#[test]
fn choice_window_keeps_trailing_whole_word_behind_sentence_pool() {
    let dictionary = Dictionary::parse(
        "不\tbu\t90000\n补\tbu\t80000\n部\tbu\t70000\n许\txu\t90000\n须\txu\t80000\n呀\tya\t90000\n压\tya\t80000\n亚\tya\t70000\n不许压\tbu xu ya\t95000\n",
    )
    .unwrap();
    struct PrefersWholeWord;
    impl ChoiceModel for PrefersWholeWord {
        fn align(&self, keys: &str, syllables: &[String]) -> Option<Vec<u32>> {
            (syllables.concat() == keys).then(|| vec![1; syllables.len()])
        }
        fn letter_units(&self, _keys: &str) -> Vec<u32> {
            vec![1]
        }
        fn score(&self, _context: &str, _typed: &[u32], texts: &[&str]) -> Vec<f32> {
            texts
                .iter()
                .map(|text| if *text == "不许压" { 100.0 } else { 0.0 })
                .collect()
        }
    }
    let mut engine = Engine::new(dictionary);
    engine.set_choice_model(Some(Arc::new(PrefersWholeWord)));
    engine.set_choice_tier(ChoiceTier::Balanced);
    engine.set_input("buxuya");
    let _ = engine.query().unwrap();
    settle(&mut engine);
    let top = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(
        top.text, "不许压",
        "Balanced 档不应因整句重排池挤掉紧随其后的全覆盖词库词"
    );
}
