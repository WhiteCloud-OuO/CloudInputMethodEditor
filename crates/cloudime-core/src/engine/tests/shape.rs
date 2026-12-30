//! 形码输入：前缀查询、按权重排序、上屏消耗、大小写与 v 模式。

use super::*;

const SHAPE_TABLE: &str = "\
a\t工\t20
a\t戈\t10
aa\t式\t20
aaa\t工\t10
aaaa\t工\t20
aaaa\t恭恭敬敬\t10
w\t人\t20
ww\t从\t10
wqvb\t你好\t20
wqvb\t您好\t10
fcms\t云朵\t10
";

/// 挂上形码码表的引擎（拼音词库只给 z 模式用）。
fn shape_engine() -> Engine {
    let mut engine =
        Engine::new(Dictionary::parse("云朵\tyun duo\t9000\n你好\tni hao\t8000\n").unwrap());
    let mut table = crate::shape::Table::parse(SHAPE_TABLE, 4).0;
    let problems = table.load_level_one("a\t工\ng\t一\nw\t人\n");
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape(Some(table));
    engine
}

/// 声笔飞单的最小码表：符号 / 数字编码、关闭 z 模式与通配、V 模式用拼音日期。
fn shengbi_engine() -> Engine {
    let mut engine = Engine::new(Dictionary::parse("云朵\tyun duo\t9000\n").unwrap());
    let source = "\
d\t的\t1
y\t一\t1
b'\t巴\t1
b'a\t边缘\t1
b,\t百\t1
b,a\t报纸\t1
b,aa\t班级\t1
0\t零\t1
z\t走\t1
zre\t做\t1
";
    let options = crate::shape::TableOptions {
        alphabet: crate::shape::CodeAlphabet::new("abcdefghijklmnopqrstuvwxyz';,./0123456789")
            .unwrap(),
        z_modes: false,
        wildcard: false,
        digits_as_code: true,
        name_plate: false,
        pinyin_v_mode_shortcuts: true,
        phrase_abbreviation: false,
        top_immediate: vec![2, 3, 4],
        top_delayed: false,
        extended_always: false,
        numeric_hints: false,
        filter_strength: 0,
        candidate_dedup: true,
        cangjie: false,
        cangjie_quick: false,
        cangjie_sentence: false,
    };
    let (table, problems) = crate::shape::Table::parse_with_options(source, 4, options);
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape(Some(table));
    engine
}

