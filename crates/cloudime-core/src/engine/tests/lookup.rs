//! 查词、切分、光标与上屏消耗。

use super::*;

#[test]
fn weight_orders_exact_longer_and_prefix_hits() {
    // 覆盖满（`kai fa` 读法）的最前，先按末音节完整匹配（开发）再按 `exact`（开发者比 开放 短），
    // 再按权重（开放 20000 > 开饭 800）；前缀词 开 覆盖少，排最后
    assert_eq!(texts("kaifa"), ["开发", "开发者", "开放", "开饭", "开"]);
}

#[test]
fn dictionary_word_reorders_pinyin_segmentation() {
    let dictionary = Dictionary::parse("山沟\tshan gou\t1009\n").unwrap();
    let mut engine = Engine::new(dictionary);
    engine.set_input("shangou");
    let query = engine.query().unwrap();
    assert_eq!(query.segmentations[0].joined("'"), "shan'gou");
    assert_eq!(query.candidates.items[0].text, "山沟");
}

#[test]
fn complete_syllable_stays_first_over_partial_word_hit() {
    // `jin` 的残缺切分 `ji n…` 能命中词库里的 机能，但完整音节 `jin` 必须仍是首选切分。
    let dictionary =
        Dictionary::parse("进\tjin\t100\n机能\tji neng\t100000\n技能\tji neng\t90000\n").unwrap();
    let mut engine = Engine::new(dictionary);
    engine.set_input("jin");
    let query = engine.query().unwrap();
    assert_eq!(query.segmentations[0].joined("'"), "jin");
    assert_eq!(query.marked_text(), "jin");
}

#[test]
fn display_prefers_no_split_even_when_split_word_is_heavier() {
    let dictionary = Dictionary::parse("先\txian\t1\n西安\txi an\t99999999\n").unwrap();
    let mut engine = Engine::new(dictionary);
    engine.set_input("xian");
    let query = engine.query().unwrap();
    // 显示不自动拆成 xi'an，但 西安 候选照样匹配得到。
    assert_eq!(query.marked_text(), "xian");
    assert!(query.candidates.items.iter().any(|c| c.text == "西安"));
}

#[test]
fn ambiguous_display_segmentation_uses_highest_strict_raw_weight() {
    for (shan, shang, expected) in [(1000, 2000, "shang'ou"), (2000, 1000, "shan'gou")] {
        let dictionary = Dictionary::parse(&format!(
            "山沟\tshan gou\t{shan}\n上欧\tshang ou\t{shang}\n"
        ))
        .unwrap();
        let mut engine = Engine::new(dictionary);
        engine.set_input("shangou");
        let query = engine.query().unwrap();
        assert_eq!(query.marked_text(), expected);
        // 两种切分对应的候选都还在，显示切分不影响实际匹配。
        assert!(query.candidates.items.iter().any(|c| c.text == "山沟"));
        assert!(query.candidates.items.iter().any(|c| c.text == "上欧"));
    }
}

#[test]
fn partial_last_syllable_expands() {
    // 末音节是没打完的 `f`，所有命中 full_last 都为假，按 `exact` 与权重排：开放(20000) > 开发(9000)
    // > 开饭(800)，更长的 开发者 覆盖同一段但 `exact` 为假，跟在其后；前缀词 开 最后
    assert_eq!(texts("kaif"), ["开放", "开发", "开饭", "开发者", "开"]);
}

#[test]
fn initials_match_abbreviated_words_and_commit_consumes_letters() {
    let all = texts("kf");
    // 完整覆盖两个声母的 开放（20000）靠覆盖压过只覆盖 `k` 的前缀词 开
    assert_eq!(all[0], "开放");
    assert!(
        all.contains(&"开放".to_owned())
            && all.contains(&"开发".to_owned())
            && all.contains(&"咖啡".to_owned())
    );

    let mut engine = engine();
    engine.set_input("kfzhe");
    let kaifa = engine
        .query()
        .unwrap()
        .candidates
        .items
        .iter()
        .find(|c| c.text == "开发")
        .unwrap()
        .clone();
    engine.commit(&kaifa);
    assert_eq!(engine.composition().text(), "zhe");
}

#[test]
fn unparsable_tail_is_kept_aside() {
    let mut engine = engine();
    // kaiv 唯一的纠法是删掉刚敲的 v，那不算纠错：v 留作尾巴等下一键（kaifv 会被纠成 kaifa）
    engine.set_input("kaiv");
    let query = engine.query().unwrap();
    assert!(query.correction.is_none());
    assert_eq!(query.tail, "v");
    assert_eq!(query.marked_text(), "kai'v");
    assert_eq!(query.candidates.items[0].text, "开");

    let kaifa = query
        .candidates
        .items
        .iter()
        .find(|c| c.text == "开发")
        .unwrap()
        .clone();
    engine.commit(&kaifa);
    assert_eq!(engine.composition().text(), "v");
    // 剩下的 v 进表达式模式：没候选但也不报错
    assert!(engine.query().unwrap().candidates.items.is_empty());
}

