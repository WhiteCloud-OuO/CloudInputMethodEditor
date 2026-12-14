//! 键位映射参考迁移到 CloudUI 的只读 spike：
//! - 验证 `cloudime_platform::input_schemes::KeyMapLayout` → `cloud_ui_render::KeyMapLayout` 的字段适配；
//! - 验证适配后的版面能通过 `cloud-ui` 的 `Painter::render_key_map` 渲染，且尺寸与旧 `cloudime-ui` 一致。
#![cfg(windows)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use cloud_ui::RenderSettings as CloudRenderSettings;
use cloud_ui::painter::{Painter as CloudPainter, SharedPainter as CloudSharedPainter};
use cloud_ui_render::{
    KeyCap as RenderKeyCap, KeyMapLayout as RenderKeyMapLayout, key_map_cell_for_layout,
    key_map_pixel_size, key_map_size,
};
use cloudime_platform::input_schemes::{KeyCap, KeyMapLayout, SAMPLES, load};
use cloudime_ui::RenderSettings as LegacyRenderSettings;
use cloudime_ui::painter::{Painter as LegacyPainter, SharedPainter as LegacySharedPainter};
use cloudime_windows_server::ui::key_map::to_render_layout;

fn sample_scheme_layout(id: &str) -> KeyMapLayout {
    let (_, text) = SAMPLES
        .iter()
        .find(|(name, _)| *name == id)
        .unwrap_or_else(|| panic!("没有样例方案 {id}"));
    let path: PathBuf = std::env::temp_dir().join(format!(
        "cloudime-key-map-spike-{id}-{}.toml",
        std::process::id()
    ));
    std::fs::write(&path, text).expect("写样例方案");
    let scheme = load(&path).expect("读样例方案");
    let _ = std::fs::remove_file(&path);
    scheme.key_map_layout()
}

fn assert_cap_eq(source: &KeyCap, render: &RenderKeyCap) {
    assert_eq!(render.key, source.key);
    assert_eq!(render.initial, source.initial);
    assert_eq!(render.mapping, source.mapping);
    assert_eq!(render.shifted, source.shifted);
}

#[test]
fn platform_layout_converts_every_field_to_renderer_layout() {
    let source = sample_scheme_layout("shoudao");
    assert!(!source.rows.is_empty(), "样例方案应当有键盘行");
    assert!(!source.zero_initials.is_empty(), "样例方案应当有零声母表");

    let render = to_render_layout(&source);
    assert_eq!(render.rows.len(), source.rows.len());
    for (source_row, render_row) in source.rows.iter().zip(&render.rows) {
        assert_eq!(render_row.len(), source_row.len());
        for (source_cap, render_cap) in source_row.iter().zip(render_row) {
            assert_cap_eq(source_cap, render_cap);
        }
    }
    assert_eq!(render.zero_initials.len(), source.zero_initials.len());
    for (source_cap, render_cap) in source.zero_initials.iter().zip(&render.zero_initials) {
        assert_cap_eq(source_cap, render_cap);
    }

    let rich = KeyMapLayout {
        rows: vec![vec![KeyCap {
            key: "Q".to_owned(),
            initial: "zh".to_owned(),
            mapping: "a\nai".to_owned(),
            shifted: "!".to_owned(),
        }]],
        zero_initials: vec![KeyCap {
            key: "AA".to_owned(),
            initial: String::new(),
            mapping: "a".to_owned(),
            shifted: "~".to_owned(),
        }],
        footer: Some("日语假名".to_owned()),
        symbol: true,
        fallback_family: Some("Yu Gothic".to_owned()),
        fallback_first: true,
        roots: true,
        roots_pua: true,
    };
    let converted = to_render_layout(&rich);
    assert_eq!(converted.rows.len(), 1);
    assert_cap_eq(&rich.rows[0][0], &converted.rows[0][0]);
    assert_cap_eq(&rich.zero_initials[0], &converted.zero_initials[0]);
    assert_eq!(converted.footer.as_deref(), Some("日语假名"));
    assert!(converted.symbol);
    assert_eq!(converted.fallback_family.as_deref(), Some("Yu Gothic"));
    assert!(converted.fallback_first);
    assert!(converted.roots);
    assert!(converted.roots_pua);
}

fn cloud_painter() -> CloudSharedPainter {
    let shared: CloudSharedPainter = Rc::new(RefCell::new(None));
    CloudPainter::configure(&shared, &CloudRenderSettings::default());
    shared
}

fn legacy_painter() -> LegacySharedPainter {
    let shared: LegacySharedPainter = Rc::new(RefCell::new(None));
    LegacyPainter::configure(&shared, &LegacyRenderSettings::default());
    shared
}

#[test]
fn adapted_layout_renders_through_cloud_ui_and_matches_legacy_size() {
    let source = sample_scheme_layout("shoudao");
    let render_layout: RenderKeyMapLayout = to_render_layout(&source);
    let cell = key_map_cell_for_layout(&render_layout, 313.0);
    let points = key_map_size(&render_layout, cell);
    assert!(points.0 > 0.0 && points.1 > 0.0, "{points:?}");

    let cloud = cloud_painter();
    let mut cloud_guard = cloud.borrow_mut();
    let cloud_painter = cloud_guard.as_mut().expect("CloudUI 渲染器");
    let rendered = cloud_painter
        .render_key_map(&render_layout, cell, 96)
        .expect("CloudUI 渲染键位映射");
    let pixels = key_map_pixel_size(&render_layout, cell, 1.0);
    assert_eq!(rendered.content_width, pixels.0.ceil() as u32);
    assert_eq!(rendered.content_height, pixels.1.ceil() as u32);

    let legacy = legacy_painter();
    let mut legacy_guard = legacy.borrow_mut();
    let legacy_painter = legacy_guard.as_mut().expect("旧渲染器");
    let legacy_rendered = legacy_painter
        .render_key_map(&render_layout, cell, 96)
        .expect("旧路径渲染键位映射");
    assert_eq!(
        (
            legacy_rendered.content_width,
            legacy_rendered.content_height
        ),
        (rendered.content_width, rendered.content_height),
        "新旧路径的键位映射内容尺寸应一致"
    );
}
