use std::path::PathBuf;

use cloudime_core::CustomPhrase;
use cloudime_dictionary::Dictionary;
use cloudime_format::Metadata;
use cloudime_platform::input_schemes::AuxiliaryCodes;
use cloudime_platform::{Config, PhraseStore};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::{backup, config, double_pinyin, phrase, shape_code, translate, word_bank};
use crate::tools::{
    BackupExportRequest, BackupImportRequest, ConfigGetRequest, ConfigSetRequest,
    DoublePinyinRequest, PhraseRequest, ShapeCodeRequest, TranslateDictionaryRequest,
    WordBankRequest,
};
use crate::workspace::Workspace;

fn fixture(name: &str) -> (PathBuf, Workspace) {
    let root =
        std::env::temp_dir().join(format!("cloudime-mcp-admin-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let root_dir = root.join("app");
    let user_dir = root.join("user");
    let local = root.join("local");
    std::fs::create_dir_all(&root_dir).unwrap();
    std::fs::create_dir_all(&user_dir).unwrap();
    std::fs::create_dir_all(&local).unwrap();
    let workspace = Workspace {
        root: root_dir,
        user_dir,
        local_dictionary_dir: local,
        word_bank_dir: root.join("app").join("WordBank"),
        pipe_name: r"\\.\pipe\cloudime-mcp-test-no-such-pipe".to_owned(),
    };
    (root, workspace)
}

fn parse<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("请求 JSON 合法")
}

#[test]
fn config_get_set_validates_and_preserves_comments() {
    let (root, workspace) = fixture("config");
    let path = workspace.config_path();
    std::fs::write(
        &path,
        "# 头注释\n[input]\n# 说明\nuse_jian_pin = false\nmo_hu_yin_list = 2\n",
    )
    .unwrap();

    let got = config::get(
        &workspace,
        parse::<ConfigGetRequest>(json!({"section": "input", "key": "use_jian_pin"})),
    )
    .unwrap();
    assert_eq!(got["value"], false);

    config::set(
        &workspace,
        parse::<ConfigSetRequest>(json!({
            "section": "candidate",
            "key": "candidate_count",
            "value": 5
        })),
    )
    .unwrap();
    config::set(
        &workspace,
        parse::<ConfigSetRequest>(json!({
            "section": "candidate",
            "key": "program_list_of_hiding_candidate",
            "value": ["a.exe", "b.exe"]
        })),
    )
    .unwrap();
    config::set(
        &workspace,
        parse::<ConfigSetRequest>(json!({
            "section": "candidate.pinyin_font",
            "key": "family",
            "value": "测试字体"
        })),
    )
    .unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("# 头注释\n[input]\n# 说明\nuse_jian_pin = false"));
    let loaded = Config::load(&path).unwrap();
    assert_eq!(loaded.candidate.candidate_count, 5);
    assert_eq!(
        loaded.candidate.program_list_of_hiding_candidate,
        ["a.exe", "b.exe"]
    );
    assert_eq!(loaded.candidate.pinyin_font.family, "测试字体");

    assert!(
        config::set(
            &workspace,
            parse::<ConfigSetRequest>(json!({
                "section": "input",
                "key": "no_such_key",
                "value": true
            }))
        )
        .is_err()
    );
    assert!(
        config::set(
            &workspace,
            parse::<ConfigSetRequest>(json!({
                "section": "input",
                "key": "use_jian_pin",
                "value": "not a bool"
            }))
        )
        .is_err()
    );
    assert!(
        config::set(
            &workspace,
            parse::<ConfigSetRequest>(json!({
                "section": "input",
                "key": "input_schemes",
                "value": "not-a-scheme"
            }))
        )
        .is_err()
    );
    assert!(!Config::load(&path).unwrap().input.use_jian_pin);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn phrases_crud_import_and_export() {
    let (root, workspace) = fixture("phrase");
    let store = workspace.phrase_store();

    let saved = phrase::execute(
        &workspace,
        parse::<PhraseRequest>(json!({
            "action": "save",
            "code": "aa",
            "text": "你好",
            "title": "问候",
            "position": 1
        })),
    )
    .unwrap()
    .0;
    assert_eq!(saved["action"], "added");
    phrase::execute(
        &workspace,
        parse::<PhraseRequest>(json!({"action": "save", "code": "bb", "text": "世界"})),
    )
    .unwrap();

    let listed = phrase::execute(
        &workspace,
        parse::<PhraseRequest>(json!({"action": "list", "query": "问候"})),
    )
    .unwrap()
    .0;
    assert_eq!(listed["total"], 2);
    assert_eq!(listed["matched"], 1);
    assert_eq!(listed["items"][0]["text"], "你好");

    phrase::execute(
        &workspace,
        parse::<PhraseRequest>(json!({
            "action": "save",
            "old_code": "aa",
            "old_text": "你好",
            "code": "aa",
            "text": "您好",
            "position": 3
        })),
    )
    .unwrap();
    assert_eq!(store.load(false).unwrap()[0].text, "您好");

    let exported = root.join("phrases.db");
    phrase::execute(
        &workspace,
        parse::<PhraseRequest>(json!({
            "action": "export",
            "destination": exported.display().to_string()
        })),
    )
    .unwrap();
    assert!(exported.is_file());

    assert!(
        phrase::execute(
            &workspace,
            parse::<PhraseRequest>(json!({"action": "remove", "code": "bb", "text": "世界"})),
        )
        .unwrap()
        .0["removed"]
            == 1
    );
    let imported = phrase::execute(
        &workspace,
        parse::<PhraseRequest>(json!({
            "action": "import",
            "source_path": exported.display().to_string()
        })),
    )
    .unwrap()
    .0;
    assert_eq!(imported["added"], 1, "只补回被删掉的那条");
    assert_eq!(imported["skipped"], 1);
    assert_eq!(store.load(false).unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn word_banks_import_remove_and_user_words_edit_file_when_server_is_down() {
    let (root, workspace) = fixture("wordbank");
    let bank_dir = workspace.word_bank_dir.clone();
    std::fs::create_dir_all(&bank_dir).unwrap();

    let source = root.join("demo.db");
    Dictionary::parse("云朵\tyun duo\t500\n")
        .unwrap()
        .write_db(
            &source,
            &Metadata {
                name: "演示词库".to_owned(),
                license: "MIT".to_owned(),
                ..Metadata::default()
            },
        )
        .unwrap();
    let imported = word_bank::execute(
        &workspace,
        parse::<WordBankRequest>(json!({
            "action": "import",
            "source_path": source.display().to_string()
        })),
    )
    .unwrap();
    assert!(imported.1, "导入后应刷新查询引擎");
    assert_eq!(imported.0["name"], "演示词库");
    assert_eq!(imported.0["entries"], 1);
    assert!(bank_dir.join("demo.db").is_file());

    let listed = word_bank::execute(
        &workspace,
        parse::<WordBankRequest>(json!({"action": "list"})),
    )
    .unwrap()
    .0;
    assert_eq!(listed["imported"][0]["file"], "demo.db");

    let removed = word_bank::execute(
        &workspace,
        parse::<WordBankRequest>(json!({"action": "remove", "file": "demo.db"})),
    )
    .unwrap()
    .0;
    assert!(removed["removed_to"].as_str().unwrap().contains("removed"));
    assert!(!bank_dir.join("demo.db").exists());
    assert!(bank_dir.join("removed").join("demo.db").is_file());
    assert!(
        word_bank::execute(
            &workspace,
            parse::<WordBankRequest>(json!({"action": "remove", "file": "Dict.db"})),
        )
        .is_err()
    );

    let saved = word_bank::execute(
        &workspace,
        parse::<WordBankRequest>(json!({
            "action": "save_user_word",
            "text": "云朵",
            "pinyin": "yun duo",
            "weight": 500
        })),
    )
    .unwrap()
    .0;
    assert_eq!(saved["weight"], 500.0);
    let words =
        cloudime_learning::user_word_bank::load(&workspace.user_word_path(&Config::default()))
            .unwrap();
    assert!(words.contains_key("云朵"));

    let updated = word_bank::execute(
        &workspace,
        parse::<WordBankRequest>(json!({
            "action": "save_user_word",
            "text": "云朵",
            "weight": 800
        })),
    )
    .unwrap()
    .0;
    assert_eq!(updated["weight"], 800.0);
    let words =
        cloudime_learning::user_word_bank::load(&workspace.user_word_path(&Config::default()))
            .unwrap();
    assert_eq!(words["云朵"].weight(), 800.0);

    let listed = word_bank::execute(
        &workspace,
        parse::<WordBankRequest>(json!({"action": "list_user_words", "query": "yun"})),
    )
    .unwrap()
    .0;
    assert_eq!(listed["matched"], 1);
    assert_eq!(listed["items"][0]["language"], "chinese");

    word_bank::execute(
        &workspace,
        parse::<WordBankRequest>(json!({"action": "remove_user_word", "text": "云朵"})),
    )
    .unwrap();
    let words =
        cloudime_learning::user_word_bank::load(&workspace.user_word_path(&Config::default()))
            .unwrap();
    assert!(!words.contains_key("云朵"));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn translate_dictionaries_and_entries_crud() {
    let (root, workspace) = fixture("translate");
    let created = translate::execute(
        &workspace,
        parse::<TranslateDictionaryRequest>(json!({
            "action": "create",
            "name": "我的词典",
            "file": "mine.db"
        })),
    )
    .unwrap()
    .0;
    assert_eq!(created["file"], "mine.db");
    assert!(workspace.local_dictionary_dir.join("mine.db").is_file());

    translate::execute(
        &workspace,
        parse::<TranslateDictionaryRequest>(json!({
            "action": "save_entry",
            "file": "mine.db",
            "word": "云朵",
            "pinyin": "yun duo",
            "translations": [
                {"text": "cloud", "pos": "n."},
                {"text": "cloudlet"}
            ]
        })),
    )
    .unwrap();
    let listed = translate::execute(
        &workspace,
        parse::<TranslateDictionaryRequest>(json!({
            "action": "list_entries",
            "file": "mine.db",
            "query": "cloud"
        })),
    )
    .unwrap()
    .0;
    assert_eq!(listed["total"], 1);
    assert_eq!(
        listed["entries"][0]["translations"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    translate::execute(
        &workspace,
        parse::<TranslateDictionaryRequest>(json!({
            "action": "select",
            "file": "mine.db"
        })),
    )
    .unwrap();
    assert_eq!(
        Config::load(&workspace.config_path())
            .unwrap()
            .translate
            .dictionary,
        "mine.db"
    );
    let all = translate::execute(
        &workspace,
        parse::<TranslateDictionaryRequest>(json!({"action": "list"})),
    )
    .unwrap()
    .0;
    assert_eq!(all["items"][0]["source"], "user");

    translate::execute(
        &workspace,
        parse::<TranslateDictionaryRequest>(json!({
            "action": "remove_entry",
            "file": "mine.db",
            "word": "云朵"
        })),
    )
    .unwrap();
    let listed = translate::execute(
        &workspace,
        parse::<TranslateDictionaryRequest>(json!({
            "action": "list_entries",
            "file": "mine.db"
        })),
    )
    .unwrap()
    .0;
    assert_eq!(listed["total"], 0);

    let source = root.join("copy.db");
    std::fs::copy(workspace.local_dictionary_dir.join("mine.db"), &source).unwrap();
    let imported = translate::execute(
        &workspace,
        parse::<TranslateDictionaryRequest>(json!({
            "action": "import",
            "source_path": source.display().to_string(),
            "name": "副本",
            "file": "copy.db"
        })),
    )
    .unwrap()
    .0;
    assert_eq!(imported["file"], "copy.db");
    assert!(
        translate::execute(
            &workspace,
            parse::<TranslateDictionaryRequest>(json!({
                "action": "import",
                "source_path": source.display().to_string(),
                "file": "copy.db",
                "overwrite": false
            })),
        )
        .is_err()
    );

    translate::execute(
        &workspace,
        parse::<TranslateDictionaryRequest>(json!({
            "action": "remove",
            "file": "mine.db"
        })),
    )
    .unwrap();
    assert!(!workspace.local_dictionary_dir.join("mine.db").exists());
    assert_eq!(
        Config::load(&workspace.config_path())
            .unwrap()
            .translate
            .dictionary,
        "copy.db"
    );
    let _ = std::fs::remove_dir_all(root);
}

mod backup_test;
mod input;