#[test]
fn cursor_edits_requery_from_the_start_and_map_into_marked_text() {
    let mut engine = engine();
    engine.set_input("kaifa");
    engine.move_cursor_left();
    engine.move_cursor_left();
    let query = engine.query().unwrap();
    assert_eq!(query.marked_text(), "kai'fa");
    assert_eq!(query.marked_cursor(), 3); // kai|'fa

    engine.push('n');
    let query = engine.query().unwrap();
    assert_eq!(query.text, "kainfa");
    assert_eq!(query.marked_cursor(), 5); // kai'n|'fa

    engine.set_input("xi'an");
    engine.move_cursor_left();
    engine.move_cursor_left();
    let query = engine.query().unwrap();
    assert_eq!(query.marked_text(), "xi'an");
    assert_eq!(query.marked_cursor(), 3); // xi'|an，紧跟用户自己敲的 '
}

#[test]
fn punctuation_follows_committed_text() {
    let mut engine = engine();
    assert_eq!(engine.punctuate(',').as_deref(), Some("，"));
    engine.note_passthrough('3');
    assert_eq!(engine.punctuate('.'), None);
    engine.set_input("kaifa");
    let kaifa = engine.query().unwrap().candidates.items[0].clone();
    engine.commit(&kaifa);
    assert_eq!(engine.punctuate('.').as_deref(), Some("。"));
}

#[test]
fn marked_text_joins_best_segmentation_with_apostrophes() {
    let mut engine = engine();
    engine.set_input("kaifa");
    assert_eq!(engine.query().unwrap().marked_text(), "kai'fa");
    engine.set_input("kf");
    assert_eq!(engine.query().unwrap().marked_text(), "k'f");

    // 末尾刚敲的隔音符也要看得见（不然按下去像没反应）；后面接上音节后仍是只有一颗
    engine.set_input("kai'");
    assert_eq!(engine.query().unwrap().marked_text(), "kai'");
    assert_eq!(
        engine.query().unwrap().marked_cursor(),
        "kai'".chars().count()
    );
    engine.set_input("kai'f");
    assert_eq!(engine.query().unwrap().marked_text(), "kai'f");
    // 连敲两颗：第二颗没有音节可接，只显示一颗
    engine.set_input("kai''");
    assert_eq!(engine.query().unwrap().marked_text(), "kai'");
    // 光标回到那颗隔音符后面（后面还有拼音）：那颗由 `rest` 那段带出来，不能再补一颗
    engine.set_input("kai'f");
    assert!(engine.move_cursor_syllable_left());
    assert_eq!(engine.query().unwrap().marked_text(), "kai'f");
}

#[test]
fn prefix_words_sort_by_weight_with_full_matches() {
    // 覆盖满三音节的 开发者（cov7）先；前缀词 开发（`kai fa`，cov5）次之；首音节单字 开（cov3）在
    // 拆开完整音节读出的 开放 / 开饭（`kai f a`）前面：拆读词与敲的拼音相差较远，排在单字之后。
    let all = texts("kaifazhe");
    assert_eq!(all, ["开发者", "开发", "开", "开饭", "开放"]);
}

#[test]
fn ambiguous_segmentation_merges_results() {
    let all = texts("xian");
    assert_eq!(all[0], "先");
    assert!(all.contains(&"西安".to_owned()));
}

/// 同一个词同时出现在靠前与靠后的词库里时，只出靠前那本的那条（跨词库去重、靠前优先），
/// 即使靠后那本词频高得多也不顶替；同一本词库里同一个词的多种读法在这一层照旧全收。
#[test]
fn earlier_dictionary_wins_for_the_same_text() {
    // 基础词库靠前、附加词库靠后；两本都有同名的「重开」但读法不同，附加词库的词频高得多
    let mut engine = Engine::new(Dictionary::parse("重开\tzhong kai\t100\n").unwrap());
    engine.set_extra_dictionaries(vec![Dictionary::parse("重开\tzong kai\t999999\n").unwrap()]);
    engine.set_input("zk");
    let items = engine.query().unwrap().candidates.items;
    let hits: Vec<&Candidate> = items.iter().filter(|c| c.text == "重开").collect();
    assert_eq!(hits.len(), 1);
    // 留下的是基础词库那条读法，不是附加词库的 zong
    assert_eq!(hits[0].syllables, ["zhong", "kai"]);

    // 同一本里同一个词按两种读法命中：这一层不去重，两条都在（rank 再按名次挑）
    let engine = Engine::new(Dictionary::parse("重\tzhong\t100\n重\tzong\t100\n").unwrap());
    let positions = vec![vec![cloudime_dictionary::SyllablePattern::prefix("z")]];
    let hits = engine.lookup_all_limited(&positions, usize::MAX);
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().all(|hit| hit.text == "重"));
}

#[test]
fn complete_syllable_that_is_also_prefix_expands_after_exact() {
    // 敲的就是完整音节 `xia` = 下：末音节完整匹配的 下 先，前缀扩展来的 先 / 想 / 西安 随后按权重
    assert_eq!(texts("xia"), ["下", "先", "想", "西安"]);
}

