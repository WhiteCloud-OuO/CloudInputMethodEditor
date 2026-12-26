//! 拼音分类重排（`arrange`）、拆开音节读法与首屏单字保底。

use std::collections::HashMap;

use cloudime_dictionary::Dictionary;

use super::CountingLearner;
use crate::engine::{Engine, Learner};

fn texts_of(engine: &Engine) -> Vec<String> {
    engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .map(|candidate| candidate.text)
        .collect()
}

fn position(texts: &[String], text: &str) -> usize {
    texts
        .iter()
        .position(|candidate| candidate == text)
        .unwrap_or_else(|| panic!("{text} 不在候选里：{texts:?}"))
}

#[test]
fn split_readings_do_not_inherit_short_key_choice_history() {
    // `jietu` 也切得成 `ji e tu`：在 `jie` 下选过的 饥饿 用不上后面的 `tu`，不排到读音正好对上的 捷途 前面；
    // 单敲 `jie` 时记录照常生效
    let dictionary = concat!(
        "截图\tjie tu\t50000\n",
        "捷途\tjie tu\t20000\n",
        "饥饿\tji e\t20000\n",
        "接\tjie\t90000\n",
        "姐\tjie\t80000\n",
    );
    let mut learner = CountingLearner(HashMap::new());
    for _ in 0..5 {
        learner.record_choice("jie", "饥饿");
    }
    let mut engine =
        Engine::new(Dictionary::parse(dictionary).unwrap()).with_learner(Box::new(learner));

    engine.set_input("jietu");
    let jietu = texts_of(&engine);
    assert_eq!(&jietu[..2], ["截图", "捷途"], "{jietu:?}");
    assert!(jietu.iter().any(|text| text == "饥饿"), "{jietu:?}");

    engine.set_input("jie");
    let jie = texts_of(&engine);
    assert_eq!(jie[0], "饥饿", "{jie:?}");
}

#[test]
fn split_prefix_prefixes_with_short_key_choice_history_stay_behind_singles() {
    // `gongfang` 拆碎首音节的短前缀（`g…` 个/给、`go` 乖哦）不借短键选词记录挤到首页单字前
    let dictionary = concat!(
        "工坊\tgong fang\t50000\n",
        "攻防\tgong fang\t40000\n",
        "工房\tgong fang\t30000\n",
        "公方\tgong fang\t20000\n",
        "公房\tgong fang\t10000\n",
        "共\tgong\t90000\n",
        "公\tgong\t80000\n",
        "工\tgong\t70000\n",
        "乖哦\tguai o\t500\n",
        "个\tge\t900000\n",
        "给\tgei\t800000\n",
    );
    let mut learner = CountingLearner(HashMap::new());
    for _ in 0..5 {
        learner.record_choice("g", "个");
        learner.record_choice("g", "给");
        learner.record_choice("go", "乖哦");
    }
    let mut engine =
        Engine::new(Dictionary::parse(dictionary).unwrap()).with_learner(Box::new(learner));
    engine.set_input("gongfang");
    let full = texts_of(&engine);
    assert_eq!(
        &full[..8],
        ["工坊", "攻防", "工房", "公方", "公房", "共", "公", "工"],
        "gongfang 首页不应混入拆读前缀 乖哦/个/给：{full:?}"
    );
}

#[test]
fn unworded_full_pinyin_keeps_single_chars_continuous() {
    // 无原样整词、首音节单字超过 9 个时，头一批首音节单字连续；至多一个与整串只差一次编辑的
    // 拆读前缀留在单字之前兜底，贴近敲入读音的至多 3 条拆读放在头一批单字之后，远的排到全部单字之后
    let mut dict = String::from(concat!(
        "研判\tyan pan\t90000\n",
        "眼皮\tyan pi\t85000\n",
        "眼泡\tyan pao\t80000\n",
        "赝品\tyan pin\t75000\n",
        "议案\tyi an\t95000\n",
        "延安\tyan an\t92000\n",
        "亚诺\tya nuo\t70000\n",
        "牌\tpai\t9000\n",
    ));
    let chars = [
        "严", "颜", "演", "燕", "言", "眼", "沿", "研", "烟", "岩", "盐", "验",
    ];
    for (i, ch) in chars.iter().enumerate() {
        dict.push_str(&format!("{ch}\tyan\t{}\n", 50000 - i * 1000));
    }
    let mut engine = Engine::new(Dictionary::parse(&dict).unwrap());
    engine.set_input("yanpai");
    let texts = texts_of(&engine);
    assert!(
        position(&texts, "研判") < position(&texts, "严"),
        "近整串的拆读前缀可留一条在单字前兜底：{texts:?}"
    );
    let first_single = position(&texts, "严");
    // 与 `arrange::SINGLE_CHARS_BEFORE_SPLIT` 一致：拆读词前先出一页首音节单字。
    let lead = 9;
    assert_eq!(
        &texts[first_single..first_single + lead],
        &chars[..lead],
        "头一批首音节单字应连续：{texts:?}"
    );
    let last_single = position(&texts, "验");
    assert!(
        position(&texts, "眼皮") < last_single,
        "贴近敲入读音的拆读可留在单字中间：{texts:?}"
    );
    for far in ["议案", "延安", "亚诺"] {
        assert!(
            position(&texts, far) > last_single,
            "{far} 应排在首音节全部单字之后：{texts:?}"
        );
    }
}

#[test]
fn unworded_input_with_clean_prefix_ranks_it_ahead_of_split_prefix() {
    // `qianliangye`：无整词但存在可靠原样多字前缀 前两，拆读前缀 前两月 不能越过 前两 或单字
    let dictionary = concat!(
        "前两月\tqian liang yue\t50000\n",
        "前两\tqian liang\t30000\n",
        "前\tqian\t90000\n",
        "钱\tqian\t80000\n",
        "页\tye\t5000\n",
    );
    let mut engine = Engine::new(Dictionary::parse(dictionary).unwrap());
    engine.set_input("qianliangye");
    let texts = texts_of(&engine);
    assert!(
        position(&texts, "前两") < position(&texts, "前"),
        "{texts:?}"
    );
    assert!(
        position(&texts, "钱") < position(&texts, "前两月"),
        "{texts:?}"
    );
}

#[test]
fn exact_homophones_get_one_extra_slot_before_singles() {
    // 单字前已有 6 个词时，第 7 个位置只给完整同音词；第 8 个同音词排到单字后面，第一个单字仍在第一页
    let mut dictionary = String::new();
    let homophones = [
        "句首", "句手", "句守", "句收", "句售", "句瘦", "句兽", "句寿",
    ];
    for (i, word) in homophones.iter().enumerate() {
        dictionary.push_str(&format!("{word}\tju shou\t{}\n", 90000 - i * 1000));
    }
    dictionary.push_str("句\tju\t95000\n据\tshou\t90000\n手\tshou\t80000\n");
    let mut engine = Engine::new(Dictionary::parse(&dictionary).unwrap());
    engine.set_input("jushou");
    let texts = texts_of(&engine);
    assert_eq!(&texts[..7], &homophones[..7], "{texts:?}");
    assert_eq!(texts[7], "句", "{texts:?}");
    assert!(
        position(&texts, homophones[7]) >= 8,
        "第 8 个同音词应排到单字后面：{texts:?}"
    );
    assert!(
        position(&texts, "句") < 9,
        "第一个单字仍在第一页：{texts:?}"
    );
}
