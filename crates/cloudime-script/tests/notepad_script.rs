//! 随包的记事本脚本：清单、v2 布局、窗口事件与保存都能一起通过。

use std::path::{Path, PathBuf};

use cloudime_script::{Runtime, WindowRequest};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn copy_file(from: &Path, to: &Path) {
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::copy(from, to).unwrap();
}

#[test]
fn notepad_script_loads_and_opens_its_window() {
    let root = repo_root();
    let runtime = Runtime::load_file(&root.join("Scripts/notepad/notepad.lua"));
    assert_eq!(runtime.scripts(), ["云朵记事本"]);

    let payload = runtime.lua().create_table().unwrap();
    payload.set("vk", 0x4E).unwrap();
    payload.set("ctrl", true).unwrap();
    payload.set("alt", true).unwrap();
    assert_eq!(runtime.dispatch("key", payload, None).len(), 1);

    let requests = runtime.take_window_requests();
    let id = requests
        .iter()
        .find_map(|request| match request {
            WindowRequest::Create(id, _) => Some(*id),
            _ => None,
        })
        .expect("应建独立窗口");
    assert!(
        requests
            .iter()
            .any(|request| matches!(request, WindowRequest::SetContent(_, _))),
        "应把 JSON 布局解析成第一份内容"
    );

    // 标题栏按钮走 window 事件的 handler；最大化会按新尺寸重新加载布局。
    let event = runtime.lua().create_table().unwrap();
    event.set("id", id).unwrap();
    event.set("action", "mouse_clicked").unwrap();
    event.set("handler", "maximize").unwrap();
    assert_eq!(runtime.dispatch("window", event, None).len(), 1);
    assert!(
        !runtime.take_window_requests().is_empty(),
        "最大化后要重排并更新列表"
    );

    // 再按一次快捷键收起，再按一次恢复：恢复时 show 必须带坐标。
    for _ in 0..2 {
        let key = runtime.lua().create_table().unwrap();
        key.set("vk", 0x4E).unwrap();
        key.set("ctrl", true).unwrap();
        key.set("alt", true).unwrap();
        assert_eq!(runtime.dispatch("key", key, None).len(), 1);
    }
}

/// 标题 / 正文改动会写进脚本自己的 `saved/notes.json`；这里用临时安装目录跑一遍。
#[test]
fn notepad_saves_title_and_body_to_saved_notes_json() {
    let root = std::env::temp_dir().join(format!("cloudime-notepad-{}", std::process::id()));
    let script = root.join("Scripts/notepad");
    copy_file(
        &repo_root().join("Scripts/notepad/notepad.lua"),
        &script.join("notepad.lua"),
    );
    copy_file(
        &repo_root().join("Scripts/notepad/layouts/notepad.json"),
        &script.join("layouts/notepad.json"),
    );
    for icon in ["减号.svg", "最大化.svg", "打叉.svg"] {
        copy_file(
            &repo_root().join("Images/SVG").join(icon),
            &root.join("Images/SVG").join(icon),
        );
    }

    let runtime = Runtime::load_file(&script.join("notepad.lua"));
    let key = runtime.lua().create_table().unwrap();
    key.set("vk", 0x4E).unwrap();
    key.set("ctrl", true).unwrap();
    key.set("alt", true).unwrap();
    runtime.dispatch("key", key, None);
    let id = runtime
        .take_window_requests()
        .iter()
        .find_map(|request| match request {
            WindowRequest::Create(id, _) => Some(*id),
            _ => None,
        })
        .expect("应建独立窗口");

    let new_note = runtime.lua().create_table().unwrap();
    new_note.set("id", id).unwrap();
    new_note.set("action", "click").unwrap();
    new_note.set("handler", "new_note").unwrap();
    assert_eq!(runtime.dispatch("window", new_note, None).len(), 1);

    let edit = |control: &str, text: &str| {
        let event = runtime.lua().create_table().unwrap();
        event.set("id", id).unwrap();
        event.set("action", "text_changed").unwrap();
        event.set("control", control).unwrap();
        event.set("text", text).unwrap();
        assert_eq!(runtime.dispatch("window", event, None).len(), 1);
    };
    edit("title", "买牛奶");
    edit("body", "两瓶，晚上回家前买。");

    // 正文是在 10 秒窗口内改的，关闭时必须强制再存一次。
    let close = runtime.lua().create_table().unwrap();
    close.set("id", id).unwrap();
    close.set("action", "mouse_clicked").unwrap();
    close.set("handler", "close").unwrap();
    assert_eq!(runtime.dispatch("window", close, None).len(), 1);

    let saved = std::fs::read_to_string(script.join("saved/notes.json")).unwrap();
    assert!(saved.contains("买牛奶"), "{saved}");
    assert!(saved.contains("两瓶"), "{saved}");

    let _ = std::fs::remove_dir_all(&root);
}
