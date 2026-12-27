use super::*;

fn write_shape_fixture(workspace: &Workspace) {
    let dir = workspace.shape_code_dir().join("wubi");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("scheme.toml"),
        "[Info]\nName = \"测试五笔\"\nVersion = \"1.0\"\n\n[Shape]\nTable = \"table.tsv\"\nMaxCodeLength = 4\n",
    )
    .unwrap();
    std::fs::write(dir.join("table.tsv"), "a\t工\t20\n").unwrap();
}

#[test]
fn shape_code_banks_and_table_entries() {
    let (root, workspace) = fixture("shape");
    write_shape_fixture(&workspace);
    let listed = shape_code::execute(
        &workspace,
        parse::<ShapeCodeRequest>(json!({"action": "list_schemes"})),
    )
    .unwrap()
    .0;
    assert_eq!(listed["current"], "wubi");
    assert_eq!(listed["schemes"][0]["name"], "测试五笔");

    let selected = shape_code::execute(
        &workspace,
        parse::<ShapeCodeRequest>(json!({"action": "select_scheme", "scheme": "wubi"})),
    )
    .unwrap()
    .0;
    assert_eq!(selected["scheme"], "wubi");

    let imported = shape_code::execute(
        &workspace,
        parse::<ShapeCodeRequest>(json!({
            "action": "import_bank",
            "name": "extra.tsv",
            "content": "aa\t式\t10\n"
        })),
    )
    .unwrap()
    .0;
    assert_eq!(imported["entries"], 1);
    let banks = shape_code::execute(
        &workspace,
        parse::<ShapeCodeRequest>(json!({"action": "list_banks"})),
    )
    .unwrap()
    .0;
    assert_eq!(banks["banks"], json!(["extra.tsv"]));

    let saved = shape_code::execute(
        &workspace,
        parse::<ShapeCodeRequest>(json!({
            "action": "save_entry",
            "file": "banks/extra.tsv",
            "code": "bb",
            "text": "林",
            "weight": 99
        })),
    )
    .unwrap()
    .0;
    assert_eq!(saved["action"], "added");
    let entries = shape_code::execute(
        &workspace,
        parse::<ShapeCodeRequest>(json!({
            "action": "list_entries",
            "file": "banks/extra.tsv",
            "query": "林"
        })),
    )
    .unwrap()
    .0;
    assert_eq!(entries["entries"][0]["code"], "bb");
    assert_eq!(entries["entries"][0]["weight"], 99);

    shape_code::execute(
        &workspace,
        parse::<ShapeCodeRequest>(json!({
            "action": "save_entry",
            "file": "banks/extra.tsv",
            "old_code": "bb",
            "old_text": "林",
            "code": "bb",
            "text": "森",
            "weight": 88
        })),
    )
    .unwrap();
    let entries = shape_code::execute(
        &workspace,
        parse::<ShapeCodeRequest>(
            json!({"action": "list_entries", "file": "banks/extra.tsv", "query": "森"}),
        ),
    )
    .unwrap()
    .0;
    assert_eq!(entries["entries"][0]["text"], "森");
    assert_eq!(entries["entries"][0]["code"], "bb");

    shape_code::execute(
        &workspace,
        parse::<ShapeCodeRequest>(json!({
            "action": "remove_entry",
            "file": "banks/extra.tsv",
            "code": "aa",
            "text": "式"
        })),
    )
    .unwrap();
    let removed = shape_code::execute(
        &workspace,
        parse::<ShapeCodeRequest>(json!({"action": "remove_bank", "name": "extra.tsv"})),
    )
    .unwrap()
    .0;
    assert!(removed["removed_to"].as_str().unwrap().contains("removed"));
    assert!(
        workspace
            .shape_code_dir()
            .join("wubi/banks/removed/extra.tsv")
            .is_file()
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn double_pinyin_schemes_and_auxiliary_tables() {
    let (root, workspace) = fixture("double");
    let listed = double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({"action": "list_schemes"})),
    )
    .unwrap()
    .0;
    let ids: Vec<&str> = listed["schemes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|scheme| scheme["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["shoudao", "xiaohe", "ziranma"]);
    assert_eq!(listed["config"]["scheme"], "shoudao");

    let scheme = double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({"action": "get_scheme", "id": "shoudao"})),
    )
    .unwrap()
    .0;
    assert_eq!(scheme["valid"], true);
    assert!(scheme["content"].as_str().unwrap().contains("首道双拼"));

    let mine = cloudime_platform::input_schemes::SAMPLE_XIAOHE;
    double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({
            "action": "save_scheme",
            "id": "mine",
            "content": mine
        })),
    )
    .unwrap();
    assert!(
        double_pinyin::execute(
            &workspace,
            parse::<DoublePinyinRequest>(json!({
                "action": "save_scheme",
                "id": "broken",
                "content": "[Info]\nName = \"缺版本\"\n"
            })),
        )
        .is_err()
    );
    assert!(!workspace.double_keys_dir().join("broken.toml").exists());

    let selected = double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({"action": "select_scheme", "id": "mine"})),
    )
    .unwrap()
    .0;
    assert_eq!(selected["scheme"], "mine");

    let imported = double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({
            "action": "import_auxiliary",
            "file": "mine.tsv",
            "content": "爱\tvy\n情\txq\n"
        })),
    )
    .unwrap()
    .0;
    assert_eq!(imported["words"], 2);
    assert_eq!(
        AuxiliaryCodes::load(&workspace.double_keys_dir().join("AuxiliaryCodes/mine.tsv"))
            .unwrap()
            .len(),
        2
    );

    double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({
            "action": "select_auxiliary",
            "file": "mine.tsv"
        })),
    )
    .unwrap();
    double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({
            "action": "set_auxiliary_using",
            "enabled": true
        })),
    )
    .unwrap();
    double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({
            "action": "set_auxiliary_mode",
            "mode": "double_head"
        })),
    )
    .unwrap();
    double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({
            "action": "set_mixture_input",
            "enabled": false
        })),
    )
    .unwrap();
    double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({
            "action": "set_candidate_auxiliary",
            "enabled": true
        })),
    )
    .unwrap();
    double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({
            "action": "set_key_map_reference",
            "mode": "always"
        })),
    )
    .unwrap();
    double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({
            "action": "set_key_map_hotkey",
            "hotkey": "ctrl+alt+f7"
        })),
    )
    .unwrap();
    let schemes = double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({"action": "list_schemes"})),
    )
    .unwrap()
    .0;
    assert_eq!(schemes["config"]["key_map_reference"], "always");
    assert_eq!(schemes["config"]["key_map_hotkey"], "ctrl+alt+f7");
    let listed = double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({"action": "list_auxiliary"})),
    )
    .unwrap()
    .0;
    assert_eq!(listed["current"], "mine.tsv");
    assert_eq!(listed["using_auxiliary_codes"], true);
    assert_eq!(listed["auxiliary_mode"], "double_head");
    assert_eq!(listed["mixture_input"], false);
    assert_eq!(listed["candidate_auxiliary"], true);

    double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({
            "action": "save_auxiliary_entry",
            "file": "mine.tsv",
            "old_word": "爱",
            "old_code": "VY",
            "word": "愛情",
            "code": "vq"
        })),
    )
    .unwrap();
    let entries = double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({
            "action": "list_auxiliary_entries",
            "file": "mine.tsv",
            "query": "愛"
        })),
    )
    .unwrap()
    .0;
    assert_eq!(entries["matched"], 1);
    assert_eq!(entries["entries"][0]["code"], "VQ");

    double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({
            "action": "remove_auxiliary_entry",
            "file": "mine.tsv",
            "word": "爱情"
        })),
    )
    .unwrap_err();
    double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({
            "action": "remove_auxiliary_entry",
            "file": "mine.tsv",
            "word": "愛情"
        })),
    )
    .unwrap();

    let deleted = double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({
            "action": "delete_auxiliary",
            "file": "mine.tsv"
        })),
    )
    .unwrap()
    .0;
    assert_eq!(deleted["cleared_selection"], true);
    assert!(
        !workspace
            .double_keys_dir()
            .join("AuxiliaryCodes/mine.tsv")
            .exists()
    );

    let deleted = double_pinyin::execute(
        &workspace,
        parse::<DoublePinyinRequest>(json!({"action": "delete_scheme", "id": "mine"})),
    )
    .unwrap()
    .0;
    assert_eq!(deleted["deleted"], "mine.toml");
    assert_eq!(deleted["current"], "shoudao");
    let _ = std::fs::remove_dir_all(root);
}
