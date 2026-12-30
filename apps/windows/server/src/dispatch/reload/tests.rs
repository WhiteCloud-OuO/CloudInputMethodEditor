//! 词库文件变化在配置不变时仍应进入正在运行的引擎。

use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use cloudime_core::Engine;
use cloudime_dictionary::{DictDb, Dictionary};
use cloudime_format::Metadata;
use cloudime_platform::{Config, WordBank};

use super::CONFIG_POLL_INTERVAL;
use crate::dispatch::{DataDirs, Router, RouterConfig};

fn poll(router: &mut Router) {
    router.reload.as_mut().unwrap().last_check = Instant::now() - CONFIG_POLL_INTERVAL;
    router.poll_config_reload();
}

fn modified_at(path: &Path, seconds: u64) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
        .unwrap();
}

#[test]
fn import_replace_and_remove_without_config_changes() {
    let dir = std::env::temp_dir().join(format!("cloudime-reload-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, "").unwrap();
    let config = Config::load(&config_path).unwrap();
    let original_config = std::fs::read(&config_path).unwrap();
    let mut router = Router::new(Engine::new(Dictionary::default()), RouterConfig::default());
    router.watch_config(
        &config,
        config_path.clone(),
        DataDirs {
            user_root: Some(dir.clone()),
            word_bank: Some(WordBank {
                dir: dir.join("WordBank"),
            }),
            ..DataDirs::default()
        },
    );

    let bank = dir.join("WordBank");
    std::fs::create_dir_all(&bank).unwrap();
    let source = bank.join("law.tsv");
    std::fs::write(&source, "合同法\the tong fa\t120\n").unwrap();
    modified_at(&source, 100);
    poll(&mut router);
    let dictionaries = router.engine.extra_dictionaries();
    assert_eq!(dictionaries.len(), 1);
    assert_eq!(
        dictionaries[0].lookup(&["he", "tong", "fa"], false)[0].text,
        "合同法"
    );

    // 只改词频：文件内容变了，靠 mtime 发现并重装。
    std::fs::write(&source, "合同法\the tong fa\t121\n").unwrap();
    modified_at(&source, 200);
    poll(&mut router);
    assert_eq!(
        router.engine.extra_dictionaries()[0].lookup(&["he", "tong", "fa"], false)[0].frequency,
        121
    );

    // 保持旧词库映射打开，模拟运行中的 Server 收到同名替换。
    std::fs::write(&source, "民法典\tmin fa dian\t100\n法律\tfa lv\t30\n").unwrap();
    modified_at(&source, 300);
    poll(&mut router);
    let dictionary = &router.engine.extra_dictionaries()[0];
    assert!(dictionary.lookup(&["he", "tong", "fa"], false).is_empty());
    assert_eq!(
        dictionary.lookup(&["min", "fa", "dian"], false)[0].text,
        "民法典"
    );

    let removed = bank.join("removed");
    std::fs::create_dir_all(&removed).unwrap();
    std::fs::rename(&source, removed.join("law.tsv")).unwrap();
    poll(&mut router);
    assert!(router.engine.extra_dictionaries().is_empty());
    assert_eq!(std::fs::read(&config_path).unwrap(), original_config);
    drop(router);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn switch_shift_side_reloads_into_input_settings() {
    let dir = std::env::temp_dir().join(format!(
        "cloudime-reload-switch-side-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, "[input]\nswitch_shift_side = \"left\"\n").unwrap();
    modified_at(&config_path, 100);
    let config = Config::load(&config_path).unwrap();
    let mut router = Router::new(
        Engine::new(Dictionary::default()),
        RouterConfig::from(&config),
    );
    router.watch_config(
        &config,
        config_path.clone(),
        DataDirs {
            user_root: Some(dir.clone()),
            ..DataDirs::default()
        },
    );
    let session = cloudime_platform::protocol::SessionId(1);
    assert_eq!(
        router.input_settings(session).switch_shift_side,
        cloudime_platform::SwitchShiftSide::Left
    );

    std::fs::write(&config_path, "[input]\nswitch_shift_side = \"right\"\n").unwrap();
    modified_at(&config_path, 200);
    poll(&mut router);
    assert_eq!(
        router.input_settings(session).switch_shift_side,
        cloudime_platform::SwitchShiftSide::Right
    );

    drop(router);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn script_worker_threads_follow_config_reload() {
    let dir = std::env::temp_dir().join(format!("cloudime-reload-workers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, "[script]\nworker_threads = 2\n").unwrap();
    modified_at(&config_path, 100);
    let config = Config::load(&config_path).unwrap();
    let mut router = Router::new(
        Engine::new(Dictionary::default()),
        RouterConfig::from(&config),
    );
    router.watch_config(
        &config,
        config_path.clone(),
        DataDirs {
            user_root: Some(dir.clone()),
            ..DataDirs::default()
        },
    );
    assert_eq!(router.script_workers.worker_count(), 2);

    std::fs::write(&config_path, "[script]\nworker_threads = 6\n").unwrap();
    modified_at(&config_path, 200);
    poll(&mut router);
    assert_eq!(router.config.script_worker_threads, 6);
    assert_eq!(router.script_workers.worker_count(), 6);

    drop(router);
    let _ = std::fs::remove_dir_all(&dir);
}

fn write_auto_script(dir: &Path, folder: &str, notice: &str) {
    let folder = dir.join(folder);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join(format!("{}.lua", folder.file_name().unwrap().to_string_lossy())),
        format!(
            "cloudime.script{{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = {{ 'w' }}, name = '{notice}', budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }}\n\
             cloudime.on('key', function() return {{ notice = '{notice}' }} end)\n"
        ),
    )
    .unwrap();
}

fn press_script_key(router: &mut Router) -> Option<String> {
    use cloudime_platform::protocol::{KeyEvent, KeyModifiers};
    router
        .script_actions(&KeyEvent::new(0x57, Some('w'), KeyModifiers::default()))
        .notice
}

#[test]
fn script_file_changes_reload_without_restart() {
    use cloudime_platform::protocol::KeyModifiers;

    let dir = std::env::temp_dir().join(format!(
        "cloudime-reload-script-files-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let scripts = dir.join("Scripts");
    write_auto_script(&scripts, "demo", "旧版");
    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, "").unwrap();
    let config = Config::load(&config_path).unwrap();
    let mut router = Router::new(
        Engine::new(Dictionary::default()),
        RouterConfig {
            scripts_dir: Some(scripts.clone()),
            ..RouterConfig::from(&config)
        },
    );
    router.watch_config(&config, config_path, DataDirs::default());
    assert_eq!(press_script_key(&mut router).as_deref(), Some("旧版"));

    // 改脚本入口（清单 / 脚本正文）→ 下一次热加载拍重装脚本
    write_auto_script(&scripts, "demo", "新版");
    modified_at(&scripts.join("demo/demo.lua"), 200);
    poll(&mut router);
    assert_eq!(press_script_key(&mut router).as_deref(), Some("新版"));

    // 新增脚本文件夹也能被扫描到
    write_auto_script(&scripts, "other", "另一个");
    modified_at(&scripts.join("other/other.lua"), 300);
    poll(&mut router);
    let event =
        cloudime_platform::protocol::KeyEvent::new(0x57, Some('w'), KeyModifiers::default());
    let actions = router.script_actions(&event);
    assert!(
        actions.notice.is_some(),
        "新增的自动触发脚本应进入后台池并生效"
    );

    // 删除脚本文件夹 → 旧实例停掉，不再响应
    std::fs::remove_dir_all(scripts.join("demo")).unwrap();
    std::fs::remove_dir_all(scripts.join("other")).unwrap();
    poll(&mut router);
    assert!(press_script_key(&mut router).is_none());

    drop(router);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn script_disabled_config_toggle_reloads_without_restart() {
    let dir = std::env::temp_dir().join(format!(
        "cloudime-reload-script-disabled-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let scripts = dir.join("Scripts");
    write_auto_script(&scripts, "demo", "可用");
    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, "").unwrap();
    let config = Config::load(&config_path).unwrap();
    let mut router = Router::new(
        Engine::new(Dictionary::default()),
        RouterConfig {
            scripts_dir: Some(scripts),
            ..RouterConfig::from(&config)
        },
    );
    router.watch_config(&config, config_path.clone(), DataDirs::default());
    assert_eq!(press_script_key(&mut router).as_deref(), Some("可用"));

    std::fs::write(&config_path, "[script]\ndisabled = [\"demo\"]\n").unwrap();
    modified_at(&config_path, 200);
    poll(&mut router);
    assert!(
        press_script_key(&mut router).is_none(),
        "禁用名单热加载后脚本应卸载"
    );

    std::fs::write(&config_path, "").unwrap();
    modified_at(&config_path, 300);
    poll(&mut router);
    assert_eq!(
        press_script_key(&mut router).as_deref(),
        Some("可用"),
        "重新启用后脚本应重新装载"
    );

    drop(router);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn manual_script_file_change_reloads_main_host() {
    let dir = std::env::temp_dir().join(format!(
        "cloudime-reload-script-main-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let scripts = dir.join("Scripts");
    let write = |commit: &str| {
        let folder = scripts.join("manual");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("manual.lua"),
            format!(
                "cloudime.script{{ api = 2, trigger_condition = 'manual', name = '手动', budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }}\n\
                 cloudime.on('manual', function() return {{ commit = '{commit}' }} end)\n"
            ),
        )
        .unwrap();
    };
    write("旧版");
    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, "").unwrap();
    let config = Config::load(&config_path).unwrap();
    let mut router = Router::new(
        Engine::new(Dictionary::default()),
        RouterConfig {
            scripts_dir: Some(scripts.clone()),
            ..RouterConfig::from(&config)
        },
    );
    router.watch_config(&config, config_path, DataDirs::default());
    assert_eq!(router.run_manual_script("manual").as_deref(), Some("旧版"));

    write("新版");
    modified_at(&scripts.join("manual/manual.lua"), 200);
    poll(&mut router);
    assert_eq!(
        router.run_manual_script("manual").as_deref(),
        Some("新版"),
        "主运行时脚本热加载后应按新脚本文本执行"
    );

    drop(router);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dictionary_changes_do_not_retry_broken_config() {
    let dir = std::env::temp_dir().join(format!("cloudime-reload-broken-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, "[candidate]\ncandidate_count = 5\n").unwrap();
    modified_at(&config_path, 100);
    let config = Config::load(&config_path).unwrap();
    let mut router = Router::new(
        Engine::new(Dictionary::default()),
        RouterConfig::from(&config),
    );
    router.watch_config(
        &config,
        config_path.clone(),
        DataDirs {
            user_root: Some(dir.clone()),
            word_bank: Some(WordBank {
                dir: dir.join("WordBank"),
            }),
            ..DataDirs::default()
        },
    );

    std::fs::write(&config_path, "[broken").unwrap();
    modified_at(&config_path, 200);
    poll(&mut router);
    let bank = dir.join("WordBank");
    std::fs::create_dir_all(&bank).unwrap();
    let source = bank.join("law.tsv");
    std::fs::write(&source, "合同法\the tong fa\t120\n").unwrap();
    poll(&mut router);
    assert_eq!(router.config.page_size, 5);
    assert_eq!(router.engine.extra_dictionaries().len(), 1);

    // 保持坏配置的 mtime，以可观察的配置值确认后续轮询不会重新读它。
    std::fs::write(&config_path, "[candidate]\ncandidate_count = 9\n").unwrap();
    modified_at(&config_path, 200);
    poll(&mut router);
    assert_eq!(router.config.page_size, 5);
    let removed = bank.join("removed");
    std::fs::create_dir_all(&removed).unwrap();
    std::fs::rename(&source, removed.join("law.tsv")).unwrap();
    poll(&mut router);
    assert_eq!(router.config.page_size, 5);
    assert!(router.engine.extra_dictionaries().is_empty());

    modified_at(&config_path, 300);
    poll(&mut router);
    assert_eq!(router.config.page_size, 9);
    drop(router);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `[candidate] sentence_delay_ms` 走配置热加载：装配时挂到引擎上（缺省 500ms）。
#[test]
fn sentence_delay_follows_config() {
    let dir = std::env::temp_dir().join(format!("cloudime-reload-delay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, "").unwrap();
    let default = Config::load(&config_path).unwrap();
    assert_eq!(default.candidate.sentence_delay_ms, 500, "缺省停键半秒");

    std::fs::write(&config_path, "[candidate]\nsentence_delay_ms = 200\n").unwrap();
    modified_at(&config_path, 200);
    let config = Config::load(&config_path).unwrap();
    let mut router = Router::new(
        Engine::new(Dictionary::default()),
        RouterConfig::from(&config),
    );
    router.watch_config(
        &config,
        config_path.clone(),
        DataDirs {
            user_root: Some(dir.clone()),
            ..DataDirs::default()
        },
    );
    // mtime 变一次才会真正应用（watch_config 已经把当前 mtime 记下了）
    modified_at(&config_path, 400);
    poll(&mut router);
    assert_eq!(router.engine.sentence_delay(), Duration::from_millis(200));

    std::fs::write(&config_path, "[candidate]\nsentence_delay_ms = 0\n").unwrap();
    modified_at(&config_path, 500);
    poll(&mut router);
    assert_eq!(router.engine.sentence_delay(), Duration::ZERO);

    drop(router);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `[word_bank] rare_items` 改动走配置热加载：装配时挂着的稀有组跟着开关参与 / 退出查询。
#[test]
fn rare_items_toggle_follows_config() {
    let dir = std::env::temp_dir().join(format!("cloudime-reload-rare-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, "[word_bank]\nrare_items = false\n").unwrap();
    let config = Config::load(&config_path).unwrap();

    let mut engine =
        Engine::new(Dictionary::default()).with_rare(Dictionary::parse("龘\tda\t500\n").unwrap());
    engine.set_rare_enabled(config.word_bank.rare_items);
    let mut router = Router::new(engine, RouterConfig::from(&config));
    router.watch_config(
        &config,
        config_path.clone(),
        DataDirs {
            user_root: Some(dir.clone()),
            ..DataDirs::default()
        },
    );
    poll(&mut router);
    assert!(!router.engine.rare_enabled());

    // 打开开关：热加载后稀有组参与查询。
    std::fs::write(&config_path, "[word_bank]\nrare_items = true\n").unwrap();
    modified_at(&config_path, 200);
    poll(&mut router);
    assert!(router.engine.rare_enabled());

    // 再关掉。
    std::fs::write(&config_path, "[word_bank]\nrare_items = false\n").unwrap();
    modified_at(&config_path, 300);
    poll(&mut router);
    assert!(!router.engine.rare_enabled());

    drop(router);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rare_items_load_lazily_from_main_dict() {
    let dir =
        std::env::temp_dir().join(format!("cloudime-reload-rare-lazy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let main_dict = dir.join("Dict.db");
    DictDb {
        chinese: Dictionary::parse("开发\tkai fa\t9000\n").unwrap(),
        rare: Dictionary::parse("龘\tda\t1\n").unwrap(),
        english: Default::default(),
        metadata: None,
    }
    .write(&main_dict, &Metadata::default())
    .unwrap();

    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, "[word_bank]\nrare_items = false\n").unwrap();
    let config = Config::load(&config_path).unwrap();
    let mut router = Router::new(
        Engine::new(Dictionary::default()),
        RouterConfig::from(&config),
    );
    router.watch_config(
        &config,
        config_path.clone(),
        DataDirs {
            user_root: Some(dir.clone()),
            word_bank: Some(WordBank { dir: dir.clone() }),
            main_dict: Some(main_dict),
            ..DataDirs::default()
        },
    );
    poll(&mut router);
    assert!(router.engine.rare_dictionary().is_none());

    std::fs::write(&config_path, "[word_bank]\nrare_items = true\n").unwrap();
    modified_at(&config_path, 200);
    poll(&mut router);
    assert!(router.engine.rare_enabled());
    assert_eq!(
        router
            .engine
            .rare_dictionary()
            .expect("打开开关后补上稀有组")
            .lookup(&["da"], false)[0]
            .text,
        "龘"
    );

    std::fs::write(&config_path, "[word_bank]\nrare_items = false\n").unwrap();
    modified_at(&config_path, 300);
    poll(&mut router);
    assert!(!router.engine.rare_enabled());
    assert!(
        router.engine.rare_dictionary().is_none(),
        "关掉后释放稀有组"
    );

    std::fs::write(&config_path, "[word_bank]\nrare_items = true\n").unwrap();
    modified_at(&config_path, 400);
    poll(&mut router);
    assert!(router.engine.rare_enabled());
    assert!(
        router.engine.rare_dictionary().is_some(),
        "再打开时重新按需加载"
    );

    drop(router);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 输入方案：设置页改配置热加载后状态条视图跟着换（下次右键菜单按它打勾）；
/// 状态条右键菜单选方案则立即写回 `config.toml` 并更新菜单选中 / 状态条视图。
#[test]
fn input_scheme_menu_switch_persists_and_updates_status_view() {
    use crate::dispatch::StatusEvent;
    use cloudime_platform::InputScheme;

    let dir = std::env::temp_dir().join(format!(
        "cloudime-reload-input-scheme-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("config.toml");
    std::fs::write(
        &config_path,
        "[input]\ninput_schemes = \"dual_key_pinyin\"\n",
    )
    .unwrap();
    modified_at(&config_path, 100);
    let config = Config::load(&config_path).unwrap();
    let mut router = Router::new(
        Engine::new(Dictionary::default()),
        RouterConfig::from(&config),
    );
    router.watch_config(&config, config_path.clone(), DataDirs::default());
    let recorder = RecordingStatus::default();
    router.set_status_sink(Box::new(recorder.clone()));
    router.ime_active = true;
    router.reconcile_status();
    assert!(
        recorder
            .views
            .lock()
            .unwrap()
            .last()
            .is_some_and(|view| view.input_scheme == InputScheme::DualKeyPinyin),
        "初始状态条视图带当前双键拼音"
    );

    // 设置 → 输入 → 输入方案改成全键拼音：热加载后状态条视图里的方案跟着变。
    std::fs::write(&config_path, "[input]\ninput_schemes = \"full_pinyin\"\n").unwrap();
    modified_at(&config_path, 200);
    poll(&mut router);
    assert_eq!(router.config.input_scheme, InputScheme::FullPinyin);
    assert!(
        recorder
            .views
            .lock()
            .unwrap()
            .last()
            .is_some_and(|view| view.input_scheme == InputScheme::FullPinyin),
        "设置页改输入方案后状态条视图同步"
    );

    // 状态条中 / 英按钮右键菜单选形码输入：立即写回配置并更新选中效果。
    router.handle_status_event(StatusEvent::SetInputScheme(InputScheme::ShapeCode));
    assert_eq!(router.config.input_scheme, InputScheme::ShapeCode);
    assert!(
        recorder
            .views
            .lock()
            .unwrap()
            .last()
            .is_some_and(|view| view.input_scheme == InputScheme::ShapeCode),
        "右键菜单切换后状态条视图同步"
    );
    let saved = std::fs::read_to_string(&config_path).unwrap();
    assert!(
        saved.contains("input_schemes = \"shape_code\""),
        "菜单选择写回 config.toml：{saved}"
    );

    drop(router);
    let _ = std::fs::remove_dir_all(&dir);
}

#[derive(Clone, Default)]
struct RecordingStatus {
    views: std::sync::Arc<std::sync::Mutex<Vec<crate::dispatch::StatusView>>>,
    tips: std::sync::Arc<std::sync::Mutex<Vec<crate::dispatch::StatusItems>>>,
}

impl crate::dispatch::StatusSink for RecordingStatus {
    fn show_status(&self, view: crate::dispatch::StatusView) {
        self.views.lock().unwrap().push(view);
    }

    fn hide_status(&self) {}

    fn show_status_tip(
        &self,
        _view: crate::dispatch::StatusView,
        _caps: bool,
        _anchor: cloudime_platform::protocol::ScreenRect,
        items: crate::dispatch::StatusItems,
    ) {
        self.tips.lock().unwrap().push(items);
    }
}

/// 设置页切「中文 / 西文标点」：热加载按新选项重置两份会话内状态，状态条图标跟着变，
/// 开着状态切换提示时弹一次；之后再改无关配置，状态条会话内切换过的值不能被冲掉。
#[test]
fn punctuation_mode_setting_reload_syncs_status_and_tip() {
    use crate::dispatch::{StatusEvent, StatusItems};
    use cloudime_platform::PunctuationMode;

    let dir = std::env::temp_dir().join(format!(
        "cloudime-reload-punctuation-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("config.toml");
    let write_config = |toggle: &str, page_size: Option<usize>| {
        let mut text = format!(
            "[input]\nchinese_western_punctuation_marks_toggle = \"{toggle}\"\nshow_status_change_tip = \"switched\"\n"
        );
        if let Some(page_size) = page_size {
            text.push_str(&format!("\n[candidate]\ncandidate_count = {page_size}\n"));
        }
        std::fs::write(&config_path, text).unwrap();
    };
    write_config("follow", None);
    modified_at(&config_path, 100);
    let config = Config::load(&config_path).unwrap();
    assert_eq!(config.input.punctuation_mode(), PunctuationMode::Follow);

    let mut router = Router::new(
        Engine::new(Dictionary::default()),
        RouterConfig::from(&config),
    );
    router.watch_config(&config, config_path.clone(), DataDirs::default());
    let recorder = RecordingStatus::default();
    router.set_status_sink(Box::new(recorder.clone()));
    router.ime_active = true;
    router.in_text_input = true;
    router.last_caret = Some(cloudime_platform::protocol::ScreenRect {
        left: 100,
        top: 200,
        right: 104,
        bottom: 220,
    });
    router.reconcile_status();
    assert!(
        recorder
            .views
            .lock()
            .unwrap()
            .last()
            .is_some_and(|view| view.full_width_punctuation),
        "缺省 follow：中文状态条是全角标点图标"
    );
    assert!(recorder.tips.lock().unwrap().is_empty());

    // 设置页切到「西文标点」：两份会话内状态都变半角，状态条刷新，状态切换提示只亮标点那一格。
    write_config("western", None);
    modified_at(&config_path, 200);
    poll(&mut router);
    assert_eq!(router.config.punctuation_mode, PunctuationMode::Western);
    assert!(!router.config.full_width_punctuation);
    assert!(!router.config.english_full_width_punctuation);
    assert!(
        recorder
            .views
            .lock()
            .unwrap()
            .last()
            .is_some_and(|view| !view.full_width_punctuation),
        "状态条图标同步成半角标点"
    );
    assert_eq!(
        recorder.tips.lock().unwrap().as_slice(),
        [StatusItems::PUNCTUATION],
        "开着状态切换提示时弹标点那一格"
    );

    // 状态条上再切回全角（会话内状态，不写配置文件）。
    router.handle_status_event(StatusEvent::TogglePunctuation);
    assert!(router.config.full_width_punctuation);
    let tip_count = recorder.tips.lock().unwrap().len();

    // 只改无关配置：标点设置仍是 western，但会话内切过的全角状态要保留，也不额外弹提示。
    write_config("western", Some(5));
    modified_at(&config_path, 300);
    poll(&mut router);
    assert_eq!(router.config.page_size, 5);
    assert!(router.config.full_width_punctuation, "保留会话内切换");
    assert!(!router.config.english_full_width_punctuation);
    assert_eq!(recorder.tips.lock().unwrap().len(), tip_count);

    drop(router);
    let _ = std::fs::remove_dir_all(&dir);
}
