//! 全拼跨音节边界换位备选。

use super::CountingLearner;
use crate::engine::tests::engine;
use crate::sentence::LanguageModel;
use crate::{CandidateKind, Engine, Learner};
use cloudime_dictionary::Dictionary;
use std::collections::HashMap;

struct Model;

impl LanguageModel for Model {
    fn log_prob(&self, _previous: Option<&str>, word: &str) -> Option<f64> {
        match word {
            "在" | "啊" => Some(-2.0),
            "里面" | "在里面" => Some(-3.0),
            "藜麦" | "买" | "卖" => Some(-9.0),
            "那" => Some(-5.0),
            _ => Some(-10.0),
        }
    }
}

const WORDS: &str = concat!(
    "藜麦\tli mai\t1000\n",
    "在\tzai\t1000\n",
    "里面\tli mian\t1000\n",
    "在里面\tzai li mian\t1000\n",
    "那\tna\t1000\n",
    "啊\ta\t1000\n",
    "买卖\tmai mai\t1000\n",
);

#[test]
fn boundary_transpose_offers_repaired_sentence_and_learns_typo() {
    let mut learner = CountingLearner(HashMap::new());
    learner.record_choice("li mian", "里面");
    let _ = engine();
    let mut engine = Engine::new(Dictionary::parse(WORDS).unwrap())
        .with_language_model(Box::new(Model))
        .with_learner(Box::new(learner));

    engine.set_input("limaina");
    let query = engine.query().unwrap();
    let alternate = query
        .candidates
        .items
        .iter()
        .find(|candidate| candidate.text == "里面啊")
        .cloned()
        .expect("里面啊 应作为跨音节换位备选出现");
    assert_eq!(alternate.kind, CandidateKind::Sentence);
    assert!(query.candidates.items.iter().any(|c| c.text == "藜麦那"));

    assert_eq!(engine.commit(&alternate).as_deref(), Some("里面啊"));
    assert!(engine.composition().is_empty());
    assert_eq!(engine.learner().typo_count("main", "mian"), 1);
    assert_eq!(engine.learner().typo_count("mai", "mian"), 0);
}

#[test]
fn complete_normal_pinyin_has_no_boundary_transpose_alternate() {
    let mut engine = Engine::new(Dictionary::parse(WORDS).unwrap());
    for input in ["maimai", "limai"] {
        engine.set_input(input);
        let query = engine.query().unwrap();
        assert!(
            query
                .candidates
                .items
                .iter()
                .all(|candidate| candidate.text != "里面啊" && candidate.text != "理卖"),
            "{input}: {:?}",
            query
                .candidates
                .items
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>()
        );
    }
}