#[test]
fn keyboard_u_umlaut_spelling_matches_canonical_dictionary_keys() {
    let dictionary =
        Dictionary::parse("策略\tce lve\t9000\n虐待\tnve dai\t8000\n学习\txue xi\t7000\n").unwrap();
    let mut engine = Engine::new(dictionary);

    engine.set_input("celue");
    let query = engine.query().unwrap();
    assert_eq!(query.marked_text(), "ce'lue");
    assert_eq!(query.candidates.items[0].text, "策略");
    assert_eq!(query.candidates.items[0].syllables, ["ce", "lve"]);
    let strategy = query.candidates.items[0].clone();
    assert_eq!(engine.commit(&strategy).as_deref(), Some("策略"));
    assert!(engine.composition().is_empty());

    engine.set_input("nuedai");
    assert_eq!(engine.query().unwrap().candidates.items[0].text, "虐待");

    engine.set_input("xuexicelue");
    let sentence = &engine.query().unwrap().candidates.items[0];
    assert_eq!(sentence.text, "学习策略");
    assert_eq!(sentence.kind, CandidateKind::Sentence);
}

#[test]
fn empty_input_is_an_error() {
    assert_eq!(engine().query().unwrap_err(), ParseError::Empty);
}

#[test]
fn commit_consumes_only_the_candidate_syllables() {
    let mut engine = engine();
    engine.set_input("kaifazhe");
    let kaifa = engine
        .query()
        .unwrap()
        .candidates
        .items
        .iter()
        .find(|c| c.text == "开发")
        .unwrap()
        .clone();
    // 开发 只吃掉前段 `kaifa`（剩下 zhe）：选中并进组句，返回 None
    assert_eq!(engine.commit(&kaifa), None);
    assert_eq!(engine.composition().text(), "zhe");
    assert_eq!(engine.composition().selected_text(), "开发");

    engine.set_input("kaif");
    assert_eq!(engine.commit(&kaifa).as_deref(), Some("开发"));
    assert!(engine.composition().is_empty());

    engine.set_input("xi'an");
    let xian = engine
        .query()
        .unwrap()
        .candidates
        .items
        .iter()
        .find(|c| c.text == "西安")
        .unwrap()
        .clone();
    engine.commit(&xian);
    assert!(engine.composition().is_empty());
}

#[test]
fn take_raw_returns_pinyin_and_clears() {
    let mut engine = engine();
    engine.set_input("kaifa");
    assert_eq!(engine.take_raw(), "kaifa");
    assert!(engine.composition().is_empty());
}

#[test]
fn choice_key_strips_separators_and_clamps() {
    assert_eq!(choice_key("kai'fa", 6), "kaifa");
    assert_eq!(choice_key("kai'fa", 3), "kai");
    assert_eq!(choice_key("ba", 10), "ba");
}

#[test]
fn sentence_conversion_competes_with_word_hits_by_weight() {
    // 想开发：SAMPLE 里没有整词，最优路径是 想 + 开发；整句进同一个按权重排的池子，不再无条件第一
    let mut engine = engine();
    engine.set_input("xiangkaifa");
    let query = engine.query().unwrap();
    let sentence = query
        .candidates
        .items
        .iter()
        .find(|c| c.kind == CandidateKind::Sentence)
        .cloned()
        .expect("整句候选");
    assert_eq!(sentence.text, "想开发");
    assert_eq!(sentence.syllables, ["xiang", "kai", "fa"]);
    // 整句权重是路径词权重的几何平均：想 9000 与 开发 9000 → 9000
    assert_eq!(engine.commit(&sentence).as_deref(), Some("想开发"));
    assert!(engine.composition().is_empty());

    // 整段本身是一个词：不出整句，词只出现一次
    let all = texts("kaifa");
    assert_eq!(all[0], "开发");
    assert_eq!(all.iter().filter(|t| *t == "开发").count(), 1);

    // 末尾只有一个字母时整句不算它：xiangkaif → 想开
    let mut engine = super::engine();
    engine.set_input("xiangkaif");
    let query = engine.query().unwrap();
    assert!(
        query
            .candidates
            .items
            .iter()
            .any(|c| c.kind == CandidateKind::Sentence && c.text == "想开")
    );
}

#[test]
fn single_syllable_input_skips_multi_syllable_words() {
    // 单字母输入会命中十几万个以它开头的词；只保留单音节词，多音节词等再敲几个字母。
    let dictionary = Dictionary::parse("在\tzai\t100\n砸\tza\t90\n咱们\tzan men\t80\n").unwrap();
    let mut engine = Engine::new(dictionary);
    engine.set_input("z");
    let short: Vec<String> = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .map(|candidate| candidate.text)
        .collect();
    assert!(short.contains(&"在".to_owned()));
    assert!(!short.contains(&"咱们".to_owned()));

    engine.set_input("zanmen");
    let long: Vec<String> = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .map(|candidate| candidate.text)
        .collect();
    assert!(long.contains(&"咱们".to_owned()));
}

