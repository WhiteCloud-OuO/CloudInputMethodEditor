use super::*;

#[test]
fn backup_export_and_import_round_trips_through_workspace_paths() {
    let (root, workspace) = fixture("backup");
    let phrase_store = workspace.phrase_store();
    phrase_store
        .save_user(&[CustomPhrase {
            code: "aa".to_owned(),
            text: "你好".to_owned(),
            title: None,
            position: 1,
        }])
        .unwrap();
    let mut words = std::collections::BTreeMap::new();
    words.insert(
        "云朵".to_owned(),
        cloudime_learning::user_word_bank::BankWord::new(
            cloudime_learning::user_word_bank::WordLanguage::Chinese,
            "yun duo".to_owned(),
            1000.0,
        ),
    );
    cloudime_learning::user_word_bank::save(&workspace.user_word_path(&Config::default()), &words)
        .unwrap();
    std::fs::create_dir_all(workspace.config_path().parent().unwrap()).unwrap();
    std::fs::write(workspace.config_path(), "[input]\nuse_jian_pin = false\n").unwrap();
    std::fs::write(
        workspace.local_dictionary_dir.join("dictionaries.list"),
        "英语=glossary-en.db\n",
    )
    .unwrap();
    std::fs::write(
        workspace.local_dictionary_dir.join("glossary-en.db"),
        b"dict",
    )
    .unwrap();

    let archive = root.join("backup.zip");
    let exported = backup::export(
        &workspace,
        parse::<BackupExportRequest>(json!({
            "destination": archive.display().to_string()
        })),
    )
    .unwrap();
    assert!(!exported.1);
    assert!(exported.0["files"].as_u64().unwrap() >= 4);
    assert!(archive.is_file());

    phrase_store.save_user(&[]).unwrap();
    cloudime_learning::user_word_bank::save(
        &workspace.user_word_path(&Config::default()),
        &std::collections::BTreeMap::new(),
    )
    .unwrap();
    std::fs::write(workspace.config_path(), "[input]\nuse_jian_pin = true\n").unwrap();
    std::fs::remove_file(workspace.local_dictionary_dir.join("glossary-en.db")).unwrap();

    let imported = backup::import(
        &workspace,
        parse::<BackupImportRequest>(json!({
            "source": archive.display().to_string(),
            "restart": false
        })),
    )
    .unwrap();
    assert!(imported.1, "导入后应刷新本进程词库");
    assert!(
        !Config::load(&workspace.config_path())
            .unwrap()
            .input
            .use_jian_pin
    );
    assert_eq!(
        PhraseStore::locate(&workspace.root)
            .load(false)
            .unwrap()
            .len(),
        1
    );
    assert!(
        cloudime_learning::user_word_bank::load(&workspace.user_word_path(&Config::default()))
            .unwrap()
            .contains_key("云朵")
    );
    assert!(
        workspace
            .local_dictionary_dir
            .join("glossary-en.db")
            .is_file()
    );

    let again = backup::import(
        &workspace,
        parse::<BackupImportRequest>(json!({
            "source": archive.display().to_string()
        })),
    )
    .unwrap()
    .0;
    assert_eq!(again["restart_requested"], true);
    assert_eq!(again["restarted"], false);
    assert!(again["restart_error"].as_str().is_some());
    let _ = std::fs::remove_dir_all(root);
}
