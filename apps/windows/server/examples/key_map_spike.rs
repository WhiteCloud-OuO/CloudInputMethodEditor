//! Server 键位映射参考迁移到 CloudUI 的只读 spike。
//!
//! 用 `cloudime_platform::input_schemes` 的样例方案生成 `KeyMapLayout`，经 Server 侧适配成
//! `cloud_ui_render::KeyMapLayout`，再由 `cloud-ui` 的辅助窗口模板画成只读键位映射面板。
//!
//! 运行（仓库根目录）：
//! ```text
//! $env:CLOUDIME_UIACCESS=0
//! cargo run -p cloudime-windows-server --example key_map_spike
//! ```
//! 弹出的宿主窗口旁边是只读键位映射参考；按 Esc 或关闭宿主窗口结束。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use cloud_ui::auxiliary_window_template::AuxiliaryWindowTemplate;
use cloud_ui::painter::{Painter, SharedPainter};
use cloud_ui::{
    AppEvent, AppLayout, Application, Context, LayoutEvent, RenderSettings, Theme, View, run_native,
};
use cloud_ui_render::{key_map_cell_for_layout, key_map_size};
use cloudime_platform::input_schemes::{KeyMapLayout, SAMPLES, load};
use cloudime_windows_server::ui::key_map::to_render_layout;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

const LAYOUT: &str = r#"{
  "version": 2,
  "window": {
    "title": "键位映射参考 Spike",
    "size": [460, 160],
    "title_bar": true,
    "caption_height": 36,
    "corner_radius": 8,
    "show_close": true,
    "show_maximize": true,
    "show_minimize": true,
    "allow_resize": false
  },
  "page": {
    "layout": { "direction": "column", "gap": 10, "padding": 16 },
    "children": [
      { "type": "label", "text": "CloudUI 键位映射参考只读 spike" },
      { "type": "label", "style": "muted", "text": "右侧辅助窗口由 cloud-ui 辅助窗口模板绘制；按 Esc 关闭" }
    ]
  }
}"#;

struct KeyMapSpike {
    layout: AppLayout,
    key_map: Option<Rc<AuxiliaryWindowTemplate>>,
}

impl Application for KeyMapSpike {
    fn update(&mut self, ctx: &mut Context) {
        let events = self.layout.update(ctx);
        for event in ctx.events() {
            if matches!(
                event,
                AppEvent::Key {
                    vk: 0x1B,
                    pressed: true
                }
            ) {
                ctx.close();
            }
        }
        for event in events {
            if matches!(event, LayoutEvent::ButtonClicked { name } if name == "close") {
                ctx.close();
            }
        }
        if self.key_map.is_some() {
            return;
        }
        let shared: SharedPainter = Rc::new(RefCell::new(None));
        Painter::configure(&shared, &RenderSettings::default());
        let template = match AuxiliaryWindowTemplate::new(shared, false, Some(ctx.hwnd())) {
            Ok(template) => Rc::new(template),
            Err(error) => {
                eprintln!("创建 CloudUI 辅助窗口失败：{error}");
                return;
            }
        };
        template.attach();
        template.set_top_most(true);

        let source = sample_layout();
        let render_layout = to_render_layout(&source);
        let cell = key_map_cell_for_layout(&render_layout, 313.0);
        let (width, height) = key_map_size(&render_layout, cell);
        eprintln!(
            "键位映射参考：{} 行键盘 / {} 个零声母 / cell={cell:.1}pt / 内容 {width:.1}×{height:.1}pt",
            render_layout.rows.len(),
            render_layout.zero_initials.len()
        );
        template.set_key_map(render_layout.clone());

        let mut rect = RECT::default();
        unsafe {
            let _ = GetWindowRect(ctx.hwnd(), &mut rect);
        }
        template.show(rect, cloud_ui::LayoutMode::Vertical);
        self.key_map = Some(template);
    }

    fn view(&mut self, ctx: &Context) -> cloud_ui_render::Document {
        let theme = Theme::default();
        let (width, height) = ctx.size();
        let mut view = View::new(width, height);
        self.layout.build(
            &mut view,
            &theme,
            &serde_json::json!({}),
            ctx.is_maximized(),
        );
        view.build_with_shaper(ctx)
    }
}

fn sample_layout() -> KeyMapLayout {
    let (_, text) = SAMPLES
        .iter()
        .find(|(name, _)| *name == "shoudao")
        .expect("内置首道双拼样例");
    let path: PathBuf = std::env::temp_dir().join(format!(
        "cloudime-key-map-spike-example-{}.toml",
        std::process::id()
    ));
    std::fs::write(&path, text).expect("写样例方案");
    let scheme = load(&path).expect("读样例方案");
    let _ = std::fs::remove_file(&path);
    scheme.key_map_layout()
}

fn main() {
    let layout = AppLayout::parse(LAYOUT).expect("解析 spike 宿主布局");
    let options = layout.window();
    if let Err(error) = run_native(
        options,
        KeyMapSpike {
            layout,
            key_map: None,
        },
    ) {
        eprintln!("键位映射参考 spike 启动失败：{error}");
    }
}