fn candidates(engine: &Engine) -> Vec<String> {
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
fn shape_english_correction_follows_the_option() {
    let mut engine = shape_engine()
        .with_english(cloudime_dictionary::WordList::parse("hello\thello\t1000\n").unwrap())
        .with_typos(crate::english::Typos::parse("helo\thello\n"));
    engine.set_shape_mixture_input(true);
    engine.set_input("helo");
    let english = |engine: &Engine| -> Vec<String> {
        engine
            .query()
            .map(|query| query.candidates.items)
            .unwrap_or_default()
            .into_iter()
            .filter(|candidate| candidate.kind == CandidateKind::English)
            .map(|candidate| candidate.text)
            .collect()
    };
    assert!(
        !english(&engine).iter().any(|word| word == "hello"),
        "关闭纠错时不补拼错的英文词"
    );
    engine.set_english_correction(crate::english::EnglishCorrection::Basic);
    assert!(
        english(&engine).iter().any(|word| word == "hello"),
        "基本纠错用误拼表补回 hello"
    );
}

#[test]
fn shape_words_get_the_standard_phrase_code() {
    let table =
        crate::shape::Table::parse("gd\t天\t10\nrnb\t气\t10\nkhk\t中\t10\nlgyi\t国\t10\n", 4).0;
    // 二字词：各取前两码；三字 / 四字 / 多字按五笔词组规则。
    assert_eq!(table.word_code("天气").as_deref(), Some("gdrn"));
    assert_eq!(table.word_code("中国").as_deref(), Some("khlg"));
    assert_eq!(table.word_code("天气中").as_deref(), Some("grkh"), "1+1+2");
}

#[test]
fn shape_remaining_codes_follow_the_option() {
    let mut engine = shape_engine();
    engine.set_input("fc");
    let candidate = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(candidate.text, "云朵");
    assert_eq!(candidate.auxiliary, None, "开关没开时不挂剩余编码");

    engine.set_shape_remaining_codes(true);
    let candidate = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(
        candidate.auxiliary.as_deref(),
        Some("ms"),
        "完整编码 fcms 去掉已敲的 fc"
    );

    engine.set_input("fcms");
    let candidate = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(candidate.auxiliary, None, "已经敲完整编码就没有剩余");
}

#[test]
fn shengbi_symbols_and_digits_are_code_keys() {
    let mut engine = shengbi_engine();
    engine.set_input("d");
    assert_eq!(candidates(&engine), ["的"]);
    engine.set_input("b'");
    assert_eq!(candidates(&engine), ["巴", "边缘"]);
    engine.set_input("b'a");
    assert_eq!(candidates(&engine), ["边缘"]);
    engine.set_input("b,");
    assert_eq!(candidates(&engine), ["百", "报纸", "班级"]);
    engine.set_input("b,aa");
    assert_eq!(candidates(&engine), ["班级"]);
    engine.set_input("0");
    assert_eq!(candidates(&engine), ["零"]);
}

#[test]
fn shengbi_z_is_a_literal_code_not_a_mode() {
    let mut engine = shengbi_engine();
    engine.set_input("z");
    assert_eq!(candidates(&engine), ["走", "做"]);
    assert!(!engine.shape_z_mode(), "声笔关闭 z 模式");
    engine.set_input("zyun");
    assert!(!engine.shape_z_mode(), "z 开头也不进 z 模式");
    engine.set_input("zre");
    let query = engine.query().unwrap();
    assert_eq!(
        query.marked_text(),
        "zre",
        "声笔的 z 是普通编码，不能显示成通配符"
    );
    assert_eq!(query.typed_display.as_deref(), Some("zre"));
    assert_eq!(query.candidates.items[0].text, "做");
}

#[test]
fn shengbi_commits_the_whole_code_with_apostrophes() {
    let mut engine = shengbi_engine();
    engine.set_input("b'a");
    assert_eq!(engine.shape_code_len(), Some(3), "`'` 也算一位编码");
    let candidate = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(candidate.text, "边缘");
    assert_eq!(engine.commit(&candidate).as_deref(), Some("边缘"));
    assert!(engine.composition().is_empty(), "整段 b'a 都要被吃掉");
}

#[test]
fn shengbi_v_mode_uses_pinyin_date_shortcuts() {
    let mut engine = shengbi_engine();
    engine.start_expression();
    engine.push('r');
    engine.push('q');
    let items = engine.query().unwrap().candidates.items;
    assert!(!items.is_empty(), "vrq 应该出日期候选");
    assert!(
        items
            .iter()
            .all(|candidate| candidate.kind == CandidateKind::Shortcut),
        "声笔 V 模式日期走拼音快捷候选"
    );
}

#[test]
fn shengbi_v_mode_also_gets_script_candidates() {
    let mut engine = shengbi_engine();
    engine.set_script_v_mode(vec![crate::shortcut::ScriptVMode {
        prefix: "unit".to_owned(),
        candidates: vec![crate::shortcut::ScriptVModeCandidate {
            text: "米".to_owned(),
            display: None,
            priority: 0,
        }],
    }]);
    engine.start_expression();
    for character in "unit".chars() {
        engine.push(character);
    }
    assert!(
        engine
            .query()
            .unwrap()
            .candidates
            .items
            .iter()
            .any(|candidate| candidate.text == "米"),
        "形码 V 模式也接脚本候选"
    );
}

#[test]
fn shengbi_uppercase_codes_use_the_extended_table() {
    let mut engine = shengbi_engine();
    let (extended, problems) =
        crate::shape::ExtendedTable::parse("cmwl\t魑魅魍魉\t5\njsjm\t计算机\t44\njsjm\t计算\t20\n");
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape_extended(Some(extended));

    // 第二码大写：4 字及以上
    for c in ['c', 'M', 'w', 'l'] {
        engine.push(c);
    }
    assert_eq!(engine.query().unwrap().candidates.items[0].text, "魑魅魍魉");

    // 第三码大写：2–3 字
    engine.clear();
    for c in ['j', 's', 'J', 'm'] {
        engine.push(c);
    }
    let query = engine.query().unwrap();
    let texts: Vec<&str> = query
        .candidates
        .items
        .iter()
        .map(|candidate| candidate.text.as_str())
        .collect();
    assert!(texts.contains(&"计算机"), "{texts:?}");
    assert!(!texts.contains(&"魑魅魍魉"), "{texts:?}");
}

#[test]
fn shape_full_code_shows_the_short_code_hint() {
    let mut engine = Engine::new(Dictionary::default());
    engine.set_shape(Some(
        crate::shape::Table::parse("xx\t学\t10\nxxoo\t学\t10\n", 4).0,
    ));
    let (hints, problems) = crate::shape::HintTable::parse("学\txx xxoo\n");
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape_hints(Some(hints));

    engine.set_input("xxoo");
    let item = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .find(|candidate| candidate.text == "学")
        .expect("学");
    assert_eq!(item.reading.as_deref(), Some("xx"), "敲全码时提示简码");

    engine.set_input("xx");
    let item = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .find(|candidate| candidate.text == "学")
        .expect("学");
    assert_eq!(item.reading, None, "输入比提示码短时不提示");
}

#[test]
fn shape_single_initial_offers_shengbi_prompts() {
    let mut engine = Engine::new(Dictionary::default());
    let options = crate::shape::TableOptions {
        alphabet: crate::shape::CodeAlphabet::new("abcdefghijklmnopqrstuvwxyz").unwrap(),
        z_modes: false,
        wildcard: false,
        ..crate::shape::TableOptions::default()
    };
    let (table, problems) = crate::shape::Table::parse_with_options(
        "s\t是\t100\nse\t事\t50\nsi\t十\t40\nsu\t书\t30\nso\t手\t20\nsa\t水\t10\n",
        4,
        options,
    );
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape(Some(table));
    let (hints, problems) = crate::shape::HintTable::parse("是\ts se\n");
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape_hints(Some(hints));

    engine.set_input("s");
    let items = engine.query().unwrap().candidates.items;
    assert_eq!(items[0].text, "是", "首选不变");
    let prompts: Vec<(&str, Option<&str>)> = items
        .iter()
        .skip(1)
        .take(5)
        .map(|candidate| (candidate.text.as_str(), candidate.reading.as_deref()))
        .collect();
    assert!(prompts.contains(&("事", Some("e"))), "{prompts:?}");
    assert!(prompts.contains(&("十", Some("i"))), "{prompts:?}");
    assert!(prompts.contains(&("水", Some("a"))), "{prompts:?}");
}

#[test]
fn shape_numeric_prompts_are_opt_in() {
    let options = crate::shape::TableOptions {
        alphabet: crate::shape::CodeAlphabet::new("abcdefghijklmnopqrstuvwxyz0123456789").unwrap(),
        z_modes: false,
        wildcard: false,
        numeric_hints: true,
        ..crate::shape::TableOptions::default()
    };
    let mut engine = Engine::new(Dictionary::default());
    let (table, problems) =
        crate::shape::Table::parse_with_options("s\t是\t100\ns2\t二\t20\ns3\t三\t10\n", 4, options);
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape(Some(table));
    let (hints, _) = crate::shape::HintTable::parse("是\ts\n");
    engine.set_shape_hints(Some(hints));

    engine.set_input("s");
    let items = engine.query().unwrap().candidates.items;
    assert!(
        items
            .iter()
            .any(|candidate| candidate.text == "二" && candidate.reading.as_deref() == Some("2")),
        "{items:?}"
    );
    assert!(
        items
            .iter()
            .any(|candidate| candidate.text == "三" && candidate.reading.as_deref() == Some("3")),
        "{items:?}"
    );
}

#[test]
fn shape_filter_strength_hides_short_phrase_completions() {
    let make = |strength: u8| {
        let options = crate::shape::TableOptions {
            alphabet: crate::shape::CodeAlphabet::new("abcdefghijklmnopqrstuvwxyz").unwrap(),
            z_modes: false,
            wildcard: false,
            filter_strength: strength,
            ..crate::shape::TableOptions::default()
        };
        let mut engine = Engine::new(Dictionary::default());
        let (table, problems) = crate::shape::Table::parse_with_options(
            "g\t个\t100\nr\t人\t90\ngr\t个人\t80\ngrrp\t个人\t70\n",
            4,
            options,
        );
        assert!(problems.is_empty(), "{problems:?}");
        engine.set_shape(Some(table));
        engine
    };

    // 强度 4：`g` 的补全候选「个人」被过滤（2 + 2 <= 4）
    let mut engine = make(4);
    engine.set_input("g");
    let texts: Vec<String> = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .map(|candidate| candidate.text)
        .collect();
    assert!(!texts.contains(&"个人".to_owned()), "{texts:?}");

    // 敲全 `gr` 时不再过滤
    engine.set_input("gr");
    let texts: Vec<String> = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .map(|candidate| candidate.text)
        .collect();
    assert!(texts.contains(&"个人".to_owned()), "{texts:?}");

    // 强度 3：不过滤
    let mut engine = make(3);
    engine.set_input("g");
    assert!(
        engine
            .query()
            .unwrap()
            .candidates
            .items
            .iter()
            .any(|candidate| candidate.text == "个人"),
        "强度 3 不过滤"
    );
}

#[test]
fn shape_keeps_the_ten_code_table_for_more_strokes() {
    let options = crate::shape::TableOptions {
        alphabet: crate::shape::CodeAlphabet::new("abcdefghijklmnopqrstuvwxyz").unwrap(),
        z_modes: false,
        wildcard: false,
        ..crate::shape::TableOptions::default()
    };
    let mut engine = Engine::new(Dictionary::default());
    let (table, problems) =
        crate::shape::Table::parse_with_options("abcde\t飞\t100\nabcdea\t飞字\t90\n", 10, options);
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape(Some(table));

    for keys in ["abc", "abcd", "abcde"] {
        engine.set_input(keys);
        let texts: Vec<String> = engine
            .query()
            .unwrap()
            .candidates
            .items
            .into_iter()
            .map(|candidate| candidate.text)
            .collect();
        assert!(texts.contains(&"飞".to_owned()), "{keys}: {texts:?}");
    }
    // 第六码继续按前缀筛选出更长的词
    engine.set_input("abcdea");
    let texts: Vec<String> = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .map(|candidate| candidate.text)
        .collect();
    assert_eq!(texts, ["飞字"], "追加笔画后只剩精确命中的词");
}

#[test]
fn shape_multi_char_selection_becomes_a_user_word() {
    let mut engine =
        Engine::new(Dictionary::default()).with_learner(Box::new(WordLearner::default()));
    let options = crate::shape::TableOptions {
        alphabet: crate::shape::CodeAlphabet::new("ab'").unwrap(),
        ..crate::shape::TableOptions::default()
    };
    let (table, problems) =
        crate::shape::Table::parse_with_options("b'\t巴\t10\nb'a\t边缘\t5\n", 4, options);
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape(Some(table));

    engine.set_input("b'a");
    let edge = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .find(|candidate| candidate.text == "边缘")
        .expect("边缘");
    assert_eq!(engine.commit(&edge).as_deref(), Some("边缘"));

    engine.set_input("b'");
    assert_eq!(
        engine.query().unwrap().candidates.items[0].text,
        "边缘",
        "选过的多字词下次排在前面"
    );
}

#[test]
fn shengbi_stroke_lookup_adds_code_and_radical() {
    let mut engine = Engine::new(Dictionary::default());
    engine.set_shape(Some(crate::shape::Table::parse("d\t的\t10\n", 10).0));
    let options = crate::shape::TableOptions {
        alphabet: crate::shape::CodeAlphabet::new("aeiou").unwrap(),
        z_modes: false,
        wildcard: false,
        ..crate::shape::TableOptions::default()
    };
    let (strokes, problems) =
        crate::shape::Table::parse_with_options("uuao\t反\t10\n", 12, options);
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape_strokes(Some(strokes));
    let (reverse, problems) = crate::shape::ReverseTable::parse("反\tfvo\t又\n");
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape_reverse(Some(reverse));

    engine.set_input("uuao");
    let items = engine.query().unwrap().candidates.items;
    assert_eq!(items[0].text, "反");
    assert_eq!(items[0].reading.as_deref(), Some("fvo [又]"));
}

#[test]
fn shengbi_a_pinyin_reverse_lookup_adds_code_and_radical() {
    let mut engine = Engine::new(Dictionary::parse("防\tfang\t100\n房\tfang\t90\n").unwrap());
    engine.set_shape(Some(crate::shape::Table::parse("d\t的\t10\n", 10).0));
    let (reverse, problems) = crate::shape::ReverseTable::parse("防\tfaio\t阝\n房\tfoae\t户\n");
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape_reverse(Some(reverse));

    engine.set_input("afang");
    let items = engine.query().unwrap().candidates.items;
    assert_eq!(items[0].text, "防");
    assert_eq!(items[0].reading.as_deref(), Some("faio [阝]"));
    assert_eq!(items[1].reading.as_deref(), Some("foae [户]"));
}

#[test]
fn typing_a_prefix_lists_its_candidates_by_weight() {
    let mut engine = shape_engine();
    engine.set_input("a");
    assert_eq!(candidates(&engine), ["工", "式", "戈", "恭恭敬敬"]);
    let query = engine.query().unwrap();
    assert_eq!(query.tail, "a", "拼音行显示敲的编码");
    assert_eq!(query.marked_text(), "a");
    assert!(query.segmentations.is_empty(), "形码没有拼音切分");
    assert!(query.candidates.items.iter().all(|candidate| {
        candidate.kind == CandidateKind::Chinese && candidate.syllables.len() == 1
    }));

    // 四键是完整码，只剩这一条编码下的候选
    engine.set_input("aaaa");
    assert_eq!(candidates(&engine), ["工", "恭恭敬敬"]);
}

#[test]
fn selecting_a_candidate_consumes_the_whole_code() {
    let mut engine = shape_engine();
    engine.set_input("wqvb");
    let first = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(first.text, "你好");
    assert_eq!(engine.commit(&first).as_deref(), Some("你好"));
    assert!(engine.composition().is_empty());
}

#[test]
fn shifted_letters_are_still_code_keys() {
    let mut engine = shape_engine();
    // Shift / Caps Lock 卡着敲的编码键按小写参与匹配，拼音行按原样显示
    engine.set_input("Wqvb");
    assert_eq!(engine.composition().scope(), "wqvb");
    assert_eq!(engine.composition().typed_scope(), "Wqvb");
    let query = engine.query().unwrap();
    assert_eq!(query.tail, "Wqvb");
    assert_eq!(
        query
            .candidates
            .items
            .iter()
            .map(|candidate| candidate.text.as_str())
            .collect::<Vec<_>>(),
        ["你好", "您好"]
    );
}

#[test]
fn v_is_a_code_key_instead_of_the_expression_prefix() {
    let mut engine = shape_engine();
    engine.set_input("v");
    assert!(
        !engine.expression_mode(),
        "形码下 v 只是一个编码键，不进表达式"
    );
    assert!(!engine.v_mode_shortcut_active());
    assert!(engine.query().is_err(), "码表里没有 v，按切不动的串处理");
}

#[test]
fn backspacing_returns_to_the_previous_prefix() {
    let mut engine = shape_engine();
    engine.set_input("aaa");
    assert_eq!(candidates(&engine), ["工", "恭恭敬敬"]);
    assert!(engine.backspace());
    assert_eq!(candidates(&engine), ["式", "工", "恭恭敬敬"]);
}

#[test]
fn moving_the_cursor_into_the_code_keeps_the_preedit_raw() {
    let mut engine = shape_engine();
    engine.set_input("wqvb");
    engine.move_cursor_left();
    engine.move_cursor_left();
    let query = engine.query().unwrap();
    assert_eq!(query.marked_text(), "wqvb", "形码不插 `'` 分音节");
    assert_eq!(query.marked_cursor(), 2, "光标落在敲了两个键的位置");
    assert_eq!(query.candidates.items[0].text, "你好");
}

#[test]
fn unmounting_the_table_returns_to_full_pinyin() {
    let mut engine = shape_engine();
    engine.set_input("a");
    assert!(engine.query().is_ok());
    engine.clear();
    engine.set_shape(None);
    engine.set_input("a");
    // 空词库里 a 切不出候选；这里只确认没有再走形码那条路（没有「工」）
    assert!(
        engine
            .query()
            .map(|query| query.candidates.items.is_empty())
            .unwrap_or(true)
    );
}

#[test]
fn a_single_key_puts_the_level_one_shortcut_first() {
    let mut engine = shape_engine();
    engine.set_input("g");
    let query = engine.query().unwrap();
    let first = &query.candidates.items[0];
    assert_eq!(first.text, "一");
    assert_eq!(first.auxiliary.as_deref(), Some("①"), "一级简码带 [①] 角标");
    assert_eq!(first.kind, CandidateKind::Chinese);
    assert_eq!(
        engine.commit(first).as_deref(),
        Some("一"),
        "一级简码只吃一个键"
    );
    assert!(engine.composition().is_empty());
}

#[test]
fn a_wildcard_z_shows_as_a_star_and_matches_one_letter() {
    let mut engine = shape_engine();
    engine.set_input("wqzb");
    let query = engine.query().unwrap();
    assert_eq!(query.marked_text(), "wq*b", "z 通配在拼音行显示成 *");
    assert_eq!(query.candidates.items[0].text, "你好");
}

#[test]
fn z_mode_runs_pinyin_and_annotates_the_wubi_code() {
    let mut engine = shape_engine();
    engine.set_input("znihao");
    assert!(engine.shape_z_mode());
    assert_eq!(engine.shape_code_len(), None, "z 模式不算纯五笔");
    let query = engine.query().unwrap();
    assert_eq!(query.marked_text(), "znihao", "z 模式不插拼音分隔符");
    let candidate = query
        .candidates
        .items
        .iter()
        .find(|candidate| candidate.text == "你好")
        .expect("拼音引擎出 你好");
    assert_eq!(
        candidate.auxiliary.as_deref(),
        Some("wqvb"),
        "右侧标五笔完整码"
    );
    assert_eq!(engine.commit(candidate).as_deref(), Some("你好"));
    assert!(engine.composition().is_empty(), "选完整段（含前导 z）");
}

#[test]
fn z_mode_uses_fuzzy_rules() {
    let dictionary = Dictionary::parse("知识\tzhi shi\t500000\n资\tzi\t1000\n").unwrap();
    let mut engine = Engine::new(dictionary);
    engine.set_shape(Some(crate::shape::Table::parse(SHAPE_TABLE, 4).0));
    engine.set_fuzzy(crate::FuzzyRules {
        z_zh: true,
        ..crate::FuzzyRules::default()
    });
    engine.set_input("zzishi");
    let texts = candidates(&engine);
    assert!(texts.iter().any(|text| text == "知识"), "{texts:?}");
}

#[test]
fn z_mode_uses_correction_readings() {
    let dictionary = Dictionary::parse(
        "你好吗\tni hao ma\t5000\n你\tni\t90000\n好\thao\t80000\n吗\tma\t70000\n",
    )
    .unwrap();
    let mut engine = Engine::new(dictionary);
    engine.set_shape(Some(crate::shape::Table::parse(SHAPE_TABLE, 4).0));
    engine.set_input("znihoama");
    let query = engine.query().unwrap();
    let candidate = query
        .candidates
        .items
        .iter()
        .find(|candidate| candidate.text == "你好吗")
        .cloned()
        .unwrap_or_else(|| {
            let texts: Vec<&str> = query
                .candidates
                .items
                .iter()
                .map(|candidate| candidate.text.as_str())
                .collect();
            panic!("{texts:?}");
        });
    assert_eq!(engine.commit(&candidate).as_deref(), Some("你好吗"));
}

#[test]
fn v_mode_swallows_leading_z() {
    let mut engine = shape_engine();
    engine.start_expression();
    engine.push('z');
    assert_eq!(engine.composition().text(), "v", "vz 的 z 要吞掉");
    engine.push('#');
    engine.push('z');
    assert_eq!(engine.composition().text(), "v#", "v#z 的 z 要吞掉");
    engine.push('x');
    engine.push('z');
    assert_eq!(
        engine.composition().text(),
        "v#xz",
        "z 不在开头时进缓冲区，按通配处理"
    );
    engine.push('\'');
    engine.push('z');
    assert_eq!(
        engine.composition().text(),
        "v#xz'",
        "取名里 `'` 后新一段开头的 z 也吞掉"
    );
    engine.start_expression();
    engine.push('@');
    engine.push('z');
    assert_eq!(engine.composition().text(), "v@", "v@z 的 z 要吞掉");
    engine.push('i');
    engine.push('\'');
    engine.push('z');
    assert_eq!(
        engine.composition().text(),
        "v@i'z",
        "v@ 的 `'` 后是车牌字母，z 不吞"
    );
}

#[test]
fn v_mode_is_not_counted_as_a_shape_code() {
    let mut engine = shape_engine();
    engine.start_expression();
    assert!(engine.expression_mode());
    assert_eq!(
        engine.shape_code_len(),
        None,
        "v 模式不算纯五笔，不做四码唯一 / 第五码顶字"
    );
}

#[test]
fn english_mixed_input_appends_english_candidates_after_chinese() {
    let mut engine = shape_engine();
    engine = engine.with_english(
        cloudime_dictionary::WordList::parse("hello\thello\t1000\nhelp\thelp\t500\n").unwrap(),
    );
    engine.set_shape_mixture_input(true);

    engine.set_input("hel");
    let items = engine.query().unwrap().candidates.items;
    let english: Vec<&str> = items
        .iter()
        .filter(|candidate| candidate.kind == CandidateKind::English)
        .map(|candidate| candidate.text.as_str())
        .collect();
    assert_eq!(english, ["hello", "help"]);

    // 有中文候选时英文排在中文后面
    engine.set_input("w");
    let items = engine.query().unwrap().candidates.items;
    let last_chinese = items
        .iter()
        .rposition(|candidate| candidate.kind == CandidateKind::Chinese)
        .unwrap();
    assert!(
        items[last_chinese + 1..]
            .iter()
            .all(|candidate| candidate.kind == CandidateKind::English),
        "英文只追加在中文候选之后"
    );

    // 关掉英文混输就没有英文候选
    engine.set_shape_mixture_input(false);
    assert!(
        engine
            .query()
            .unwrap()
            .candidates
            .items
            .iter()
            .all(|candidate| candidate.kind != CandidateKind::English)
    );
}

/// 假选词模型：盖住整段的候选里偏爱给定的文本。
struct PrefersChoice(&'static str);

impl ChoiceModel for PrefersChoice {
    fn align(&self, keys: &str, syllables: &[String]) -> Option<Vec<u32>> {
        // 跟真模型一样：音节必须正好把敲的字母用完（z 模式的前导 `z` 不能算进来）
        let mut rest = keys;
        for syllable in syllables {
            rest = rest.strip_prefix(syllable.as_str())?;
        }
        rest.is_empty().then(|| vec![1; syllables.len()])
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
}

/// 假整句打分器：偏爱给定的文本。
struct PrefersSentence(&'static str);

impl SentenceScorer for PrefersSentence {
    fn score(&self, _context: &str, texts: &[&str]) -> Vec<f64> {
        texts
            .iter()
            .map(|text| if *text == self.0 { -1.0 } else { -20.0 })
            .collect()
    }
}

/// 等到选词模型的分回来并重画当前页。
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

/// 纯五笔不接本地模型：挂了选词模型也照旧按码表权重出，连打分请求都不排。
#[test]
fn pure_shape_candidates_ignore_the_local_model() {
    let mut engine = shape_engine();
    engine.set_choice_model(Some(Arc::new(PrefersChoice("式"))));
    engine.set_input("a");
    assert_eq!(candidates(&engine), ["工", "式", "戈", "恭恭敬敬"]);
    assert!(!engine.rescoring_pending(), "纯五笔不该给模型排任务");
}

/// z 模式仍是拼音查询：选词模型在临时拼音里照常重排候选。
#[test]
fn z_mode_uses_the_choice_model() {
    let mut engine =
        Engine::new(Dictionary::parse("开发\tkai fa\t9000\n开罚\tkai fa\t10\n").unwrap());
    engine.set_shape(Some(crate::shape::Table::parse(SHAPE_TABLE, 4).0));
    engine.set_choice_model(Some(Arc::new(PrefersChoice("开罚"))));
    engine.set_input("zkaifa");
    assert_eq!(candidates(&engine), ["开发", "开罚"]);
    assert!(engine.rescoring_pending());
    settle(&mut engine);
    assert_eq!(candidates(&engine), ["开罚", "开发"]);
    assert!(!engine.rescoring_pending());
}

/// z 模式仍是拼音查询：本地整句模型照常给整句路径重排。
#[test]
fn z_mode_uses_the_sentence_model() {
    let dictionary = "在\tzai\t9000\n再\tzai\t8500\n见\tjian\t9000\n剑\tjian\t8500\n";
    let mut plain = Engine::new(Dictionary::parse(dictionary).unwrap());
    plain.set_shape(Some(crate::shape::Table::parse(SHAPE_TABLE, 4).0));
    plain.set_input("zzaijian");
    assert_eq!(candidates(&plain)[0], "在见");

    let mut engine = Engine::new(Dictionary::parse(dictionary).unwrap()).with_sentence_scorer(
        Box::new(PrefersSentence("在剑")),
        None,
        None,
        None,
    );
    engine.set_shape(Some(crate::shape::Table::parse(SHAPE_TABLE, 4).0));
    engine.set_input("zzaijian");
    assert_eq!(candidates(&engine)[0], "在剑");
}

fn phrase(code: &str, position: u32, text: &str) -> crate::CustomPhrase {
    crate::CustomPhrase {
        code: code.into(),
        text: text.into(),
        title: None,
        position,
    }
}

/// 五笔模式也出短语：短码敲全即可，码表里没有的输入码也能靠短语出候选。
#[test]
fn custom_phrases_are_available_in_shape_mode() {
    let mut engine = shape_engine();
    engine
        .set_custom_phrases(vec![phrase("wqvb", 5, "短语")])
        .unwrap();
    engine.set_input("wqvb");
    assert_eq!(candidates(&engine), ["你好", "您好", "短语"]);

    engine
        .set_custom_phrases(vec![phrase("ee", 1, "，")])
        .unwrap();
    engine.set_input("ee");
    let query = engine.query().unwrap();
    assert_eq!(query.candidates.items[0].text, "，");
    let candidate = query.candidates.items[0].clone();
    assert_eq!(engine.commit(&candidate).as_deref(), Some("，"));
}

/// 超过 4 个字母的输入码：五笔里只敲前 3 个 + 最后一个字母；4 个字母以内不做缩写。
#[test]
fn long_phrase_codes_use_first_three_plus_last_in_shape_mode() {
    let mut engine = shape_engine();
    engine
        .set_custom_phrases(vec![
            phrase("wujiaoxing", 5, "☆"),
            phrase("wujiaoxing", 6, "★"),
        ])
        .unwrap();
    // 五笔码表最多 4 键，长码用前 3 个字母 + 最后一个字母
    engine.set_input("wujg");
    assert_eq!(candidates(&engine), ["☆", "★"]);

    // 4 个字母的输入码不缩写：wubi 不能被 wubx 命中
    engine
        .set_custom_phrases(vec![phrase("wubi", 1, "不该出")])
        .unwrap();
    engine.set_input("wubx");
    assert!(engine.query().is_err());
}

/// 五笔逐字输入模式：逐字按单字码选，禁用一级简码 / 多字词；`;` 空码和 `'` 手动分段，
/// 满 4 码自动进入下一字；开启「逐字输入模式时造词」时把整段收进形码用户词库。
#[test]
fn shape_character_input_walks_one_character_code_segments() {
    let learner = WordLearner::default();
    let mut engine =
        Engine::new(Dictionary::parse("云\tyun\t100\n").unwrap()).with_learner(Box::new(learner));
    // 五笔逐字输入模式造词权重沿用“Z 模式自动造词权重”，与 z_auto_learn 开关本身无关。
    engine.set_shape_z_auto_learn(false, 3456);
    let (mut table, problems) = crate::shape::Table::parse(
        "fcu\t云\t100\nfcu\t芸\t80\nmsu\t朵\t100\nabcd\t天\t100\nf\t发\t100\nfcms\t云彩\t90\n",
        4,
    );
    assert!(problems.is_empty(), "{problems:?}");
    assert!(table.load_level_one("f\t发\n").is_empty());
    engine.set_shape(Some(table));

    // 普通五笔单键有一级简码；逐字输入模式禁用一级简码，只按单字码查。
    engine.set_input("f");
    let normal = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(normal.text, "发");
    assert_eq!(normal.auxiliary.as_deref(), Some("①"));
    engine.set_character_input(true);
    let character = engine.query().unwrap().candidates.items;
    assert!(
        character.iter().all(|candidate| {
            candidate.kind == CandidateKind::Chinese
                && candidate.text.chars().count() == 1
                && candidate.auxiliary.as_deref() != Some("①")
        }),
        "逐字输入模式只出单字且禁用一级简码：{character:?}"
    );

    // 多字词被过滤：`fc` 只出单字，不出 `fcms 云彩`。
    engine.set_input("fc");
    let items = engine.query().unwrap().candidates.items;
    assert!(
        items
            .iter()
            .all(|candidate| candidate.text.chars().count() == 1),
        "逐字输入模式不出多字词：{items:?}"
    );

    // 3 码字用 `;` 补空码：`fcu;msu;` → 云 + 朵；空格逐字选，整段上屏并造形码用户词。
    engine.set_character_input_word(true);
    engine.set_input("fcu;msu;");
    assert_eq!(engine.composition().scope(), "fcu;msu;");
    let yun = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(yun.text, "云");
    assert_eq!(engine.commit(&yun), None);
    assert_eq!(engine.composition().selected_text(), "云");
    assert_eq!(engine.composition().scope(), "msu;");
    let duo = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(duo.text, "朵");
    assert_eq!(engine.commit(&duo).as_deref(), Some("云朵"));
    assert!(engine.composition().is_empty());
    let words = engine.learner().shape_words().expect("形码用户词");
    assert_eq!(
        words.weight_of("fcms", "云朵"),
        Some(3456),
        "逐字输入模式造词权重取 Z 模式自动造词权重"
    );

    // 满 4 码自动进入下一个字：`abcdfcu;` → 天 + 云。
    engine.set_character_input_word(false);
    engine.set_input("abcdfcu;");
    let tian = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(tian.text, "天");
    assert_eq!(engine.commit(&tian), None);
    assert_eq!(engine.composition().scope(), "fcu;");
    let yun = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(yun.text, "云");
    assert_eq!(engine.commit(&yun).as_deref(), Some("天云"));

    // 手写 `'` 分段：`fcu'abcd` → 云 + 天。
    engine.set_input("fcu'abcd");
    let yun = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(yun.text, "云");
    assert_eq!(engine.commit(&yun), None);
    assert_eq!(engine.composition().scope(), "abcd");
    let tian = engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(tian.text, "天");
    assert_eq!(engine.commit(&tian).as_deref(), Some("云天"));
}
