//! 随包的测试脚本（`Scripts/test-caret-window/test-caret-window.lua`）的行为：
//! `manual` 事件请求光标 → `caret` 事件建 AppLayout 窗口 → 点关闭按钮销毁。

use std::path::Path;

use cloudime_script::{Runtime, WindowRequest, mlua};

fn event(runtime: &Runtime, fields: &[(&str, mlua::Value)]) -> mlua::Table {
    let table = runtime.lua().create_table().unwrap();
    for (name, value) in fields {
        table.set(*name, value.clone()).unwrap();
    }
    table
}

fn text(runtime: &Runtime, value: &str) -> mlua::Value {
    mlua::Value::String(runtime.lua().create_string(value).unwrap())
}

#[test]
fn the_caret_window_script_opens_and_closes_itself() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let runtime = Runtime::load(&repo.join("Scripts"), &[]);
    assert!(runtime.scripts().iter().any(|name| name == "光标窗口测试"));

    // i 模式选中脚本（`manual`）：脚本请求光标位置。
    runtime.dispatch("manual", event(&runtime, &[]), None);
    assert!(runtime.take_caret_request());

    // DLL 回来光标矩形（屏幕点）：窗口摆在光标下方 30 点。
    let caret = event(
        &runtime,
        &[
            ("left", mlua::Value::Number(100.0)),
            ("top", mlua::Value::Number(200.0)),
            ("right", mlua::Value::Number(101.0)),
            ("bottom", mlua::Value::Number(216.0)),
            ("work_left", mlua::Value::Number(0.0)),
            ("work_top", mlua::Value::Number(0.0)),
            ("work_right", mlua::Value::Number(1920.0)),
            ("work_bottom", mlua::Value::Number(1080.0)),
            ("scale", mlua::Value::Number(1.0)),
        ],
    );
    runtime.dispatch("caret", caret, None);

    let requests = runtime.take_window_requests();
    let id = requests
        .iter()
        .find_map(|request| match request {
            WindowRequest::Create(id, spec) => {
                assert_eq!((spec.width, spec.height), (760.0, 640.0));
                assert!(spec.shadow, "阴影与候选窗同一套（缺省开启）");
                Some(*id)
            }
            _ => None,
        })
        .expect("建了窗口");
    assert!(
        requests.iter().any(|request| matches!(
            request,
            WindowRequest::LoadLayout(shown, layout)
                if *shown == id && layout.path.ends_with("test-caret-window.json")
        )),
        "应该把 AppLayout 交给宿主加载"
    );
    let show = requests
        .iter()
        .find_map(|request| match request {
            WindowRequest::Show(shown, Some((x, y))) => (*shown == id).then_some((*x, *y)),
            _ => None,
        })
        .expect("显示窗口");
    assert_eq!(show, (100.0, 246.0), "上方放不下，改到光标下方 30 点");

    // 开着窗口再运行一次：只显示，不创建、不关闭。
    runtime.dispatch("manual", event(&runtime, &[]), None);
    let requests = runtime.take_window_requests();
    assert!(
        requests
            .iter()
            .any(|request| matches!(request, WindowRequest::Show(shown, None) if *shown == id))
    );
    assert!(!requests.iter().any(|request| matches!(
        request,
        WindowRequest::Close(_) | WindowRequest::Create(_, _)
    )));

    // 点「关闭」按钮：销毁窗口。
    runtime.dispatch(
        "window",
        event(
            &runtime,
            &[
                ("id", mlua::Value::Integer(i64::from(id))),
                ("action", text(&runtime, "clicked")),
                ("control", text(&runtime, "close")),
                ("handler", text(&runtime, "close")),
            ],
        ),
        None,
    );
    assert!(
        runtime
            .take_window_requests()
            .iter()
            .any(|request| matches!(request, WindowRequest::Close(closed) if *closed == id))
    );
}