#[test]
fn normal_input_does_not_offer_calendar_shortcuts() {
    // 日期 / 时间 / 星期已经移到 V 模式：普通全拼里 `rq` / `sj` / `xq` 只是普通拼音。
    for input in ["rq", "sj", "xq"] {
        let mut engine = engine();
        engine.set_input(input);
        let query = engine.query().unwrap();
        assert!(
            !query
                .candidates
                .items
                .iter()
                .any(|c| c.kind == CandidateKind::Shortcut),
            "普通输入 {input} 不该再出快捷候选"
        );
    }
}

#[test]
fn v_mode_offers_plate_shortcuts() {
    let dir = std::env::temp_dir().join("cloudime-core-plate-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("plates-{}.qj", std::process::id()));
    cloudime_plate::write_qj(
        &path,
        [
            cloudime_plate::PlateRow {
                key: "sua".into(),
                plate: "苏A".into(),
                full: "江苏省南京市".into(),
                short: "江苏南京".into(),
            },
            cloudime_plate::PlateRow {
                key: "sub".into(),
                plate: "苏B".into(),
                full: "江苏省无锡市".into(),
                short: "江苏无锡".into(),
            },
            cloudime_plate::PlateRow {
                key: "mink".into(),
                plate: "闽K".into(),
                full: "福建省直系统、平潭综合实验区".into(),
                short: String::new(),
            },
        ],
        cloudime_format::Metadata::default(),
    )
    .unwrap();

    let mut engine = engine();
    engine.set_plates(cloudime_plate::PlateTable::open(&path).unwrap());
    engine.set_input("v@sua");
    let texts: Vec<String> = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .map(|candidate| candidate.text)
        .collect();
    assert_eq!(texts, ["苏A", "江苏省南京市", "江苏南京"]);

    engine.set_input("v@su");
    let texts: Vec<String> = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .map(|candidate| candidate.text)
        .collect();
    assert!(texts.contains(&"苏A".to_owned()));
    assert!(texts.contains(&"苏B".to_owned()));

    engine.set_input("v@mink");
    let texts: Vec<String> = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .map(|candidate| candidate.text)
        .collect();
    assert_eq!(
        texts,
        ["闽K", "福建省直系统、平潭综合实验区"],
        "没有行政地名时不能硬造短地名"
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn shape_v_mode_time_codes_use_wubi_words() {
    fn type_v(engine: &mut Engine, input: &str) {
        engine.start_expression();
        for character in input.chars() {
            engine.push(character);
        }
    }

    let mut engine = Engine::new(Dictionary::parse(SAMPLE).unwrap());
    engine.set_shape(Some(
        crate::shape::Table::parse(
            "jfuj\t时间\t10\njjad\t日期\t10\njtad\t星期\t10\ngmdh\t现在\t10\nrq\t白\t10\n",
            4,
        )
        .0,
    ));
    for (input, count) in [
        ("jfuj", 8),
        ("jfuz", 8),
        ("jjad", 12),
        ("jtad", 3),
        ("gmdh", 14),
    ] {
        type_v(&mut engine, input);
        let query = engine.query().unwrap();
        assert_eq!(query.candidates.items.len(), count, "{input}");
        assert!(
            query
                .candidates
                .items
                .iter()
                .all(|candidate| candidate.kind == CandidateKind::Shortcut),
            "{input}"
        );
    }

    // 五笔方案改认词的五笔全码，拼音的 rq 不再出日期
    type_v(&mut engine, "rq");
    assert!(engine.query().unwrap().candidates.items.is_empty());
}

#[test]
fn shape_v_mode_plate_uses_wubi_code_and_separator() {
    let dir = std::env::temp_dir().join("cloudime-core-shape-plate-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("plates-{}.qj", std::process::id()));
    cloudime_plate::write_qj(
        &path,
        [cloudime_plate::PlateRow {
            key: "huc".into(),
            plate: "沪C".into(),
            full: "上海市".into(),
            short: "上海".into(),
        }],
        cloudime_format::Metadata::default(),
    )
    .unwrap();

    let mut engine = Engine::new(Dictionary::parse(SAMPLE).unwrap());
    engine.set_shape(Some(crate::shape::Table::parse("iynt\t沪\t10\n", 4).0));
    engine.set_plates(cloudime_plate::PlateTable::open(&path).unwrap());
    // Ctrl+Alt+V 进 v 模式，后面 `'` 前是「沪」的五笔编码、`'` 后是车牌字母
    engine.start_expression();
    for character in "@iynt'c".chars() {
        engine.push(character);
    }
    let texts: Vec<String> = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .map(|candidate| candidate.text)
        .collect();
    assert_eq!(texts, ["沪C", "上海市", "上海"]);

    // 不在开头的 z 按五笔通配一位：iyzt 也能命中 iynt（沪）
    engine.clear();
    engine.start_expression();
    for character in "@iyzt'c".chars() {
        engine.push(character);
    }
    let texts: Vec<String> = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .map(|candidate| candidate.text)
        .collect();
    assert_eq!(texts, ["沪C", "上海市", "上海"]);
    let _ = std::fs::remove_file(path);
}

#[test]
fn shape_v_mode_name_plate_switch_hides_plate_candidates() {
    let dir = std::env::temp_dir().join("cloudime-core-shape-plate-off-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("plates-{}.qj", std::process::id()));
    cloudime_plate::write_qj(
        &path,
        [cloudime_plate::PlateRow {
            key: "huc".into(),
            plate: "沪C".into(),
            full: "上海市".into(),
            short: "上海".into(),
        }],
        cloudime_format::Metadata::default(),
    )
    .unwrap();

    let mut engine = Engine::new(Dictionary::parse(SAMPLE).unwrap());
    let options = crate::shape::TableOptions {
        name_plate: false,
        ..crate::shape::TableOptions::default()
    };
    engine.set_shape(Some(
        crate::shape::Table::parse_with_options("iynt\t沪\t10\n", 4, options).0,
    ));
    engine.set_plates(cloudime_plate::PlateTable::open(&path).unwrap());
    engine.start_expression();
    for character in "@iynt'c".chars() {
        engine.push(character);
    }
    let texts: Vec<String> = engine
        .query()
        .unwrap()
        .candidates
        .items
        .into_iter()
        .map(|candidate| candidate.text)
        .collect();
    assert!(texts.is_empty(), "NamePlate = false 不出车牌候选");
    let _ = std::fs::remove_file(path);
}

#[test]
fn script_v_mode_candidates_are_exact_and_after_builtins() {
    let mut engine = engine();
    engine.set_script_v_mode(vec![crate::shortcut::ScriptVMode {
        prefix: "unit".to_owned(),
        candidates: vec![
            crate::shortcut::ScriptVModeCandidate {
                text: "米".to_owned(),
                display: Some("米 (m)".to_owned()),
                priority: 1,
            },
            crate::shortcut::ScriptVModeCandidate {
                text: "千米".to_owned(),
                display: None,
                priority: 10,
            },
        ],
    }]);
    engine.start_expression();
    for character in "unit".chars() {
        engine.push(character);
    }
    let items = engine.query().unwrap().candidates.items;
    let texts: Vec<&str> = items
        .iter()
        .filter(|candidate| candidate.kind == CandidateKind::Shortcut)
        .map(|candidate| candidate.text.as_str())
        .collect();
    assert_eq!(texts, ["千米", "米"], "脚本候选按 priority 排");
    assert_eq!(
        items
            .iter()
            .find(|candidate| candidate.text == "米")
            .and_then(|candidate| candidate.display.as_deref()),
        Some("米 (m)"),
        "display 只影响显示"
    );

    engine.clear();
    engine.start_expression();
    for character in "unitx".chars() {
        engine.push(character);
    }
    let items = engine.query().unwrap().candidates.items;
    assert!(
        items
            .iter()
            .all(|candidate| candidate.text != "米" && candidate.text != "千米"),
        "前缀必须完全相等"
    );
}

#[test]
fn v_mode_offers_calendar_shortcuts() {
    for (input, count) in [("vrq", 12), ("vsj", 8), ("vxq", 3), ("vxz", 14)] {
        let mut engine = engine();
        engine.set_input(input);
        let query = engine.query().unwrap();
        assert_eq!(query.candidates.items.len(), count, "{input}");
        assert!(
            query
                .candidates
                .items
                .iter()
                .all(|c| c.kind == CandidateKind::Shortcut),
            "{input} 应全是快捷候选"
        );
    }

    let mut engine = engine();
    engine.set_input("vsj");
    assert!(
        engine.query().unwrap().candidates.items[0]
            .text
            .ends_with('分')
    );
    engine.set_v_mode_time_seconds(true);
    engine.set_input("vsj");
    assert!(
        engine.query().unwrap().candidates.items[0]
            .text
            .contains('秒'),
        "打开设置后 sj 应带秒"
    );
}

#[test]
fn uppercase_letters_are_english_literals_not_pinyin() {
    let sample = "C盘\tc pan\t8000\n盘\tpan\t1000\n磁盘\tci pan\t249\n";
    let mut engine = Engine::new(Dictionary::parse(sample).unwrap());
    // 全拼里大写 C 仍不参与普通拼音匹配（pan 照出 盘），但能作为中英混杂词的字母一起匹配 C盘。
    engine.push('C');
    for c in "pan".chars() {
        engine.push(c);
    }
    let query = engine.query().unwrap();
    assert_eq!(query.candidates.items[0].text, "C盘");
    assert!(query.candidates.items.iter().any(|c| c.text == "盘"));
    assert_eq!(query.marked_text(), "Cpan");
    let candidate = query.candidates.items[0].clone();
    assert_eq!(engine.commit(&candidate).as_deref(), Some("C盘"));
    assert!(engine.composition().is_empty());

    let mut raw_engine = Engine::new(Dictionary::parse(sample).unwrap());
    raw_engine.set_input("Cpan");
    assert_eq!(raw_engine.query().unwrap().marked_text(), "Cpan");
    assert_eq!(raw_engine.take_raw(), "Cpan");
    assert!(raw_engine.composition().is_empty());
}

/// 开头或中间含大写字母的中英混杂词（`Cweichudao` / `Citybucity`）都要能匹配并正确上屏。
#[test]
fn uppercase_leading_letters_match_mixed_words() {
    let dictionary =
        Dictionary::parse("C位出道\tc wei chu dao\t8000\nCity不City\tci t y bu ci t y\t8000\n")
            .unwrap();
    let mut engine = Engine::new(dictionary);
    for (input, text) in [("Cweichudao", "C位出道"), ("Citybucity", "City不City")] {
        engine.set_input(input);
        let query = engine.query().unwrap();
        assert_eq!(query.candidates.items[0].text, text);
        assert_eq!(query.marked_text(), input);
        let candidate = query.candidates.items[0].clone();
        assert_eq!(engine.commit(&candidate).as_deref(), Some(text));
        assert!(engine.composition().is_empty(), "{input} 上屏后应清空组合");
    }
}

#[test]
fn calculator_panel_shows_only_the_result() {
    let mut engine = self::engine();
    engine.set_input("v2*(3+4)");
    engine.set_calculator(true);
    let query = engine.query().unwrap();
    // 候选只有结果那一条；拼音行显示算式本身（去掉 `v` 前缀）
    assert_eq!(query.candidates.items.len(), 1);
    assert_eq!(query.candidates.items[0].text, "14");
    assert_eq!(query.marked_text(), "2*(3+4)");
    assert_eq!(query.marked_cursor(), 7);

    // 算式空着（刚切进来）：结果是 0
    engine.set_input("v");
    assert_eq!(texts_of(&engine), ["0"]);

    // 算错 / 溢出：空候选
    engine.set_input("v1/0");
    assert!(texts_of(&engine).is_empty());
    engine.set_input("v9^9^9");
    assert!(texts_of(&engine).is_empty());

    // 退出面板后又回到 V 模式那一套（结果 + 「算式=结果」）
    engine.set_input("v1+2");
    engine.set_calculator(false);
    let query = engine.query().unwrap();
    assert_eq!(query.marked_text(), "v1+2");
    assert_eq!(query.candidates.items[1].text, "1+2=3");
}

#[test]
fn expression_mode_skips_pinyin_and_evaluates() {
    let mut engine = self::engine();
    assert!(!engine.expression_mode());
    engine.set_input("v1+2");
    assert!(engine.expression_mode());
    let query = engine.query().unwrap();
    assert_eq!(query.marked_text(), "v1+2");
    assert_eq!(query.marked_cursor(), 4);
    assert_eq!(query.candidates.items[0].text, "3");
    assert_eq!(query.candidates.items[0].kind, CandidateKind::Shortcut);
    assert_eq!(query.candidates.items[1].text, "1+2=3");
    let result = query.candidates.items[0].clone();
    assert_eq!(engine.commit(&result).as_deref(), Some("3"));
    assert!(engine.composition().is_empty());

    // 只有 v：候选为空但不报错，preedit 照显示
    engine.set_input("v");
    let query = engine.query().unwrap();
    assert!(query.candidates.items.is_empty());
    assert_eq!(query.marked_text(), "v");

    // v 开头的英文词仍能混输
    let words = WordList::parse("very\tvery\t4800\n").unwrap();
    let mut engine = self::engine().with_english(words);
    engine.set_input("very");
    let query = engine.query().unwrap();
    assert_eq!(query.candidates.items[0].text, "very");
    assert_eq!(query.candidates.items[0].kind, CandidateKind::English);
}

/// 只认句首的 开发 与 开发 → 先 的假模型：让两词路径压过整段的词。
struct XianModel;

impl LanguageModel for XianModel {
    fn log_prob(&self, previous: Option<&str>, word: &str) -> Option<f64> {
        match (previous, word) {
            (None, "开发") => Some(-1.0),
            (Some("开发"), "先") => Some(-0.5),
            _ => None,
        }
    }
}

#[test]
fn a_word_spelling_the_sentence_keeps_its_rank_unless_its_reading_differs() {
    // 整句读出 开发 + 先 时，与词 开发先 同文本同读音：不重复插，词留在池子里（只出现一次）
    let sample = format!("{SAMPLE}开发线\tkai fa xian\t5000\n开发先\tkai fa xian\t1\n");
    let mut engine =
        Engine::new(Dictionary::parse(&sample).unwrap()).with_language_model(Box::new(XianModel));
    engine.set_input("kaifaxian");
    let all = texts_of(&engine);
    assert!(all.contains(&"开发线".to_owned()));
    assert_eq!(all.iter().filter(|t| *t == "开发先").count(), 1);

    // 同文本的词是按别的读音（xiang，靠模糊音 an-ang 对上）收的：那条错读音的词让位，整句以正确读音顶上
    let sample = format!("{SAMPLE}开发线\tkai fa xian\t5000\n开发先\tkai fa xiang\t1\n");
    let mut engine =
        Engine::new(Dictionary::parse(&sample).unwrap()).with_language_model(Box::new(XianModel));
    engine.set_fuzzy(FuzzyRules {
        an_ang: true,
        ..FuzzyRules::default()
    });
    engine.set_input("kaifaxian");
    let items = engine.query().unwrap().candidates.items;
    let sentence = items
        .iter()
        .find(|c| c.kind == CandidateKind::Sentence && c.text == "开发先")
        .expect("整句以正确读音顶上");
    assert_eq!(sentence.syllables, ["kai", "fa", "xian"]);
    assert_eq!(items.iter().filter(|c| c.text == "开发先").count(), 1);
}

#[test]
fn delete_syllable_backward_deletes_a_syllable_and_delete_to_start_deletes_to_the_start() {
    let mut engine = engine();
    // 全拼：删最优切分的最后一个音节；`'` 连同前面的音节一起删；切不动的尾巴整个删
    engine.set_input("kaifaxian");
    assert!(engine.delete_syllable_backward());
    assert_eq!(engine.composition().text(), "kaifa");
    engine.set_input("kai'fa'");
    assert!(engine.delete_syllable_backward());
    assert_eq!(engine.composition().text(), "kai'");
    engine.set_input("kaifv");
    assert!(engine.delete_syllable_backward());
    assert_eq!(engine.composition().text(), "kaif");
    assert!(engine.delete_syllable_backward());
    assert_eq!(engine.composition().text(), "kai");
    // 光标停在中间：只动光标前的
    engine.set_input("kaifaxian");
    for _ in 0..4 {
        engine.move_cursor_left();
    }
    assert!(engine.delete_syllable_backward());
    assert_eq!(engine.composition().text(), "kaixian");
    assert_eq!(engine.composition().cursor(), 3);
    assert!(engine.delete_to_start());
    assert_eq!(engine.composition().text(), "xian");
    assert_eq!(engine.composition().cursor(), 0);
    assert!(!engine.delete_syllable_backward());
    assert!(!engine.delete_to_start());
    // 英文直输段：字母一段一段删，标点一次一个
    engine.set_input("hello,world");
    assert!(engine.delete_syllable_backward());
    assert_eq!(engine.composition().text(), "hello,");
    assert!(engine.delete_syllable_backward());
    assert_eq!(engine.composition().text(), "hello");
}

#[test]
fn cursor_moves_by_syllable() {
    let mut engine = engine();
    // 光标在末尾发现前面错了：左跳音节两下跳到第二个音节后面，删音节删掉它，重敲，右跳音节回末尾
    engine.set_input("kaifa'xian'xia");
    assert!(engine.move_cursor_syllable_left());
    assert_eq!(engine.composition().cursor(), "kaifa'xian'".len());
    assert!(engine.move_cursor_syllable_left());
    assert_eq!(engine.composition().cursor(), "kaifa'".len());
    assert!(engine.move_cursor_syllable_left());
    assert_eq!(engine.composition().cursor(), "kai".len());
    assert!(engine.delete_syllable_backward());
    assert_eq!(engine.composition().text(), "fa'xian'xia");
    engine.push('x');
    engine.push('i');
    assert_eq!(engine.composition().text(), "xifa'xian'xia");
    // 右跳音节：从 xi| 起跳过一个音节到 xifa|，再跳先越过 `'` 再过一个音节
    assert!(engine.move_cursor_syllable_right());
    assert_eq!(engine.composition().cursor(), "xifa".len());
    assert!(engine.move_cursor_syllable_right());
    assert_eq!(engine.composition().cursor(), "xifa'xian".len());
    assert!(engine.move_cursor_syllable_right());
    assert_eq!(engine.composition().cursor(), "xifa'xian'xia".len());
    assert!(!engine.move_cursor_syllable_right());
    engine.move_cursor_home();
    assert!(!engine.move_cursor_syllable_left());
    // 直输段按字母段跳
    engine.set_input("hello,world");
    assert!(engine.move_cursor_syllable_left());
    assert_eq!(engine.composition().cursor(), "hello,".len());
    engine.move_cursor_home();
    assert!(engine.move_cursor_syllable_right());
    assert_eq!(engine.composition().cursor(), "hello".len());
}

#[test]
fn cursor_jumps_after_matching_letter_and_cycles_duplicates() {
    let mut engine = engine();
    engine.set_input("yun'duo'shu'ru'fa");
    // 光标在末尾时从开头找，跳到唯一 y 后面
    assert!(engine.move_cursor_after_letter('y'));
    assert_eq!(engine.composition().cursor(), 1);
    // 已经在这个 y 后面，再按 y 没有下一个也不动
    assert!(!engine.move_cursor_after_letter('y'));
    assert_eq!(engine.composition().cursor(), 1);
    // 多个 u：从当前光标往后找，重复按依次经过每一个 u
    assert!(engine.move_cursor_after_letter('u'));
    assert_eq!(engine.composition().cursor(), 2);
    assert!(engine.move_cursor_after_letter('u'));
    assert_eq!(engine.composition().cursor(), 6);
    assert!(engine.move_cursor_after_letter('u'));
    assert_eq!(engine.composition().cursor(), "yun'duo'shu".len());
    // 找不到的字母不动
    assert!(!engine.move_cursor_after_letter('z'));
    assert_eq!(engine.composition().cursor(), "yun'duo'shu".len());
    // 光标移到开头后从开头找
    engine.move_cursor_home();
    assert!(engine.move_cursor_after_letter('d'));
    assert_eq!(engine.composition().cursor(), "yun'd".len());
}

/// 脚本给的加权 / 降权：同一个结构档里按系数重排，跨档的仍听 Core（覆盖少的 开 不会因此跑到最前）。
#[test]
fn word_adjustments_boost_and_demote_within_the_tier() {
    let mut engine = engine();
    engine.set_input("kaifa");
    let plain = texts_of(&engine);
    assert!(
        plain.iter().position(|text| text == "开饭") > plain.iter().position(|text| text == "开放"),
        "{plain:?}"
    );

    // 加权：开饭（词频 800）乘 1000 压过 开放（20000）
    engine.set_word_adjustments([("开饭".to_owned(), 1000.0)]);
    let boosted = texts_of(&engine);
    assert!(
        boosted.iter().position(|text| text == "开饭")
            < boosted.iter().position(|text| text == "开放"),
        "{boosted:?}"
    );
    // 覆盖不够的 开 还在最后：系数只改词频那一层
    assert_eq!(boosted.last().unwrap(), "开");

    // 降权：开放 沉到 开饭 后面；清空后回到原样
    engine.set_word_adjustments([("开放".to_owned(), 0.001)]);
    let demoted = texts_of(&engine);
    assert!(
        demoted.iter().position(|text| text == "开放")
            > demoted.iter().position(|text| text == "开饭"),
        "{demoted:?}"
    );
    engine.set_word_adjustments([]);
    assert_eq!(texts_of(&engine), plain);
}

/// `j/q/x/y + u` 的 u 是 ü：词库键写 v，标准写法与 v 写法都能打到。
#[test]
fn u_after_j_q_x_y_is_typed_as_v_or_u() {
    let mut engine = Engine::new(
        Dictionary::parse(
            "居\tjv\t100\n局\tjv\t90\n军\tjvn\t100\n月\tyve\t100\n云\tyvn\t100\n学\txve\t100\n去\tqv\t100\n有\tyou\t100\n",
        )
        .unwrap(),
    );
    for (input, text) in [
        ("ju", "居"),
        ("jv", "居"),
        ("jun", "军"),
        ("jvn", "军"),
        ("yue", "月"),
        ("yve", "月"),
        ("yun", "云"),
        ("yvn", "云"),
        ("xue", "学"),
        ("xve", "学"),
        ("qu", "去"),
        ("qv", "去"),
        ("you", "有"),
    ] {
        engine.set_input(input);
        let query = engine.query().unwrap();
        assert!(
            query.candidates.items.iter().any(|c| c.text == text),
            "{input} 应能打到 {text}"
        );
    }
}

/// 万象词库的生僻 / 叹词音节要能直接打到对应的字。
#[test]
fn rare_syllables_reach_dictionary_entries() {
    let mut engine = Engine::new(
        Dictionary::parse(
            "哼\thng\t10\n嗯\tng\t10\n呣\tme\t10\n覅\tfiao\t10\n𰻝\tbiang\t10\n𤭢\tcei\t10\n忒\ttei\t10\n",
        )
        .unwrap(),
    );
    for (input, text) in [
        ("hng", "哼"),
        ("ng", "嗯"),
        ("me", "呣"),
        ("fiao", "覅"),
        ("biang", "𰻝"),
        ("cei", "𤭢"),
        ("tei", "忒"),
    ] {
        engine.set_input(input);
        let query = engine.query().unwrap();
        assert!(
            query.candidates.items.iter().any(|c| c.text == text),
            "{input} 应能打到 {text}"
        );
    }
}

/// 中英混杂词的拼音键把字母逐个拆开，输入要能按连续字母 + 拼音直接打出候选。
#[test]
fn mixed_words_match_letters_and_pinyin_by_raw_input() {
    let mut engine = Engine::new(
        Dictionary::parse(
            "疯狂diss\tfeng kuang d i s s\t10000\nUP主\tu p zhu\t12000\nout了\to u t le\t6000\nT恤\tt xv\t7000\n",
        )
        .unwrap(),
    );
    for (input, text) in [
        ("fengkuangdiss", "疯狂diss"),
        ("upzhu", "UP主"),
        ("outle", "out了"),
        ("txu", "T恤"),
        ("t'xu", "T恤"),
    ] {
        engine.set_input(input);
        let query = engine.query().unwrap();
        assert!(
            query.candidates.items.iter().any(|c| c.text == text),
            "{input} 应能打到 {text}"
        );
    }
    engine.set_input("fengkuangdiss");
    let query = engine.query().unwrap();
    assert_eq!(query.candidates.items[0].text, "疯狂diss");
}
