//! 最小独立应用：界面在 `hello.json`，Rust 只保留状态与事件。
//!
//! 前端：`examples/hello.json`（标题、窗口属性、页面树与控件）。
//! 后端：本文件（状态、按钮事件、消息对话框）。

use std::time::Duration;

use cloud_ui::{
    AnchorPoint, AppEvent, AppLayout, Application, Context, LayoutEvent, MessageDialog, Theme,
    View, WindowTarget, run_native,
};
use cloud_ui_render::Document;
use serde_json::json;

struct Hello {
    layout: AppLayout,
    pointer: Option<(f32, f32)>,
    message: String,
}

impl Hello {
    fn show_hello() {
        let mut dialog = MessageDialog::new(
            "Hello",
            "这是独立 CloudUI workspace 里的消息对话框。",
            "success",
            &["好"],
        );
        // 对话框是类：属性在 show 之前改。
        dialog.style.text_size = Some(15.0);
        dialog.show();
    }

    fn start_background(ctx: &Context) {
        let dispatcher = ctx.dispatcher();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            dispatcher.post("后台任务完成".to_owned());
        });
    }

    /// 鼠标与键盘共用同一套按钮动作。
    fn activate(name: &str, ctx: &Context) {
        match name {
            "background" => Self::start_background(ctx),
            "hello" => Self::show_hello(),
            "move" => ctx.set_position((40, 40)),
            "move_by" => ctx.move_by((40, 0)),
            "anchor" => {
                // 也支持 WindowTarget::Handle / ProcessName；这里用进程 ID 找自己的主窗口。
                let target = WindowTarget::ProcessId(std::process::id());
                ctx.set_position_relative_to(&target, AnchorPoint::TopLeft, (16, 16));
            }
            _ => {}
        }
    }
}

impl Application for Hello {
    fn update(&mut self, ctx: &mut Context) {
        let layout_events = self.layout.update(ctx);
        for event in ctx.events() {
            match event {
                AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                AppEvent::MouseLeft => self.pointer = None,
                AppEvent::RegionClicked(name) => Self::activate(name, ctx),
                AppEvent::Key {
                    vk: 0x1B,
                    pressed: true,
                } if !self.layout.popup_open() => ctx.close(),
                _ => {}
            }
        }
        // JSON 里的控件把用户操作通过这里交给后端；键盘 Space / Enter 也走同一套。
        for event in layout_events {
            match event {
                LayoutEvent::ControlActivated { name } => Self::activate(&name, ctx),
                _ => tracing::debug!(?event, "布局控件事件"),
            }
        }
        for event in ctx.take_user_events() {
            if let Some(text) = event.downcast_ref::<String>() {
                self.message = text.clone();
            }
        }
    }

    fn view(&mut self, ctx: &Context) -> Document {
        let theme = Theme::default();
        let (width, height) = ctx.size();
        let mut view = View::new(width, height);
        if let Some((x, y)) = self.pointer {
            view.pointer(x, y);
        }
        // 前端界面来自 JSON；这里只准备这一帧的数据。
        let data = json!({ "message": self.message });
        self.layout
            .build(&mut view, &theme, &data, ctx.is_maximized());
        view.build_with_shaper(ctx)
    }
}

fn main() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/hello.json");
    let layout = match AppLayout::load(path) {
        Ok(layout) => layout,
        Err(error) => {
            eprintln!("读布局文件失败：{error}");
            return;
        }
    };
    let mut options = layout.window();
    // 示例把位置记忆放在临时目录；真实应用一般放 `%LOCALAPPDATA%\<应用名>\window.json`。
    options.remember_position = Some(std::env::temp_dir().join("cloud-ui-hello-position.json"));
    if let Err(error) = run_native(
        options,
        Hello {
            layout,
            pointer: None,
            message: "点「后台任务」测试跨线程投递".to_owned(),
        },
    ) {
        eprintln!("cloud-ui 示例启动失败：{error}");
    }
}
