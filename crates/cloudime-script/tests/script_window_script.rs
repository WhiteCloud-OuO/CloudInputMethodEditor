//! 通用脚本窗口集成测试：用临时脚本和 AppLayout 覆盖清单加载、窗口创建 / 复用、
//! `window` 事件、文本更新与 `saved/` 持久化，不绑定任何具体脚本。

use std::path::PathBuf;

use cloudime_script::{Runtime, WindowRequest};

const SCRIPT: &str = r#"
cloudime.script{
    name = "窗口示例",
    description = "测试用：独立窗口、AppLayout、window 事件与保存",
    api = 2,
    trigger_condition = "combination_key",
    combination_modifiers = "ctrl+alt",
    keys = { "j" },
    budget = 1000000,
    timeout = 10000,
    sync = true,
    handover = "return",
    on_error = false,
}

local win = nil
local state = { title = "", body = "" }

local function save()
    local path = cloudime.saved_path("state.json")
    if not path then
        cloudime.log("示例：拿不到 saved 路径")
        return
    end
    local file = io.open(path, "w")
    if not file then
        cloudime.log("示例：打不开 " .. path)
        return
    end
    file:write(string.format('{"title":"%s","body":"%s"}', state.title, state.body))
    file:close()
end

cloudime.on("key", function(event)
    if event.vk == 0x4A and event.ctrl and event.alt then
        if win then
            win:show()
            win:focus_text("body")
        else
            win = cloudime.window.create{
                name = "窗口示例",
                width = 480,
                height = 320,
                interactive = true,
                layout = cloudime.layout_path("demo.json"),
                data = state,
            }
            win:show{ x = 120, y = 100 }
        end
        return {}
    end
    return {}
end)

cloudime.on("window", function(event)
    if not win or event.id ~= win.id then
        return {}
    end
    if event.handler == "reset" then
        state.title = ""
        state.body = ""
        win:set_data(state)
        return {}
    end
    if event.action == "text_changed" then
        if event.control == "title" then
            state.title = event.text
        elseif event.control == "body" then
            state.body = event.text
        end
    elseif event.handler == "close" then
        save()
        win:close()
    end
    return {}
end)
"#;

const LAYOUT: &str = r##"{
    "version": 2,
    "window": {
        "title": "窗口示例",
        "size": [480, 320],
        "show_close": true,
        "show_maximize": true,
        "show_minimize": true,
        "allow_resize": true
    },
    "page": {
        "layout": { "direction": "column" },
        "children": [
            { "type": "text_edit", "name": "title", "text": "{{title}}" },
            { "type": "text_box", "name": "body", "text": "{{body}}" }
        ]
    }
}"##;

struct Fixture {
    root: PathBuf,
    script: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "cloudime-script-window-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let script = root.join("Scripts/demo");
        std::fs::create_dir_all(script.join("layouts")).unwrap();
        std::fs::write(script.join("demo.lua"), SCRIPT).unwrap();
        std::fs::write(script.join("layouts/demo.json"), LAYOUT).unwrap();
        Self { root, script }
    }

    fn entry(&self) -> PathBuf {
        self.script.join("demo.lua")
    }

    fn open_window(runtime: &Runtime) -> u32 {
        let key = runtime.lua().create_table().unwrap();
        key.set("vk", 0x4A).unwrap();
        key.set("ctrl", true).unwrap();
        key.set("alt", true).unwrap();
        assert_eq!(runtime.dispatch("key", key, None).len(), 1);
        runtime
            .take_window_requests()
            .iter()
            .find_map(|request| match request {
                WindowRequest::Create(id, _) => Some(*id),
                _ => None,
            })
            .expect("应建独立窗口")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn generic_window_script_loads_and_opens_its_window() {
    let fixture = Fixture::new("open");
    let runtime = Runtime::load_file(&fixture.entry());
    assert_eq!(runtime.scripts(), ["窗口示例"]);

    let key = runtime.lua().create_table().unwrap();
    key.set("vk", 0x4A).unwrap();
    key.set("ctrl", true).unwrap();
    key.set("alt", true).unwrap();
    assert_eq!(runtime.dispatch("key", key, None).len(), 1);

    let requests = runtime.take_window_requests();
    let id = requests
        .iter()
        .find_map(|request| match request {
            WindowRequest::Create(id, _) => Some(*id),
            _ => None,
        })
        .expect("应建独立窗口");
    assert!(
        requests.iter().any(|request| matches!(
            request,
            WindowRequest::LoadLayout(shown, layout)
                if *shown == id && layout.path.ends_with("demo.json")
        )),
        "应把 AppLayout 文件交给宿主加载"
    );
    assert!(
        requests
            .iter()
            .any(|request| matches!(request, WindowRequest::Show(shown, _) if *shown == id)),
        "应该显示窗口"
    );

    // 再按快捷键：窗口已经存在，只重新显示并聚焦正文。
    let key = runtime.lua().create_table().unwrap();
    key.set("vk", 0x4A).unwrap();
    key.set("ctrl", true).unwrap();
    key.set("alt", true).unwrap();
    assert_eq!(runtime.dispatch("key", key, None).len(), 1);
    let requests = runtime.take_window_requests();
    assert!(
        requests
            .iter()
            .any(|request| matches!(request, WindowRequest::Show(shown, None) if *shown == id)),
        "已有窗口时应该直接显示"
    );
    assert!(requests.iter().any(|request| matches!(
        request,
        WindowRequest::FocusText { id: focused, name } if *focused == id && name == "body"
    )));
    assert!(
        !requests
            .iter()
            .any(|request| matches!(request, WindowRequest::Create(_, _)))
    );
}

/// 标题 / 正文改动会写进脚本自己的 `saved/state.json`；这里用临时安装目录跑一遍。
#[test]
fn window_events_update_state_and_save_to_script_directory() {
    let fixture = Fixture::new("save");
    let runtime = Runtime::load_file(&fixture.entry());
    let id = Fixture::open_window(&runtime);

    let new_note = runtime.lua().create_table().unwrap();
    new_note.set("id", id).unwrap();
    new_note.set("action", "clicked").unwrap();
    new_note.set("handler", "reset").unwrap();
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

    let close = runtime.lua().create_table().unwrap();
    close.set("id", id).unwrap();
    close.set("action", "clicked").unwrap();
    close.set("handler", "close").unwrap();
    assert_eq!(runtime.dispatch("window", close, None).len(), 1);

    let saved = std::fs::read_to_string(fixture.script.join("saved/state.json")).unwrap();
    assert!(saved.contains("买牛奶"), "{saved}");
    assert!(saved.contains("两瓶"), "{saved}");
}
