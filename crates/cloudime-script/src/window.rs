//! 脚本窗口：`cloudime.window.create` / `cloudime.window.create_auxiliary` 的请求与句柄。
//!
//! 脚本在**工人线程**上跑，窗口在 **UI 线程**上：两边不能互相调用，所以这里只把脚本要的东西
//! 读成一份**普通数据**（[`Request`]），由 Server 在派发结束后取走、经命令通道交给 UI 线程执行
//! （与 `cloudime.candidate.set_*` / `cloudime.apply_theme` 同一个路子）。
//!
//! 内容是一份声明式的元素表（[`Document`]，坐标一律是**点**）：脚本不直接画，UI 线程拿着它经
//! `Renderer::render_document` 一次出图 —— 这样脚本再怎么写也卡不住 UI 线程，反过来也一样。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use cloud_ui_render::{
    ButtonColors, ButtonShadow, ButtonShape, ButtonState, ButtonText, Color, DefaultButton,
    Document, Element, FlatSvgButton, FontSlot, HitRect, HitShape, InstanceInfo, Label, LabelRun,
    ListBox, ListBoxAlign, ListBoxHit, ListBoxRow, ListBoxWindow, Panel, PathCommand, Pixmap,
    Region, ScrollAxis, ScrollBar, SelfDrawingPanel, StaticImage, StaticShape, StaticTextContent,
    SvgAlign, TextBlock, TextBox, TextBoxScroll, TextEdit, TextListStyle, WindowGlyph,
    build_text_list, flip_image, gray_image, load_image, mask_image, rotate_image, scale_image,
    svg_size, visible_items,
};

use crate::mlua;

/// 窗口编号：脚本那一侧只当句柄的一部分，UI 线程按它认窗口。
pub type WindowId = u32;

#[derive(Clone, Copy, Default)]
struct CachedListBoxState {
    selected: Option<i32>,
    scroll: usize,
}

/// 一个 `text_list` 的脚本侧副本：增删改项目后据此重算行。
#[derive(Clone)]
struct CachedTextList {
    items: Vec<String>,
    query: String,
    sort: bool,
    style: TextListStyle,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    auto_height: bool,
    /// 选中项的原下标（0 起）。
    selected: Option<usize>,
    /// 水平滚动偏移（点）。
    h_scroll: f32,
    /// 量字宽用（截断 / 水平滚动条判断）；没有量尺时退回估算。
    measure: Option<crate::runtime::LayoutMeasureHook>,
}

type ListScrollHandler = Rc<dyn Fn(&mlua::Lua, &str, usize) -> mlua::Result<()>>;

/// 一个子页面实例的脚本上下文。
struct SubpageInstance {
    script: String,
    ctx: mlua::Table,
}

thread_local! {
    /// UI 线程派回来的列表盒状态镜像；查询接口读它，避免为读一个整数再走一次同步回环。
    static LIST_BOX_STATES: RefCell<HashMap<(WindowId, String), CachedListBoxState>> =
        RefCell::new(HashMap::new());

    /// 窗口句柄的 Lua 侧副本：子页面脚本的 `ctx.window` 用它。
    static WINDOW_HANDLES: RefCell<HashMap<WindowId, mlua::Table>> =
        RefCell::new(HashMap::new());

    /// 同一窗口里按脚本绝对路径缓存已加载的子页面模块。
    static SUBPAGE_SCRIPTS: RefCell<HashMap<(WindowId, String), mlua::Table>> =
        RefCell::new(HashMap::new());

    /// 已创建的子页面实例（实例路径 → 脚本 / 上下文）。
    static SUBPAGE_INSTANCES: RefCell<HashMap<(WindowId, String), SubpageInstance>> =
        RefCell::new(HashMap::new());

    static LIST_SCROLL_HANDLERS: RefCell<HashMap<WindowId, ListScrollHandler>> =
        RefCell::new(HashMap::new());

    /// 上一次已经请求过的首个可见行；动画每帧都会上报，窗口没跨行时不必重建。
    static LIST_SCROLL_LAST: RefCell<HashMap<(WindowId, String), usize>> =
        RefCell::new(HashMap::new());

    /// 关闭窗口时即使 Lua 还持有句柄，也要把页面树状态放掉。
    static WINDOW_PAGES: RefCell<HashMap<WindowId, Rc<RefCell<Option<crate::page_layout::PageLayout>>>>> =
        RefCell::new(HashMap::new());

    /// 刚解析完的 `text_list`（解析时先攒在这里，`cache_document_text_lists` 再按窗口收走）。
    static PARSED_TEXT_LISTS: RefCell<Vec<(String, CachedTextList)>> =
        const { RefCell::new(Vec::new()) };

    /// 脚本侧的 `text_list` 数据副本：`(窗口编号, 控件名) → 项目 / 查询 / 样式 / 几何`。
    static TEXT_LISTS: RefCell<HashMap<(WindowId, String), CachedTextList>> =
        RefCell::new(HashMap::new());
}

pub(crate) fn register_window_page(
    id: WindowId,
    page: Rc<RefCell<Option<crate::page_layout::PageLayout>>>,
) {
    WINDOW_PAGES.with(|pages| {
        pages.borrow_mut().insert(id, page);
    });
}

pub(crate) fn register_list_scroll(id: WindowId, handler: ListScrollHandler) {
    LIST_SCROLL_HANDLERS.with(|handlers| {
        handlers.borrow_mut().insert(id, handler);
    });
}

pub(crate) fn register_window_handle(id: WindowId, handle: mlua::Table) {
    WINDOW_HANDLES.with(|handles| {
        handles.borrow_mut().insert(id, handle);
    });
}

pub(crate) fn forget_window(id: WindowId) {
    WINDOW_HANDLES.with(|handles| {
        handles.borrow_mut().remove(&id);
    });
    SUBPAGE_SCRIPTS.with(|scripts| {
        scripts.borrow_mut().retain(|(window, _), _| *window != id);
    });
    SUBPAGE_INSTANCES.with(|instances| {
        instances
            .borrow_mut()
            .retain(|(window, _), _| *window != id);
    });
    LIST_SCROLL_HANDLERS.with(|handlers| {
        handlers.borrow_mut().remove(&id);
    });
    LIST_SCROLL_LAST.with(|last| {
        last.borrow_mut().retain(|(window, _), _| *window != id);
    });
    LIST_BOX_STATES.with(|states| {
        states.borrow_mut().retain(|(window, _), _| *window != id);
    });
    TEXT_LISTS.with(|lists| {
        lists.borrow_mut().retain(|(window, _), _| *window != id);
    });
    if let Some(page) = WINDOW_PAGES.with(|pages| pages.borrow_mut().remove(&id)) {
        *page.borrow_mut() = None;
    }
}

fn load_subpage_script(lua: &mlua::Lua, id: WindowId, path: &str) -> mlua::Result<mlua::Table> {
    let key = (id, path.to_owned());
    if let Some(script) = SUBPAGE_SCRIPTS.with(|scripts| scripts.borrow().get(&key).cloned()) {
        return Ok(script);
    }
    let source = std::fs::read_to_string(path).map_err(|error| {
        mlua::Error::RuntimeError(format!("读取子页面脚本失败 {path}：{error}"))
    })?;
    let script = lua
        .load(&source)
        .set_name(path)
        .eval::<mlua::Table>()
        .map_err(|error| {
            mlua::Error::RuntimeError(format!("子页面脚本必须 return 一个表 {path}：{error}"))
        })?;
    SUBPAGE_SCRIPTS.with(|scripts| {
        scripts.borrow_mut().insert(key, script.clone());
    });
    Ok(script)
}

fn call_subpage_hook(script: &mlua::Table, ctx: &mlua::Table, name: &str) -> mlua::Result<()> {
    let Some(hook) = script.get::<Option<mlua::Function>>(name)? else {
        return Ok(());
    };
    hook.call::<mlua::Value>((ctx.clone(),))?;
    Ok(())
}

/// 内容/窗口变化后，为当前页树里的子页面实例建好脚本上下文并调用 `created`。
///
/// 同一窗口、同一实例只调用一次；列表虚拟化滚出窗口的实例调用 `destroyed` 后回收。
pub(crate) fn ensure_subpage_instances(
    lua: &mlua::Lua,
    id: WindowId,
    page: &crate::page_layout::PageLayout,
) -> mlua::Result<()> {
    let Some(handle) = WINDOW_HANDLES.with(|handles| handles.borrow().get(&id).cloned()) else {
        return Ok(());
    };
    let mut wanted = HashMap::new();
    for info in page.instances().values() {
        if info.script.is_none() {
            continue;
        }
        wanted.entry(info.instance.clone()).or_insert(info);
    }

    for (instance_path, info) in &wanted {
        let script_path = info.script.clone().unwrap_or_default();
        let existing = SUBPAGE_INSTANCES.with(|instances| {
            instances
                .borrow()
                .get(&(id, instance_path.clone()))
                .map(|state| state.script.clone())
        });
        if existing.as_deref() == Some(script_path.as_str()) {
            // 同一条实例只换了 item 数据：更新上下文里的 item，不重复 created。
            if let Some(item) = page.instance_item(instance_path)
                && let Ok(value) = crate::layout_file::to_lua(lua, item, Path::new("."))
            {
                SUBPAGE_INSTANCES.with(|instances| {
                    if let Some(state) = instances.borrow().get(&(id, instance_path.clone())) {
                        let _ = state.ctx.set("item", value.clone());
                    }
                });
            }
            continue;
        }
        if let Some(old) = SUBPAGE_INSTANCES
            .with(|instances| instances.borrow_mut().remove(&(id, instance_path.clone())))
            && let Ok(script) = load_subpage_script(lua, id, &old.script)
        {
            let _ = call_subpage_hook(&script, &old.ctx, "destroyed");
        }
        let Ok(script) = load_subpage_script(lua, id, &script_path) else {
            continue;
        };
        let ctx = lua.create_table()?;
        ctx.set("window", handle.clone())?;
        ctx.set("subpage", info.subpage.clone())?;
        ctx.set("instance", info.instance.clone())?;
        ctx.set("index", info.item_index)?;
        ctx.set("key", info.item_key.clone())?;
        ctx.set("script", script_path.clone())?;
        if let Some(item) = page.instance_item(instance_path)
            && let Ok(value) = crate::layout_file::to_lua(lua, item, Path::new("."))
        {
            ctx.set("item", value)?;
        }
        let path_instance = info.instance.clone();
        ctx.set(
            "path",
            lua.create_function(move |_, name: String| Ok(format!("{path_instance}.{name}")))?,
        )?;
        if let Err(error) = call_subpage_hook(&script, &ctx, "created") {
            tracing::warn!(%error, script = %script_path, "子页面脚本 created 失败");
        }
        SUBPAGE_INSTANCES.with(|instances| {
            instances.borrow_mut().insert(
                (id, instance_path.clone()),
                SubpageInstance {
                    script: script_path,
                    ctx,
                },
            );
        });
    }

    // 不在当前页树里的旧实例：滚出虚拟窗口 / 数据删除。
    let stale: Vec<(WindowId, String)> = SUBPAGE_INSTANCES.with(|instances| {
        instances
            .borrow()
            .keys()
            .filter(|(window, instance)| *window == id && !wanted.contains_key(instance))
            .cloned()
            .collect()
    });
    for key in stale {
        let old = SUBPAGE_INSTANCES.with(|instances| instances.borrow_mut().remove(&key));
        if let Some(old) = old
            && let Ok(script) = load_subpage_script(lua, id, &old.script)
        {
            let _ = call_subpage_hook(&script, &old.ctx, "destroyed");
        }
    }
    Ok(())
}

/// 把一个窗口事件派给所属子页面脚本；返回 `true` 表示脚本要求吞掉父窗口处理。
pub(crate) fn dispatch_subpage_event(lua: &mlua::Lua, payload: &mlua::Table) -> mlua::Result<bool> {
    let Ok(id) = payload.get::<WindowId>("id") else {
        return Ok(false);
    };
    let Ok(instance) = payload.get::<String>("instance") else {
        return Ok(false);
    };
    let state = SUBPAGE_INSTANCES.with(|instances| {
        instances
            .borrow()
            .get(&(id, instance))
            .map(|state| (state.script.clone(), state.ctx.clone()))
    });
    let Some((script_path, ctx)) = state else {
        return Ok(false);
    };
    let script = load_subpage_script(lua, id, &script_path)?;
    let Some(handler) = script.get::<Option<mlua::Function>>("event")? else {
        return Ok(false);
    };
    let result = handler.call::<mlua::Value>((ctx, payload.clone()))?;
    Ok(matches!(result, mlua::Value::Boolean(true)))
}

pub(crate) fn auto_list_scroll(
    lua: &mlua::Lua,
    id: WindowId,
    control: &str,
    first: usize,
) -> mlua::Result<bool> {
    // 列表窗口按固定块对齐，块内滚动只移动已有行，不改 RichEdit 宿主的行内容。
    // 每帧都按首行重建窗口会让文字宿主频繁换行/重建，滚动时肉眼看到闪烁和串行。
    const WINDOW_STRIDE: usize = 8;
    let window_first = first - first % WINDOW_STRIDE;
    let key = (id, control.to_owned());
    let changed = LIST_SCROLL_LAST.with(|last| {
        let mut last = last.borrow_mut();
        if last.get(&key).copied() == Some(window_first) {
            false
        } else {
            last.insert(key, window_first);
            true
        }
    });
    if !changed {
        return Ok(false);
    }
    let handler = LIST_SCROLL_HANDLERS.with(|handlers| handlers.borrow().get(&id).cloned());
    let Some(handler) = handler else {
        return Ok(false);
    };
    handler(lua, control, window_first)?;
    Ok(true)
}

pub(crate) fn cache_list_box_selected(id: WindowId, name: &str, index: i32) {
    LIST_BOX_STATES.with(|states| {
        states
            .borrow_mut()
            .entry((id, name.to_owned()))
            .or_default()
            .selected = Some(index);
    });
}

pub(crate) fn cached_list_box_selected(id: WindowId, name: &str) -> Option<i32> {
    LIST_BOX_STATES.with(|states| {
        states
            .borrow()
            .get(&(id, name.to_owned()))
            .and_then(|state| state.selected)
    })
}

pub(crate) fn cached_list_box_scroll(id: WindowId, name: &str) -> usize {
    LIST_BOX_STATES.with(|states| {
        states
            .borrow()
            .get(&(id, name.to_owned()))
            .map(|state| state.scroll)
            .unwrap_or(0)
    })
}

/// 从派给脚本的 `window` 事件里同步列表盒状态镜像。
pub(crate) fn observe_list_box_event(payload: &mlua::Table) {
    let Ok(id) = payload.get::<WindowId>("id") else {
        return;
    };
    let Ok(control) = payload.get::<String>("control") else {
        return;
    };
    let Ok(action) = payload.get::<String>("action") else {
        return;
    };
    if action == "selected_index_changed" {
        if let Ok(Some(index)) = payload.get::<Option<i32>>("index") {
            cache_list_box_selected(id, &control, index);
            mark_text_list_selected(id, &control, index);
        }
    } else if action == "scroll_changed"
        && let Ok(Some(value)) = payload.get::<Option<u64>>("value")
    {
        LIST_BOX_STATES.with(|states| {
            states
                .borrow_mut()
                .entry((id, control.clone()))
                .or_default()
                .scroll = value.min(usize::MAX as u64) as usize;
        });
    }
}

/// 选中项变了：`text_list` 的脚本副本也记下原下标（事件给的是显示行，按当前过滤 / 排序换算）。
fn mark_text_list_selected(id: WindowId, name: &str, display: i32) {
    TEXT_LISTS.with(|lists| {
        let mut lists = lists.borrow_mut();
        let Some(entry) = lists.get_mut(&(id, name.to_owned())) else {
            return;
        };
        let visible = visible_items(&entry.items, &entry.query, entry.sort);
        entry.selected = visible.get(display.max(0) as usize).copied();
    });
}

/// 脚本侧看到的编辑框文本缓存：`(窗口编号, 控件名) → 最近一次文本`。
/// UI 线程通过 `text_changed` 事件刷新，`get_text` 直接读它（不阻塞工人线程）。
pub(crate) type TextCache = Rc<RefCell<HashMap<(WindowId, String), String>>>;

/// 一个脚本窗口最多画几个元素（超了当场报错 —— 一份内容要在一帧里画完）。
const MAX_ELEMENTS: usize = 512;

thread_local! {
    /// 解析 v1 `set_content` / JSON 时临时借给自绘面板的精确量尺。
    static PARSE_MEASURE: RefCell<Option<crate::runtime::LayoutMeasureHook>> =
        const { RefCell::new(None) };
}

fn with_parse_measure<T>(
    measure: Option<&crate::runtime::LayoutMeasureHook>,
    body: impl FnOnce() -> T,
) -> T {
    let previous = PARSE_MEASURE.with(|slot| slot.replace(measure.cloned()));
    let result = body();
    PARSE_MEASURE.with(|slot| *slot.borrow_mut() = previous);
    result
}

/// 内容区尺寸上下限（点）：太小放不下一个元素，太大一块位图太重。
const MIN_SIZE: f32 = 8.0;
const MAX_SIZE: f32 = 2048.0;

/// 一段文字最多多少个字符。
const MAX_TEXT: usize = 4096;

/// 编辑框 / 面板未写边框宽度时的缺省值（点；100% 缩放下等于 1 像素）。
const DEFAULT_BORDER_WIDTH: f32 = 1.0;

/// 线元素未写厚度时的缺省值（点；100% 缩放下等于 1 像素）。
const DEFAULT_LINE_WIDTH: f32 = 1.0;

/// 一份内容最多几个区域（点击 / 拖拽范围）。
const MAX_REGIONS: usize = 128;

/// 一个区域最多合并 / 剪除几个形状。
const MAX_REGION_PARTS: usize = 32;

/// 一个标签最多几段不同颜色。
const MAX_LABEL_RUNS: usize = 64;

/// 一个区域 / 动态控件最多声明几个事件处理器。
const MAX_EVENT_HANDLERS: usize = 32;

/// 面板最多套几层（防止脚本写出无限嵌套）。
const MAX_PANEL_DEPTH: usize = 8;

/// 图像解码后的像素数上限（约 4096 × 4096）：脚本给的图不该把整块内存吃掉。
const MAX_IMAGE_PIXELS: u32 = 16 * 1024 * 1024;

/// 从文件读 SVG 时的大小上限（字节）：SVG 是文本，2 MB 已经够复杂图标用了。
const MAX_SVG_BYTES: u64 = 2 * 1024 * 1024;

/// 图像缓存最多留几张（按最近使用排序，超了丢最久没用的）。
const MAX_CACHED_IMAGES: usize = 8;

/// 图像缓存里所有位图加起来最多多少像素（约 32M，128MB 的 RGBA）。
const MAX_CACHED_PIXELS: u64 = 32 * 1024 * 1024;

/// 图像缓存：路径 → 解码好的位图（`Arc` 与内容共享，不复制像素）。
///
/// 每次 `set_content` 都会重新读元素表，但同一张图不需要重新解码：按**文件长度 + 修改时间**
/// 判断要不要重读，没变就直接复用。文件换了（用户改图）下次 `set_content` 就能看到新图。
#[derive(Default)]
pub(crate) struct ImageCache {
    /// 最近用过的排在前面（最简单的 LRU）。
    entries: Vec<CachedImage>,

    /// 这些位图加起来多少像素。
    pixels: u64,
}

/// 脚本拿在手里的图像句柄（`cloudime.image.load`）：内部是可变的 `Arc<Pixmap>`，
/// 与元素共享位图；Lua 丢掉句柄后，已经放进内容里的图仍然活着。
#[derive(Clone)]
pub(crate) struct ImageHandle {
    image: Rc<RefCell<Arc<Pixmap>>>,
}

impl ImageHandle {
    pub(crate) fn new(image: Arc<Pixmap>) -> Self {
        Self {
            image: Rc::new(RefCell::new(image)),
        }
    }

    pub(crate) fn snapshot(&self) -> Arc<Pixmap> {
        self.image.borrow().clone()
    }
}

impl mlua::UserData for ImageHandle {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("scale", |_, this, (a, b): (f32, Option<f32>)| {
            let current = this.snapshot();
            let (width, height) = match b {
                Some(height) => {
                    if !a.is_finite() || !height.is_finite() || a < 1.0 || height < 1.0 {
                        return Err(mlua::Error::RuntimeError(
                            "scale(width, height) 要两个正数".to_owned(),
                        ));
                    }
                    (a.round() as u32, height.round() as u32)
                }
                None => {
                    if !a.is_finite() || a <= 0.0 {
                        return Err(mlua::Error::RuntimeError(
                            "scale(factor) 要给正数".to_owned(),
                        ));
                    }
                    (
                        (current.width() as f32 * a).round().max(1.0) as u32,
                        (current.height() as f32 * a).round().max(1.0) as u32,
                    )
                }
            };
            let next = scale_image(&current, width, height)
                .map_err(|error| mlua::Error::RuntimeError(format!("缩放图像失败：{error}")))?;
            *this.image.borrow_mut() = Arc::new(next);
            Ok(())
        });
        methods.add_method("rotate", |_, this, degrees: u16| {
            let next = rotate_image(&this.snapshot(), degrees)
                .map_err(|error| mlua::Error::RuntimeError(format!("旋转图像失败：{error}")))?;
            *this.image.borrow_mut() = Arc::new(next);
            Ok(())
        });
        methods.add_method("flip", |_, this, direction: String| {
            let horizontal = match direction.to_ascii_lowercase().as_str() {
                "horizontal" | "h" => true,
                "vertical" | "v" => false,
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "flip 只支持 horizontal / vertical，给的是 {other}"
                    )));
                }
            };
            let next = flip_image(&this.snapshot(), horizontal);
            *this.image.borrow_mut() = Arc::new(next);
            Ok(())
        });
        methods.add_method("to_gray", |_, this, ()| {
            let next = gray_image(&this.snapshot());
            *this.image.borrow_mut() = Arc::new(next);
            Ok(())
        });
        methods.add_method("use_path_mask", |_, this, path: mlua::Table| {
            let commands = if path.get::<Option<mlua::Table>>("commands")?.is_some() {
                parse_path(&path)?
            } else {
                parse_path_commands(&path)?
            };
            let next = mask_image(&this.snapshot(), &commands)
                .map_err(|error| mlua::Error::RuntimeError(format!("路径蒙版失败：{error}")))?;
            *this.image.borrow_mut() = Arc::new(next);
            Ok(())
        });
    }
}

struct CachedImage {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
    image: Arc<Pixmap>,
}

impl ImageCache {
    /// 读一张图（缓存命中就不解码）。路径按 Server 的工作目录（安装目录）解析。
    pub(crate) fn load(&mut self, path: &Path) -> mlua::Result<Arc<Pixmap>> {
        let metadata = std::fs::metadata(path).map_err(|error| {
            mlua::Error::RuntimeError(format!("读不了图像 {}：{error}", path.display()))
        })?;
        let len = metadata.len();
        let modified = metadata.modified().ok();
        if let Some(index) = self.entries.iter().position(|entry| entry.path == path) {
            let same = self.entries[index].len == len && self.entries[index].modified == modified;
            if same {
                let entry = self.entries.remove(index);
                let image = entry.image.clone();
                self.entries.insert(0, entry);
                return Ok(image);
            }
            let stale = self.entries.remove(index);
            self.pixels -= cached_pixels(&stale.image);
        }
        let image = load_image(path).map_err(|error| {
            mlua::Error::RuntimeError(format!("读不了图像 {}：{error}", path.display()))
        })?;
        let pixels = u64::from(image.width()) * u64::from(image.height());
        if pixels > u64::from(MAX_IMAGE_PIXELS) {
            return Err(mlua::Error::RuntimeError(format!(
                "图像 {} 太大（{} × {}，上限 4096 × 4096）",
                path.display(),
                image.width(),
                image.height()
            )));
        }
        let image = Arc::new(image);
        self.entries.insert(
            0,
            CachedImage {
                path: path.to_path_buf(),
                len,
                modified,
                image: image.clone(),
            },
        );
        self.pixels += pixels;
        while self.entries.len() > MAX_CACHED_IMAGES || self.pixels > MAX_CACHED_PIXELS {
            let Some(old) = self.entries.pop() else {
                break;
            };
            self.pixels -= cached_pixels(&old.image);
        }
        Ok(image)
    }
}

fn cached_pixels(image: &Pixmap) -> u64 {
    u64::from(image.width()) * u64::from(image.height())
}

/// AppLayout 窗口的布局来源：布局文件路径 + `{{...}}` 数据绑定。
///
/// 布局由 CloudUI 宿主线程解析（`AppLayout::load`），脚本侧只读 `window.size` 这一项，
/// 用来让 `win.width` / `win.height` 与布局文件一致。
#[derive(Debug, Clone)]
pub struct LayoutSpec {
    /// 布局文件（AppLayout JSON）。
    pub path: PathBuf,

    /// 这一帧的 `{{...}}` 数据。
    pub data: serde_json::Value,
}

/// 独立窗口的创建参数（尺寸是**点**）。
#[derive(Debug, Clone)]
pub struct WindowSpec {
    /// 日志与 `window` 事件里的名字。
    pub name: String,

    /// 内容区宽（点）。
    pub width: f32,

    /// 内容区高（点）。
    pub height: f32,

    /// 接不接鼠标（`false` = 鼠标穿透，纯展示）。
    pub interactive: bool,

    /// 要不要阴影（与候选窗同源的那一层）。
    pub shadow: bool,

    /// 要不要输入法画的面板底色 / 圆角。`false` = 内容区透明，由脚本自己画背景
    ///（窗口外观完全归脚本；阴影仍按 `shadow` 决定）。
    pub background: bool,
}

/// 辅助窗口（宿主名下的资产）的创建参数。
#[derive(Debug, Clone)]
pub struct AuxiliarySpec {
    /// 日志与事件里的名字。
    pub name: String,

    /// 宿主（必须是脚本建过的独立窗口）。
    pub owner: WindowId,

    /// 内容区宽（点）；`None` = 跟内容走 / 模板默认。
    pub width: Option<f32>,

    /// 内容区高（点）；`None` = 跟内容走 / 模板默认。
    pub height: Option<f32>,

    /// 与宿主之间的间隙（点）；`None` = 模板默认。
    pub gap: Option<f32>,

    /// 接不接鼠标（`true` 才在创建时声明 `able_to_get_focus`）。
    pub interactive: bool,

    /// 要不要阴影。
    pub shadow: bool,
}

/// 内核对话框（`cloudime.window.create_dialog`）的创建参数。
///
/// 正文布局由 Cloud UI 内部生成，脚本只给宿主与蒙版要求。
#[derive(Debug, Clone)]
pub struct DialogSpec {
    /// 日志与事件里的名字。
    pub name: String,

    /// 宿主（必须是脚本建过的独立窗口）。
    pub owner: WindowId,

    /// 是否要求宿主开蒙版；对话框销毁时恢复宿主原来的蒙版。
    pub mask: bool,
}

/// 对话框实例的外观属性（脚本侧 DTO）。
///
/// 与 `cloud-ui` 的 `dialog::DialogStyle` 一一对应；两边都依赖 `cloudime-render`，
/// 转换只发生在 UI 侧。
#[derive(Debug, Clone, Default)]
pub struct DialogStyle {
    /// 正文 / 标题 / 按钮用的字体槽。
    pub font: FontSlot,
    /// 正文与按钮字号；`None` = 主题缺省。
    pub text_size: Option<f32>,
    /// 标题字号；`None` = 标题栏缺省。
    pub title_size: Option<f32>,
    /// 面板底色；`None` = 主题背景色。
    pub background: Option<Color>,
    /// 标题文字颜色；`None` = 主题次要文字色。
    pub title_color: Option<Color>,
    /// 正文文字颜色；`None` = 主题正文色。
    pub text_color: Option<Color>,
    /// 按钮底色；`None` = 主题强调色。
    pub button_background: Option<Color>,
    /// 按钮文字颜色；`None` = 主题强调文字色。
    pub button_text_color: Option<Color>,
}

/// 脚本同步消息对话框请求（`cloudime.window.message_dialog`）。
#[derive(Debug, Clone)]
pub struct MessageDialogRequest {
    /// 宿主脚本独立窗口。
    pub owner: WindowId,
    pub title: String,
    pub text: String,
    pub icon: String,
    pub buttons: Vec<String>,
    /// 实例上设过的外观属性。
    pub style: DialogStyle,
}

/// 脚本文本输入对话框请求（`cloudime.window.text_input_dialog`）。
#[derive(Debug, Clone)]
pub struct TextInputDialogRequest {
    /// 宿主脚本独立窗口。
    pub owner: WindowId,
    pub title: String,
    pub text: String,
    /// `true` 用多行 `text_box`，否则单行 `text_edit`。
    pub allow_multiline: bool,
    /// 打开时编辑框里的文本；取消时也返回它。
    pub default_text: String,
    /// 实例上设过的外观属性。
    pub style: DialogStyle,
}

/// 脚本对窗口的一次操作：工人线程产出，UI 线程按顺序执行。
#[derive(Debug, Clone)]
pub enum Request {
    /// 建一块独立窗口（内容随后用 [`Request::SetContent`] 送）。
    Create(WindowId, WindowSpec),

    /// 建一件辅助窗口（宿主名下的一件资产）。
    CreateAuxiliary(WindowId, AuxiliarySpec),

    /// 建一件内置对话框（宿主名下的一件资产，创建即强制模态）。
    CreateDialog(WindowId, DialogSpec),

    /// 换一整份内容（尺寸可以跟着变）。
    SetContent(WindowId, Document),

    /// 换 AppLayout 布局（路径 + 数据）；布局在 CloudUI 宿主线程上读。
    LoadLayout(WindowId, LayoutSpec),

    /// 只换 AppLayout 数据；布局文件不重读。
    SetData(WindowId, serde_json::Value),

    /// 设置 AppLayout `scrollable_page` 的垂直偏移（按控件名）。
    SetScroll {
        id: WindowId,
        name: String,
        offset: f32,
    },

    /// 运行时替换 AppLayout `list_box` 的行（只保留标题）。
    SetListItems {
        id: WindowId,
        name: String,
        items: Vec<String>,
    },

    /// 列表盒虚拟化：只替换一个 `list_box` 的可见行窗口。
    SetListWindow {
        id: WindowId,
        name: String,
        window: ListBoxWindow,
    },

    /// 显示；`position` 是内容区左上角的屏幕坐标（点），`None` = 上次的位置 / 光标旁。
    Show(WindowId, Option<(f32, f32)>),

    /// 收起。
    Hide(WindowId),

    /// 销毁（独立窗口连名下资产一起放掉）。
    Close(WindowId),

    /// 把逻辑焦点指定给这件辅助窗口 / 交还给宿主；独立窗口则是拿 / 放键盘焦点。
    Focus(WindowId, bool),

    /// 设置 / 取消辅助窗口的**模态**；同一宿主同时只允许一件模态辅助窗口。
    SetModal(WindowId, bool),

    /// 把键盘焦点交给某个 `text_edit` / `text_box` 宿主。
    FocusText { id: WindowId, name: String },

    /// 动态改一个**已有区域**的命中范围：`combine` = 合并进来（并集），否则剪除（差集）。
    /// 只影响鼠标命中，不重画（区域不参与绘制）。
    EditRegion {
        id: WindowId,
        name: String,
        shape: HitShape,
        combine: bool,
    },

    /// 设置某个 `text_edit` 的文本（按控件名找）。
    SetText {
        id: WindowId,
        name: String,
        text: String,
    },

    /// 更新静态 `label` / `text_block` 的显示内容（不参与交互）。
    UpdateContent {
        id: WindowId,
        name: String,
        content: StaticTextContent,
    },

    /// 整块替换一个 `text_list`（增删改项目后脚本侧已按新项目重算好行）。
    SetTextList {
        id: WindowId,
        name: String,
        list: ListBox,
    },

    /// 改一个 `flat_svg_button` 的背景色（三个状态一起改，SVG 染色不动）。
    SetButtonBackground {
        id: WindowId,
        name: String,
        color: Color,
    },

    /// 改一个 `text_edit` / `text_box` 的选区背景色。
    SetSelectionBackground {
        id: WindowId,
        name: String,
        color: Color,
    },

    /// 全选（`true`）或取消选择（`false`）。
    SelectAll {
        id: WindowId,
        name: String,
        select: bool,
    },

    /// 把文本里的 `find` 全部替换成 `text`。
    ReplaceText {
        id: WindowId,
        name: String,
        find: String,
        text: String,
    },

    /// 清空文本。
    ClearText { id: WindowId, name: String },

    /// 把 `list_box` 的指定行滚到可视区域。
    ListBoxScrollTo {
        id: WindowId,
        name: String,
        index: usize,
        /// 页面树已算好的目标偏移；旧调用没有时由 UI 估算。
        offset: Option<f32>,
    },

    /// 设置 `list_box` 的选中项；`-1` 表示取消选择。
    ListBoxSelect {
        id: WindowId,
        name: String,
        index: i32,
        offset: Option<f32>,
    },
}

/// 窗口句柄是「独立窗口」还是「辅助窗口」（同一套方法，落点不同）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Independent,
    Auxiliary,
    Dialog,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Independent => "window",
            Self::Auxiliary => "auxiliary",
            Self::Dialog => "dialog",
        }
    }
}

/// 给一个窗口句柄装上方法：`set_content` / `show` / `hide` / `close` / `focus` /
/// `combine_region` / `prune_region` / `region_contains` / `region_relation`。
///
/// 句柄是一张普通表（`kind` / `name` / `width` / `height` 只是给人看的），方法闭包里带着编号；
/// 脚本怎么改那张表都影响不到运行时 —— 与 `cloudime` 表是只读代理同一个规矩。
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle(
    lua: &mlua::Lua,
    kind: Kind,
    id: WindowId,
    name: &str,
    size: (Option<f32>, Option<f32>),
    requests: Rc<RefCell<Vec<Request>>>,
    images: Rc<RefCell<ImageCache>>,
    texts: TextCache,
    layout_measure: Option<crate::runtime::LayoutMeasureHook>,
    initial_page: Option<crate::page_layout::PageLayout>,
    initial_layout: Option<PathBuf>,
    initial_data: serde_json::Value,
    initial_app_layout: bool,
) -> mlua::Result<mlua::Table> {
    let handle = lua.create_table()?;
    handle.set("id", id)?;
    handle.set("kind", kind.as_str())?;
    handle.set("name", name)?;
    handle.set("width", size.0)?;
    handle.set("height", size.1)?;

    // 最近一次布局文件与数据上下文：`set_data` 只重跑布局，不再读文件。
    let layout_path = Rc::new(RefCell::new(initial_layout));
    let layout_app = Rc::new(std::cell::Cell::new(initial_app_layout));
    let layout_data = Rc::new(RefCell::new(initial_data));
    // v2 页面树保留在脚本侧，节点 API 改完直接重排；v1 没有这层状态。
    let layout_page = Rc::new(RefCell::new(initial_page));

    // 这份窗口的区域镜像：`set_content` / `combine_region` / `prune_region` 时同步更新，
    // `region_contains` / `region_relation` 就在工人线程上直接查它（不用等 UI 线程回话）。
    let regions: Rc<RefCell<Vec<Region>>> = Rc::new(RefCell::new(Vec::new()));

    let content_requests = requests.clone();
    let content_images = images.clone();
    let content_regions = regions.clone();
    let content_texts = texts.clone();
    let content_measure = layout_measure.clone();
    let content_app = layout_app.clone();
    handle.set(
        "set_content",
        lua.create_function(move |_, (this, content): (mlua::Table, mlua::Table)| {
            let document = with_parse_measure(content_measure.as_ref(), || {
                parse_document(
                    &content,
                    fallback_size(&this),
                    &mut content_images.borrow_mut(),
                )
            })?;
            cache_document_texts(&document, id, &content_texts);
            cache_document_text_lists(id);
            *content_regions.borrow_mut() = document.regions.clone();
            content_app.set(false);
            content_requests
                .borrow_mut()
                .push(Request::SetContent(id, document));
            Ok(())
        })?,
    )?;

    let get_texts = texts.clone();
    handle.set(
        "get_text",
        lua.create_function(move |_, (_this, name): (mlua::Table, String)| {
            Ok(get_texts.borrow().get(&(id, name)).cloned())
        })?,
    )?;

    let set_text_requests = requests.clone();
    let set_texts = texts.clone();
    handle.set(
        "set_text",
        lua.create_function(
            move |_, (_this, name, text): (mlua::Table, String, String)| {
                set_texts
                    .borrow_mut()
                    .insert((id, name.clone()), text.clone());
                set_text_requests
                    .borrow_mut()
                    .push(Request::SetText { id, name, text });
                Ok(())
            },
        )?,
    )?;

    let list_requests = requests.clone();
    handle.set(
        "set_list_items",
        lua.create_function(
            move |_, (_this, name, items): (mlua::Table, String, mlua::Table)| {
                list_requests.borrow_mut().push(Request::SetListItems {
                    id,
                    name,
                    items: sequence_items(&items)?,
                });
                Ok(())
            },
        )?,
    )?;

    let path_texts = texts.clone();
    let path_text_requests = requests.clone();
    let path_text_page = layout_page.clone();
    handle.set(
        "set_text_at",
        lua.create_function(
            move |_, (_this, path, text): (mlua::Table, String, String)| {
                let name = path_text_page
                    .borrow()
                    .as_ref()
                    .and_then(|page| page.control_name(&path))
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(format!(
                            "页面树里找不到可写文本的控件路径：{path}"
                        ))
                    })?;
                path_texts
                    .borrow_mut()
                    .insert((id, name.clone()), text.clone());
                path_text_requests
                    .borrow_mut()
                    .push(Request::SetText { id, name, text });
                Ok(())
            },
        )?,
    )?;

    let path_get_texts = texts.clone();
    let path_get_page = layout_page.clone();
    handle.set(
        "get_text_at",
        lua.create_function(move |_, (_this, path): (mlua::Table, String)| {
            let name = path_get_page
                .borrow()
                .as_ref()
                .and_then(|page| page.control_name(&path))
                .map(str::to_owned);
            Ok(name.and_then(|name| path_get_texts.borrow().get(&(id, name)).cloned()))
        })?,
    )?;

    let update_requests = requests.clone();
    handle.set(
        "update_content",
        lua.create_function(
            move |_, (_this, name, value): (mlua::Table, String, mlua::Value)| {
                let content = parse_static_content(value)?;
                update_requests
                    .borrow_mut()
                    .push(Request::UpdateContent { id, name, content });
                Ok(())
            },
        )?,
    )?;

    let path_update_requests = requests.clone();
    let path_update_page = layout_page.clone();
    handle.set(
        "update_content_at",
        lua.create_function(
            move |_, (_this, path, value): (mlua::Table, String, mlua::Value)| {
                let name = path_update_page
                    .borrow()
                    .as_ref()
                    .and_then(|page| page.control_name(&path))
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(format!(
                            "页面树里找不到可更新内容的控件路径：{path}"
                        ))
                    })?;
                let content = parse_static_content(value)?;
                path_update_requests
                    .borrow_mut()
                    .push(Request::UpdateContent { id, name, content });
                Ok(())
            },
        )?,
    )?;

    install_text_list_methods(lua, &handle, id, &requests)?;

    let button_requests = requests.clone();
    handle.set(
        "set_button_background",
        lua.create_function(
            move |_, (_this, name, color): (mlua::Table, String, String)| {
                let color = parse_hex_color(&color).ok_or_else(|| {
                    mlua::Error::RuntimeError(format!(
                        "set_button_background 的颜色写法不认识：{color}（要 \"#RRGGBB\" 或 \"#AARRGGBB\"）"
                    ))
                })?;
                button_requests
                    .borrow_mut()
                    .push(Request::SetButtonBackground { id, name, color });
                Ok(())
            },
        )?,
    )?;

    let selection_requests = requests.clone();
    handle.set(
        "set_selection_background",
        lua.create_function(
            move |_, (_this, name, color): (mlua::Table, String, String)| {
                let color = parse_hex_color(&color).ok_or_else(|| {
                    mlua::Error::RuntimeError(format!(
                        "set_selection_background 的颜色写法不认识：{color}（要 \"#RRGGBB\" 或 \"#AARRGGBB\"）"
                    ))
                })?;
                selection_requests
                    .borrow_mut()
                    .push(Request::SetSelectionBackground { id, name, color });
                Ok(())
            },
        )?,
    )?;

    let select_requests = requests.clone();
    handle.set(
        "select_all",
        lua.create_function(
            move |_, (_this, name, select): (mlua::Table, String, Option<bool>)| {
                select_requests.borrow_mut().push(Request::SelectAll {
                    id,
                    name,
                    select: select.unwrap_or(true),
                });
                Ok(())
            },
        )?,
    )?;

    let replace_requests = requests.clone();
    let replace_texts = texts.clone();
    handle.set(
        "replace",
        lua.create_function(
            move |_, (_this, name, find, text): (mlua::Table, String, String, String)| {
                if find.is_empty() {
                    return Ok(());
                }
                let current = replace_texts
                    .borrow()
                    .get(&(id, name.clone()))
                    .cloned()
                    .unwrap_or_default();
                replace_texts
                    .borrow_mut()
                    .insert((id, name.clone()), current.replace(&find, &text));
                replace_requests.borrow_mut().push(Request::ReplaceText {
                    id,
                    name,
                    find,
                    text,
                });
                Ok(())
            },
        )?,
    )?;

    let clear_requests = requests.clone();
    let clear_texts = texts.clone();
    handle.set(
        "clear",
        lua.create_function(move |_, (_this, name): (mlua::Table, String)| {
            // `text_list` 与文本编辑共用这个名字：按控件名先认列表。
            if clear_text_list(id, &name, &clear_requests) {
                return Ok(());
            }
            clear_texts
                .borrow_mut()
                .insert((id, name.clone()), String::new());
            clear_requests
                .borrow_mut()
                .push(Request::ClearText { id, name });
            Ok(())
        })?,
    )?;

    let show_requests = requests.clone();
    handle.set(
        "show",
        lua.create_function(
            move |_, (_this, position): (mlua::Table, Option<mlua::Table>)| {
                let position = position.as_ref().map(parse_position).transpose()?;
                show_requests.borrow_mut().push(Request::Show(id, position));
                Ok(())
            },
        )?,
    )?;

    let layout_requests = requests.clone();
    let layout_images = images.clone();
    let layout_regions = regions.clone();
    let layout_texts = texts.clone();
    let current_path = layout_path.clone();
    let current_data = layout_data.clone();
    let current_page = layout_page.clone();
    let current_app = layout_app.clone();
    let load_measure = layout_measure.clone();
    let data_measure = layout_measure;
    handle.set(
        "load_layout",
        lua.create_function(
            move |lua, (this, path, data): (mlua::Table, String, Option<mlua::Table>)| {
                let data = match data {
                    Some(data) => crate::page_layout::lua_to_json(mlua::Value::Table(data))?,
                    None => current_data.borrow().clone(),
                };
                match crate::layout_file::file_kind(Path::new(&path))? {
                    crate::layout_file::FileKind::App { size } => {
                        if let Some((width, height)) = size {
                            this.set("width", width)?;
                            this.set("height", height)?;
                        }
                        *current_path.borrow_mut() = Some(PathBuf::from(&path));
                        *current_data.borrow_mut() = data.clone();
                        *current_page.borrow_mut() = None;
                        current_app.set(true);
                        layout_requests.borrow_mut().push(Request::LoadLayout(
                            id,
                            LayoutSpec {
                                path: PathBuf::from(path),
                                data,
                            },
                        ));
                        return Ok(());
                    }
                    crate::layout_file::FileKind::Legacy => current_app.set(false),
                }
                let loaded = load_layout_document(
                    lua,
                    Path::new(&path),
                    fallback_size(&this),
                    &mut layout_images.borrow_mut(),
                    &data,
                    load_measure.as_ref(),
                )?;
                let document = loaded.document;
                cache_document_texts(&document, id, &layout_texts);
                cache_document_text_lists(id);
                this.set("width", document.width)?;
                this.set("height", document.height)?;
                *layout_regions.borrow_mut() = document.regions.clone();
                *current_path.borrow_mut() = Some(PathBuf::from(path));
                *current_data.borrow_mut() = data;
                *current_page.borrow_mut() = loaded.page;
                let script_page = current_page.borrow().clone();
                if let Some(page) = script_page.as_ref()
                    && let Err(error) = ensure_subpage_instances(lua, id, page)
                {
                    tracing::warn!(%error, "子页面脚本初始化失败");
                }
                layout_requests
                    .borrow_mut()
                    .push(Request::SetContent(id, document));
                Ok(())
            },
        )?,
    )?;

    let data_requests = requests.clone();
    let data_images = images.clone();
    let data_regions = regions.clone();
    let data_texts = texts.clone();
    let data_path = layout_path.clone();
    let data_state = layout_data.clone();
    let data_page = layout_page.clone();
    let data_app = layout_app.clone();
    handle.set(
        "set_data",
        lua.create_function(move |lua, (this, data): (mlua::Table, mlua::Table)| {
            let data = crate::page_layout::lua_to_json(mlua::Value::Table(data))?;
            if *data_state.borrow() == data {
                return Ok(());
            }
            *data_state.borrow_mut() = data.clone();
            let Some(path) = data_path.borrow().clone() else {
                return Ok(());
            };
            if data_app.get() {
                data_requests.borrow_mut().push(Request::SetData(id, data));
                return Ok(());
            }
            let rebuilt = {
                let page = data_page.borrow();
                page.as_ref()
                    .map(|page| page.with_data(&data))
                    .transpose()?
            };
            let loaded = match rebuilt {
                Some(page) => {
                    let layout = page.render(lua)?;
                    let document = layout_document(
                        layout,
                        fallback_size(&this),
                        &mut data_images.borrow_mut(),
                    )?;
                    LoadedLayout {
                        document,
                        page: Some(page),
                    }
                }
                None => load_layout_document(
                    lua,
                    &path,
                    fallback_size(&this),
                    &mut data_images.borrow_mut(),
                    &data,
                    data_measure.as_ref(),
                )?,
            };
            let document = loaded.document;
            cache_document_texts(&document, id, &data_texts);
            cache_document_text_lists(id);
            this.set("width", document.width)?;
            this.set("height", document.height)?;
            *data_regions.borrow_mut() = document.regions.clone();
            *data_page.borrow_mut() = loaded.page;
            let script_page = data_page.borrow().clone();
            if let Some(page) = script_page.as_ref()
                && let Err(error) = ensure_subpage_instances(lua, id, page)
            {
                tracing::warn!(%error, "子页面脚本更新失败");
            }
            data_requests
                .borrow_mut()
                .push(Request::SetContent(id, document));
            Ok(())
        })?,
    )?;

    let visible_requests = requests.clone();
    let visible_images = images.clone();
    let visible_regions = regions.clone();
    let visible_texts = texts.clone();
    let visible_page = layout_page.clone();
    let visible_app = layout_app.clone();
    handle.set(
        "set_visible",
        lua.create_function(
            move |lua, (this, path, visible): (mlua::Table, String, bool)| {
                if visible_app.get() {
                    return Err(mlua::Error::RuntimeError(
                        "AppLayout 窗口用数据绑定显隐：在节点上写 visible = \"{{路径}}\"，再用 set_data 改值。"
                            .to_owned(),
                    ));
                }
                let Some(mut page) = visible_page.borrow_mut().take() else {
                    return Err(mlua::Error::RuntimeError(
                        "set_visible 只支持 v2 页面树布局".to_owned(),
                    ));
                };
                if !page.set_visible(&path, visible) {
                    *visible_page.borrow_mut() = Some(page);
                    return Err(mlua::Error::RuntimeError(format!(
                        "页面树里找不到节点路径：{path}"
                    )));
                }
                let result = page.render(lua).and_then(|layout| {
                    layout_document(
                        layout,
                        fallback_size(&this),
                        &mut visible_images.borrow_mut(),
                    )
                });
                let document = match result {
                    Ok(document) => document,
                    Err(error) => {
                        *visible_page.borrow_mut() = Some(page);
                        return Err(error);
                    }
                };
                cache_document_texts(&document, id, &visible_texts);
                cache_document_text_lists(id);
                this.set("width", document.width)?;
                this.set("height", document.height)?;
                *visible_regions.borrow_mut() = document.regions.clone();
                *visible_page.borrow_mut() = Some(page);
                visible_requests
                    .borrow_mut()
                    .push(Request::SetContent(id, document));
                Ok(())
            },
        )?,
    )?;

    let scroll_requests = requests.clone();
    let scroll_images = images.clone();
    let scroll_regions = regions.clone();
    let scroll_texts = texts.clone();
    let scroll_page = layout_page.clone();
    let scroll_app = layout_app.clone();
    handle.set(
        "set_scroll",
        lua.create_function(
            move |lua, (this, path, offset): (mlua::Table, String, f32)| {
                if scroll_app.get() {
                    scroll_requests.borrow_mut().push(Request::SetScroll {
                        id,
                        name: path,
                        offset,
                    });
                    return Ok(());
                }
                let Some(page) = scroll_page.borrow_mut().take() else {
                    return Err(mlua::Error::RuntimeError(
                        "set_scroll 只支持 v2 页面树布局".to_owned(),
                    ));
                };
                let next = match page.with_scroll(&path, offset) {
                    Ok(next) => next,
                    Err(error) => {
                        *scroll_page.borrow_mut() = Some(page);
                        return Err(error);
                    }
                };
                let result = next.render(lua).and_then(|layout| {
                    layout_document(
                        layout,
                        fallback_size(&this),
                        &mut scroll_images.borrow_mut(),
                    )
                });
                let document = match result {
                    Ok(document) => document,
                    Err(error) => {
                        *scroll_page.borrow_mut() = Some(page);
                        return Err(error);
                    }
                };
                cache_document_texts(&document, id, &scroll_texts);
                cache_document_text_lists(id);
                this.set("width", document.width)?;
                this.set("height", document.height)?;
                *scroll_regions.borrow_mut() = document.regions.clone();
                let script_page = next.clone();
                *scroll_page.borrow_mut() = Some(next);
                if let Err(error) = ensure_subpage_instances(lua, id, &script_page) {
                    tracing::warn!(%error, "子页面脚本更新失败");
                }
                scroll_requests
                    .borrow_mut()
                    .push(Request::SetContent(id, document));
                Ok(())
            },
        )?,
    )?;

    let list_scroll_page = layout_page.clone();
    let list_scroll_requests = requests.clone();
    let list_scroll_images = images.clone();
    register_list_scroll(
        id,
        Rc::new(move |lua, control, first| {
            let Some(page) = list_scroll_page.borrow_mut().take() else {
                return Err(mlua::Error::RuntimeError(
                    "list_box 自动滚动只支持 v2 页面树布局".to_owned(),
                ));
            };
            let Some((path, offset)) = page.list_box_window(control, first) else {
                *list_scroll_page.borrow_mut() = Some(page);
                return Ok(());
            };
            let (next, table) = match page.render_list_window(lua, &path, offset) {
                Ok(result) => result,
                Err(error) => {
                    *list_scroll_page.borrow_mut() = Some(page);
                    return Err(error);
                }
            };
            let window = match parse_list_box_window(
                &table,
                &mut list_scroll_images.borrow_mut(),
                0,
                None,
            ) {
                Ok(window) => window,
                Err(error) => {
                    *list_scroll_page.borrow_mut() = Some(page);
                    return Err(error);
                }
            };
            let name = table
                .get::<Option<String>>("name")?
                .unwrap_or_else(|| control.to_owned());
            let script_page = next.clone();
            *list_scroll_page.borrow_mut() = Some(next);
            if let Err(error) = ensure_subpage_instances(lua, id, &script_page) {
                tracing::warn!(%error, "列表子页面脚本更新失败");
            }
            list_scroll_requests
                .borrow_mut()
                .push(Request::SetListWindow { id, name, window });
            Ok(())
        }),
    );

    handle.set(
        "get_selected_index",
        lua.create_function(move |_, (_this, name): (mlua::Table, String)| {
            if let Some(index) = text_list_selected(id, &name) {
                return Ok(Some(index));
            }
            Ok(cached_list_box_selected(id, &name))
        })?,
    )?;

    handle.set(
        "get_scroll_offset",
        lua.create_function(move |_, (_this, name): (mlua::Table, String)| {
            Ok(cached_list_box_scroll(id, &name))
        })?,
    )?;

    let list_box_count_page = layout_page.clone();
    handle.set(
        "get_item_count",
        lua.create_function(move |_, (_this, name): (mlua::Table, String)| {
            Ok(list_box_count_page
                .borrow()
                .as_ref()
                .and_then(|page| page.list_box_count(&name))
                .unwrap_or(0))
        })?,
    )?;

    let list_box_handle_page = layout_page.clone();
    let list_box_handle_requests = requests.clone();
    let list_box_handle_images = images.clone();
    let list_box_handle_texts = texts.clone();
    handle.set(
        "list_box",
        lua.create_function(move |lua, (_this, name): (mlua::Table, String)| {
            let handle = lua.create_table()?;

            let scroll_requests = list_box_handle_requests.clone();
            let scroll_page = list_box_handle_page.clone();
            let scroll_name = name.clone();
            handle.set(
                "scroll_to",
                lua.create_function(move |_, (_this, index): (mlua::Table, usize)| {
                    let offset = scroll_page
                        .borrow()
                        .as_ref()
                        .and_then(|page| page.list_box_scroll_to(&scroll_name, index));
                    scroll_requests.borrow_mut().push(Request::ListBoxScrollTo {
                        id,
                        name: scroll_name.clone(),
                        index,
                        offset,
                    });
                    Ok(())
                })?,
            )?;

            let select_requests = list_box_handle_requests.clone();
            let select_page = list_box_handle_page.clone();
            let select_name = name.clone();
            handle.set(
                "set_selected_index",
                lua.create_function(move |_, (_this, index): (mlua::Table, i32)| {
                    cache_list_box_selected(id, &select_name, index);
                    let offset = (index >= 0)
                        .then(|| {
                            select_page.borrow().as_ref().and_then(|page| {
                                page.list_box_scroll_to(&select_name, index as usize)
                            })
                        })
                        .flatten();
                    select_requests.borrow_mut().push(Request::ListBoxSelect {
                        id,
                        name: select_name.clone(),
                        index,
                        offset,
                    });
                    Ok(())
                })?,
            )?;

            let count_page = list_box_handle_page.clone();
            let count_name = name.clone();
            handle.set(
                "get_item_count",
                lua.create_function(move |_, _this: mlua::Table| {
                    Ok(count_page
                        .borrow()
                        .as_ref()
                        .and_then(|page| page.list_box_count(&count_name))
                        .unwrap_or(0))
                })?,
            )?;

            let item_page = list_box_handle_page.clone();
            let item_requests = list_box_handle_requests.clone();
            let item_images = list_box_handle_images.clone();
            let item_texts = list_box_handle_texts.clone();
            let item_name = name.clone();
            handle.set(
                "get_item",
                lua.create_function(move |lua, (_this, index): (mlua::Table, usize)| {
                    let count = item_page
                        .borrow()
                        .as_ref()
                        .and_then(|page| page.list_box_count(&item_name))
                        .unwrap_or(0);
                    if index >= count {
                        return Err(mlua::Error::RuntimeError(format!(
                            "list_box.get_item 索引 {index} 越界（共 {count} 项）"
                        )));
                    }
                    let key = item_page
                        .borrow()
                        .as_ref()
                        .and_then(|page| page.list_box_item_key(&item_name, index))
                        .flatten();
                    let mut guard = item_page.borrow_mut();
                    let Some(page) = guard.take() else {
                        return Err(mlua::Error::RuntimeError(
                            "list_box.get_item 只支持 v2 页面树布局".to_owned(),
                        ));
                    };
                    let instance = page
                        .list_box_item_path(&item_name, index)
                        .unwrap_or_else(|| format!("items[{index}]"));
                    if !page.pin_list_box_item(&item_name, index) {
                        *guard = Some(page);
                        return Err(mlua::Error::RuntimeError(
                            "list_box.get_item 找不到目标行".to_owned(),
                        ));
                    }
                    let offset = page.list_box_scroll(&item_name);
                    let (next, table) = match page.render_list_window(lua, &item_name, offset) {
                        Ok(result) => result,
                        Err(error) => {
                            *guard = Some(page);
                            return Err(error);
                        }
                    };
                    let window =
                        match parse_list_box_window(&table, &mut item_images.borrow_mut(), 0, None)
                        {
                            Ok(window) => window,
                            Err(error) => {
                                *guard = Some(page);
                                return Err(error);
                            }
                        };
                    {
                        let mut texts = item_texts.borrow_mut();
                        for row in &window.rows {
                            for element in &row.elements {
                                let (region, text) = match element {
                                    Element::TextEdit(edit) => (&edit.region_name, &edit.text),
                                    Element::TextBox(edit) => (&edit.region_name, &edit.text),
                                    _ => continue,
                                };
                                if !region.is_empty() {
                                    texts.insert((id, region.clone()), text.clone());
                                }
                            }
                        }
                    }
                    let name = table
                        .get::<Option<String>>("name")?
                        .unwrap_or_else(|| item_name.clone());
                    *guard = Some(next);
                    item_requests
                        .borrow_mut()
                        .push(Request::SetListWindow { id, name, window });
                    let item = lua.create_table()?;
                    item.set("index", index)?;
                    item.set("key", key)?;
                    item.set("subpage", "items")?;
                    item.set("instance", instance.clone())?;

                    let get_page = item_page.clone();
                    let get_texts = item_texts.clone();
                    let get_instance = instance.clone();
                    item.set(
                        "get_text",
                        lua.create_function(move |_, (_this, name): (mlua::Table, String)| {
                            let path = format!("{get_instance}.{name}");
                            let control = get_page
                                .borrow()
                                .as_ref()
                                .and_then(|page| page.control_name(&path).map(str::to_owned));
                            Ok(control.and_then(|control| {
                                get_texts.borrow().get(&(id, control)).cloned()
                            }))
                        })?,
                    )?;

                    let set_page = item_page.clone();
                    let set_requests = item_requests.clone();
                    let set_texts = item_texts.clone();
                    let set_instance = instance.clone();
                    item.set(
                        "set_text",
                        lua.create_function(
                            move |_, (_this, name, text): (mlua::Table, String, String)| {
                                let path = format!("{set_instance}.{name}");
                                let control = set_page
                                    .borrow()
                                    .as_ref()
                                    .and_then(|page| page.control_name(&path).map(str::to_owned))
                                    .ok_or_else(|| {
                                        mlua::Error::RuntimeError(format!(
                                            "list_box 行里找不到控件：{path}"
                                        ))
                                    })?;
                                set_texts
                                    .borrow_mut()
                                    .insert((id, control.clone()), text.clone());
                                set_requests.borrow_mut().push(Request::SetText {
                                    id,
                                    name: control,
                                    text,
                                });
                                Ok(())
                            },
                        )?,
                    )?;

                    let focus_requests = item_requests.clone();
                    let focus_page = item_page.clone();
                    let focus_instance = instance.clone();
                    item.set(
                        "focus",
                        lua.create_function(move |_, (_this, name): (mlua::Table, String)| {
                            let path = format!("{focus_instance}.{name}");
                            let control = focus_page
                                .borrow()
                                .as_ref()
                                .and_then(|page| page.control_name(&path).map(str::to_owned))
                                .ok_or_else(|| {
                                    mlua::Error::RuntimeError(format!(
                                        "list_box 行里找不到控件：{path}"
                                    ))
                                })?;
                            focus_requests
                                .borrow_mut()
                                .push(Request::FocusText { id, name: control });
                            Ok(())
                        })?,
                    )?;

                    let path_instance = instance.clone();
                    item.set(
                        "control_path",
                        lua.create_function(move |_, (_this, name): (mlua::Table, String)| {
                            Ok(format!("{path_instance}.{name}"))
                        })?,
                    )?;
                    Ok(item)
                })?,
            )?;

            let selected_name = name.clone();
            handle.set(
                "get_selected_index",
                lua.create_function(move |_, _this: mlua::Table| {
                    Ok(cached_list_box_selected(id, &selected_name))
                })?,
            )?;

            let offset_name = name.clone();
            handle.set(
                "get_scroll_offset",
                lua.create_function(move |_, _this: mlua::Table| {
                    Ok(cached_list_box_scroll(id, &offset_name))
                })?,
            )?;

            let properties_page = list_box_handle_page.clone();
            let properties_name = name.clone();
            let properties = lua.create_table()?;
            properties.set(
                "__index",
                lua.create_function(move |_, (this, key): (mlua::Table, String)| {
                    match key.as_str() {
                        "item_count" => Ok(mlua::Value::Integer(
                            properties_page
                                .borrow()
                                .as_ref()
                                .and_then(|page| page.list_box_count(&properties_name))
                                .unwrap_or(0) as i64,
                        )),
                        "selected_index" => Ok(cached_list_box_selected(id, &properties_name)
                            .map(|index| mlua::Value::Integer(index as i64))
                            .unwrap_or(mlua::Value::Nil)),
                        "scroll_offset" => {
                            Ok(mlua::Value::Integer(
                                cached_list_box_scroll(id, &properties_name) as i64,
                            ))
                        }
                        _ => this.raw_get(key),
                    }
                })?,
            )?;

            let newindex_requests = list_box_handle_requests.clone();
            let newindex_page = list_box_handle_page.clone();
            let newindex_name = name.clone();
            properties.set(
                "__newindex",
                lua.create_function(
                    move |_, (this, key, value): (mlua::Table, String, mlua::Value)| {
                        if key == "selected_index" {
                            let index = value.as_i64().ok_or_else(|| {
                                mlua::Error::RuntimeError(
                                    "list_box.selected_index 需要整数".to_owned(),
                                )
                            })? as i32;
                            cache_list_box_selected(id, &newindex_name, index);
                            let offset = (index >= 0)
                                .then(|| {
                                    newindex_page.borrow().as_ref().and_then(|page| {
                                        page.list_box_scroll_to(&newindex_name, index as usize)
                                    })
                                })
                                .flatten();
                            newindex_requests.borrow_mut().push(Request::ListBoxSelect {
                                id,
                                name: newindex_name.clone(),
                                index,
                                offset,
                            });
                        } else {
                            this.raw_set(key, value)?;
                        }
                        Ok(())
                    },
                )?,
            )?;
            handle.set_metatable(Some(properties))?;
            Ok(handle)
        })?,
    )?;

    let list_box_scroll_requests = requests.clone();
    let list_box_scroll_page = layout_page.clone();
    handle.set(
        "scroll_to",
        lua.create_function(
            move |_, (_this, name, index): (mlua::Table, String, usize)| {
                let offset = list_box_scroll_page
                    .borrow()
                    .as_ref()
                    .and_then(|page| page.list_box_scroll_to(&name, index));
                list_box_scroll_requests
                    .borrow_mut()
                    .push(Request::ListBoxScrollTo {
                        id,
                        name,
                        index,
                        offset,
                    });
                Ok(())
            },
        )?,
    )?;

    let list_box_select_requests = requests.clone();
    let list_box_select_page = layout_page.clone();
    handle.set(
        "set_selected_index",
        lua.create_function(move |_, (_this, name, index): (mlua::Table, String, i32)| {
            // `text_list` 与列表盒共用这个名字：按控件名先认列表（原下标，-1 清空）。
            if is_text_list(id, &name) {
                if !set_text_list_selected(id, &list_box_select_requests, &name, index) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "text_list.selected_index = {index} 越界"
                    )));
                }
                return Ok(());
            }
            cache_list_box_selected(id, &name, index);
            let offset = (index >= 0)
                .then(|| {
                    list_box_select_page
                        .borrow()
                        .as_ref()
                        .and_then(|page| page.list_box_scroll_to(&name, index as usize))
                })
                .flatten();
            list_box_select_requests
                .borrow_mut()
                .push(Request::ListBoxSelect {
                    id,
                    name,
                    index,
                    offset,
                });
            Ok(())
        })?,
    )?;

    let draw_requests = requests.clone();
    let draw_images = images.clone();
    let draw_regions = regions.clone();
    let draw_texts = texts.clone();
    let draw_page = layout_page.clone();
    handle.set(
        "set_draw_at",
        lua.create_function(
            move |lua, (this, path, draw): (mlua::Table, String, mlua::Table)| {
                let serde_json::Value::Array(draw) =
                    crate::page_layout::lua_to_json(mlua::Value::Table(draw))?
                else {
                    return Err(mlua::Error::RuntimeError(
                        "set_draw_at 的 draw 必须是数组".to_owned(),
                    ));
                };
                update_page_and_render(
                    lua,
                    &this,
                    id,
                    draw_page.clone(),
                    draw_images.clone(),
                    draw_texts.clone(),
                    draw_regions.clone(),
                    draw_requests.clone(),
                    |page| page.set_draw(&path, draw),
                    "set_draw_at",
                )
            },
        )?,
    )?;

    let update_draw_page = layout_page.clone();
    let update_draw_images = images.clone();
    let update_draw_regions = regions.clone();
    let update_draw_texts = texts.clone();
    let update_draw_requests = requests.clone();
    handle.set(
        "update_draw_at",
        lua.create_function(
            move |lua, (this, path, name, element): (mlua::Table, String, String, mlua::Table)| {
                let element = crate::page_layout::lua_to_json(mlua::Value::Table(element))?;
                if element.get("name").and_then(serde_json::Value::as_str) != Some(name.as_str()) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "update_draw_at 的元素 name 必须和参数一致：{name}"
                    )));
                }
                update_page_and_render(
                    lua,
                    &this,
                    id,
                    update_draw_page.clone(),
                    update_draw_images.clone(),
                    update_draw_texts.clone(),
                    update_draw_regions.clone(),
                    update_draw_requests.clone(),
                    |page| page.update_draw(&path, &name, element),
                    "update_draw_at",
                )
            },
        )?,
    )?;

    let insert_draw_page = layout_page.clone();
    let insert_draw_images = images.clone();
    let insert_draw_regions = regions.clone();
    let insert_draw_texts = texts.clone();
    let insert_draw_requests = requests.clone();
    handle.set(
        "insert_draw_at",
        lua.create_function(
            move |lua, (this, path, index, element): (mlua::Table, String, usize, mlua::Table)| {
                let element = crate::page_layout::lua_to_json(mlua::Value::Table(element))?;
                update_page_and_render(
                    lua,
                    &this,
                    id,
                    insert_draw_page.clone(),
                    insert_draw_images.clone(),
                    insert_draw_texts.clone(),
                    insert_draw_regions.clone(),
                    insert_draw_requests.clone(),
                    |page| page.insert_draw(&path, index, element),
                    "insert_draw_at",
                )
            },
        )?,
    )?;

    let remove_draw_page = layout_page.clone();
    let remove_draw_images = images.clone();
    let remove_draw_regions = regions.clone();
    let remove_draw_texts = texts.clone();
    let remove_draw_requests = requests.clone();
    handle.set(
        "remove_draw_at",
        lua.create_function(
            move |lua, (this, path, name): (mlua::Table, String, String)| {
                update_page_and_render(
                    lua,
                    &this,
                    id,
                    remove_draw_page.clone(),
                    remove_draw_images.clone(),
                    remove_draw_texts.clone(),
                    remove_draw_regions.clone(),
                    remove_draw_requests.clone(),
                    |page| page.remove_draw(&path, &name),
                    "remove_draw_at",
                )
            },
        )?,
    )?;

    let update_region_page = layout_page.clone();
    let update_region_images = images.clone();
    let update_region_regions = regions.clone();
    let update_region_texts = texts.clone();
    let update_region_requests = requests.clone();
    handle.set(
        "update_region_at",
        lua.create_function(
            move |lua, (this, path, name, region): (mlua::Table, String, String, mlua::Table)| {
                let region = crate::page_layout::lua_to_json(mlua::Value::Table(region))?;
                update_page_and_render(
                    lua,
                    &this,
                    id,
                    update_region_page.clone(),
                    update_region_images.clone(),
                    update_region_texts.clone(),
                    update_region_regions.clone(),
                    update_region_requests.clone(),
                    |page| page.update_region(&path, &name, region),
                    "update_region_at",
                )
            },
        )?,
    )?;

    let remove_region_page = layout_page.clone();
    let remove_region_images = images.clone();
    let remove_region_regions = regions.clone();
    let remove_region_texts = texts.clone();
    let remove_region_requests = requests.clone();
    handle.set(
        "remove_region_at",
        lua.create_function(
            move |lua, (this, path, name): (mlua::Table, String, String)| {
                update_page_and_render(
                    lua,
                    &this,
                    id,
                    remove_region_page.clone(),
                    remove_region_images.clone(),
                    remove_region_texts.clone(),
                    remove_region_regions.clone(),
                    remove_region_requests.clone(),
                    |page| page.remove_region(&path, &name),
                    "remove_region_at",
                )
            },
        )?,
    )?;

    let hide_requests = requests.clone();
    handle.set(
        "hide",
        lua.create_function(move |_, _this: mlua::Table| {
            hide_requests.borrow_mut().push(Request::Hide(id));
            Ok(())
        })?,
    )?;

    let focus_text_requests = requests.clone();
    handle.set(
        "focus_text",
        lua.create_function(move |_, (_this, name): (mlua::Table, String)| {
            focus_text_requests
                .borrow_mut()
                .push(Request::FocusText { id, name });
            Ok(())
        })?,
    )?;

    let close_requests = requests.clone();
    let close_regions = regions.clone();
    let close_page = layout_page.clone();
    let close_texts = texts.clone();
    handle.set(
        "close",
        lua.create_function(move |_, _this: mlua::Table| {
            forget_window(id);
            close_regions.borrow_mut().clear();
            *close_page.borrow_mut() = None;
            close_texts
                .borrow_mut()
                .retain(|(window, _), _| *window != id);
            close_requests.borrow_mut().push(Request::Close(id));
            Ok(())
        })?,
    )?;

    let combine_requests = requests.clone();
    let combine_regions = regions.clone();
    handle.set(
        "combine_region",
        lua.create_function(
            move |_, (_this, name, shape): (mlua::Table, String, mlua::Table)| {
                let shape = shape_from_table(&shape)?;
                if let Some(region) = combine_regions
                    .borrow_mut()
                    .iter_mut()
                    .find(|region| region.name == name)
                {
                    region.combine(shape.clone());
                }
                combine_requests.borrow_mut().push(Request::EditRegion {
                    id,
                    name,
                    shape,
                    combine: true,
                });
                Ok(())
            },
        )?,
    )?;

    let prune_requests = requests.clone();
    let prune_regions = regions.clone();
    handle.set(
        "prune_region",
        lua.create_function(
            move |_, (_this, name, shape): (mlua::Table, String, mlua::Table)| {
                let shape = shape_from_table(&shape)?;
                if let Some(region) = prune_regions
                    .borrow_mut()
                    .iter_mut()
                    .find(|region| region.name == name)
                {
                    region.prune(shape.clone());
                }
                prune_requests.borrow_mut().push(Request::EditRegion {
                    id,
                    name,
                    shape,
                    combine: false,
                });
                Ok(())
            },
        )?,
    )?;

    // 查询：点是否在区域里（与鼠标命中同一套判断，含边界）。
    let contains_regions = regions.clone();
    handle.set(
        "region_contains",
        lua.create_function(
            move |_, (_this, name, x, y): (mlua::Table, String, f32, f32)| {
                let found = contains_regions
                    .borrow()
                    .iter()
                    .find(|region| region.name == name)
                    .map(|region| region.contains(x, y));
                Ok(found)
            },
        )?,
    )?;

    // 查询：两块区域的关系（相离 / 相交 / 内含 / 重合）。只有面积上的重叠才算相交，贴一条边算相离。
    let relation_regions = regions.clone();
    handle.set(
        "region_relation",
        lua.create_function(
            move |lua, (_this, name_a, name_b): (mlua::Table, String, String)| {
                let regions = relation_regions.borrow();
                let (Some(a), Some(b)) = (
                    regions.iter().find(|region| region.name == name_a),
                    regions.iter().find(|region| region.name == name_b),
                ) else {
                    return Ok(mlua::Value::Nil);
                };
                let a_in_b = a.contains_region(b);
                let b_in_a = b.contains_region(a);
                let (relation, contains) = if a_in_b && b_in_a {
                    ("coincide", None)
                } else if a_in_b {
                    ("contains", Some("a"))
                } else if b_in_a {
                    ("contains", Some("b"))
                } else if a.intersects(b) {
                    ("intersect", None)
                } else {
                    ("disjoint", None)
                };
                let result = lua.create_table()?;
                result.set("relation", relation)?;
                if let Some(side) = contains {
                    result.set("contains", side)?;
                }
                Ok(mlua::Value::Table(result))
            },
        )?,
    )?;

    // `focus`：独立窗口 = 拿键盘焦点（`key` 载荷里会带 `window`）；辅助窗口 = 把逻辑焦点指定给它 /
    // 交还给宿主（所有权在宿主，资产自己说了不算）。
    let focus_requests = requests.clone();
    handle.set(
        "focus",
        lua.create_function(move |_, (_this, focus): (mlua::Table, Option<bool>)| {
            focus_requests
                .borrow_mut()
                .push(Request::Focus(id, focus.unwrap_or(true)));
            Ok(())
        })?,
    )?;

    // `set_modal`：只有辅助窗口有模态。宿主同一时刻只允许一件模态辅助窗口；真实仲裁在 UI 线程
    // （`Assets::set_modal`），这里只排队。
    let modal_requests = requests.clone();
    handle.set(
        "set_modal",
        lua.create_function(move |_, (_this, modal): (mlua::Table, Option<bool>)| {
            modal_requests
                .borrow_mut()
                .push(Request::SetModal(id, modal.unwrap_or(true)));
            Ok(())
        })?,
    )?;
    let script_page = layout_page.clone();
    register_window_page(id, layout_page);
    register_window_handle(id, handle.clone());
    if let Some(page) = script_page.borrow().as_ref()
        && let Err(error) = ensure_subpage_instances(lua, id, page)
    {
        tracing::warn!(%error, "子页面脚本初始化失败");
    }
    Ok(handle)
}

/// `create{…}` 的参数：`name` / `width` / `height` / `interactive` / `shadow`。
pub(crate) fn parse_window(options: &mlua::Table) -> mlua::Result<WindowSpec> {
    let name = options
        .get::<Option<String>>("name")?
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "脚本窗口".to_owned());
    Ok(WindowSpec {
        name,
        width: size(options, "width", 240.0)?,
        height: size(options, "height", 120.0)?,
        interactive: options.get::<Option<bool>>("interactive")?.unwrap_or(false),
        shadow: options.get::<Option<bool>>("shadow")?.unwrap_or(true),
        background: options.get::<Option<bool>>("background")?.unwrap_or(true),
    })
}

/// `create_auxiliary{…}` 的参数：`owner` 必给，尺寸 / 间隙可选。
pub(crate) fn parse_auxiliary(options: &mlua::Table, id: WindowId) -> mlua::Result<AuxiliarySpec> {
    let owner = match options.get::<mlua::Value>("owner")? {
        mlua::Value::Table(handle) => handle.get::<WindowId>("id").map_err(|_| {
            mlua::Error::RuntimeError(
                "owner 不是 cloudime.window.create 建出来的窗口句柄".to_owned(),
            )
        })?,
        mlua::Value::Integer(owner) if owner > 0 => owner as WindowId,
        _ => {
            return Err(mlua::Error::RuntimeError(
                "create_auxiliary 要给 owner（宿主：cloudime.window.create 建出来的那个窗口）"
                    .to_owned(),
            ));
        }
    };
    if owner == id {
        return Err(mlua::Error::RuntimeError(
            "create_auxiliary 的 owner 不能是它自己".to_owned(),
        ));
    }
    Ok(AuxiliarySpec {
        name: options
            .get::<Option<String>>("name")?
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "脚本辅助窗口".to_owned()),
        owner,
        width: optional_size(options, "width")?,
        height: optional_size(options, "height")?,
        gap: options
            .get::<Option<f32>>("gap")?
            .map(|gap| gap.clamp(0.0, 256.0)),
        interactive: options.get::<Option<bool>>("interactive")?.unwrap_or(false),
        shadow: options.get::<Option<bool>>("shadow")?.unwrap_or(true),
    })
}

/// `create_dialog{…}` 的参数：`owner` 必给，`mask` 可选（默认 false）。
pub(crate) fn parse_dialog(options: &mlua::Table, id: WindowId) -> mlua::Result<DialogSpec> {
    let owner = match options.get::<mlua::Value>("owner")? {
        mlua::Value::Table(handle) => handle.get::<WindowId>("id").map_err(|_| {
            mlua::Error::RuntimeError(
                "owner 不是 cloudime.window.create 建出来的窗口句柄".to_owned(),
            )
        })?,
        mlua::Value::Integer(owner) if owner > 0 => owner as WindowId,
        _ => {
            return Err(mlua::Error::RuntimeError(
                "create_dialog 要给 owner（宿主：cloudime.window.create 建出来的那个窗口）"
                    .to_owned(),
            ));
        }
    };
    if owner == id {
        return Err(mlua::Error::RuntimeError(
            "create_dialog 的 owner 不能是它自己".to_owned(),
        ));
    }
    Ok(DialogSpec {
        name: options
            .get::<Option<String>>("name")?
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "脚本对话框".to_owned()),
        owner,
        mask: options.get::<Option<bool>>("mask")?.unwrap_or(false),
    })
}

/// `message_dialog{…}` / `text_input_dialog{…}` 共用的 `owner` 解析。
fn dialog_owner(options: &mlua::Table, function: &str) -> mlua::Result<WindowId> {
    match options.get::<mlua::Value>("owner")? {
        mlua::Value::Table(handle) => handle.get::<WindowId>("id").map_err(|_| {
            mlua::Error::RuntimeError(
                "owner 不是 cloudime.window.create 建出来的窗口句柄".to_owned(),
            )
        }),
        mlua::Value::Integer(owner) if owner > 0 => Ok(owner as WindowId),
        _ => Err(mlua::Error::RuntimeError(format!(
            "{function} 要给 owner（宿主：cloudime.window.create 建出来的那个窗口）"
        ))),
    }
}

/// 对话框实例的公共部分：外观属性 + 「show 之前才能改」的闸门。
trait DialogInstance {
    fn dialog_name(&self) -> &'static str;
    fn style(&self) -> &DialogStyle;
    fn style_mut(&mut self) -> &mut DialogStyle;
    fn is_shown(&self) -> bool;
}

/// 属性只能在 `show` 之前改；`show` 之后再改报 Lua 错误。
fn ensure_editable<T: DialogInstance>(this: &T) -> mlua::Result<()> {
    if this.is_shown() {
        return Err(mlua::Error::RuntimeError(format!(
            "{} 已经 show 过，属性不能再改",
            this.dialog_name()
        )));
    }
    Ok(())
}

fn font_slot_name(slot: FontSlot) -> &'static str {
    match slot {
        FontSlot::Candidate => "candidate",
        FontSlot::Pinyin => "pinyin",
        FontSlot::ItemNumber => "item_number",
        FontSlot::Translate => "translate",
    }
}

fn color_hex(color: Color) -> String {
    if color.a == 255 {
        format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b)
    } else {
        format!(
            "#{:02X}{:02X}{:02X}{:02X}",
            color.a, color.r, color.g, color.b
        )
    }
}

fn color_property(name: &str, text: &str) -> mlua::Result<Color> {
    parse_hex_color(text).ok_or_else(|| {
        mlua::Error::RuntimeError(format!(
            "{name} 的颜色写错了：{text}，要 \"#RRGGBB\" 或 \"#AARRGGBB\""
        ))
    })
}

fn size_property(name: &str, size: f32) -> mlua::Result<f32> {
    if size.is_finite() && size > 0.0 {
        Ok(size)
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{name} 要写正数字号，写的是 {size}"
        )))
    }
}

/// 两类对话框共用的外观属性：`font` / `text_size` / `title_size` / 各种颜色。
fn add_style_fields<T, F>(fields: &mut F)
where
    T: DialogInstance + 'static,
    F: mlua::UserDataFields<T>,
{
    fields.add_field_method_get("font", |_, this| Ok(font_slot_name(this.style().font)));
    fields.add_field_method_set("font", |_, this, name: String| {
        ensure_editable(this)?;
        let slot = FontSlot::from_name(&name).ok_or_else(|| {
            mlua::Error::RuntimeError(format!(
                "font 只支持 candidate / pinyin / item_number / translate，写的是 {name}"
            ))
        })?;
        this.style_mut().font = slot;
        Ok(())
    });

    fields.add_field_method_get("text_size", |_, this| Ok(this.style().text_size));
    fields.add_field_method_set("text_size", |_, this, size: f32| {
        ensure_editable(this)?;
        this.style_mut().text_size = Some(size_property("text_size", size)?);
        Ok(())
    });

    fields.add_field_method_get("title_size", |_, this| Ok(this.style().title_size));
    fields.add_field_method_set("title_size", |_, this, size: f32| {
        ensure_editable(this)?;
        this.style_mut().title_size = Some(size_property("title_size", size)?);
        Ok(())
    });

    fields.add_field_method_get("background", |_, this| {
        Ok(this.style().background.map(color_hex))
    });
    fields.add_field_method_set("background", |_, this, text: String| {
        ensure_editable(this)?;
        this.style_mut().background = Some(color_property("background", &text)?);
        Ok(())
    });

    fields.add_field_method_get("title_color", |_, this| {
        Ok(this.style().title_color.map(color_hex))
    });
    fields.add_field_method_set("title_color", |_, this, text: String| {
        ensure_editable(this)?;
        this.style_mut().title_color = Some(color_property("title_color", &text)?);
        Ok(())
    });

    fields.add_field_method_get("text_color", |_, this| {
        Ok(this.style().text_color.map(color_hex))
    });
    fields.add_field_method_set("text_color", |_, this, text: String| {
        ensure_editable(this)?;
        this.style_mut().text_color = Some(color_property("text_color", &text)?);
        Ok(())
    });

    fields.add_field_method_get("button_background", |_, this| {
        Ok(this.style().button_background.map(color_hex))
    });
    fields.add_field_method_set("button_background", |_, this, text: String| {
        ensure_editable(this)?;
        this.style_mut().button_background = Some(color_property("button_background", &text)?);
        Ok(())
    });

    fields.add_field_method_get("button_text_color", |_, this| {
        Ok(this.style().button_text_color.map(color_hex))
    });
    fields.add_field_method_set("button_text_color", |_, this, text: String| {
        ensure_editable(this)?;
        this.style_mut().button_text_color = Some(color_property("button_text_color", &text)?);
        Ok(())
    });
}

/// 脚本消息对话框实例：`cloudime.window.message_dialog{…}` 的返回值。
pub struct MessageDialogHandle {
    owner: WindowId,
    title: String,
    text: String,
    icon: String,
    buttons: Vec<String>,
    style: DialogStyle,
    hook: Rc<RefCell<Option<crate::runtime::MessageDialogHook>>>,
    shown: bool,
}

impl MessageDialogHandle {
    pub(crate) fn new(
        options: &mlua::Table,
        hook: Rc<RefCell<Option<crate::runtime::MessageDialogHook>>>,
    ) -> mlua::Result<Self> {
        let buttons = options
            .get::<mlua::Table>("buttons")
            .map_err(|_| {
                mlua::Error::RuntimeError(
                    "message_dialog 要给 buttons（字符串表，1..=4 个）".to_owned(),
                )
            })?
            .sequence_values::<String>()
            .collect::<mlua::Result<Vec<_>>>()?;
        Ok(Self {
            owner: dialog_owner(options, "message_dialog")?,
            title: options.get::<Option<String>>("title")?.unwrap_or_default(),
            text: options.get::<Option<String>>("text")?.unwrap_or_default(),
            icon: options.get::<Option<String>>("icon")?.unwrap_or_default(),
            buttons,
            style: DialogStyle::default(),
            hook,
            shown: false,
        })
    }

    fn show(&mut self) -> mlua::Result<u8> {
        if self.shown {
            return Err(mlua::Error::RuntimeError(
                "message_dialog 已经 show 过，不能再 show".to_owned(),
            ));
        }
        let hook = self.hook.borrow().clone().ok_or_else(|| {
            mlua::Error::RuntimeError(
                "message_dialog 需要 UI 线程（没有安装对话框后端）".to_owned(),
            )
        })?;
        self.shown = true;
        Ok(hook(&MessageDialogRequest {
            owner: self.owner,
            title: self.title.clone(),
            text: self.text.clone(),
            icon: self.icon.clone(),
            buttons: self.buttons.clone(),
            style: self.style.clone(),
        }))
    }
}

impl DialogInstance for MessageDialogHandle {
    fn dialog_name(&self) -> &'static str {
        "message_dialog"
    }

    fn style(&self) -> &DialogStyle {
        &self.style
    }

    fn style_mut(&mut self) -> &mut DialogStyle {
        &mut self.style
    }

    fn is_shown(&self) -> bool {
        self.shown
    }
}

impl mlua::UserData for MessageDialogHandle {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        add_style_fields(fields);
        fields.add_field_method_get("owner", |_, this| Ok(this.owner));
        fields.add_field_method_get("title", |_, this| Ok(this.title.clone()));
        fields.add_field_method_set("title", |_, this, value: String| {
            ensure_editable(this)?;
            this.title = value;
            Ok(())
        });
        fields.add_field_method_get("text", |_, this| Ok(this.text.clone()));
        fields.add_field_method_set("text", |_, this, value: String| {
            ensure_editable(this)?;
            this.text = value;
            Ok(())
        });
        fields.add_field_method_get("icon", |_, this| Ok(this.icon.clone()));
        fields.add_field_method_set("icon", |_, this, value: String| {
            ensure_editable(this)?;
            this.icon = value;
            Ok(())
        });
        fields.add_field_method_get("buttons", |_, this| Ok(this.buttons.clone()));
        fields.add_field_method_set("buttons", |_, this, value: Vec<String>| {
            ensure_editable(this)?;
            this.buttons = value;
            Ok(())
        });
    }

    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method_mut("show", |_, this, ()| this.show());
    }
}

/// 脚本文本输入对话框实例：`cloudime.window.text_input_dialog{…}` 的返回值。
pub struct TextInputDialogHandle {
    owner: WindowId,
    title: String,
    text: String,
    allow_multiline: bool,
    default_text: String,
    style: DialogStyle,
    hook: Rc<RefCell<Option<crate::runtime::TextInputDialogHook>>>,
    shown: bool,
}

impl TextInputDialogHandle {
    pub(crate) fn new(
        options: &mlua::Table,
        hook: Rc<RefCell<Option<crate::runtime::TextInputDialogHook>>>,
    ) -> mlua::Result<Self> {
        Ok(Self {
            owner: dialog_owner(options, "text_input_dialog")?,
            title: options.get::<Option<String>>("title")?.unwrap_or_default(),
            text: options.get::<Option<String>>("text")?.unwrap_or_default(),
            allow_multiline: options
                .get::<Option<bool>>("allow_multiline")?
                .unwrap_or(false),
            default_text: options
                .get::<Option<String>>("default_text")?
                .unwrap_or_default(),
            style: DialogStyle::default(),
            hook,
            shown: false,
        })
    }

    fn show(&mut self) -> mlua::Result<String> {
        if self.shown {
            return Err(mlua::Error::RuntimeError(
                "text_input_dialog 已经 show 过，不能再 show".to_owned(),
            ));
        }
        let hook = self.hook.borrow().clone().ok_or_else(|| {
            mlua::Error::RuntimeError(
                "text_input_dialog 需要 UI 线程（没有安装对话框后端）".to_owned(),
            )
        })?;
        self.shown = true;
        Ok(hook(&TextInputDialogRequest {
            owner: self.owner,
            title: self.title.clone(),
            text: self.text.clone(),
            allow_multiline: self.allow_multiline,
            default_text: self.default_text.clone(),
            style: self.style.clone(),
        }))
    }
}

impl DialogInstance for TextInputDialogHandle {
    fn dialog_name(&self) -> &'static str {
        "text_input_dialog"
    }

    fn style(&self) -> &DialogStyle {
        &self.style
    }

    fn style_mut(&mut self) -> &mut DialogStyle {
        &mut self.style
    }

    fn is_shown(&self) -> bool {
        self.shown
    }
}

impl mlua::UserData for TextInputDialogHandle {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        add_style_fields(fields);
        fields.add_field_method_get("owner", |_, this| Ok(this.owner));
        fields.add_field_method_get("title", |_, this| Ok(this.title.clone()));
        fields.add_field_method_set("title", |_, this, value: String| {
            ensure_editable(this)?;
            this.title = value;
            Ok(())
        });
        fields.add_field_method_get("text", |_, this| Ok(this.text.clone()));
        fields.add_field_method_set("text", |_, this, value: String| {
            ensure_editable(this)?;
            this.text = value;
            Ok(())
        });
        fields.add_field_method_get("allow_multiline", |_, this| Ok(this.allow_multiline));
        fields.add_field_method_set("allow_multiline", |_, this, value: bool| {
            ensure_editable(this)?;
            this.allow_multiline = value;
            Ok(())
        });
        fields.add_field_method_get("default_text", |_, this| Ok(this.default_text.clone()));
        fields.add_field_method_set("default_text", |_, this, value: String| {
            ensure_editable(this)?;
            this.default_text = value;
            Ok(())
        });
    }

    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method_mut("show", |_, this, ()| this.show());
    }
}

/// 句柄表里记着的尺寸（`set_content` 没写 `width` / `height` 时用它）。
fn fallback_size(handle: &mlua::Table) -> (Option<f32>, Option<f32>) {
    (
        handle.get::<Option<f32>>("width").ok().flatten(),
        handle.get::<Option<f32>>("height").ok().flatten(),
    )
}

/// Lua 数据表 → JSON 数据上下文。
pub(crate) fn lua_data(value: mlua::Value) -> mlua::Result<serde_json::Value> {
    crate::page_layout::lua_to_json(value)
}

/// 一份已解析布局的运行时状态：`Document` 给 UI 线程，`PageLayout` 留在脚本侧供节点 API 使用。
pub(crate) struct LoadedLayout {
    pub document: Document,
    pub page: Option<crate::page_layout::PageLayout>,
}

/// 读一份 JSON 布局并解析成 [`Document`]；错误里带上文件路径。
pub(crate) fn load_layout_document(
    lua: &mlua::Lua,
    path: &Path,
    fallback: (Option<f32>, Option<f32>),
    images: &mut ImageCache,
    data: &serde_json::Value,
    measure: Option<&crate::runtime::LayoutMeasureHook>,
) -> mlua::Result<LoadedLayout> {
    let value = crate::layout_file::read_value(path)?;
    let is_v2 = matches!(
        &value,
        serde_json::Value::Object(root)
            if root.get("version").and_then(serde_json::Value::as_u64) == Some(2)
    );
    if is_v2 {
        let base = path.parent().unwrap_or_else(|| Path::new("."));
        let page = crate::page_layout::PageLayout::build(
            &value,
            base,
            fallback,
            data,
            &HashMap::new(),
            measure,
        )
        .map_err(|error| layout_error(path, error))?;
        let layout = page
            .render(lua)
            .map_err(|error| layout_error(path, error))?;
        let document = with_parse_measure(measure, || layout_document(layout, fallback, images))?;
        Ok(LoadedLayout {
            document,
            page: Some(page),
        })
    } else {
        let layout = crate::layout_file::read(lua, path, fallback, data, measure)?;
        Ok(LoadedLayout {
            document: with_parse_measure(measure, || layout_document(layout, fallback, images))?,
            page: None,
        })
    }
}

fn layout_document(
    layout: crate::layout_file::Layout,
    fallback: (Option<f32>, Option<f32>),
    images: &mut ImageCache,
) -> mlua::Result<Document> {
    let mut document = parse_document(&layout.table, fallback, images)?;
    document.control_names = layout.control_names;
    document.instances = layout.instances;
    Ok(document)
}

fn layout_error(path: &Path, error: mlua::Error) -> mlua::Error {
    mlua::Error::RuntimeError(format!("布局文件 {}：{error}", path.display()))
}

/// 对保留的 v2 页面树做一次节点更新，然后重排、重画并排队。
#[allow(clippy::too_many_arguments)]
fn update_page_and_render(
    lua: &mlua::Lua,
    this: &mlua::Table,
    id: WindowId,
    page_state: Rc<RefCell<Option<crate::page_layout::PageLayout>>>,
    images: Rc<RefCell<ImageCache>>,
    texts: TextCache,
    regions: Rc<RefCell<Vec<Region>>>,
    requests: Rc<RefCell<Vec<Request>>>,
    update: impl FnOnce(&mut crate::page_layout::PageLayout) -> bool,
    api: &str,
) -> mlua::Result<()> {
    let Some(mut page) = page_state.borrow_mut().take() else {
        return Err(mlua::Error::RuntimeError(format!(
            "{api} 只支持 v2 页面树布局"
        )));
    };
    if !update(&mut page) {
        *page_state.borrow_mut() = Some(page);
        return Err(mlua::Error::RuntimeError(format!(
            "{api}：页面树里找不到目标自绘面板或元素"
        )));
    }
    let result = page
        .render(lua)
        .and_then(|layout| layout_document(layout, fallback_size(this), &mut images.borrow_mut()));
    let document = match result {
        Ok(document) => document,
        Err(error) => {
            *page_state.borrow_mut() = Some(page);
            return Err(error);
        }
    };
    cache_document_texts(&document, id, &texts);
    cache_document_text_lists(id);
    this.set("width", document.width)?;
    this.set("height", document.height)?;
    *regions.borrow_mut() = document.regions.clone();
    *page_state.borrow_mut() = Some(page);
    requests
        .borrow_mut()
        .push(Request::SetContent(id, document));
    Ok(())
}

/// 把一份内容里的编辑框初始文本写进脚本侧缓存（换内容 / 建布局时用）。
pub(crate) fn cache_document_texts(document: &Document, id: WindowId, cache: &TextCache) {
    let mut cache = cache.borrow_mut();
    cache.retain(|(window, _), _| *window != id);
    for placement in document.text_edits() {
        let Some(Element::TextEdit(edit)) = document.element_at_path(&placement.path) else {
            continue;
        };
        if !edit.region_name.is_empty() {
            cache.insert((id, edit.region_name.clone()), edit.text.clone());
        }
    }
    for placement in document.text_boxes() {
        let Some(Element::TextBox(edit)) = document.element_at_path(&placement.path) else {
            continue;
        };
        if !edit.region_name.is_empty() {
            cache.insert((id, edit.region_name.clone()), edit.text.clone());
        }
    }
}

/// 把刚解析出来的 `text_list` 副本按窗口收进 [`TEXT_LISTS`]；同一窗口的旧条目整份换掉。
pub(crate) fn cache_document_text_lists(id: WindowId) {
    let parsed: Vec<(String, CachedTextList)> =
        PARSED_TEXT_LISTS.with(|lists| lists.borrow_mut().drain(..).collect());
    TEXT_LISTS.with(|lists| {
        let mut lists = lists.borrow_mut();
        lists.retain(|(window, _), _| *window != id);
        for (name, entry) in parsed {
            lists.insert((id, name), entry);
        }
    });
}

/// 内容表 → [`Document`]：`width` / `height` 可省（用句柄里那份），元素是 1 起的数组。
fn parse_document(
    content: &mlua::Table,
    fallback: (Option<f32>, Option<f32>),
    images: &mut ImageCache,
) -> mlua::Result<Document> {
    PARSED_TEXT_LISTS.with(|lists| lists.borrow_mut().clear());
    let width = content
        .get::<Option<f32>>("width")?
        .or(fallback.0)
        .unwrap_or(240.0);
    let height = content
        .get::<Option<f32>>("height")?
        .or(fallback.1)
        .unwrap_or(120.0);
    let width = check_size(width, "width")?;
    let height = check_size(height, "height")?;
    let mut elements = Vec::new();
    let mut regions = parse_regions(content)?;
    let mut button_regions = Vec::new();
    for entry in content.sequence_values::<mlua::Value>() {
        let entry = entry
            .map_err(|error| mlua::Error::RuntimeError(format!("内容里的元素读不动：{error}")))?;
        let mlua::Value::Table(table) = entry else {
            return Err(mlua::Error::RuntimeError(format!(
                "内容的第 {} 项不是表（元素要写成 {{ type = … }}）",
                elements.len() + 1
            )));
        };
        if elements.len() >= MAX_ELEMENTS {
            return Err(mlua::Error::RuntimeError(format!(
                "一份内容最多 {MAX_ELEMENTS} 个元素"
            )));
        }
        let mut element = parse_element(&table, images, 0)?;
        let handlers = parse_handlers(&table)?;
        if !handlers.is_empty()
            && !matches!(
                &element,
                Element::FlatSvgButton(_)
                    | Element::ListBox(_)
                    | Element::TextEdit(_)
                    | Element::TextBox(_)
                    | Element::ScrollBar(_)
                    | Element::SelfDrawingPanel(_)
            )
        {
            return Err(mlua::Error::RuntimeError(
                "events 只能写在 flat_svg_button / text_button / list_box / text_edit / text_box / scroll_bar 这类动态控件上；普通元素请用 regions"
                    .to_owned(),
            ));
        }
        if let Element::FlatSvgButton(button) = &mut element {
            let kind = if button.text.is_some() {
                "text_button"
            } else {
                "flat_svg_button"
            };
            if button.region_name.trim().is_empty() {
                button.region_name = format!("{kind}_{}", elements.len() + 1);
            }
            if regions
                .iter()
                .chain(button_regions.iter())
                .any(|region: &Region| region.name == button.region_name)
            {
                return Err(mlua::Error::RuntimeError(format!(
                    "{kind} 的区域名重复：{}",
                    button.region_name
                )));
            }
            let mut region = Region::new(
                button.region_name.clone(),
                button.hit_shape((0.0, 0.0)),
                false,
            );
            region.handlers = handlers.clone();
            button_regions.push(region);
        }
        if let Element::TextEdit(edit) = &mut element {
            if edit.region_name.trim().is_empty() {
                edit.region_name = format!("text_edit_{}", elements.len() + 1);
            }
            if regions
                .iter()
                .chain(button_regions.iter())
                .any(|region: &Region| region.name == edit.region_name)
            {
                return Err(mlua::Error::RuntimeError(format!(
                    "文本编辑框的区域名重复：{}",
                    edit.region_name
                )));
            }
            let mut region =
                Region::new(edit.region_name.clone(), edit.hit_shape((0.0, 0.0)), false);
            region.handlers = handlers.clone();
            button_regions.push(region);
        }
        if let Element::TextBox(edit) = &mut element {
            if edit.region_name.trim().is_empty() {
                edit.region_name = format!("text_box_{}", elements.len() + 1);
            }
            if regions
                .iter()
                .chain(button_regions.iter())
                .any(|region: &Region| region.name == edit.region_name)
            {
                return Err(mlua::Error::RuntimeError(format!(
                    "多行编辑框的区域名重复：{}",
                    edit.region_name
                )));
            }
            let mut region =
                Region::new(edit.region_name.clone(), edit.hit_shape((0.0, 0.0)), false);
            region.handlers = handlers.clone();
            button_regions.push(region);
        }
        if let Element::ScrollBar(bar) = &mut element {
            if bar.region_name.trim().is_empty() {
                bar.region_name = format!("scroll_bar_{}", elements.len() + 1);
            }
            if regions
                .iter()
                .chain(button_regions.iter())
                .any(|region: &Region| region.name == bar.region_name)
            {
                return Err(mlua::Error::RuntimeError(format!(
                    "滚动条的区域名重复：{}",
                    bar.region_name
                )));
            }
            let mut region = Region::new(bar.region_name.clone(), bar.hit_shape((0.0, 0.0)), false);
            region.handlers = handlers.clone();
            button_regions.push(region);
        }
        if let Element::ListBox(list) = &mut element {
            if list.region_name.trim().is_empty() {
                list.region_name = format!("list_box_{}", elements.len() + 1);
            }
            if regions
                .iter()
                .chain(button_regions.iter())
                .any(|region: &Region| region.name == list.region_name)
            {
                return Err(mlua::Error::RuntimeError(format!(
                    "列表盒的区域名重复：{}",
                    list.region_name
                )));
            }
            let mut region =
                Region::new(list.region_name.clone(), list.hit_shape((0.0, 0.0)), false);
            region.handlers = handlers;
            button_regions.push(region);
        }
        elements.push(element);
    }
    regions.extend(button_regions);

    // 面板里的 `text_edit`：补自动区域名，并给命中测试补一块绝对坐标的区域。
    let mut path = Vec::new();
    assign_nested_text_names(&mut elements, &mut path);
    for region in nested_text_edit_regions(&elements, (0.0, 0.0), false) {
        if regions.iter().any(|existing| existing.name == region.name) {
            return Err(mlua::Error::RuntimeError(format!(
                "文本编辑框的区域名重复：{}",
                region.name
            )));
        }
        regions.push(region);
    }
    regions.extend(self_panel_regions(&elements, (0.0, 0.0)));

    Ok(Document {
        width,
        height,
        elements,
        regions,
        control_names: Vec::new(),
        instances: HashMap::new(),
        scroll_targets: Vec::new(),
        animating: false,
    })
}

/// 嵌套 `text_edit` 没写 `name` 时用路径生成一个合法区域名（顶层仍用 `text_edit_N`）。
fn assign_nested_text_names(elements: &mut [Element], path: &mut Vec<usize>) {
    for (index, element) in elements.iter_mut().enumerate() {
        path.push(index);
        match element {
            Element::TextEdit(edit) if edit.region_name.is_empty() => {
                let suffix = path
                    .iter()
                    .map(|index| index.to_string())
                    .collect::<Vec<_>>()
                    .join("_");
                edit.region_name = format!("text_edit_{suffix}");
            }
            Element::TextBox(edit) if edit.region_name.is_empty() => {
                let suffix = path
                    .iter()
                    .map(|index| index.to_string())
                    .collect::<Vec<_>>()
                    .join("_");
                edit.region_name = format!("text_box_{suffix}");
            }
            Element::Panel(panel) => assign_nested_text_names(&mut panel.children, path),
            Element::SelfDrawingPanel(panel) => assign_nested_text_names(&mut panel.children, path),
            _ => {}
        }
        path.pop();
    }
}

fn nested_text_edit_regions(elements: &[Element], origin: (f32, f32), nested: bool) -> Vec<Region> {
    let mut regions = Vec::new();
    for element in elements {
        match element {
            Element::TextEdit(edit) if nested => {
                let mut region =
                    Region::new(edit.region_name.clone(), edit.hit_shape(origin), false);
                region.handlers = edit.handlers.clone();
                regions.push(region);
            }
            Element::TextBox(edit) if nested => {
                let mut region =
                    Region::new(edit.region_name.clone(), edit.hit_shape(origin), false);
                region.handlers = edit.handlers.clone();
                regions.push(region);
            }
            Element::Panel(panel) => regions.extend(nested_text_edit_regions(
                &panel.children,
                (origin.0 + panel.x, origin.1 + panel.y),
                true,
            )),
            Element::SelfDrawingPanel(panel) => regions.extend(nested_text_edit_regions(
                &panel.children,
                (origin.0 + panel.x, origin.1 + panel.y),
                true,
            )),
            _ => {}
        }
    }
    regions
}

/// 自绘面板的局部区域展开到内容坐标；面板里的子控件继续递归。
fn self_panel_regions(elements: &[Element], origin: (f32, f32)) -> Vec<Region> {
    let mut regions = Vec::new();
    for element in elements {
        match element {
            Element::SelfDrawingPanel(panel) => {
                let panel_origin = (origin.0 + panel.x, origin.1 + panel.y);
                for region in &panel.regions {
                    let mut local = Region::new(
                        region.name.clone(),
                        region.shape.translated(panel_origin.0, panel_origin.1),
                        region.draggable,
                    );
                    local.handlers = region.handlers.clone();
                    local.combined = region
                        .combined
                        .iter()
                        .map(|shape| shape.translated(panel_origin.0, panel_origin.1))
                        .collect();
                    local.pruned = region
                        .pruned
                        .iter()
                        .map(|shape| shape.translated(panel_origin.0, panel_origin.1))
                        .collect();
                    regions.push(local);
                }
                regions.extend(self_panel_regions(&panel.children, panel_origin));
            }
            Element::Panel(panel) => regions.extend(self_panel_regions(
                &panel.children,
                (origin.0 + panel.x, origin.1 + panel.y),
            )),
            _ => {}
        }
    }
    regions
}

/// 内容里的 `regions`：`{ { name = "plus", x = …, y = …, w = …, h = …, radius = …, drag = true } }`。
///
/// 区域是**鼠标点击 / 拖拽**的命中范围（元素只管画）。名字在同一份内容里唯一；
/// 后写的区域盖住先写的（与元素的绘制顺序一致）。
fn parse_regions(content: &mlua::Table) -> mlua::Result<Vec<Region>> {
    let Some(list) = content.get::<Option<mlua::Table>>("regions")? else {
        return Ok(Vec::new());
    };
    let mut regions: Vec<Region> = Vec::new();
    for entry in list.sequence_values::<mlua::Table>() {
        let entry = entry?;
        if regions.len() >= MAX_REGIONS {
            return Err(mlua::Error::RuntimeError(format!(
                "一份内容最多 {MAX_REGIONS} 个区域"
            )));
        }
        let name: String = entry.get("name").map_err(|_| {
            mlua::Error::RuntimeError("区域缺 name（同一份内容里唯一，事件里带它）".to_owned())
        })?;
        let name = name.trim().to_owned();
        if name.is_empty() {
            return Err(mlua::Error::RuntimeError(
                "区域的 name 不能是空的".to_owned(),
            ));
        }
        if regions.iter().any(|region| region.name == name) {
            return Err(mlua::Error::RuntimeError(format!("区域名字重复：{name}")));
        }
        let shape = shape_from_table(&entry)?;
        let mut region = Region::new(
            name,
            shape,
            entry.get::<Option<bool>>("drag")?.unwrap_or(true),
        );
        region.handlers = parse_handlers(&entry)?;
        for shape in parse_region_shapes(&entry, "combine")? {
            region.combine(shape);
        }
        for shape in parse_region_shapes(&entry, "prune")? {
            region.prune(shape);
        }
        regions.push(region);
    }
    Ok(regions)
}

/// 静态文本更新参数：`text_block` 用字符串；`label` 用 `{ { text=…, color=… }, … }`。
fn parse_static_content(value: mlua::Value) -> mlua::Result<StaticTextContent> {
    match value {
        mlua::Value::String(text) => Ok(StaticTextContent::Text(text.to_str()?.to_owned())),
        mlua::Value::Table(table) => {
            let mut runs = Vec::new();
            for entry in table.sequence_values::<mlua::Table>() {
                let entry = entry?;
                let text: String = entry.get("text").map_err(|_| {
                    mlua::Error::RuntimeError("label 的每一段都必须写 text".to_owned())
                })?;
                let color = color(&entry, "color", false)?.ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "label 的每一段都必须写 color（update_content 不猜颜色）".to_owned(),
                    )
                })?;
                runs.push(LabelRun { text, color });
            }
            Ok(StaticTextContent::Runs(runs))
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "update_content 只接受字符串或 label runs 表，现在是 {}",
            other.type_name()
        ))),
    }
}

/// 事件表：`events = { mouse_clicked = "close", … }`；动作名必须是窗口事件认识的。
fn parse_handlers(table: &mlua::Table) -> mlua::Result<Vec<(String, String)>> {
    let Some(events) = table.get::<Option<mlua::Table>>("events")? else {
        return Ok(Vec::new());
    };
    let mut handlers = Vec::new();
    for entry in events.pairs::<String, String>() {
        let (action, handler) = entry?;
        let action = action.trim();
        let handler = handler.trim();
        let Some(action) = WindowAction::from_name(action) else {
            return Err(mlua::Error::RuntimeError(format!(
                "events 的事件名不认识：{action}（可用：click / right_click / hover / leave / wheel / \
                 focus / blur / mouse_enter / mouse_leave / mouse_pressed / mouse_released / \
                 mouse_clicked / clicked / mouse_double_clicked / text_changed / key_pressed / \
                 focused / unfocused）"
            )));
        };
        let action = action.as_str();
        if handler.is_empty() {
            return Err(mlua::Error::RuntimeError(format!(
                "events 的 {action} 处理器名不能为空"
            )));
        }
        if handlers.iter().any(|(name, _)| name == action) {
            return Err(mlua::Error::RuntimeError(format!(
                "events 的事件名重复：{action}"
            )));
        }
        if handlers.len() >= MAX_EVENT_HANDLERS {
            return Err(mlua::Error::RuntimeError(format!(
                "一个控件最多声明 {MAX_EVENT_HANDLERS} 个事件处理器"
            )));
        }
        handlers.push((action.to_owned(), handler.to_owned()));
    }
    Ok(handlers)
}

/// 一个形状表 → [`HitShape`]（区域 / 合并 / 剪除共用）。
///
/// 形状不必是矩形：`shape` 显式写 `rect` / `round_rect` / `circle` / `path`；不写就按字段猜
///（有 `commands` 当路径，有 `cx` / `cy` 当圆，其余当矩形 / 圆角矩形）。
fn shape_from_table(table: &mlua::Table) -> mlua::Result<HitShape> {
    match table.get::<Option<String>>("shape")?.as_deref() {
        Some("circle") => circle_shape(table),
        Some("path") => path_shape(table),
        Some("rect") | Some("round_rect") => rect_shape(table),
        Some(other) => Err(mlua::Error::RuntimeError(format!(
            "形状的 shape 不认识：{other}（可用：rect / round_rect / circle / path）"
        ))),
        None if has_field(table, "commands")? => path_shape(table),
        None if has_field(table, "cx")? || has_field(table, "cy")? => circle_shape(table),
        None => rect_shape(table),
    }
}

/// 自绘面板：内部只允许 Render 基础元素；`children` 才是动态控件。
fn parse_self_drawing_panel(
    table: &mlua::Table,
    images: &mut ImageCache,
    depth: usize,
) -> mlua::Result<Element> {
    if depth >= MAX_PANEL_DEPTH {
        return Err(mlua::Error::RuntimeError(format!(
            "self_drawing_panel 最多套 {MAX_PANEL_DEPTH} 层"
        )));
    }
    let mut draw = Vec::new();
    let mut draw_names = std::collections::HashSet::new();
    if let Some(list) = table.get::<Option<mlua::Table>>("draw")? {
        for child in list.sequence_values::<mlua::Table>() {
            let child = child?;
            let name = child
                .get::<Option<String>>("name")?
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty())
                .ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "self_drawing_panel.draw 的每个元素都必须有非空 name".to_owned(),
                    )
                })?;
            if !draw_names.insert(name.clone()) {
                return Err(mlua::Error::RuntimeError(format!(
                    "self_drawing_panel.draw 的 name 重复（大小写敏感）：{name}"
                )));
            }
            // 统一成去掉首尾空白的 name，后续 update_draw_at 才能按同一个名字找到。
            child.set("name", name.clone())?;
            if draw.len() >= MAX_ELEMENTS {
                return Err(mlua::Error::RuntimeError(format!(
                    "一个自绘面板最多 {MAX_ELEMENTS} 个 draw 元素"
                )));
            }
            let element = parse_element(&child, images, depth + 1)?;
            if !matches!(
                element,
                Element::Rect { .. }
                    | Element::Line { .. }
                    | Element::Circle { .. }
                    | Element::Text { .. }
                    | Element::Svg { .. }
                    | Element::Image { .. }
                    | Element::Path { .. }
            ) {
                return Err(mlua::Error::RuntimeError(format!(
                    "self_drawing_panel.draw 只接受 rect / line / circle / text / svg / img / path，收到 {name}"
                )));
            }
            draw.push(element);
        }
    }

    let mut children = Vec::new();
    if let Some(list) = table.get::<Option<mlua::Table>>("children")? {
        for child in list.sequence_values::<mlua::Table>() {
            if children.len() >= MAX_ELEMENTS {
                return Err(mlua::Error::RuntimeError(format!(
                    "一个自绘面板最多 {MAX_ELEMENTS} 个子控件"
                )));
            }
            children.push(parse_element(&child?, images, depth + 1)?);
        }
    }

    let explicit_width = optional_positive(table, "w")?;
    let explicit_height = optional_positive(table, "h")?;
    let auto_size = match table.get::<Option<String>>("auto_size")?.as_deref() {
        None => false,
        Some("draw") => true,
        Some(other) => {
            return Err(mlua::Error::RuntimeError(format!(
                "self_drawing_panel.auto_size 只接受 \"draw\"，收到 {other}"
            )));
        }
    };
    let measured = auto_size.then(|| draw_bounds(&draw));
    let width = explicit_width
        .or_else(|| measured.map(|size| size.0))
        .ok_or_else(|| {
            mlua::Error::RuntimeError(
                "self_drawing_panel 缺 w；要按 draw 内容测量请写 auto_size = \"draw\"".to_owned(),
            )
        })?;
    let height = explicit_height
        .or_else(|| measured.map(|size| size.1))
        .ok_or_else(|| {
            mlua::Error::RuntimeError(
                "self_drawing_panel 缺 h；要按 draw 内容测量请写 auto_size = \"draw\"".to_owned(),
            )
        })?;

    let mut regions = parse_regions(table)?;
    let handlers = parse_handlers(table)?;
    if !handlers.is_empty() {
        let name = table
            .get::<Option<String>>("name")?
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| {
                mlua::Error::RuntimeError(
                    "self_drawing_panel 写 events 时必须同时写 name".to_owned(),
                )
            })?;
        let mut region = Region::new(
            name,
            HitShape::Rect(HitRect::new(0.0, 0.0, width, height)),
            false,
        );
        region.handlers = handlers;
        regions.push(region);
    }

    Ok(Element::SelfDrawingPanel(SelfDrawingPanel {
        x: number(table, "x", 0.0)?,
        y: number(table, "y", 0.0)?,
        width,
        height,
        clip: table.get::<Option<bool>>("clip")?.unwrap_or(true),
        opacity: 255,
        draw,
        children,
        regions,
    }))
}

fn draw_bounds(elements: &[Element]) -> (f32, f32) {
    let hook = PARSE_MEASURE.with(|slot| slot.borrow().clone());
    let mut max_x = 0.0_f32;
    let mut max_y = 0.0_f32;
    for element in elements {
        let (x, y, width, height) = match element {
            Element::Rect {
                x,
                y,
                width,
                height,
                ..
            }
            | Element::Image {
                x,
                y,
                width,
                height,
                ..
            } => (*x, *y, *width, *height),
            Element::Line {
                from,
                to,
                thickness,
                ..
            } => (
                from.0.min(to.0),
                from.1.min(to.1),
                (from.0 - to.0).abs() + *thickness * 0.5,
                (from.1 - to.1).abs() + *thickness * 0.5,
            ),
            Element::Circle { cx, cy, radius, .. } => {
                (cx - radius, cy - radius, radius * 2.0, radius * 2.0)
            }
            Element::Svg { x, y, size, .. } => (*x, *y, *size, *size),
            Element::Text {
                x,
                y,
                text,
                size,
                slot,
                ..
            } => {
                let font = match slot {
                    FontSlot::Pinyin => crate::runtime::MeasureFont::Pinyin,
                    FontSlot::ItemNumber => crate::runtime::MeasureFont::ItemNumber,
                    FontSlot::Translate => crate::runtime::MeasureFont::Translate,
                    FontSlot::Candidate => crate::runtime::MeasureFont::Candidate,
                };
                let measured = hook
                    .as_ref()
                    .and_then(|hook| hook(text, *size, 0.0, font))
                    .unwrap_or_else(|| (text.chars().count() as f32 * *size * 0.6, *size * 1.25));
                (*x, *y, measured.0, measured.1)
            }
            Element::Path { commands, .. } => {
                let (width, height) = path_bounds(commands);
                (0.0, 0.0, width, height)
            }
            _ => continue,
        };
        max_x = max_x.max(x + width);
        max_y = max_y.max(y + height);
    }
    (max_x.max(0.0), max_y.max(0.0))
}

fn path_bounds(commands: &[PathCommand]) -> (f32, f32) {
    let mut max_x = 0.0_f32;
    let mut max_y = 0.0_f32;
    for command in commands {
        let coordinates = match command {
            PathCommand::MoveTo(x, y) | PathCommand::LineTo(x, y) => vec![(*x, *y)],
            PathCommand::QuadTo(cx, cy, x, y) => vec![(*cx, *cy), (*x, *y)],
            PathCommand::CubicTo(cx1, cy1, cx2, cy2, x, y) => {
                vec![(*cx1, *cy1), (*cx2, *cy2), (*x, *y)]
            }
            PathCommand::Close => Vec::new(),
        };
        for (x, y) in coordinates {
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    (max_x.max(0.0), max_y.max(0.0))
}

/// 表里有没有这个字段（`nil` 也算没有）。
fn has_field(table: &mlua::Table, key: &str) -> mlua::Result<bool> {
    Ok(!matches!(
        table.raw_get::<mlua::Value>(key)?,
        mlua::Value::Nil
    ))
}

/// 矩形 / 圆角矩形：`{ x, y, w, h, radius }`。
fn rect_shape(table: &mlua::Table) -> mlua::Result<HitShape> {
    let x = number(table, "x", 0.0)?;
    let y = number(table, "y", 0.0)?;
    let width = positive(table, "w", "width")?;
    let height = positive(table, "h", "height")?;
    let radius = number(table, "radius", 0.0)?.max(0.0);
    Ok(if radius > 0.0 {
        HitShape::RoundRect {
            x,
            y,
            width,
            height,
            radius,
        }
    } else {
        HitShape::Rect(HitRect::new(x, y, width, height))
    })
}

/// 圆：`{ cx, cy, radius }`。
fn circle_shape(table: &mlua::Table) -> mlua::Result<HitShape> {
    Ok(HitShape::Circle {
        cx: number(table, "cx", 0.0)?,
        cy: number(table, "cy", 0.0)?,
        radius: positive(table, "radius", "radius")?,
    })
}

/// 任意闭合路径：`{ commands = { {"M", …}, … } }`（与 `path` 元素同一套命令）。
fn path_shape(table: &mlua::Table) -> mlua::Result<HitShape> {
    let commands = parse_path(table)?;
    HitShape::from_path(&commands).ok_or_else(|| {
        mlua::Error::RuntimeError(
            "path 形状的 commands 画不出闭合区域（至少要有一段 M / L / Q / C / Z）".to_owned(),
        )
    })
}

/// `regions[i].combine` / `.prune`：可以写一个形状表，也可以写一张形状表的数组。
fn parse_region_shapes(entry: &mlua::Table, key: &str) -> mlua::Result<Vec<HitShape>> {
    let mlua::Value::Table(table) = entry.get::<mlua::Value>(key)? else {
        return Ok(Vec::new());
    };
    // 单个形状：带了形状字段就是形状本身，否则当数组
    if has_field(&table, "x")?
        || has_field(&table, "w")?
        || has_field(&table, "cx")?
        || has_field(&table, "cy")?
        || has_field(&table, "shape")?
        || has_field(&table, "commands")?
    {
        return Ok(vec![shape_from_table(&table)?]);
    }
    let mut shapes = Vec::new();
    for item in table.sequence_values::<mlua::Table>() {
        if shapes.len() >= MAX_REGION_PARTS {
            return Err(mlua::Error::RuntimeError(format!(
                "一个区域最多 {MAX_REGION_PARTS} 个合并 / 剪除形状"
            )));
        }
        shapes.push(shape_from_table(&item?)?);
    }
    Ok(shapes)
}

/// 一个元素：按 `type` 分派到七类里的一类。
fn parse_element(
    table: &mlua::Table,
    images: &mut ImageCache,
    depth: usize,
) -> mlua::Result<Element> {
    let kind: String = table.get("type").map_err(|_| {
        mlua::Error::RuntimeError(
            "元素缺 type（可用：rect / circle / line / text / svg / img / path / panel / self_drawing_panel）"
                .to_owned(),
        )
    })?;
    match kind.as_str() {
        "rect" => Ok(Element::Rect {
            x: number(table, "x", 0.0)?,
            y: number(table, "y", 0.0)?,
            width: positive(table, "w", "width")?,
            height: positive(table, "h", "height")?,
            radius: number(table, "radius", 0.0)?.max(0.0),
            color: color(table, "color", true)?.expect("要了颜色"),
        }),
        "circle" => Ok(Element::Circle {
            cx: number(table, "cx", 0.0)?,
            cy: number(table, "cy", 0.0)?,
            radius: positive(table, "radius", "radius")?,
            color: color(table, "color", true)?.expect("要了颜色"),
        }),
        "line" => Ok(Element::Line {
            from: point(table, "from")?,
            to: point(table, "to")?,
            thickness: number(table, "thickness", DEFAULT_LINE_WIDTH)?.max(0.5),
            color: color(table, "color", true)?.expect("要了颜色"),
        }),
        "text" => {
            let text: String = table
                .get("text")
                .map_err(|_| mlua::Error::RuntimeError("text 元素缺 text".to_owned()))?;
            if text.chars().count() > MAX_TEXT {
                return Err(mlua::Error::RuntimeError(format!(
                    "一段文字最多 {MAX_TEXT} 个字符"
                )));
            }
            let size = number(table, "size", 16.0)?.clamp(1.0, 256.0);
            let slot = match table.get::<Option<String>>("font")? {
                None => FontSlot::Candidate,
                Some(name) => FontSlot::from_name(&name).ok_or_else(|| {
                    mlua::Error::RuntimeError(format!(
                        "font 不认识：{name}（可用：candidate / pinyin / item_number / translate）"
                    ))
                })?,
            };
            Ok(Element::Text {
                x: number(table, "x", 0.0)?,
                y: number(table, "y", 0.0)?,
                text,
                size,
                slot,
                family: None,
                ligatures: false,
                color: color(table, "color", false)?.unwrap_or(Color::rgb(0, 0, 0)),
                italic: table.get::<Option<bool>>("italic")?.unwrap_or(false),
            })
        }
        "svg" => {
            let source = match table.get::<Option<String>>("source")? {
                Some(source) => source,
                None => {
                    let path: String = table.get("path").map_err(|_| {
                        mlua::Error::RuntimeError(
                            "svg 元素缺 source（整段 SVG 文本）或 path（SVG 文件路径）".to_owned(),
                        )
                    })?;
                    read_svg(&path)?
                }
            };
            Ok(Element::Svg {
                x: number(table, "x", 0.0)?,
                y: number(table, "y", 0.0)?,
                size: positive(table, "size", "size")?,
                source,
                tint: color(table, "tint", false)?,
            })
        }
        "img" => {
            let path: String = table.get("path").map_err(|_| {
                mlua::Error::RuntimeError("img 元素缺 path（PNG 文件路径）".to_owned())
            })?;
            Ok(Element::Image {
                x: number(table, "x", 0.0)?,
                y: number(table, "y", 0.0)?,
                width: positive(table, "w", "width")?,
                height: positive(table, "h", "height")?,
                image: images.load(Path::new(&path))?,
            })
        }
        "path" => {
            let commands = parse_path(table)?;
            Ok(Element::Path {
                commands,
                color: color(table, "color", true)?.expect("要了颜色"),
            })
        }
        "label" => parse_label(table),
        "text_block" => parse_text_block(table),
        "static_shape" => parse_static_shape(table),
        "static_image" => parse_static_image(table, images),
        "panel" => parse_panel(table, images, depth),
        "self_drawing_panel" => parse_self_drawing_panel(table, images, depth),
        "flat_svg_button" => parse_flat_svg_button(table),
        "window_icon" => parse_window_icon(table),
        "text_button" => parse_text_button(table),
        "list_box" => parse_list_box(table, images, depth),
        "text_list" => parse_text_list(table),
        "text_edit" => parse_text_edit(table),
        "text_box" => parse_text_box(table),
        "hscroll_bar" | "hscrollbar" => parse_scroll_bar(table, ScrollAxis::Horizontal),
        "vscroll_bar" | "vhscroll_bar" | "vhsroll_bar" => {
            parse_scroll_bar(table, ScrollAxis::Vertical)
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "元素 type 不认识：{other}（可用：rect / circle / line / text / svg / img / path / \
             label / text_block / static_shape / static_image / panel / self_drawing_panel / \
             flat_svg_button / window_icon / text_button / list_box / text_list / text_edit / \
             hscroll_bar / vscroll_bar）"
        ))),
    }
}

/// `window_icon`：设置页标题栏同款设备像素字形（最小化 / 最大化 / 还原），只画不接鼠标。
fn parse_window_icon(table: &mlua::Table) -> mlua::Result<Element> {
    let glyph = match table.get::<Option<String>>("glyph")?.as_deref() {
        Some("minimize") => WindowGlyph::Minimize,
        Some("maximize") => WindowGlyph::Maximize,
        Some("restore") => WindowGlyph::Restore,
        None => {
            return Err(mlua::Error::RuntimeError(
                "window_icon 缺 glyph（minimize / maximize / restore）".to_owned(),
            ));
        }
        Some(other) => {
            return Err(mlua::Error::RuntimeError(format!(
                "window_icon 的 glyph 不认识：{other}（可用：minimize / maximize / restore）"
            )));
        }
    };
    Ok(Element::WindowIcon {
        x: number(table, "x", 0.0)?,
        y: number(table, "y", 0.0)?,
        size: positive(table, "size", "size")?,
        glyph,
        color: color(table, "color", true)?.expect("要了颜色"),
    })
}

/// `flat_svg_button`：背景形状 + 自动区域 + SVG，三种鼠标状态各有一套颜色。
fn parse_flat_svg_button(table: &mlua::Table) -> mlua::Result<Element> {
    let svg = match table.get::<Option<String>>("svg")? {
        Some(source) => source,
        None => {
            let path: String = table.get("svg_path").map_err(|_| {
                mlua::Error::RuntimeError(
                    "flat_svg_button 缺 svg（整段 SVG）或 svg_path（SVG 文件）".to_owned(),
                )
            })?;
            read_svg(&path)?
        }
    };
    let art = svg_size(&svg).ok_or_else(|| {
        mlua::Error::RuntimeError("flat_svg_button 的 SVG 解析失败（拿不到画板尺寸）".to_owned())
    })?;
    if !(art.0.is_finite() && art.1.is_finite() && art.0 > 0.0 && art.1 > 0.0) {
        return Err(mlua::Error::RuntimeError(
            "flat_svg_button 的 SVG 画板尺寸不对".to_owned(),
        ));
    }
    let explicit_width = optional_positive(table, "w")?;
    let explicit_height = optional_positive(table, "h")?;
    let (width, height) = match (explicit_width, explicit_height) {
        (Some(width), Some(height)) => (width, height),
        (Some(width), None) => (width, width * art.1 / art.0),
        (None, Some(height)) => (height * art.0 / art.1, height),
        (None, None) => art,
    };
    let shape = match table
        .get::<Option<String>>("shape")?
        .as_deref()
        .unwrap_or("rect")
    {
        "rect" => ButtonShape::Rect,
        "round_rect" => ButtonShape::RoundRect {
            radius: number(table, "radius", 3.0)?.max(0.0),
        },
        "circle" => ButtonShape::Circle {
            radius: number(table, "radius", width.min(height) * 0.5)?.max(0.0),
        },
        "path" => ButtonShape::Path {
            commands: parse_path(table)?,
        },
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "flat_svg_button 的 shape 不认识：{other}（可用：rect / round_rect / circle / path）"
            )));
        }
    };
    Ok(Element::FlatSvgButton(FlatSvgButton {
        x: number(table, "x", 0.0)?,
        y: number(table, "y", 0.0)?,
        width,
        height,
        shape,
        svg,
        svg_size: art,
        icon_size: optional_positive(table, "icon_size")?,
        normal: button_colors(
            table,
            "normal",
            Color::rgba(0, 0, 0, 0),
            Color::rgb(0, 0, 0),
        )?,
        hovered: button_colors(
            table,
            "hovered",
            Color::rgba(0, 0, 0, 0x1F),
            Color::rgb(0, 0, 0),
        )?,
        pressed: button_colors(
            table,
            "pressed",
            Color::rgba(0, 0, 0, 0x33),
            Color::rgb(0, 0, 0),
        )?,
        disabled: button_colors(
            table,
            "disabled",
            Color::rgba(0, 0, 0, 0),
            Color::rgb(0, 0, 0),
        )?,
        state: ButtonState::Normal,
        enabled: table.get::<Option<bool>>("enabled")?.unwrap_or(true),
        text: None,
        shadow: None,
        show_shadow: false,
        default_button: None,
        region_name: table.get::<Option<String>>("name")?.unwrap_or_default(),
    }))
}

/// `text_button`：背景形状 + 文本 + 自动区域；文本按钮也复用扁平按钮的按下 / 悬停状态。
fn parse_text_button(table: &mlua::Table) -> mlua::Result<Element> {
    let text: String = table.get::<Option<String>>("text")?.unwrap_or_default();
    if text.chars().count() > MAX_TEXT {
        return Err(mlua::Error::RuntimeError(format!(
            "text_button 的文本最多 {MAX_TEXT} 个字符"
        )));
    }
    let font = table.get::<Option<mlua::Table>>("font")?;
    let size = font
        .as_ref()
        .and_then(|font| font.get::<Option<f32>>("size").ok().flatten())
        .unwrap_or(14.0)
        .clamp(1.0, 256.0);
    let family = font
        .as_ref()
        .and_then(|font| font.get::<Option<String>>("family").ok().flatten())
        .map(|family| family.trim().to_owned())
        .filter(|family| !family.is_empty());
    let weight = font
        .as_ref()
        .and_then(|font| font.get::<Option<u16>>("weight").ok().flatten())
        .unwrap_or(400);
    if !(100..=900).contains(&weight) {
        return Err(mlua::Error::RuntimeError(format!(
            "text_button 的 font.weight 要在 100–900，现在是 {weight}"
        )));
    }
    let italic = font
        .as_ref()
        .and_then(|font| font.get::<Option<bool>>("italic").ok().flatten())
        .unwrap_or(false);

    let background = table.get::<Option<mlua::Table>>("background")?;
    let shape_name = background
        .as_ref()
        .and_then(|background| background.get::<Option<String>>("shape").ok().flatten())
        .unwrap_or_else(|| "round_rect".to_owned());
    let background_color = background
        .as_ref()
        .map(|background| color(background, "color", false))
        .transpose()?
        .flatten()
        .unwrap_or(Color::rgb(0xFF, 0xFF, 0xFF));
    let radius = background
        .as_ref()
        .and_then(|background| background.get::<Option<f32>>("radius").ok().flatten())
        .unwrap_or(3.0)
        .max(0.0);

    let (text_width, text_height) = text_button_extent(&text, size);
    let padding_x = 12.0;
    let padding_y = 6.0;
    let min_width = text_width + padding_x * 2.0;
    let min_height = text_height + padding_y * 2.0;
    let mut width = optional_positive(table, "w")?
        .unwrap_or(min_width)
        .max(min_width);
    let mut height = optional_positive(table, "h")?
        .unwrap_or(min_height)
        .max(min_height);
    if shape_name == "circle" {
        let diameter = width.max(height).max(min_width.hypot(min_height));
        width = diameter;
        height = diameter;
    }
    let shape = match shape_name.as_str() {
        "rect" => ButtonShape::Rect,
        "round_rect" => ButtonShape::RoundRect { radius },
        "circle" => ButtonShape::Circle {
            radius: width.min(height) * 0.5,
        },
        "path" => ButtonShape::Path {
            commands: parse_path(table)?,
        },
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "text_button 的 background.shape 不认识：{other}（可用：rect / round_rect / circle / path）"
            )));
        }
    };

    let shadow = table.get::<Option<mlua::Table>>("shadow")?;
    let shadow_color = shadow
        .as_ref()
        .map(|shadow| color(shadow, "color", false))
        .transpose()?
        .flatten()
        .unwrap_or(Color::rgba(0, 0, 0, 0x5A));
    let offset = shadow
        .as_ref()
        .and_then(|shadow| shadow.get::<Option<mlua::Table>>("offset").ok().flatten());
    let offset_x = offset
        .as_ref()
        .and_then(|offset| offset.get::<Option<f32>>("x").ok().flatten())
        .unwrap_or(2.0);
    let offset_y = offset
        .as_ref()
        .and_then(|offset| offset.get::<Option<f32>>("y").ok().flatten())
        .unwrap_or(6.0);

    let text_color = color(table, "text_color", false)?.unwrap_or(Color::rgb(0x1F, 0x23, 0x29));
    let normal = text_button_colors(table, "normal", background_color, text_color)?;
    let hovered = text_button_colors(table, "hovered", normal.background, normal.svg)?;
    let pressed = text_button_colors(table, "pressed", normal.background, normal.svg)?;
    let disabled = text_button_colors(table, "disabled", normal.background, normal.svg)?;
    let enabled = table.get::<Option<bool>>("enabled")?.unwrap_or(true);
    let show_shadow = table.get::<Option<bool>>("show_shadow")?.unwrap_or(false);
    let default_button = match table.get::<Option<String>>("default_button")?.as_deref() {
        None | Some("null") => None,
        Some("escape") => Some(DefaultButton::Escape),
        Some("enter") => Some(DefaultButton::Enter),
        Some(other) => {
            return Err(mlua::Error::RuntimeError(format!(
                "text_button 的 default_button 只能是 null / escape / enter，现在是 {other}"
            )));
        }
    };
    let text = ButtonText {
        text,
        color: normal.svg,
        family,
        size,
        weight,
        italic,
    };
    Ok(Element::FlatSvgButton(FlatSvgButton {
        x: number(table, "x", 0.0)?,
        y: number(table, "y", 0.0)?,
        width,
        height,
        shape,
        svg: String::new(),
        svg_size: (width, height),
        icon_size: None,
        normal,
        hovered,
        pressed,
        disabled,
        state: ButtonState::Normal,
        enabled,
        text: Some(text),
        shadow: Some(ButtonShadow {
            color: shadow_color,
            offset_x,
            offset_y,
        }),
        show_shadow,
        default_button,
        region_name: table.get::<Option<String>>("name")?.unwrap_or_default(),
    }))
}

/// 文本按钮某一状态的颜色：`{ background, text }`；`text_color` / `svg` 也认。
fn text_button_colors(
    table: &mlua::Table,
    key: &str,
    default_background: Color,
    default_text: Color,
) -> mlua::Result<ButtonColors> {
    let Some(state) = table.get::<Option<mlua::Table>>(key)? else {
        return Ok(ButtonColors {
            background: default_background,
            svg: default_text,
        });
    };
    let text = color(&state, "text", false)?
        .or(color(&state, "text_color", false)?)
        .or(color(&state, "svg", false)?)
        .unwrap_or(default_text);
    Ok(ButtonColors {
        background: color(&state, "background", false)?.unwrap_or(default_background),
        svg: text,
    })
}

/// `list_box` 的直接内容形式：`rows = { { height, elements = { … } }, … }`。
///
/// 页面树里的 `list_box` 由 `page_layout` 先展开成这个形状；这里只负责几何和嵌套元素。
fn allow_select(table: &mlua::Table, _rows: usize) -> mlua::Result<bool> {
    table
        .get::<Option<bool>>("allow_select")
        .map(|value| value.unwrap_or(false))
}

fn list_box_align(table: &mlua::Table) -> mlua::Result<ListBoxAlign> {
    Ok(match table.get::<Option<String>>("align")?.as_deref() {
        None | Some("center") => ListBoxAlign::Center,
        Some("left") => ListBoxAlign::Left,
        Some("right") => ListBoxAlign::Right,
        Some(other) => {
            return Err(mlua::Error::RuntimeError(format!(
                "list_box.align 无法识别：{other}（left / center / right）"
            )));
        }
    })
}

fn selected_index(table: &mlua::Table, rows: usize) -> mlua::Result<i32> {
    let allow = allow_select(table, rows)?;
    let explicit = table.get::<Option<i32>>("selected_index")?;
    if !allow {
        if explicit.unwrap_or(-2) != -2 {
            return Err(mlua::Error::RuntimeError(
                "allow_select = false 时 selected_index 只能是 -2".to_owned(),
            ));
        }
        return Ok(-2);
    }
    let index = explicit.unwrap_or(-1);
    if index < -1 || index >= rows as i32 {
        return Err(mlua::Error::RuntimeError(format!(
            "selected_index = {index} 超出 -1..{}",
            rows as i32 - 1
        )));
    }
    Ok(index)
}

fn parse_list_box(
    table: &mlua::Table,
    images: &mut ImageCache,
    depth: usize,
) -> mlua::Result<Element> {
    let window = parse_list_box_window(table, images, depth, None)?;
    let width = positive(table, "w", "width")?;
    let height = positive(table, "h", "height")?;
    let allow_select = allow_select(table, window.row_count)?;
    Ok(Element::ListBox(ListBox {
        x: number(table, "x", 0.0)?,
        y: number(table, "y", 0.0)?,
        width,
        height,
        radius: number(table, "radius", 3.0)?.max(0.0),
        fill: color(table, "fill", false)?.or(color(table, "back_color", false)?),
        edge_color: color(table, "edge_color", false)?
            .or(color(table, "color", false)?)
            .unwrap_or(Color::rgba(0xD2, 0xD2, 0xD2, 0xFF)),
        edge_width: number(table, "edge_width", 1.0)?.max(0.0),
        content_gap: number(table, "the_gap_between_border_and_content", 2.0)?.max(0.0),
        gap: number(table, "gap", 0.0)?.max(0.0),
        auto_item_gap_averaging: table
            .get::<Option<bool>>("auto_item_gap_averaging")?
            .unwrap_or(true),
        align: list_box_align(table)?,
        rows: window.rows,
        row_count: window.row_count,
        scroll_offset: window.scroll_offset,
        content_width: 0.0,
        h_scroll_offset: 0.0,
        content_height: window.content_height,
        allow_select,
        selected_index: selected_index(table, window.row_count)?,
        auto_center_selected: allow_select
            && table
                .get::<Option<bool>>("auto_center_selected")?
                .unwrap_or(false),
        hovered_index: None,
        checkbox: None,
        region_name: table.get::<Option<String>>("name")?.unwrap_or_default(),
    }))
}

fn parse_list_box_window(
    table: &mlua::Table,
    images: &mut ImageCache,
    depth: usize,
    scroll_offset: Option<f32>,
) -> mlua::Result<ListBoxWindow> {
    if depth >= MAX_PANEL_DEPTH {
        return Err(mlua::Error::RuntimeError(format!(
            "list_box 嵌套超过 {MAX_PANEL_DEPTH} 层"
        )));
    }
    let mut rows = Vec::new();
    let gap = number(table, "gap", 0.0)?.max(0.0);
    let mut content_height: f32 = 0.0;
    let mut visible_top: f32 = 0.0;
    if let Some(list) = table.get::<Option<mlua::Table>>("rows")? {
        for (fallback_index, row) in list.sequence_values::<mlua::Table>().enumerate() {
            let row = row?;
            let index = row.get::<Option<usize>>("index")?.unwrap_or(fallback_index);
            let height = optional_positive(&row, "height")?.unwrap_or(0.0);
            if height <= 0.0 {
                return Err(mlua::Error::RuntimeError(
                    "list_box 的每一行都要有正的 height".to_owned(),
                ));
            }
            let mut elements = Vec::new();
            let mut hits = Vec::new();
            if let Some(children) = row.get::<Option<mlua::Table>>("elements")? {
                for child in children.sequence_values::<mlua::Table>() {
                    let child = child?;
                    let handlers = parse_handlers(&child)?;
                    let child_type = child.get::<Option<String>>("type")?;
                    let text_control =
                        matches!(child_type.as_deref(), Some("text_edit" | "text_box"));
                    if (!handlers.is_empty() || text_control)
                        && matches!(
                            child_type.as_deref(),
                            Some("flat_svg_button" | "text_button" | "text_edit" | "text_box")
                        )
                    {
                        let x = number(&child, "x", 0.0)?;
                        let y = number(&child, "y", 0.0)?;
                        let width = number(&child, "w", 0.0)?;
                        let height = number(&child, "h", 0.0)?;
                        if width > 0.0 && height > 0.0 {
                            hits.push(ListBoxHit {
                                shape: HitShape::Rect(HitRect::new(x, y, width, height)),
                                control: child.get::<Option<String>>("name")?.unwrap_or_default(),
                                handlers,
                                element: elements.len(),
                            });
                        }
                    }
                    elements.push(parse_element(&child, images, depth + 1)?);
                }
            }
            let selected_elements =
                if let Some(states) = row.get::<Option<mlua::Table>>("states")? {
                    states
                        .get::<Option<mlua::Table>>(2)?
                        .map(|table| parse_list_box_row_elements(&table, images, depth + 1))
                        .transpose()?
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
            let hovered_elements = if let Some(states) = row.get::<Option<mlua::Table>>("states")? {
                states
                    .get::<Option<mlua::Table>>(3)?
                    .map(|table| parse_list_box_row_elements(&table, images, depth + 1))
                    .transpose()?
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let top = row.get::<Option<f32>>("top")?.unwrap_or(visible_top);
            visible_top = top + height + gap;
            content_height = content_height.max(top + height);
            rows.push(ListBoxRow {
                index,
                top,
                height,
                width: row.get::<Option<f32>>("width")?.unwrap_or(0.0).max(0.0),
                key: row.get::<Option<String>>("key")?,
                elements,
                selected_elements,
                hovered_elements,
                selected: false,
                checkbox_progress: 0.0,
                hits,
                background: None,
                selected_background: None,
                hovered_background: None,
            });
        }
    }
    let computed_height =
        content_height.max((visible_top - if rows.is_empty() { 0.0 } else { gap }).max(0.0));
    let row_count = table
        .get::<Option<usize>>("row_count")?
        .unwrap_or(rows.len())
        .max(rows.len());
    let content_height = table
        .get::<Option<f32>>("content_height")?
        .unwrap_or(computed_height)
        .max(computed_height);
    let scroll_offset = scroll_offset
        .unwrap_or(table.get::<Option<f32>>("scroll_offset")?.unwrap_or(0.0))
        .max(0.0);
    rows.sort_by_key(|row| row.index);
    Ok(ListBoxWindow {
        rows,
        row_count,
        content_height,
        scroll_offset,
    })
}

/// 文本按钮的文本范围（宽取最宽一行，高取行数 × 行高）。
fn parse_list_box_row_elements(
    elements: &mlua::Table,
    images: &mut ImageCache,
    depth: usize,
) -> mlua::Result<Vec<Element>> {
    let mut parsed = Vec::new();
    for child in elements.sequence_values::<mlua::Table>() {
        parsed.push(parse_element(&child?, images, depth)?);
    }
    Ok(parsed)
}

fn text_button_extent(text: &str, size: f32) -> (f32, f32) {
    let measure = PARSE_MEASURE.with(|slot| slot.borrow().clone());
    let line_height = size * 1.25;
    let mut width = 0.0_f32;
    let mut lines = 0;
    for line in text.split('\n') {
        lines += 1;
        let line_width = measure
            .as_ref()
            .and_then(|measure| measure(line, size, 0.0, crate::runtime::MeasureFont::Candidate))
            .map(|(width, _)| width)
            .unwrap_or_else(|| line.chars().count() as f32 * size * 0.6);
        width = width.max(line_width);
    }
    (width, lines.max(1) as f32 * line_height)
}

/// `text_edit`：背景胶囊 + 可选 SVG + Windowless RichEdit 承载的文本区。
/// 控件名是不是一个 `text_list`（`clear` / `get_selected_index` / `set_selected_index` 按它分派）。
fn is_text_list(id: WindowId, name: &str) -> bool {
    TEXT_LISTS.with(|lists| lists.borrow().contains_key(&(id, name.to_owned())))
}

/// 设置 `text_list` 的选中项（0 起的原下标；`-1` 清空）；越界返回 `false`。
fn set_text_list_selected(
    id: WindowId,
    requests: &Rc<RefCell<Vec<Request>>>,
    name: &str,
    index: i32,
) -> bool {
    let len = cached_text_list_items(id, name).len() as i32;
    if index < -1 || index >= len {
        return false;
    }
    mutate_text_list(id, requests, name, |entry| {
        entry.selected = (index >= 0).then_some(index as usize);
    })
}

/// 脚本侧 `text_list` 的选中项（0 起的原下标；没选中是 -1）。
/// 名字不是 `text_list` 时返回 `None`，让 `get_selected_index` 走列表盒那条老路。
fn text_list_selected(id: WindowId, name: &str) -> Option<i32> {
    TEXT_LISTS.with(|lists| {
        lists
            .borrow()
            .get(&(id, name.to_owned()))
            .map(|entry| entry.selected.map_or(-1, |index| index as i32))
    })
}

/// 脚本侧 `text_list` 的副本（按窗口 + 控件名）。
fn cached_text_list_items(id: WindowId, name: &str) -> Vec<String> {
    TEXT_LISTS.with(|lists| {
        lists
            .borrow()
            .get(&(id, name.to_owned()))
            .map(|entry| entry.items.clone())
            .unwrap_or_default()
    })
}

/// 改一个 `text_list` 的副本，按新项目重算列表元素并推给 UI 线程。
fn mutate_text_list(
    id: WindowId,
    requests: &Rc<RefCell<Vec<Request>>>,
    name: &str,
    mutate: impl FnOnce(&mut CachedTextList),
) -> bool {
    let list = TEXT_LISTS.with(|lists| {
        let mut lists = lists.borrow_mut();
        let entry = lists.get_mut(&(id, name.to_owned()))?;
        mutate(entry);
        let visible = visible_items(&entry.items, &entry.query, entry.sort);
        let mut measure = text_list_measure(entry.measure.clone());
        let height = if entry.auto_height {
            let measured = cloud_ui_render::text_list_measured_width(
                &entry.style,
                &entry.items,
                &visible,
                &mut measure,
            );
            cloud_ui_render::text_list_auto_height(
                &entry.style,
                visible.len(),
                entry.width,
                measured,
            )
        } else {
            entry.height
        };
        Some(build_text_list(
            &entry.style,
            &entry.items,
            &visible,
            entry.selected,
            None,
            0.0,
            entry.h_scroll,
            (entry.x, entry.y, entry.width, height),
            name,
            &mut measure,
        ))
    });
    let Some(list) = list else {
        return false;
    };
    requests.borrow_mut().push(Request::SetTextList {
        id,
        name: name.to_owned(),
        list,
    });
    true
}

/// 清空一个 `text_list`；控件名不是列表时返回 `false`（让 `clear` 走文本编辑那条老路）。
fn clear_text_list(id: WindowId, name: &str, requests: &Rc<RefCell<Vec<Request>>>) -> bool {
    let is_list = TEXT_LISTS.with(|lists| lists.borrow().contains_key(&(id, name.to_owned())));
    if !is_list {
        return false;
    }
    if !cached_text_list_items(id, name).is_empty() {
        mutate_text_list(id, requests, name, |entry| {
            entry.items.clear();
            entry.selected = None;
        });
    }
    true
}

/// 给窗口句柄装 `text_list` 的增删查改方法（项目序号一律 1 起，与 Lua 数组一致）。
fn install_text_list_methods(
    lua: &mlua::Lua,
    handle: &mlua::Table,
    id: WindowId,
    requests: &Rc<RefCell<Vec<Request>>>,
) -> mlua::Result<()> {
    let add_requests = requests.clone();
    handle.set(
        "add_item",
        lua.create_function(
            move |_, (_this, name, value): (mlua::Table, String, mlua::Value)| {
                let mlua::Value::String(text) = value else {
                    return Ok(());
                };
                let text = text.to_str()?.to_owned();
                mutate_text_list(id, &add_requests, &name, |entry| entry.items.push(text));
                Ok(())
            },
        )?,
    )?;

    let adds_requests = requests.clone();
    handle.set(
        "add_items",
        lua.create_function(
            move |_, (_this, name, values): (mlua::Table, String, mlua::Value)| {
                let mlua::Value::Table(values) = values else {
                    return Ok(());
                };
                let mut added = Vec::new();
                for value in values.sequence_values::<mlua::Value>() {
                    if let mlua::Value::String(text) = value? {
                        added.push(text.to_str()?.to_owned());
                    }
                }
                if added.is_empty() {
                    return Ok(());
                }
                mutate_text_list(id, &adds_requests, &name, |entry| entry.items.extend(added));
                Ok(())
            },
        )?,
    )?;

    let remove_requests = requests.clone();
    handle.set(
        "remove_item",
        lua.create_function(move |_, (_this, name, index): (mlua::Table, String, i64)| {
            if index < 1 {
                return Ok(());
            }
            let index = index as usize - 1;
            if index >= cached_text_list_items(id, &name).len() {
                return Ok(());
            }
            mutate_text_list(id, &remove_requests, &name, |entry| {
                entry.items.remove(index);
                entry.selected = match entry.selected {
                    Some(selected) if selected == index => None,
                    Some(selected) if selected > index => Some(selected - 1),
                    other => other,
                };
            });
            Ok(())
        })?,
    )?;

    handle.set(
        "find_item",
        lua.create_function(
            move |_, (_this, name, text): (mlua::Table, String, String)| {
                Ok(cached_text_list_items(id, &name)
                    .iter()
                    .position(|item| item == &text)
                    .map(|index| index + 1))
            },
        )?,
    )?;

    handle.set(
        "query_item",
        lua.create_function(
            move |_, (_this, name, text): (mlua::Table, String, String)| {
                Ok(cached_text_list_items(id, &name)
                    .iter()
                    .any(|item| item == &text))
            },
        )?,
    )?;

    let update_requests = requests.clone();
    handle.set(
        "update_item",
        lua.create_function(
            move |_, (_this, name, index, value): (mlua::Table, String, i64, mlua::Value)| {
                let mlua::Value::String(text) = value else {
                    return Ok(());
                };
                if index < 1 {
                    return Ok(());
                }
                let index = index as usize - 1;
                let text = text.to_str()?.to_owned();
                let current = cached_text_list_items(id, &name);
                if current.get(index) == Some(&text) || index >= current.len() {
                    return Ok(());
                }
                mutate_text_list(id, &update_requests, &name, |entry| {
                    if index < entry.items.len() {
                        entry.items[index] = text;
                    }
                });
                Ok(())
            },
        )?,
    )?;

    let replace_requests = requests.clone();
    handle.set(
        "replace_item",
        lua.create_function(
            move |_, (_this, name, old, new): (mlua::Table, String, String, String)| {
                let Some(index) = cached_text_list_items(id, &name)
                    .iter()
                    .position(|item| item == &old)
                else {
                    return Ok(());
                };
                mutate_text_list(id, &replace_requests, &name, |entry| {
                    if index < entry.items.len() {
                        entry.items[index] = new;
                    }
                });
                Ok(())
            },
        )?,
    )?;

    handle.set(
        "export_to_array",
        lua.create_function(move |lua, (_this, name): (mlua::Table, String)| {
            let array = lua.create_table()?;
            for (index, item) in cached_text_list_items(id, &name).iter().enumerate() {
                array.set(index + 1, item.clone())?;
            }
            Ok(array)
        })?,
    )?;

    handle.set(
        "get_item_amount",
        lua.create_function(move |_, (_this, name): (mlua::Table, String)| {
            Ok(cached_text_list_items(id, &name).len())
        })?,
    )?;

    let handle_requests = requests.clone();
    handle.set(
        "text_list",
        lua.create_function(move |lua, (_this, name): (mlua::Table, String)| {
            let list = lua.create_table()?;
            let properties = lua.create_table()?;

            let index_name = name.clone();
            properties.set(
                "__index",
                lua.create_function(move |_, (this, key): (mlua::Table, String)| {
                    match key.as_str() {
                        "item_amount" => Ok(mlua::Value::Integer(
                            cached_text_list_items(id, &index_name).len() as i64,
                        )),
                        "selected_index" => Ok(mlua::Value::Integer(
                            text_list_selected(id, &index_name).unwrap_or(-1) as i64,
                        )),
                        _ => this.raw_get(key),
                    }
                })?,
            )?;

            let set_name = name.clone();
            let set_requests = handle_requests.clone();
            properties.set(
                "__newindex",
                lua.create_function(
                    move |_, (this, key, value): (mlua::Table, String, mlua::Value)| {
                        if key == "selected_index" {
                            let index = value.as_i64().ok_or_else(|| {
                                mlua::Error::RuntimeError(
                                    "text_list.selected_index 需要整数".to_owned(),
                                )
                            })? as i32;
                            if !set_text_list_selected(id, &set_requests, &set_name, index) {
                                return Err(mlua::Error::RuntimeError(format!(
                                    "text_list.selected_index = {index} 越界"
                                )));
                            }
                        } else {
                            this.raw_set(key, value)?;
                        }
                        Ok(())
                    },
                )?,
            )?;
            list.set_metatable(Some(properties))?;
            Ok(list)
        })?,
    )?;
    Ok(())
}

/// `text_list`：一组字符串的叶子列表（不是容器）。行内只有文本；模糊查询 / 排序在
/// [`cloud_ui_render::visible_items`] 里做，和 `cloud-ui::view` 共用同一套顺序。
fn parse_text_list(table: &mlua::Table) -> mlua::Result<Element> {
    let mut style = TextListStyle {
        width: None,
        row_height: optional_positive(table, "item_height")?
            .or(optional_positive(table, "row_height")?)
            .unwrap_or(26.0)
            .max(1.0),
        height: None,
        auto_height: true,
        max_visible_items: 0,
        gap: number(table, "gap", 2.0)?.max(0.0),
        content_gap: number(table, "the_gap_between_border_and_content", 4.0)?.max(0.0),
        radius: number(table, "radius", 6.0)?.max(0.0),
        fill: color(table, "fill", false)?.or(color(table, "back_color", false)?),
        edge_color: color(table, "edge_color", false)?
            .unwrap_or(Color::rgba(0xD2, 0xD2, 0xD2, 0xFF)),
        edge_width: number(table, "edge_width", 1.0)?.max(0.0),
        show_border: table.get::<Option<bool>>("show_border")?.unwrap_or(true),
        padding_x: number(table, "padding_x", 10.0)?.max(0.0),
        row_radius: number(table, "row_radius", 5.0)?.max(0.0),
        size: optional_size(table, "size")?
            .or(optional_size(table, "font_size")?)
            .unwrap_or(14.0),
        font: table
            .get::<Option<String>>("font")?
            .as_deref()
            .and_then(FontSlot::from_name)
            .unwrap_or(FontSlot::Candidate),
        text: color(table, "color", false)?.unwrap_or(Color::rgb(0xEC, 0xEC, 0xF2)),
        selection: color(table, "selection", false)?.unwrap_or(Color::rgb(0x30, 0x6C, 0xDC)),
        selection_text: color(table, "selection_text", false)?
            .unwrap_or(Color::rgb(0xFF, 0xFF, 0xFF)),
        hover: color(table, "hover", false)?.unwrap_or(Color::rgb(0x2D, 0x2D, 0x38)),
        allow_text_wrapping: table
            .get::<Option<bool>>("allow_text_wrapping")?
            .unwrap_or(true),
    };
    let items = text_list_items(table)?;
    let query = table.get::<Option<String>>("query")?.unwrap_or_default();
    let sort = table.get::<Option<bool>>("sort")?.unwrap_or(false);
    let shown = visible_items(&items, &query, sort);
    let allow_select = table.get::<Option<bool>>("allow_select")?.unwrap_or(true);
    let selected = table
        .get::<Option<usize>>("selected")?
        .filter(|index| *index < items.len());
    let explicit_height = optional_positive(table, "h")?;
    // v2 页面树会把量好的 `h` 写进 payload，另外带一个 `auto_height` 标记说明它是不是自动高度。
    let auto_height = table
        .get::<Option<bool>>("auto_height")?
        .unwrap_or(explicit_height.is_none());
    style.auto_height = auto_height;
    let height = explicit_height.unwrap_or(0.0);
    let name = table.get::<Option<String>>("name")?.unwrap_or_default();
    let x = number(table, "x", 0.0)?;
    let y = number(table, "y", 0.0)?;
    let width = positive(table, "w", "width")?;
    let h_scroll = number(table, "h_scroll_offset", 0.0)?.max(0.0);
    let measure = PARSE_MEASURE.with(|slot| slot.borrow().clone());
    let mut measure_text = text_list_measure(measure.clone());
    let height = if auto_height {
        let measured =
            cloud_ui_render::text_list_measured_width(&style, &items, &shown, &mut measure_text);
        cloud_ui_render::text_list_auto_height(&style, shown.len(), width, measured)
    } else {
        height
    };
    PARSED_TEXT_LISTS.with(|lists| {
        lists.borrow_mut().push((
            name.clone(),
            CachedTextList {
                items: items.clone(),
                query: query.clone(),
                sort,
                style,
                x,
                y,
                width,
                height,
                auto_height,
                selected,
                h_scroll,
                measure,
            },
        ));
    });
    let mut list = build_text_list(
        &style,
        &items,
        &shown,
        selected,
        None,
        number(table, "scroll_offset", 0.0)?.max(0.0),
        h_scroll,
        (x, y, width, height),
        &name,
        &mut measure_text,
    );
    if !allow_select {
        list.allow_select = false;
        list.selected_index = -1;
        list.hovered_index = None;
    }
    Ok(Element::ListBox(list))
}

/// `text_list` 行宽用的量尺：优先用脚本侧量尺，没有就按字号估算。
fn text_list_measure(
    measure: Option<crate::runtime::LayoutMeasureHook>,
) -> impl FnMut(&str, FontSlot, f32) -> (f32, f32) {
    move |text, slot, size| {
        let font = match slot {
            FontSlot::Pinyin => crate::runtime::MeasureFont::Pinyin,
            FontSlot::ItemNumber => crate::runtime::MeasureFont::ItemNumber,
            FontSlot::Translate => crate::runtime::MeasureFont::Translate,
            FontSlot::Candidate => crate::runtime::MeasureFont::Candidate,
        };
        measure
            .as_ref()
            .and_then(|measure| measure(text, size, 0.0, font))
            .unwrap_or_else(|| (text.chars().count() as f32 * size * 0.6, size * 1.25))
    }
}

/// 一个 Lua 数组里的字符串项；数字 / 布尔也转成文本，其它类型跳过。
fn sequence_items(table: &mlua::Table) -> mlua::Result<Vec<String>> {
    let mut texts = Vec::new();
    for item in table.sequence_values::<mlua::Value>() {
        match item? {
            mlua::Value::String(text) => texts.push(text.to_str()?.to_owned()),
            mlua::Value::Integer(number) => texts.push(number.to_string()),
            mlua::Value::Number(number) => texts.push(number.to_string()),
            mlua::Value::Boolean(flag) => texts.push(flag.to_string()),
            _ => {}
        }
    }
    Ok(texts)
}

/// `text_list.items`：字符串数组；数字 / 布尔也转成文本，其它类型跳过。
fn text_list_items(table: &mlua::Table) -> mlua::Result<Vec<String>> {
    let Some(items) = table.get::<Option<mlua::Table>>("items")? else {
        return Ok(Vec::new());
    };
    let mut texts = Vec::new();
    for item in items.sequence_values::<mlua::Value>() {
        match item? {
            mlua::Value::String(text) => texts.push(text.to_str()?.to_owned()),
            mlua::Value::Integer(number) => texts.push(number.to_string()),
            mlua::Value::Number(number) => texts.push(number.to_string()),
            mlua::Value::Boolean(flag) => texts.push(flag.to_string()),
            _ => {}
        }
    }
    Ok(texts)
}

fn parse_text_edit(table: &mlua::Table) -> mlua::Result<Element> {
    let width = positive(table, "w", "width")?;
    let height = positive(table, "h", "height")?;
    let (svg, svg_size, svg_align) = match table.get::<Option<String>>("svg")? {
        Some(source) => {
            let size = svg_size(&source).ok_or_else(|| {
                mlua::Error::RuntimeError("text_edit 的 SVG 解析失败（拿不到画板尺寸）".to_owned())
            })?;
            (Some(source), size, parse_svg_align(table)?)
        }
        None => {
            if let Some(path) = table.get::<Option<String>>("svg_path")? {
                let source = read_svg(&path)?;
                let size = svg_size(&source).ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "text_edit 的 SVG 文件解析失败（拿不到画板尺寸）".to_owned(),
                    )
                })?;
                (Some(source), size, parse_svg_align(table)?)
            } else {
                (None, (height, height), SvgAlign::Left)
            }
        }
    };
    let (border_width, border_width_fixed) = parse_edit_border(table)?;
    let font_size = table
        .get::<Option<f32>>("font_size")?
        .or(table.get::<Option<f32>>("size")?)
        .map(|size| size.clamp(1.0, 256.0));
    let font_flag = table.get::<Option<u8>>("font_flag")?.unwrap_or(0);
    if font_flag & !0x0F != 0 {
        return Err(mlua::Error::RuntimeError(format!(
            "font_flag 只能是 0–15 的组合（1 加粗 / 2 斜体 / 4 下划线 / 8 删除线），现在是 {font_flag}"
        )));
    }
    let font_name = table
        .get::<Option<String>>("font_name")?
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty());
    Ok(Element::TextEdit(TextEdit {
        x: number(table, "x", 0.0)?,
        y: number(table, "y", 0.0)?,
        width,
        height,
        radius: number(table, "radius", height * 0.5)?.max(0.0),
        fill: color(table, "back_color", false)?.or(color(table, "fill", false)?),
        border: color(table, "edge_color", false)?.or(color(table, "color", false)?),
        border_width,
        border_width_fixed,
        svg,
        svg_size,
        svg_align,
        svg_tint: color(table, "fill_color", false)?.or(color(table, "svg_color", false)?),
        selection_background: color(table, "sel_back_color", false)?.or(color(
            table,
            "selection_background",
            false,
        )?),
        selection_color: color(table, "sel_text_color", false)?.or(color(
            table,
            "selection_color",
            false,
        )?),
        caret_color: color(table, "cursor_color", false)?.or(color(table, "caret_color", false)?),
        text_color: color(table, "text_color", false)?,
        read_only: table.get::<Option<bool>>("read_only")?.unwrap_or(false),
        numeric_mode: table.get::<Option<bool>>("numeric_mode")?.unwrap_or(false),
        deselect_on_blur: table
            .get::<Option<bool>>("deselect_on_blur")?
            .unwrap_or(true),
        passkey: table
            .get::<Option<bool>>("passkey")?
            .or(table.get::<Option<bool>>("password")?)
            .unwrap_or(false),
        font_name,
        font_flag,
        handlers: parse_handlers(table)?,
        text: table.get::<Option<String>>("text")?.unwrap_or_default(),
        font: font_slot(table)?,
        size: font_size,
        region_name: table.get::<Option<String>>("name")?.unwrap_or_default(),
    }))
}

/// 编辑框边框：显式 `edge_width` / `border_width` 按点缩放；完全不写时固定 1 物理像素。
fn parse_edit_border(table: &mlua::Table) -> mlua::Result<(f32, bool)> {
    let edge = table.get::<Option<f32>>("edge_width")?;
    let legacy = if edge.is_none() {
        table.get::<Option<f32>>("border_width")?
    } else {
        None
    };
    match edge.or(legacy) {
        Some(width) => Ok((width.clamp(0.0, 16.0), false)),
        None => Ok((DEFAULT_BORDER_WIDTH, true)),
    }
}

fn parse_text_box(table: &mlua::Table) -> mlua::Result<Element> {
    let width = positive(table, "w", "width")?;
    let height = positive(table, "h", "height")?;
    let (border_width, border_width_fixed) = parse_edit_border(table)?;
    let font_size = table
        .get::<Option<f32>>("font_size")?
        .or(table.get::<Option<f32>>("size")?)
        .map(|size| size.clamp(1.0, 256.0));
    let font_flag = table.get::<Option<u8>>("font_flag")?.unwrap_or(0);
    if font_flag & !0x0F != 0 {
        return Err(mlua::Error::RuntimeError(format!(
            "font_flag 只能是 0–15 的组合（1 加粗 / 2 斜体 / 4 下划线 / 8 删除线），现在是 {font_flag}"
        )));
    }
    let font_name = table
        .get::<Option<String>>("font_name")?
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty());
    let line_spacing = table
        .get::<Option<u64>>("line_spacing")?
        .unwrap_or(8)
        .min(u16::MAX as u64) as u16;
    Ok(Element::TextBox(TextBox {
        x: number(table, "x", 0.0)?,
        y: number(table, "y", 0.0)?,
        width,
        height,
        radius: number(table, "radius", 6.0)?.max(0.0),
        fill: color(table, "back_color", false)?.or(color(table, "fill", false)?),
        border: color(table, "edge_color", false)?.or(color(table, "color", false)?),
        border_width,
        border_width_fixed,
        content_gap: number(table, "the_gap_between_border_and_content", 2.0)?.max(0.0),
        selection_background: color(table, "sel_back_color", false)?.or(color(
            table,
            "selection_background",
            false,
        )?),
        selection_color: color(table, "sel_text_color", false)?.or(color(
            table,
            "selection_color",
            false,
        )?),
        caret_color: color(table, "cursor_color", false)?.or(color(table, "caret_color", false)?),
        text_color: color(table, "text_color", false)?,
        read_only: table.get::<Option<bool>>("read_only")?.unwrap_or(false),
        deselect_on_blur: table
            .get::<Option<bool>>("deselect_on_blur")?
            .unwrap_or(true),
        auto_line_wrap: table.get::<Option<bool>>("auto_line_wrap")?.unwrap_or(true),
        line_spacing,
        font_name,
        font_flag,
        handlers: parse_handlers(table)?,
        text: table.get::<Option<String>>("text")?.unwrap_or_default(),
        font: font_slot(table)?,
        size: font_size,
        region_name: table.get::<Option<String>>("name")?.unwrap_or_default(),
        h_scroll: TextBoxScroll::default(),
        v_scroll: TextBoxScroll::default(),
    }))
}

/// `hscroll_bar` / `vscroll_bar`：整条背景胶囊 + 滑块胶囊；值域 `min_value..=max_value`。
fn parse_scroll_bar(table: &mlua::Table, axis: ScrollAxis) -> mlua::Result<Element> {
    let min = u64_value(table, "min_value", 0)?;
    let max = u64_value(table, "max_value", 100)?;
    if max < min {
        return Err(mlua::Error::RuntimeError(format!(
            "滚动条的 max_value（{max}）不能小于 min_value（{min}）"
        )));
    }
    let value = u64_value(table, "value", 0)?.clamp(min, max);
    let step = u64_value(table, "step", 1)?;
    if step == 0 {
        return Err(mlua::Error::RuntimeError(
            "滚动条的 step 不能为 0".to_owned(),
        ));
    }
    Ok(Element::ScrollBar(ScrollBar {
        x: number(table, "x", 0.0)?,
        y: number(table, "y", 0.0)?,
        width: optional_positive(table, "w")?.unwrap_or(8.0),
        height: optional_positive(table, "h")?.unwrap_or(8.0),
        background: color(table, "background_color", false)?
            .or(color(table, "back_color", false)?)
            .or(color(table, "background", false)?)
            .or(color(table, "color", false)?)
            .or(color(table, "fill", false)?),
        thumb: color(table, "thumb_color", false)?
            .or(color(table, "slider_color", false)?)
            .or(color(table, "thumb", false)?)
            .or(color(table, "highlight", false)?),
        axis,
        value,
        min,
        max,
        step,
        region_name: table.get::<Option<String>>("name")?.unwrap_or_default(),
    }))
}

/// 非负整数属性（Lua 数字可能是浮点；四舍五入后夹到 `u64`）。
fn u64_value(table: &mlua::Table, key: &str, default: u64) -> mlua::Result<u64> {
    let Some(value) = table.get::<Option<f64>>(key)? else {
        return Ok(default);
    };
    if !value.is_finite() || value < 0.0 {
        return Err(mlua::Error::RuntimeError(format!(
            "滚动条 {key} 要是非负数（现在是 {value}）"
        )));
    }
    Ok(value.round().min(u64::MAX as f64) as u64)
}

fn parse_svg_align(table: &mlua::Table) -> mlua::Result<SvgAlign> {
    match table
        .get::<Option<String>>("svg_align")?
        .as_deref()
        .unwrap_or("left")
    {
        "left" => Ok(SvgAlign::Left),
        "right" => Ok(SvgAlign::Right),
        other => Err(mlua::Error::RuntimeError(format!(
            "svg_align 不认识：{other}（可用：left / right）"
        ))),
    }
}

/// 按钮某一状态的颜色：`{ background = …, svg = … }`。
fn button_colors(
    table: &mlua::Table,
    key: &str,
    background: Color,
    svg: Color,
) -> mlua::Result<ButtonColors> {
    let Some(state) = table.get::<Option<mlua::Table>>(key)? else {
        return Ok(ButtonColors { background, svg });
    };
    Ok(ButtonColors {
        background: color(&state, "background", false)?.unwrap_or(background),
        svg: color(&state, "svg", false)?.unwrap_or(svg),
    })
}

/// `label`：一行文字，`runs` 里每段自带颜色。
fn parse_label(table: &mlua::Table) -> mlua::Result<Element> {
    let runs = table.get::<Option<mlua::Table>>("runs")?.ok_or_else(|| {
        mlua::Error::RuntimeError("label 缺 runs（每段 { text, color }）".to_owned())
    })?;
    let mut parsed = Vec::new();
    for entry in runs.sequence_values::<mlua::Table>() {
        if parsed.len() >= MAX_LABEL_RUNS {
            return Err(mlua::Error::RuntimeError(format!(
                "一个 label 最多 {MAX_LABEL_RUNS} 段文字"
            )));
        }
        let entry = entry?;
        let text: String = entry
            .get("text")
            .map_err(|_| mlua::Error::RuntimeError("label 的 runs 里有一段缺 text".to_owned()))?;
        check_text(&text)?;
        parsed.push(LabelRun {
            text,
            color: color(&entry, "color", false)?.unwrap_or(Color::rgb(0, 0, 0)),
        });
    }
    if parsed.is_empty() {
        return Err(mlua::Error::RuntimeError(
            "label 的 runs 不能是空的".to_owned(),
        ));
    }
    Ok(Element::Label(Label {
        x: number(table, "x", 0.0)?,
        y: number(table, "y", 0.0)?,
        size: number(table, "size", 16.0)?.clamp(1.0, 256.0),
        slot: font_slot(table)?,
        runs: parsed,
    }))
}

/// `text_block`：多行文本，统一颜色、行距可调；`auto_text_wrapping` 为真时按 `w` 折行。
fn parse_text_block(table: &mlua::Table) -> mlua::Result<Element> {
    let text: String = table
        .get("text")
        .map_err(|_| mlua::Error::RuntimeError("text_block 缺 text".to_owned()))?;
    check_text(&text)?;
    let size = number(table, "size", 16.0)?.clamp(1.0, 256.0);
    Ok(Element::TextBlock(TextBlock {
        x: number(table, "x", 0.0)?,
        y: number(table, "y", 0.0)?,
        size,
        slot: font_slot_or(table, FontSlot::ItemNumber)?,
        family: None,
        weight: 400,
        italic: false,
        line_spacing: number(table, "line_spacing", 2.0)?.clamp(-size * 2.0, size * 4.0),
        color: color(table, "color", false)?.unwrap_or(Color::rgb(0, 0, 0)),
        text,
        width: number(table, "w", 0.0)?.clamp(0.0, 100_000.0),
        auto_text_wrapping: table
            .get::<Option<bool>>("auto_text_wrapping")?
            .unwrap_or(false),
        max_lines: number(table, "max_lines", 0.0)?
            .round()
            .clamp(0.0, 10_000.0) as usize,
        ellipsis: table.get::<Option<bool>>("ellipsis")?.unwrap_or(true),
    }))
}

/// `static_shape`：`shape = "line" | "rect" | "round_rect" | "circle" | "path"`。
fn parse_static_shape(table: &mlua::Table) -> mlua::Result<Element> {
    let kind: String = table
        .get("shape")
        .map_err(|_| mlua::Error::RuntimeError("static_shape 缺 shape".to_owned()))?;
    let color = || {
        color(table, "color", true)?
            .ok_or_else(|| mlua::Error::RuntimeError("static_shape 缺 color".to_owned()))
    };
    let shape = match kind.as_str() {
        "line" => StaticShape::Line {
            from: point(table, "from")?,
            to: point(table, "to")?,
            thickness: number(table, "thickness", DEFAULT_LINE_WIDTH)?.max(0.5),
            color: color()?,
        },
        "rect" => StaticShape::Rect {
            x: number(table, "x", 0.0)?,
            y: number(table, "y", 0.0)?,
            width: positive(table, "w", "width")?,
            height: positive(table, "h", "height")?,
            color: color()?,
        },
        "round_rect" => StaticShape::RoundRect {
            x: number(table, "x", 0.0)?,
            y: number(table, "y", 0.0)?,
            width: positive(table, "w", "width")?,
            height: positive(table, "h", "height")?,
            radius: number(table, "radius", 6.0)?.max(0.0),
            color: color()?,
        },
        "circle" => StaticShape::Circle {
            cx: number(table, "cx", 0.0)?,
            cy: number(table, "cy", 0.0)?,
            radius: positive(table, "radius", "radius")?,
            color: color()?,
        },
        "path" => StaticShape::Path {
            commands: parse_path(table)?,
            color: color()?,
        },
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "static_shape 的 shape 不认识：{other}（可用：line / rect / round_rect / circle / path）"
            )));
        }
    };
    Ok(Element::StaticShape(shape))
}

/// `static_image`：`image` 给 `cloudime.image.load` 的句柄，或 `path` 给文件（PNG / BMP / JPG）。
fn parse_static_image(table: &mlua::Table, images: &mut ImageCache) -> mlua::Result<Element> {
    let image = match table.get::<mlua::Value>("image")? {
        mlua::Value::UserData(handle) => handle.borrow::<ImageHandle>()?.snapshot(),
        mlua::Value::Nil => {
            let path: String = table.get("path").map_err(|_| {
                mlua::Error::RuntimeError("static_image 缺 image 或 path".to_owned())
            })?;
            images.load(Path::new(&path))?
        }
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "static_image 的 image 要 cloudime.image.load 的句柄，给的是 {}",
                other.type_name()
            )));
        }
    };
    Ok(Element::StaticImage(StaticImage {
        x: number(table, "x", 0.0)?,
        y: number(table, "y", 0.0)?,
        width: optional_positive(table, "w")?.unwrap_or(image.width() as f32),
        height: optional_positive(table, "h")?.unwrap_or(image.height() as f32),
        image,
    }))
}

/// `panel`：容器 + 背景，`children` 里是面板内相对坐标的元素。
fn parse_panel(
    table: &mlua::Table,
    images: &mut ImageCache,
    depth: usize,
) -> mlua::Result<Element> {
    if depth >= MAX_PANEL_DEPTH {
        return Err(mlua::Error::RuntimeError(format!(
            "panel 最多套 {MAX_PANEL_DEPTH} 层"
        )));
    }
    let mut children = Vec::new();
    if let Some(list) = table.get::<Option<mlua::Table>>("children")? {
        for child in list.sequence_values::<mlua::Table>() {
            if children.len() >= MAX_ELEMENTS {
                return Err(mlua::Error::RuntimeError(format!(
                    "一个 panel 最多 {MAX_ELEMENTS} 个子控件"
                )));
            }
            children.push(parse_element(&child?, images, depth + 1)?);
        }
    }
    Ok(Element::Panel(Panel {
        x: number(table, "x", 0.0)?,
        y: number(table, "y", 0.0)?,
        width: positive(table, "w", "width")?,
        height: positive(table, "h", "height")?,
        radius: number(table, "radius", 6.0)?.max(0.0),
        // 缺省只画边缘：`#FFE0E0E0`、1 点；要填色才写 `fill`。
        color: color(table, "color", false)?.unwrap_or(Color::rgba(0xE0, 0xE0, 0xE0, 0xFF)),
        border_width: number(table, "border_width", DEFAULT_BORDER_WIDTH)?.clamp(0.0, 16.0),
        fill: color(table, "fill", false)?,
        children,
    }))
}

/// 单个控件允许的最大字符数（与 `text` 元素共用 [`MAX_TEXT`]）。
fn check_text(text: &str) -> mlua::Result<()> {
    if text.chars().count() > MAX_TEXT {
        return Err(mlua::Error::RuntimeError(format!(
            "一段文字最多 {MAX_TEXT} 个字符"
        )));
    }
    Ok(())
}

/// 控件与 `text` 元素共用的字体槽位解析（缺省 [`FontSlot::Candidate`]）。
fn font_slot(table: &mlua::Table) -> mlua::Result<FontSlot> {
    font_slot_or(table, FontSlot::Candidate)
}

/// 同上，但可以指定缺省槽位（`text_block` 缺省用序号字体）。
fn font_slot_or(table: &mlua::Table, default: FontSlot) -> mlua::Result<FontSlot> {
    match table.get::<Option<String>>("font")? {
        None => Ok(default),
        Some(name) => FontSlot::from_name(&name).ok_or_else(|| {
            mlua::Error::RuntimeError(format!(
                "font 不认识：{name}（可用：candidate / pinyin / item_number / translate）"
            ))
        }),
    }
}

/// 从文件读一段 SVG 文本（`svg` 元素的 `path`）。
fn read_svg(path: &str) -> mlua::Result<String> {
    let path = Path::new(path);
    let size = std::fs::metadata(path)
        .map_err(|error| {
            mlua::Error::RuntimeError(format!("svg 文件读不到：{}（{error}）", path.display()))
        })?
        .len();
    if size > MAX_SVG_BYTES {
        return Err(mlua::Error::RuntimeError(format!(
            "svg 文件太大：{}（{size} 字节，最多 {MAX_SVG_BYTES}）",
            path.display()
        )));
    }
    std::fs::read(path)
        .map_err(|error| {
            mlua::Error::RuntimeError(format!("svg 文件读不到：{}（{error}）", path.display()))
        })
        .and_then(|bytes| {
            String::from_utf8(bytes).map_err(|error| {
                mlua::Error::RuntimeError(format!(
                    "svg 文件不是 UTF-8：{}（{error}）",
                    path.display()
                ))
            })
        })
}

/// `path` 的 `commands`：`{ {"M", 0, 0}, {"L", 10, 0}, {"C", …}, {"Z"} }`。
fn parse_path(table: &mlua::Table) -> mlua::Result<Vec<PathCommand>> {
    let list: mlua::Table = table
        .get("commands")
        .map_err(|_| mlua::Error::RuntimeError("path 缺 commands".to_owned()))?;
    parse_path_commands(&list)
}

/// 路径命令数组 → [`PathCommand`]（`path` 元素与图像蒙版共用）。
fn parse_path_commands(list: &mlua::Table) -> mlua::Result<Vec<PathCommand>> {
    let mut commands = Vec::new();
    for entry in list.sequence_values::<mlua::Table>() {
        let entry = entry?;
        let verb: String = entry.get(1)?;
        let arg = |index: usize| -> mlua::Result<f32> {
            entry.get::<Option<f32>>(index)?.ok_or_else(|| {
                mlua::Error::RuntimeError(format!("路径命令 {verb} 缺第 {index} 个坐标"))
            })
        };
        commands.push(match verb.to_ascii_uppercase().as_str() {
            "M" => PathCommand::MoveTo(arg(2)?, arg(3)?),
            "L" => PathCommand::LineTo(arg(2)?, arg(3)?),
            "Q" => PathCommand::QuadTo(arg(2)?, arg(3)?, arg(4)?, arg(5)?),
            "C" => PathCommand::CubicTo(arg(2)?, arg(3)?, arg(4)?, arg(5)?, arg(6)?, arg(7)?),
            "Z" => PathCommand::Close,
            other => {
                return Err(mlua::Error::RuntimeError(format!(
                    "路径命令不认识：{other}（可用：M / L / Q / C / Z）"
                )));
            }
        });
    }
    if commands.is_empty() {
        return Err(mlua::Error::RuntimeError(
            "path 的 commands 是空的".to_owned(),
        ));
    }
    Ok(commands)
}

/// `show{ x = …, y = … }`：屏幕坐标（点）。两个都给才行。
fn parse_position(table: &mlua::Table) -> mlua::Result<(f32, f32)> {
    Ok((point_value(table, "x")?, point_value(table, "y")?))
}

fn point_value(table: &mlua::Table, key: &str) -> mlua::Result<f32> {
    table
        .get::<Option<f32>>(key)?
        .ok_or_else(|| mlua::Error::RuntimeError(format!("show 的位置要给全：缺 {key}")))
}

/// `from = { x = 0, y = 0 }`，也接受 `from = { 0, 0 }`。
fn point(table: &mlua::Table, key: &str) -> mlua::Result<(f32, f32)> {
    let value: mlua::Table = table
        .get(key)
        .map_err(|_| mlua::Error::RuntimeError(format!("line 元素缺 {key}（{{x, y}}）")))?;
    match (
        value.get::<Option<f32>>("x")?,
        value.get::<Option<f32>>("y")?,
    ) {
        (Some(x), Some(y)) => Ok((x, y)),
        _ => Ok((
            value
                .get::<Option<f32>>(1)?
                .ok_or_else(|| mlua::Error::RuntimeError(format!("{key} 缺 x 坐标")))?,
            value
                .get::<Option<f32>>(2)?
                .ok_or_else(|| mlua::Error::RuntimeError(format!("{key} 缺 y 坐标")))?,
        )),
    }
}

/// 数字字段：没写用 `default`。
fn number(table: &mlua::Table, key: &str, default: f32) -> mlua::Result<f32> {
    Ok(table.get::<Option<f32>>(key)?.unwrap_or(default))
}

/// 必给的正尺寸：先认 `first`（如 `w`），没有再认 `second`（如 `width`）。
fn positive(table: &mlua::Table, first: &str, second: &str) -> mlua::Result<f32> {
    let value = table
        .get::<Option<f32>>(first)?
        .or(table.get::<Option<f32>>(second)?)
        .ok_or_else(|| mlua::Error::RuntimeError(format!("元素缺尺寸 {first}")))?;
    if !(value.is_finite() && value > 0.0) {
        return Err(mlua::Error::RuntimeError(format!(
            "元素的尺寸 {first} 要是正数（现在是 {value}）"
        )));
    }
    Ok(value)
}

/// 可选的正尺寸；没写返回 `None`，写了但 <= 0 / 非有限数报错。
fn optional_positive(table: &mlua::Table, key: &str) -> mlua::Result<Option<f32>> {
    let Some(value) = table.get::<Option<f32>>(key)? else {
        return Ok(None);
    };
    if !(value.is_finite() && value > 0.0) {
        return Err(mlua::Error::RuntimeError(format!(
            "元素的尺寸 {key} 要是正数（现在是 {value}）"
        )));
    }
    Ok(Some(value))
}

fn size(table: &mlua::Table, key: &str, default: f32) -> mlua::Result<f32> {
    check_size(table.get::<Option<f32>>(key)?.unwrap_or(default), key)
}

fn optional_size(table: &mlua::Table, key: &str) -> mlua::Result<Option<f32>> {
    table
        .get::<Option<f32>>(key)?
        .map(|value| check_size(value, key))
        .transpose()
}

fn check_size(value: f32, key: &str) -> mlua::Result<f32> {
    if !value.is_finite() {
        return Err(mlua::Error::RuntimeError(format!("尺寸 {key} 不是有限数")));
    }
    Ok(value.clamp(MIN_SIZE, MAX_SIZE))
}

/// 颜色：`"#RRGGBB"` / `"#AARRGGBB"` / `{ r = …, g = …, b = …, a = … }`。
/// `required` = 没写就报错（形状类元素），否则给 `None`（文字用缺省色）。
fn color(table: &mlua::Table, key: &str, required: bool) -> mlua::Result<Option<Color>> {
    match table.get::<mlua::Value>(key)? {
        mlua::Value::Nil if !required => Ok(None),
        mlua::Value::Nil => Err(mlua::Error::RuntimeError(format!(
            "元素缺颜色 {key}（\"#RRGGBB\" 或 \"#AARRGGBB\"）"
        ))),
        mlua::Value::String(text) => {
            let text = text
                .to_str()
                .map_err(|_| mlua::Error::RuntimeError(format!("颜色 {key} 不是合法 UTF-8")))?;
            parse_hex_color(&text).map(Some).ok_or_else(|| {
                mlua::Error::RuntimeError(format!(
                    "颜色 {key} 写法不认识：{text}（要 \"#RRGGBB\" 或 \"#AARRGGBB\"）"
                ))
            })
        }
        mlua::Value::Table(fields) => {
            let channel = |name: &str, default: u8| -> mlua::Result<u8> {
                Ok(fields
                    .get::<Option<f32>>(name)?
                    .map(|value| value.clamp(0.0, 255.0).round() as u8)
                    .unwrap_or(default))
            };
            Ok(Some(Color::rgba(
                channel("r", 0)?,
                channel("g", 0)?,
                channel("b", 0)?,
                channel("a", 255)?,
            )))
        }
        value => Err(mlua::Error::RuntimeError(format!(
            "颜色 {key} 要是字符串或表，不是 {}",
            value.type_name()
        ))),
    }
}

/// `#RGB` / `#RRGGBB` / `#AARRGGBB`（`#` 可省，大小写都行）。
fn parse_hex_color(text: &str) -> Option<Color> {
    let hex = text.trim().trim_start_matches('#');
    if !hex.is_ascii() {
        return None;
    }
    let parse = |slice: &str| u8::from_str_radix(slice, 16).ok();
    match hex.len() {
        3 => {
            let mut channels = [0u8; 3];
            for (index, channel) in channels.iter_mut().enumerate() {
                let digit = parse(&hex[index..index + 1])?;
                *channel = digit * 17;
            }
            Some(Color::rgba(channels[0], channels[1], channels[2], 255))
        }
        6 => Some(Color::rgba(
            parse(&hex[0..2])?,
            parse(&hex[2..4])?,
            parse(&hex[4..6])?,
            255,
        )),
        8 => Some(Color::rgba(
            parse(&hex[2..4])?,
            parse(&hex[4..6])?,
            parse(&hex[6..8])?,
            parse(&hex[0..2])?,
        )),
        _ => None,
    }
}

/// 脚本窗口上的鼠标 / 键盘动作：UI 线程判定，工人线程再派给脚本（`cloudime.on("window", …)`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAction {
    /// 左键单击（按下又抬起，且没拖动过）。
    Click,

    /// 右键单击。
    RightClick,

    /// 鼠标停在与上一次不同的元素上（同一元素里移动不重复派）。
    Hover,

    /// 鼠标离开了窗口。
    Leave,

    /// 滚轮：`event.delta` 是滚动量（一格 = ±120，正数往上 / 往远离用户的方向）。
    Wheel,

    /// 这块窗口拿到了**键盘焦点**（点它、或脚本 `win:focus()`）。
    Focus,

    /// 键盘焦点离开（点了别的窗口、收起 / 销毁、或脚本 `win:focus(false)`）。
    Blur,

    /// 窗口已经从 UI 侧销毁；Runtime 用它清理按窗口保存的虚拟列表状态。
    Closed,

    /// 鼠标进入扁平按钮区域。
    MouseEnter,

    /// 鼠标离开扁平按钮区域。
    MouseLeave,

    /// 在扁平按钮上按下鼠标（修饰键在载荷 `ctrl` / `alt` / `shift` 里）。
    MousePressed,

    /// 在扁平按钮上松开鼠标。
    MouseReleased,

    /// 在扁平按钮上单击（没有拖拽、没有修饰键）。
    MouseClicked,

    /// 文本按钮的单击：鼠标点击，或默认键 `Enter` / `Esc`。
    Clicked,

    /// `list_box` 的单击：鼠标在同一行 / 控件内按下并抬起。
    ListClicked,

    /// 在扁平按钮上双击（第二次 `mouse_clicked`，没有修饰键）。
    MouseDoubleClicked,

    /// `list_box` 的双击：不再派 `clicked`。
    DoubleClicked,

    /// `text_edit` / `text_box` 的三击：单行已全选，多行已选中整行。
    TripleClicked,

    /// `list_box` 的选中项变了。
    SelectedIndexChanged,

    /// `list_box` 的滚动偏移 / 滚动条可见性变了；`event.value` 是第一个可见行。
    ScrollChanged,

    /// `list_box` 选中行里的控件完成了一次操作；`event.child_action` 是子事件名。
    SelectedItemOperated,

    /// `text_edit` 里的文字或选区变了（`event.control` / `event.text` 一起给）。
    TextChanged,

    /// `text_edit` 按键按下；`event.key` / `event.modifier`。
    KeyPressed,

    /// `text_edit` 获得焦点。
    Focused,

    /// `text_edit` 失去焦点。
    Unfocused,

    /// 滚动条的值变了；`event.value`。
    ValueChanged,
}

impl WindowAction {
    /// 载荷里的写法。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Click => "click",
            Self::RightClick => "right_click",
            Self::Hover => "hover",
            Self::Leave => "leave",
            Self::Wheel => "wheel",
            Self::Focus => "focus",
            Self::Blur => "blur",
            Self::Closed => "closed",
            Self::MouseEnter => "mouse_enter",
            Self::MouseLeave => "mouse_leave",
            Self::MousePressed => "mouse_pressed",
            Self::MouseReleased => "mouse_released",
            Self::MouseClicked => "mouse_clicked",
            Self::Clicked | Self::ListClicked => "clicked",
            Self::MouseDoubleClicked => "mouse_double_clicked",
            Self::DoubleClicked => "double_clicked",
            Self::TripleClicked => "triple_clicked",
            Self::SelectedIndexChanged => "selected_index_changed",
            Self::ScrollChanged => "scroll_changed",
            Self::SelectedItemOperated => "selected_item_operated",
            Self::TextChanged => "text_changed",
            Self::KeyPressed => "key_pressed",
            Self::Focused => "focused",
            Self::Unfocused => "unfocused",
            Self::ValueChanged => "value_changed",
        }
    }

    /// 事件名 → 动作；布局文件 / 区域的事件表用它校验。
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "click" => Self::Click,
            "right_click" => Self::RightClick,
            "hover" => Self::Hover,
            "leave" => Self::Leave,
            "wheel" => Self::Wheel,
            "focus" => Self::Focus,
            "blur" => Self::Blur,
            "closed" => Self::Closed,
            "mouse_enter" => Self::MouseEnter,
            "mouse_leave" => Self::MouseLeave,
            "mouse_pressed" => Self::MousePressed,
            "mouse_released" => Self::MouseReleased,
            "mouse_clicked" => Self::MouseClicked,
            "clicked" | "on_clicked" | "onClicked" => Self::Clicked,
            "mouse_double_clicked" => Self::MouseDoubleClicked,
            "double_click" | "double_clicked" | "on_double_clicked" => Self::DoubleClicked,
            "triple_click" | "triple_clicked" | "on_triple_clicked" => Self::TripleClicked,
            "selected_index_changed" | "on_selected_index_changed" => Self::SelectedIndexChanged,
            "scroll_changed" | "on_scroll_changed" => Self::ScrollChanged,
            "selected_item_operated" | "on_selected_item_operated" => Self::SelectedItemOperated,
            "text_changed" => Self::TextChanged,
            "key_pressed" => Self::KeyPressed,
            "on_key_pressed" | "onKeyPressed" => Self::KeyPressed,
            "focused" => Self::Focused,
            "on_focused" | "onFocused" => Self::Focused,
            "unfocused" => Self::Unfocused,
            "on_unfocused" | "onUnfocused" => Self::Unfocused,
            "value_changed" | "on_value_changed" | "onValueChanged" => Self::ValueChanged,
            _ => return None,
        })
    }
}

/// 一次窗口鼠标 / 键盘事件：UI 线程 → 工人线程（经 `Work` 通道）。
#[derive(Debug, Clone)]
pub struct ScriptWindowEvent {
    /// 哪一块窗口（`cloudime.window.create` 给的编号）。
    pub window: WindowId,

    /// 建窗口时给的名字（日志 / 脚本分支用）。
    pub name: String,

    /// 发生了什么。
    pub action: WindowAction,

    /// 内容区坐标（点）；`Leave` / `Focus` / `Blur` 时是最后一次的位置。
    pub x: f32,

    /// 内容区坐标（点）。
    pub y: f32,

    /// 命中的元素（内容是 1 起的数组，这里也是 1 起）；`Leave` / 没命中时是 `None`。
    pub element: Option<usize>,

    /// 命中的**区域**名（内容里 `regions` 那个 `name`）；没命中 / 没声明区域时是 `None`。
    pub region: Option<String>,

    /// 命中的控件名（布局文件里每个控件的 `name`）；没有名字或没命中根元素时是 `None`。
    pub control: Option<String>,

    /// 命中的控件属于哪个子页面实例；普通窗口控件是 `None`。
    pub instance: Option<InstanceInfo>,

    /// `list_box` 事件里的行号（0 起；空白 / 无选择时 `None`）。
    pub index: Option<i32>,

    /// `list_box` 事件里的稳定 key。
    pub item_key: Option<String>,

    /// `selected_item_operated` 里子控件实际发生的事件名。
    pub child_action: Option<String>,

    /// 区域 / 布局为这个事件声明的处理器名（`events` 表）；没声明是 `None`。
    pub handler: Option<String>,

    /// `text_changed` 时当前编辑框的完整文本；其它事件是 `None`。
    pub text: Option<String>,

    /// `key_pressed` 的虚拟键码；其它事件是 `None`。
    pub key: Option<u32>,

    /// `key_pressed` 的修饰键位（1 shift / 2 ctrl / 4 alt / 8 win，可相加）。
    pub modifier: Option<u8>,

    /// `value_changed` 的新值；其它事件是 `None`。
    pub value: Option<u64>,

    /// 滚轮量（只有 `Wheel` 有）。
    pub delta: Option<i32>,

    /// 鼠标事件发生时的 Ctrl / Alt / Shift 状态。
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// 事件的载荷：`{ window = 名字, id = 编号, action = …, x, y, element, region, handler, delta }`。
pub fn event_payload(lua: &mlua::Lua, event: &ScriptWindowEvent) -> mlua::Result<mlua::Table> {
    let payload = lua.create_table()?;
    payload.set("window", event.name.clone())?;
    payload.set("id", event.window)?;
    payload.set("action", event.action.as_str())?;
    payload.set("x", event.x)?;
    payload.set("y", event.y)?;
    payload.set("element", event.element)?;
    payload.set("region", event.region.clone())?;
    payload.set("control", event.control.clone())?;
    if let Some(instance) = &event.instance {
        payload.set("subpage", instance.subpage.clone())?;
        payload.set("instance", instance.instance.clone())?;
        payload.set("item_index", instance.item_index)?;
        payload.set("item_key", instance.item_key.clone())?;
        payload.set("control_path", instance.control_path())?;
    } else {
        payload.set("subpage", mlua::Value::Nil)?;
        payload.set("instance", mlua::Value::Nil)?;
        payload.set("item_index", mlua::Value::Nil)?;
        payload.set("item_key", mlua::Value::Nil)?;
        payload.set("control_path", mlua::Value::Nil)?;
    }
    payload.set("handler", event.handler.clone())?;
    payload.set("text", event.text.clone())?;
    payload.set("index", event.index)?;
    payload.set("child_action", event.child_action.clone())?;
    if let Some(item_key) = &event.item_key {
        payload.set("item_key", item_key.clone())?;
    }
    let item_key = event.item_key.clone().or_else(|| {
        event
            .instance
            .as_ref()
            .and_then(|instance| instance.item_key.clone())
    });
    match (event.key, item_key) {
        (Some(key), _) => payload.set("key", key)?,
        (None, Some(key)) => payload.set("key", key)?,
        (None, None) => payload.set("key", mlua::Value::Nil)?,
    }
    payload.set("modifier", event.modifier)?;
    payload.set("value", event.value)?;
    payload.set("delta", event.delta)?;
    payload.set("ctrl", event.ctrl)?;
    payload.set("alt", event.alt)?;
    payload.set("shift", event.shift)?;
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_list_element_parses_items_and_auto_height() {
        let lua = mlua::Lua::new();
        let table: mlua::Table = lua
            .load(
                r#"{
                    type = "text_list", name = "recent", x = 5, y = 6, w = 200,
                    items = { "乙", "甲", "丙" }, sort = true,
                }"#,
            )
            .eval()
            .unwrap();
        let mut images = ImageCache::default();
        let Element::ListBox(list) = parse_element(&table, &mut images, 0).unwrap() else {
            panic!("text_list 应生成列表元素");
        };
        assert_eq!(list.row_count, 3);
        assert_eq!(list.region_name, "recent");
        // 3 行 × (26 + 2) − 2 + (1 + 2) × 2 = 88（自动高度时上下间隙取项目间隙）
        assert!((list.height - 88.0).abs() < 0.01, "{}", list.height);
        assert_eq!(
            list.rows
                .iter()
                .map(|row| row.key.as_deref().unwrap_or_default())
                .collect::<Vec<_>>(),
            ["丙", "乙", "甲"],
            "sort 按文本（码点）排"
        );
        assert_eq!((list.x, list.y), (5.0, 6.0));
    }

    #[test]
    fn text_list_selected_uses_the_original_index() {
        let lua = mlua::Lua::new();
        let table: mlua::Table = lua
            .load(
                r#"{
                    type = "text_list", name = "recent", w = 200,
                    items = { "甲乙", "丙" }, query = "甲", selected = 0,
                }"#,
            )
            .eval()
            .unwrap();
        let mut images = ImageCache::default();
        let Element::ListBox(list) = parse_element(&table, &mut images, 0).unwrap() else {
            panic!("text_list 应生成列表元素");
        };
        assert_eq!(list.row_count, 1);
        assert_eq!(list.selected_index, 0, "原下标 0 就是可见的第 1 行");
    }

    /// `text_list` 的增删查改：项目序号 1 起，非字符串 / 越界静默跳过。
    #[test]
    fn text_list_methods_add_remove_find_and_replace() {
        let lua = mlua::Lua::new();
        let requests = Rc::new(RefCell::new(Vec::new()));
        let win = handle(
            &lua,
            Kind::Independent,
            1,
            "面板",
            (Some(200.0), Some(160.0)),
            requests.clone(),
            Rc::new(RefCell::new(ImageCache::default())),
            Rc::new(RefCell::new(HashMap::new())),
            None,
            None,
            None,
            serde_json::Value::Null,
            false,
        )
        .unwrap();
        lua.globals().set("win", win).unwrap();
        lua.load(
            r#"win:set_content{
                width = 200, height = 160,
                { type = "text_list", name = "recent", x = 0, y = 0, w = 200,
                  items = { "甲", "乙" } },
            }"#,
        )
        .exec()
        .unwrap();

        lua.load(
            r#"win:add_item("recent", "丙")
               win:add_item("recent", 5)
               win:add_items("recent", { "丁", 7, "戊" })
               win:add_items("recent", {})"#,
        )
        .exec()
        .unwrap();
        assert_eq!(
            lua.load("return win:export_to_array('recent')")
                .eval::<Vec<String>>()
                .unwrap(),
            ["甲", "乙", "丙", "丁", "戊"]
        );
        assert_eq!(
            lua.load("return win:get_item_amount('recent')")
                .eval::<usize>()
                .unwrap(),
            5
        );
        assert_eq!(
            lua.load("return win:get_selected_index('recent')")
                .eval::<i32>()
                .unwrap(),
            -1,
            "没有选中就是 -1"
        );

        // 句柄属性：item_amount / selected_index（可读可写，0 起，-1 清空）。
        assert_eq!(
            lua.load("return win:text_list('recent').item_amount")
                .eval::<usize>()
                .unwrap(),
            5
        );
        lua.load("win:text_list('recent').selected_index = 1")
            .exec()
            .unwrap();
        assert_eq!(
            lua.load("return win:text_list('recent').selected_index")
                .eval::<i32>()
                .unwrap(),
            1
        );
        lua.load("win:text_list('recent').selected_index = -1")
            .exec()
            .unwrap();
        assert_eq!(
            lua.load("return win:text_list('recent').selected_index")
                .eval::<i32>()
                .unwrap(),
            -1
        );
        assert!(
            lua.load("win:set_selected_index('recent', 9)")
                .exec()
                .is_err(),
            "越界要报错"
        );

        assert_eq!(
            lua.load("return win:find_item('recent', '丁')")
                .eval::<Option<usize>>()
                .unwrap(),
            Some(4)
        );
        assert!(
            lua.load("return win:find_item('recent', '无')")
                .eval::<Option<usize>>()
                .unwrap()
                .is_none()
        );
        assert!(
            lua.load("return win:query_item('recent', '甲')")
                .eval::<bool>()
                .unwrap()
        );
        assert!(
            !lua.load("return win:query_item('recent', '无')")
                .eval::<bool>()
                .unwrap()
        );

        lua.load(
            r#"win:update_item("recent", 1, "子")
               win:update_item("recent", 9, "越界")
               win:replace_item("recent", "乙", "丑")
               win:remove_item("recent", 1)"#,
        )
        .exec()
        .unwrap();
        assert_eq!(
            lua.load("return win:export_to_array('recent')")
                .eval::<Vec<String>>()
                .unwrap(),
            ["丑", "丙", "丁", "戊"]
        );

        let last = requests
            .borrow()
            .iter()
            .rev()
            .find_map(|request| match request {
                Request::SetTextList { list, .. } => Some(list.clone()),
                _ => None,
            });
        let last = last.expect("应有 SetTextList 请求");
        assert_eq!(last.row_count, 4);
        assert!(
            last.rows
                .iter()
                .map(|row| row.key.clone().unwrap_or_default())
                .eq(["丑", "丙", "丁", "戊"])
        );

        lua.load("win:clear('recent')").exec().unwrap();
        assert!(
            lua.load("return win:export_to_array('recent')")
                .eval::<Vec<String>>()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn text_list_wrapping_flag_truncates_or_adds_a_horizontal_bar() {
        let lua = mlua::Lua::new();
        let long = "很长很长很长很长很长很长很长很长很长很长很长很长很长";
        let table: mlua::Table = lua
            .load(format!(
                r#"{{ type = "text_list", name = "recent", w = 100, h = 40,
                      allow_text_wrapping = false, items = {{ "{long}" }} }}"#
            ))
            .eval()
            .unwrap();
        let mut images = ImageCache::default();
        let Element::ListBox(list) = parse_element(&table, &mut images, 0).unwrap() else {
            panic!("text_list 应生成列表元素");
        };
        assert!(list.h_scrollbar_visible(), "不换行 + 长文本要出水平滚动条");
        assert!(list.max_h_scroll_px() > 0.0);

        let table: mlua::Table = lua
            .load(format!(
                r#"{{ type = "text_list", name = "recent", w = 100, h = 40,
                      items = {{ "{long}" }} }}"#
            ))
            .eval()
            .unwrap();
        let Element::ListBox(list) = parse_element(&table, &mut images, 0).unwrap() else {
            panic!("text_list 应生成列表元素");
        };
        assert!(!list.h_scrollbar_visible(), "默认截断，不出水平条");
        let Some(Element::Text { text, .. }) = list.rows[0].elements.last() else {
            panic!("行里应有文字");
        };
        assert!(text.ends_with('…'), "{text}");
    }

    #[test]
    fn list_box_selection_defaults_and_ranges_are_checked() {
        let lua = mlua::Lua::new();
        let table = lua.create_table().unwrap();
        assert_eq!(selected_index(&table, 3).unwrap(), -2);

        table.set("allow_select", true).unwrap();
        assert_eq!(selected_index(&table, 3).unwrap(), -1);
        table.set("selected_index", 2).unwrap();
        assert_eq!(selected_index(&table, 3).unwrap(), 2);
        table.set("selected_index", 3).unwrap();
        assert!(selected_index(&table, 3).is_err());

        let table = lua.create_table().unwrap();
        table.set("selected_index", 0).unwrap();
        assert!(selected_index(&table, 3).is_err());
    }

    /// 建窗口的缺省：面板底色（`background`）与阴影（`shadow`）都开着，与候选窗一致。
    #[test]
    fn windows_default_to_panel_background_and_shadow() {
        let lua = mlua::Lua::new();
        let options = lua.load("return {}").eval::<mlua::Table>().unwrap();
        let spec = parse_window(&options).unwrap();
        assert!(spec.background);
        assert!(spec.shadow);
    }

    /// 颜色三种写法（`#RGB` / `#RRGGBB` / `#AARRGGBB`）与非法写法。
    #[test]
    fn hex_colors_cover_the_three_lengths() {
        assert_eq!(parse_hex_color("#f00"), Some(Color::rgb(255, 0, 0)));
        assert_eq!(parse_hex_color("00ff00"), Some(Color::rgb(0, 255, 0)));
        assert_eq!(
            parse_hex_color("#800000FF"),
            Some(Color::rgba(0, 0, 255, 128)),
            "AARRGGBB"
        );
        assert_eq!(parse_hex_color("#12345"), None);
        assert_eq!(parse_hex_color("gggggg"), None);
    }

    /// 随包测试布局能通过内容解析器，名字也进入 Document。
    #[test]
    fn bundled_json_layout_parses_into_a_document() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../Scripts/test-caret-window/layouts/test-caret-window.json");
        let lua = mlua::Lua::new();
        let document = load_layout_document(
            &lua,
            &path,
            (Some(500.0), Some(360.0)),
            &mut ImageCache::default(),
            &serde_json::Value::Null,
            None,
        )
        .unwrap_or_else(|error| panic!("{}：{error}", path.display()))
        .document;
        assert_eq!((document.width, document.height), (760.0, 640.0));
        assert!(
            document
                .control_names
                .iter()
                .any(|control| control.name == "search")
        );
        assert!(
            document
                .control_names
                .iter()
                .any(|control| control.name == "close")
        );
        for name in ["search", "notes", "close"] {
            assert!(
                document
                    .control_names
                    .iter()
                    .any(|control| control.name == name),
                "缺少控件 {name}"
            );
        }
    }

    /// `set_data` 只重跑最近一次布局，不重新读文件；子页面按新数据重建实例。
    #[test]
    fn set_data_recomputes_subpage_instances() {
        let dir = std::env::temp_dir().join(format!("cloudime-set-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let template = dir.join("row.json");
        std::fs::write(
            &template,
            r##"{
              "version": 2,
              "page": {
                "w": 100, "h": 30,
                "layout": { "type": "linear" },
                "children": [
                  { "type": "text_block", "name": "title", "w": 100, "h": 30,
                    "text": "{{item.title}}", "size": 14, "color": "#FF000000" }
                ]
              }
            }"##,
        )
        .unwrap();
        let layout = dir.join("main.json");
        std::fs::write(
            &layout,
            r##"{
              "version": 2,
              "page": {
                "w": 100, "h": 100,
                "layout": { "type": "flex", "direction": "column" },
                "children": [{
                  "type": "subpage", "name": "rows", "src": "row.json",
                  "repeat": "items", "key": "id"
                }]
              }
            }"##,
        )
        .unwrap();

        let lua = mlua::Lua::new();
        let requests = Rc::new(RefCell::new(Vec::new()));
        let win = handle(
            &lua,
            Kind::Independent,
            1,
            "测试",
            (Some(100.0), Some(100.0)),
            requests.clone(),
            Rc::new(RefCell::new(ImageCache::default())),
            Rc::new(RefCell::new(HashMap::new())),
            None,
            None,
            None,
            serde_json::Value::Null,
            false,
        )
        .unwrap();
        lua.globals().set("win", win).unwrap();
        lua.load(format!(
            "win:load_layout([[{}]], {{ items = {{ {{ title = \"A\" }} }} }})\n\
             win:set_data{{ items = {{ {{ title = \"B\" }} }} }}",
            layout.display()
        ))
        .exec()
        .unwrap();

        let documents: Vec<Document> = requests
            .borrow()
            .iter()
            .filter_map(|request| match request {
                Request::SetContent(_, document) => Some(document.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(documents.len(), 2);
        let last = documents.last().unwrap();
        let text = last.elements.iter().find_map(|element| match element {
            Element::TextBlock(block) => Some(block.text.as_str()),
            _ => None,
        });
        assert_eq!(text, Some("B"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// v2 页面树：flex / linear / 绝对定位先展开成同一份 Document。
    #[test]
    fn v2_page_tree_flattens_into_a_document() {
        let json = r##"{
          "version": 2,
          "page": {
            "w": 300,
            "h": 100,
            "padding": 5,
            "layout": { "type": "flex", "direction": "column", "gap": 5 },
            "children": [
              { "type": "rect", "name": "background", "w": 290, "h": 90, "color": "#FFFFFFFF" },
              { "type": "stem", "name": "row",
                "layout": { "type": "linear", "gap": 4 },
                "children": [
                  { "type": "text_block", "name": "a", "w": 40, "h": 20, "text": "A", "size": 14, "color": "#FF000000" },
                  { "type": "text_block", "name": "b", "w": 60, "h": 20, "text": "B", "size": 14, "color": "#FF000000" }
                ]
              },
              { "type": "rect", "name": "overlay", "position": "absolute",
                "inset": { "top": 2, "right": 3 }, "w": 10, "h": 10, "color": "#FF000000" }
            ]
          }
        }"##;
        let path =
            std::env::temp_dir().join(format!("cloudime-v2-layout-{}.json", std::process::id()));
        std::fs::write(&path, json).expect("写 v2 测试布局");
        let lua = mlua::Lua::new();
        let document = load_layout_document(
            &lua,
            &path,
            (Some(300.0), Some(100.0)),
            &mut ImageCache::default(),
            &serde_json::Value::Null,
            None,
        )
        .unwrap_or_else(|error| panic!("v2 布局解析失败：{error}"))
        .document;
        let _ = std::fs::remove_file(&path);
        assert_eq!((document.width, document.height), (300.0, 100.0));
        assert_eq!(document.elements.len(), 4);
        for name in ["background", "a", "b", "overlay"] {
            assert!(
                document
                    .control_names
                    .iter()
                    .any(|control| control.name == name),
                "缺控件名 {name}"
            );
        }
    }

    /// v2 页面树里的动态控件也要生成可交互区域和事件处理器。
    #[test]
    fn v2_dynamic_controls_keep_their_regions_and_handlers() {
        let json = r##"{
          "version": 2,
          "page": {
            "w": 200, "h": 40,
            "children": [{
              "type": "text_edit", "name": "search", "w": 200, "h": 40,
              "text": "hi", "events": { "text_changed": "search_changed" }
            }]
          }
        }"##;
        let path =
            std::env::temp_dir().join(format!("cloudime-v2-dynamic-{}.json", std::process::id()));
        std::fs::write(&path, json).expect("写 v2 动态控件布局");
        let lua = mlua::Lua::new();
        let document = load_layout_document(
            &lua,
            &path,
            (Some(200.0), Some(40.0)),
            &mut ImageCache::default(),
            &serde_json::Value::Null,
            None,
        )
        .unwrap_or_else(|error| panic!("v2 动态控件解析失败：{error}"))
        .document;
        let _ = std::fs::remove_file(&path);
        assert!(matches!(
            document.elements.first(),
            Some(Element::TextEdit(_))
        ));
        let region = document
            .regions
            .iter()
            .find(|region| region.name == "search")
            .expect("动态控件该有自动区域");
        assert!(
            region
                .handlers
                .iter()
                .any(|(action, handler)| action == "text_changed" && handler == "search_changed")
        );
    }

    #[test]
    fn a_self_drawing_panel_parses_draw_and_local_regions() {
        let json = r##"{
          "version": 2,
          "page": {
            "w": 100, "h": 100,
            "children": [{
              "type": "self_drawing_panel", "name": "canvas",
              "x": 5, "y": 7, "w": 80, "h": 60, "clip": true,
              "draw": [
                { "name": "bg", "type": "rect", "x": 0, "y": 0, "w": 80, "h": 60,
                  "color": "#FFFFFFFF" },
                { "name": "BG", "type": "text", "x": 4, "y": 4,
                  "text": "A", "size": 14, "color": "#FF000000" }
              ],
              "regions": [{
                "name": "row", "shape": "rect", "x": 0, "y": 0, "w": 80, "h": 20,
                "events": { "mouse_clicked": "hit" }
              }]
            }]
          }
        }"##;
        let path =
            std::env::temp_dir().join(format!("cloudime-self-panel-{}.json", std::process::id()));
        std::fs::write(&path, json).expect("写自绘面板布局");
        let lua = mlua::Lua::new();
        let document = load_layout_document(
            &lua,
            &path,
            (Some(100.0), Some(100.0)),
            &mut ImageCache::default(),
            &serde_json::Value::Null,
            None,
        )
        .unwrap_or_else(|error| panic!("自绘面板解析失败：{error}"))
        .document;
        let _ = std::fs::remove_file(&path);
        let Some(Element::SelfDrawingPanel(panel)) = document.elements.first() else {
            panic!("应得到自绘面板");
        };
        assert_eq!(panel.draw.len(), 2);
        assert_eq!(panel.regions.len(), 1);
        let region = document
            .regions
            .iter()
            .find(|region| region.name == "row")
            .expect("局部区域应展开到 Document.regions");
        assert!(region.shape.contains(6.0, 8.0));
    }

    #[test]
    fn a_v1_self_drawing_panel_can_auto_size_with_the_parse_measure() {
        let lua = mlua::Lua::new();
        let content = lua
            .load(
                r##"return {
                    { type = "self_drawing_panel", name = "canvas",
                      auto_size = "draw",
                      draw = {
                        { name = "label", type = "text", x = 0, y = 0,
                          text = "ABC", size = 20, color = "#FF000000" }
                      } }
                }"##,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let hook: crate::runtime::LayoutMeasureHook =
            Rc::new(|_text, _size, _spacing, _font| Some((123.0, 25.0)));
        let document = with_parse_measure(Some(&hook), || {
            parse_document(
                &content,
                (Some(300.0), Some(200.0)),
                &mut ImageCache::default(),
            )
        })
        .unwrap();
        let Some(Element::SelfDrawingPanel(panel)) = document.elements.first() else {
            panic!("应得到自绘面板");
        };
        assert_eq!((panel.width, panel.height), (123.0, 25.0));
    }

    #[test]
    fn v2_self_drawing_panel_nests_its_children_inside_the_panel() {
        let json = r##"{
          "version": 2,
          "page": {
            "w": 120, "h": 80,
            "children": [{
              "type": "self_drawing_panel", "name": "canvas", "w": 100, "h": 60,
              "draw": [
                { "name": "bg", "type": "rect", "x": 0, "y": 0, "w": 100, "h": 60,
                  "color": "#FFFFFFFF" }
              ],
              "children": [{
                "type": "text_block", "name": "child", "w": 40, "h": 20,
                "text": "inside", "size": 14, "color": "#FF000000"
              }]
            }]
          }
        }"##;
        let path = std::env::temp_dir().join(format!(
            "cloudime-self-panel-child-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, json).unwrap();
        let lua = mlua::Lua::new();
        let document = load_layout_document(
            &lua,
            &path,
            (Some(120.0), Some(80.0)),
            &mut ImageCache::default(),
            &serde_json::Value::Null,
            None,
        )
        .unwrap_or_else(|error| panic!("自绘面板子控件解析失败：{error}"))
        .document;
        let _ = std::fs::remove_file(&path);
        let Some(Element::SelfDrawingPanel(panel)) = document.elements.first() else {
            panic!("应得到自绘面板");
        };
        assert_eq!(panel.children.len(), 1);
        assert!(matches!(
            panel.children.first(),
            Some(Element::TextBlock(_))
        ));
    }

    #[test]
    fn self_drawing_panel_rejects_duplicate_or_non_primitive_draw_elements() {
        let json = r##"{
          "version": 2,
          "page": {
            "w": 100, "h": 100,
            "children": [{
              "type": "self_drawing_panel", "name": "canvas", "w": 80, "h": 60,
              "draw": [
                { "name": "same", "type": "rect", "x": 0, "y": 0, "w": 80, "h": 60,
                  "color": "#FFFFFFFF" },
                { "name": "same", "type": "rect", "x": 0, "y": 0, "w": 80, "h": 60,
                  "color": "#FFFFFFFF" }
              ]
            }]
          }
        }"##;
        let dir =
            std::env::temp_dir().join(format!("cloudime-self-panel-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layout.json");
        std::fs::write(&path, json).unwrap();
        let lua = mlua::Lua::new();
        let error = load_layout_document(
            &lua,
            &path,
            (Some(100.0), Some(100.0)),
            &mut ImageCache::default(),
            &serde_json::Value::Null,
            None,
        )
        .err()
        .expect("重名应失败");
        assert!(error.to_string().contains("name 重复"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_self_drawing_panel_draw_element_can_be_updated_in_place() {
        let dir =
            std::env::temp_dir().join(format!("cloudime-self-draw-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = dir.join("layout.json");
        std::fs::write(
            &layout,
            r##"{
              "version": 2,
              "page": {
                "w": 120, "h": 80,
                "children": [{
                  "type": "self_drawing_panel", "name": "canvas",
                  "w": 100, "h": 60,
                  "draw": [
                    { "name": "bg", "type": "rect", "x": 0, "y": 0,
                      "w": 10, "h": 10, "color": "#FFFFFFFF" }
                  ]
                }]
              }
            }"##,
        )
        .unwrap();
        let lua = mlua::Lua::new();
        let requests = Rc::new(RefCell::new(Vec::new()));
        let win = handle(
            &lua,
            Kind::Independent,
            1,
            "测试",
            (Some(120.0), Some(80.0)),
            requests.clone(),
            Rc::new(RefCell::new(ImageCache::default())),
            Rc::new(RefCell::new(HashMap::new())),
            None,
            None,
            None,
            serde_json::Value::Null,
            false,
        )
        .unwrap();
        lua.globals().set("win", win).unwrap();
        lua.load(format!("win:load_layout([[{}]])", layout.display()))
            .exec()
            .unwrap();
        lua.load(
            r##"win:update_draw_at("canvas", "bg", {
                name = "bg", type = "rect", x = 0, y = 0, w = 42, h = 24,
                color = "#FFFFFFFF"
            })"##,
        )
        .exec()
        .unwrap();
        let document = requests
            .borrow()
            .iter()
            .rev()
            .find_map(|request| match request {
                Request::SetContent(_, document) => Some(document.clone()),
                _ => None,
            })
            .expect("更新后应有新内容");
        let Some(Element::SelfDrawingPanel(panel)) = document.elements.first() else {
            panic!("应保留自绘面板");
        };
        let Some(Element::Rect { width, height, .. }) = panel.draw.first() else {
            panic!("应保留 draw 元素");
        };
        assert_eq!((*width, *height), (42.0, 24.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 嵌套在 `panel.children` 里的 `text_edit`：绝对位置、区域和自动名字都要有。
    #[test]
    fn nested_text_edits_get_absolute_placements_and_regions() {
        let lua = mlua::Lua::new();
        let content = lua
            .load(
                r##"
                return {
                    width = 220, height = 120,
                    { type = "panel", x = 10, y = 20, w = 200, h = 90,
                      children = {
                          { type = "panel", x = 4, y = 6, w = 190, h = 70,
                            children = {
                                { type = "text_edit", name = "inner", x = 8, y = 10,
                                  w = 120, h = 28, text = "inside" }
                            } }
                      } }
                }
            "##,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let document = parse_document(
            &content,
            (Some(220.0), Some(120.0)),
            &mut ImageCache::default(),
        )
        .expect("读得出来");
        let placements = document.text_edits();
        assert_eq!(placements.len(), 1);
        assert_eq!(placements[0].path, vec![0, 0, 0]);
        assert_eq!((placements[0].x, placements[0].y), (22.0, 36.0));
        assert!(matches!(
            document.element_at_path(&[0, 0, 0]),
            Some(Element::TextEdit(edit)) if edit.region_name == "inner"
        ));
        assert!(document.regions.iter().any(|region| region.name == "inner"));
    }

    /// 脚本按控件名读写文本：`set_content` 的初始文本进缓存，`set_text` / `get_text` 同步。
    #[test]
    fn text_edits_can_be_read_and_written_by_control_name() {
        let lua = mlua::Lua::new();
        let requests = Rc::new(RefCell::new(Vec::new()));
        let cache = Rc::new(RefCell::new(HashMap::new()));
        let win = handle(
            &lua,
            Kind::Independent,
            1,
            "面板",
            (Some(120.0), Some(40.0)),
            requests.clone(),
            Rc::new(RefCell::new(ImageCache::default())),
            cache.clone(),
            None,
            None,
            None,
            serde_json::Value::Null,
            false,
        )
        .unwrap();
        lua.globals().set("win", win).unwrap();
        lua.load(
            r#"win:set_content{
                width = 120, height = 40,
                { type = "text_edit", name = "search", x = 0, y = 0, w = 120, h = 40,
                  text = "hello" },
            }"#,
        )
        .exec()
        .unwrap();
        let text: Option<String> = lua.load("return win:get_text('search')").eval().unwrap();
        assert_eq!(text.as_deref(), Some("hello"));

        lua.load("win:set_text('search', 'world')").exec().unwrap();
        let text: Option<String> = lua.load("return win:get_text('search')").eval().unwrap();
        assert_eq!(text.as_deref(), Some("world"));
        assert!(requests.borrow().iter().any(|request| matches!(
            request,
            Request::SetText { name, text, .. } if name == "search" && text == "world"
        )));

        lua.load("win:select_all('search', false)").exec().unwrap();
        lua.load("win:replace('search', 'world', 'earth')")
            .exec()
            .unwrap();
        assert_eq!(
            lua.load("return win:get_text('search')")
                .eval::<Option<String>>()
                .unwrap()
                .as_deref(),
            Some("earth")
        );
        lua.load("win:clear('search')").exec().unwrap();
        assert_eq!(
            lua.load("return win:get_text('search')")
                .eval::<Option<String>>()
                .unwrap()
                .as_deref(),
            Some("")
        );
        let taken = requests.borrow();
        assert!(taken.iter().any(|request| matches!(
            request,
            Request::SelectAll { name, select: false, .. } if name == "search"
        )));
        assert!(taken.iter().any(|request| matches!(
            request,
            Request::ReplaceText { name, find, text, .. }
                if name == "search" && find == "world" && text == "earth"
        )));
        assert!(taken.iter().any(|request| matches!(
            request,
            Request::ClearText { name, .. } if name == "search"
        )));
        drop(taken);

        lua.load("win:update_content('hint', { { text = '新提示', color = '#FF112233' } })")
            .exec()
            .unwrap();
        assert!(requests.borrow().iter().any(|request| matches!(
            request,
            Request::UpdateContent { name, content: StaticTextContent::Runs(runs), .. }
                if name == "hint"
                    && runs.len() == 1
                    && runs[0].text == "新提示"
                    && runs[0].color == Color::rgba(0x11, 0x22, 0x33, 0xFF)
        )));

        lua.load("win:set_button_background('search', '#FF123456')")
            .exec()
            .unwrap();
        assert!(requests.borrow().iter().any(|request| matches!(
            request,
            Request::SetButtonBackground { name, color, .. }
                if name == "search" && *color == Color::rgba(0x12, 0x34, 0x56, 0xFF)
        )));
    }

    /// 新属性名映射到编辑框字段；`font_flag` 只接受 0–15。
    #[test]
    fn text_edit_new_properties_are_parsed() {
        let lua = mlua::Lua::new();
        let content = lua
            .load(
                r##"
                return {
                    width = 120, height = 40,
                    { type = "text_edit", name = "input", x = 0, y = 0, w = 120, h = 40,
                      read_only = true, passkey = true,
                      back_color = "#FF112233", edge_color = "#FF445566", edge_width = 0,
                      text_color = "#FF778899", cursor_color = "#FFAABBCC",
                      sel_back_color = "#FFDDEEFF", sel_text_color = "#FF010203",
                      fill_color = "#FF0A0B0C", font_name = "Consolas",
                      font_size = 20, font_flag = 3, text = "x" },
                }
            "##,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let document = parse_document(
            &content,
            (Some(120.0), Some(40.0)),
            &mut ImageCache::default(),
        )
        .expect("读得出来");
        let Element::TextEdit(edit) = &document.elements[0] else {
            panic!("不是 text_edit");
        };
        assert!(edit.read_only);
        assert!(edit.passkey);
        assert_eq!(edit.fill, Some(Color::rgba(0x11, 0x22, 0x33, 0xFF)));
        assert_eq!(edit.border, Some(Color::rgba(0x44, 0x55, 0x66, 0xFF)));
        assert_eq!(edit.border_width, 0.0);
        assert!(!edit.border_width_fixed, "显式 edge_width 仍按点缩放");
        assert_eq!(edit.text_color, Some(Color::rgba(0x77, 0x88, 0x99, 0xFF)));
        assert_eq!(edit.caret_color, Some(Color::rgba(0xAA, 0xBB, 0xCC, 0xFF)));
        assert_eq!(
            edit.selection_background,
            Some(Color::rgba(0xDD, 0xEE, 0xFF, 0xFF))
        );
        assert_eq!(
            edit.selection_color,
            Some(Color::rgba(0x01, 0x02, 0x03, 0xFF))
        );
        assert_eq!(edit.svg_tint, Some(Color::rgba(0x0A, 0x0B, 0x0C, 0xFF)));
        assert_eq!(edit.font_name.as_deref(), Some("Consolas"));
        assert_eq!(edit.size, Some(20.0));
        assert_eq!(edit.font_flag, 3);

        let bad = lua
            .load(
                r#"return { width = 10, height = 10,
                    { type = "text_edit", name = "bad", x = 0, y = 0, w = 10, h = 10,
                      font_flag = 16 } }"#,
            )
            .eval::<mlua::Table>()
            .unwrap();
        assert!(
            parse_document(&bad, (Some(10.0), Some(10.0)), &mut ImageCache::default()).is_err()
        );
    }

    /// `text_box`：多行属性、缺省行距 / 自动换行和区域。
    #[test]
    fn text_box_parses_multiline_defaults() {
        let lua = mlua::Lua::new();
        let content = lua
            .load(
                r##"
                return {
                    width = 300, height = 200,
                    { type = "text_box", name = "notes", x = 10, y = 10, w = 280, h = 120,
                      text = "第一行\n第二行", font_name = "Consolas", font_size = 16 },
                    { type = "text_box", name = "code", x = 10, y = 140, w = 280, h = 40,
                      auto_line_wrap = false, line_spacing = 0, text = "一行" },
                }
            "##,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let document = parse_document(
            &content,
            (Some(300.0), Some(200.0)),
            &mut ImageCache::default(),
        )
        .expect("text_box 读得出来");
        let Element::TextBox(notes) = &document.elements[0] else {
            panic!("不是 text_box");
        };
        assert_eq!(notes.region_name, "notes");
        assert!(notes.auto_line_wrap);
        assert_eq!(notes.line_spacing, 8);
        assert_eq!(notes.font_name.as_deref(), Some("Consolas"));
        assert_eq!(notes.size, Some(16.0));
        assert_eq!(notes.text, "第一行\n第二行");
        assert!(!notes.h_scroll.visible && !notes.v_scroll.visible);

        let Element::TextBox(code) = &document.elements[1] else {
            panic!("不是 text_box");
        };
        assert!(!code.auto_line_wrap);
        assert_eq!(code.line_spacing, 0);
    }

    /// 编辑框 / 面板 / 线的默认线宽都是 1 点。
    #[test]
    fn default_stroke_widths_are_one() {
        let lua = mlua::Lua::new();
        let content = lua
            .load(
                r##"
                return {
                    width = 200, height = 200,
                    { type = "line", from = { x = 0, y = 0 }, to = { x = 10, y = 0 },
                      color = "#FF000000" },
                    { type = "panel", x = 0, y = 10, w = 100, h = 40 },
                    { type = "text_edit", name = "edit", x = 0, y = 60, w = 100, h = 30 },
                    { type = "text_box", name = "box", x = 0, y = 100, w = 100, h = 50 },
                }
            "##,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let document = parse_document(
            &content,
            (Some(200.0), Some(200.0)),
            &mut ImageCache::default(),
        )
        .expect("读得出来");
        let Element::Line { thickness, .. } = &document.elements[0] else {
            panic!("不是 line");
        };
        assert_eq!(*thickness, 1.0);
        let Element::Panel(panel) = &document.elements[1] else {
            panic!("不是 panel");
        };
        assert_eq!(panel.border_width, 1.0);
        let Element::TextEdit(edit) = &document.elements[2] else {
            panic!("不是 text_edit");
        };
        assert_eq!(edit.border_width, 1.0);
        assert!(edit.border_width_fixed, "缺省边框固定 1 物理像素");
        let Element::TextBox(text_box) = &document.elements[3] else {
            panic!("不是 text_box");
        };
        assert_eq!(text_box.border_width, 1.0);
        assert!(text_box.border_width_fixed, "缺省边框固定 1 物理像素");
    }

    /// 水平 / 垂直滚动条：值域、区域、事件处理器和 u64 夹取。
    #[test]
    fn scroll_bars_parse_values_and_regions() {
        let lua = mlua::Lua::new();
        let content = lua
            .load(
                r##"
                return {
                    width = 300, height = 200,
                    { type = "hscroll_bar", name = "hours", x = 10, y = 10, w = 200,
                      value = 150, min_value = 0, max_value = 100, step = 7,
                      background_color = "#FF112233", thumb_color = "#FF445566",
                      events = { value_changed = "hours_changed" } },
                    { type = "vscroll_bar", name = "minutes", x = 250, y = 10, h = 150,
                      value = 5, min_value = 10, max_value = 20 },
                }
            "##,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let document = parse_document(
            &content,
            (Some(300.0), Some(200.0)),
            &mut ImageCache::default(),
        )
        .expect("读得出来");
        let Element::ScrollBar(hours) = &document.elements[0] else {
            panic!("不是水平滚动条");
        };
        assert_eq!(hours.axis, ScrollAxis::Horizontal);
        assert_eq!((hours.value, hours.min, hours.max), (100, 0, 100));
        assert_eq!(hours.step, 7);
        assert_eq!(hours.height, 8.0, "水平滚动条高度缺省 8");
        assert_eq!(hours.width, 200.0);
        assert_eq!(hours.background, Some(Color::rgba(0x11, 0x22, 0x33, 0xFF)));
        assert_eq!(hours.thumb, Some(Color::rgba(0x44, 0x55, 0x66, 0xFF)));
        assert!(document.regions.iter().any(|region| region.name == "hours"));
        assert_eq!(
            document
                .regions
                .iter()
                .find(|region| region.name == "hours")
                .and_then(|region| region.handler("value_changed")),
            Some("hours_changed")
        );
        let Element::ScrollBar(minutes) = &document.elements[1] else {
            panic!("不是垂直滚动条");
        };
        assert_eq!(minutes.axis, ScrollAxis::Vertical);
        assert_eq!((minutes.value, minutes.min, minutes.max), (10, 10, 20));
        assert_eq!(minutes.step, 1);
        assert_eq!(minutes.width, 8.0, "垂直滚动条宽度缺省 8");
        assert_eq!(minutes.height, 150.0);

        let bad = lua
            .load(
                r#"return { width = 20, height = 20,
                    { type = "hscroll_bar", name = "bad", x = 0, y = 0, w = 10, h = 10,
                      min_value = 10, max_value = 1 } }"#,
            )
            .eval::<mlua::Table>()
            .unwrap();
        assert!(
            parse_document(&bad, (Some(20.0), Some(20.0)), &mut ImageCache::default()).is_err()
        );

        let zero_step = lua
            .load(
                r#"return { width = 20, height = 20,
                    { type = "hscroll_bar", name = "zero", x = 0, y = 0, w = 10, h = 10,
                      step = 0 } }"#,
            )
            .eval::<mlua::Table>()
            .unwrap();
        assert!(
            parse_document(
                &zero_step,
                (Some(20.0), Some(20.0)),
                &mut ImageCache::default()
            )
            .is_err()
        );

        let defaults = lua
            .load(
                r#"return { width = 20, height = 20,
                    { type = "hscroll_bar", name = "defaults", x = 0, y = 0 } }"#,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let document = parse_document(
            &defaults,
            (Some(20.0), Some(20.0)),
            &mut ImageCache::default(),
        )
        .unwrap();
        let Element::ScrollBar(bar) = &document.elements[0] else {
            panic!("不是滚动条");
        };
        assert_eq!((bar.width, bar.height), (8.0, 8.0));
    }

    /// 扁平按钮的六个事件名。
    #[test]
    fn flat_button_actions_have_stable_payload_names() {
        for (action, name) in [
            (WindowAction::MouseEnter, "mouse_enter"),
            (WindowAction::MouseLeave, "mouse_leave"),
            (WindowAction::MousePressed, "mouse_pressed"),
            (WindowAction::MouseReleased, "mouse_released"),
            (WindowAction::MouseClicked, "mouse_clicked"),
            (WindowAction::Clicked, "clicked"),
            (WindowAction::MouseDoubleClicked, "mouse_double_clicked"),
            (WindowAction::TripleClicked, "triple_clicked"),
        ] {
            assert_eq!(action.as_str(), name);
            assert_eq!(WindowAction::from_name(name), Some(action));
        }
    }

    /// 动态控件的 `events` 会挂到自动区域上，事件载荷里据此给 `handler`。
    #[test]
    fn dynamic_control_events_land_on_the_auto_region() {
        let lua = mlua::Lua::new();
        let content = lua
            .load(
                r##"
                return {
                    width = 120, height = 48,
                    { type = "flat_svg_button", name = "close", x = 96, y = 8, w = 16, h = 16,
                      svg = [[<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16">
                                <rect width="16" height="16"/></svg>]],
                      events = { mouse_clicked = "close_window", mouse_enter = "close_hover",
                                 on_key_pressed = "on_key" } },
                }
            "##,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let document = parse_document(
            &content,
            (Some(120.0), Some(48.0)),
            &mut ImageCache::default(),
        )
        .expect("读得出来");
        assert_eq!(document.regions.len(), 1);
        assert_eq!(document.regions[0].name, "close");
        assert_eq!(
            document.regions[0].handler("mouse_clicked"),
            Some("close_window")
        );
        assert_eq!(
            document.regions[0].handler("mouse_enter"),
            Some("close_hover")
        );
        assert_eq!(document.regions[0].handler("mouse_leave"), None);
        assert_eq!(
            document.regions[0].handler("key_pressed"),
            Some("on_key"),
            "on_key_pressed 归一成 key_pressed"
        );

        let bad = lua
            .load(
                r#"
                return {
                    width = 20, height = 20,
                    { type = "text_edit", name = "q", x = 0, y = 0, w = 20, h = 20,
                      events = { no_such_event = "x" } },
                }
            "#,
            )
            .eval::<mlua::Table>()
            .unwrap();
        assert!(
            parse_document(&bad, (Some(20.0), Some(20.0)), &mut ImageCache::default()).is_err()
        );
    }

    /// 图像缓存：同一份文件不重复解码（拿到同一个 `Arc`）；文件改过就重读。
    #[test]
    fn the_image_cache_reuses_unchanged_files_and_notices_rewrites() {
        let dir = std::env::temp_dir().join("cloudime-script-image-cache");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("icon.png");
        Pixmap::new(4, 4).unwrap().save_png(&path).unwrap();

        let mut cache = ImageCache::default();
        let first = cache.load(&path).expect("读得出来");
        let second = cache.load(&path).expect("读得出来");
        assert!(Arc::ptr_eq(&first, &second), "没改过就复用同一张位图");

        // 文件改了（尺寸变了）：必须重读，并把旧的那份从缓存里换掉
        Pixmap::new(5, 5).unwrap().save_png(&path).unwrap();
        // 有些文件系统 / 负载下连续两次写可能拿到同一个 mtime，缓存键是 `len + mtime`，
        // 会把这次写当成“没改过”。显式把 mtime 推后，保证测试不依赖时间戳粒度。
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(1))
            .unwrap();
        let third = cache.load(&path).expect("读得出来");
        assert!(!Arc::ptr_eq(&first, &third), "文件变了要重读");
        assert_eq!((third.width(), third.height()), (5, 5));
    }

    /// `window` 事件的载荷：滚轮量、命中元素、区域、动作名都带上了。
    #[test]
    fn the_window_event_payload_carries_delta_and_element() {
        let lua = mlua::Lua::new();
        let event = ScriptWindowEvent {
            window: 3,
            name: "面板".to_owned(),
            action: WindowAction::Wheel,
            x: 12.5,
            y: 8.0,
            element: Some(2),
            region: Some("plus".to_owned()),
            control: Some("title".to_owned()),
            instance: Some(InstanceInfo {
                subpage: "rows".to_owned(),
                instance: "rows[1]".to_owned(),
                item_index: 1,
                item_key: Some("2".to_owned()),
                local_name: "title".to_owned(),
                script: None,
            }),
            index: Some(4),
            item_key: Some("row-key".to_owned()),
            child_action: None,
            handler: Some("plus_clicked".to_owned()),
            text: Some("12".to_owned()),
            key: Some(0x41),
            modifier: Some(3),
            value: Some(42),
            delta: Some(120),
            ctrl: true,
            alt: false,
            shift: true,
        };
        let payload = event_payload(&lua, &event).unwrap();
        assert_eq!(payload.get::<String>("action").unwrap(), "wheel");
        assert!(payload.get::<bool>("ctrl").unwrap());
        assert!(!payload.get::<bool>("alt").unwrap());
        assert!(payload.get::<bool>("shift").unwrap());
        assert_eq!(payload.get::<String>("window").unwrap(), "面板");
        assert_eq!(payload.get::<String>("region").unwrap(), "plus");
        assert_eq!(payload.get::<String>("control").unwrap(), "title");
        assert_eq!(payload.get::<String>("subpage").unwrap(), "rows");
        assert_eq!(payload.get::<String>("instance").unwrap(), "rows[1]");
        assert_eq!(payload.get::<usize>("item_index").unwrap(), 1);
        assert_eq!(payload.get::<Option<i32>>("index").unwrap(), Some(4));
        assert_eq!(
            payload.get::<String>("item_key").unwrap(),
            "row-key".to_owned()
        );
        assert_eq!(
            payload.get::<String>("control_path").unwrap(),
            "rows[1].title"
        );
        assert_eq!(payload.get::<String>("handler").unwrap(), "plus_clicked");
        assert_eq!(payload.get::<String>("text").unwrap(), "12");
        assert_eq!(payload.get::<u32>("key").unwrap(), 0x41);
        assert_eq!(payload.get::<u8>("modifier").unwrap(), 3);
        assert_eq!(payload.get::<u64>("value").unwrap(), 42);
        assert_eq!(payload.get::<u32>("id").unwrap(), 3);
        assert_eq!(payload.get::<i32>("delta").unwrap(), 120);
        assert_eq!(payload.get::<usize>("element").unwrap(), 2);
        assert_eq!(payload.get::<f32>("x").unwrap(), 12.5);
    }

    /// `regions`：名字 / 命中形状 / `drag` 开关都读出来；重名判无效。
    #[test]
    fn regions_are_parsed_with_names_and_drag_flags() {
        let lua = mlua::Lua::new();
        let content = lua
            .load(
                r##"
                return {
                    width = 200, height = 100,
                    regions = {
                        { name = "plus",  x = 0,  y = 0, w = 40, h = 40, radius = 8 },
                        { name = "box",   x = 50, y = 0, w = 100, h = 40, drag = false },
                    },
                    { type = "rect", x = 0, y = 0, w = 200, h = 100, color = "#FFFFFFFF" },
                }
            "##,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let document = parse_document(
            &content,
            (Some(200.0), Some(100.0)),
            &mut ImageCache::default(),
        )
        .expect("读得出来");
        assert_eq!(document.elements.len(), 1);
        assert_eq!(document.regions.len(), 2);
        assert_eq!(document.regions[0].name, "plus");
        assert!(document.regions[0].draggable);
        assert!(document.regions[0].contains(20.0, 20.0), "圆角矩形中间");
        assert!(!document.regions[0].contains(150.0, 20.0));
        assert_eq!(document.regions[1].name, "box");
        assert!(!document.regions[1].draggable, "drag = false");

        // 重名 → 整份内容判无效
        let content = lua
            .load(
                r#"
                return {
                    regions = {
                        { name = "same", x = 0, y = 0, w = 10, h = 10 },
                        { name = "same", x = 20, y = 0, w = 10, h = 10 },
                    },
                }
            "#,
            )
            .eval::<mlua::Table>()
            .unwrap();
        assert!(
            parse_document(
                &content,
                (Some(200.0), Some(100.0)),
                &mut ImageCache::default()
            )
            .is_err(),
            "区域名字重复该报错"
        );
    }

    /// 区域声明的 `combine` / `prune`：合并（并集）与剪除（差集）都进命中范围。
    #[test]
    fn region_combine_and_prune_are_parsed() {
        let lua = mlua::Lua::new();
        let content = lua
            .load(
                r##"
                return {
                    regions = {
                        {
                            name = "union", x = 0, y = 0, w = 100, h = 100,
                            combine = { x = 50, y = 50, w = 100, h = 100 },
                            prune = { { x = 60, y = 60, w = 20, h = 20 } },
                        },
                    },
                    { type = "rect", x = 0, y = 0, w = 10, h = 10, color = "#FF000000" },
                }
            "##,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let document = parse_document(
            &content,
            (Some(200.0), Some(100.0)),
            &mut ImageCache::default(),
        )
        .expect("读得出来");
        let region = &document.regions[0];
        assert_eq!(region.name, "union");
        assert!(region.contains(25.0, 25.0), "原始形状");
        assert!(region.contains(120.0, 60.0), "合并进来的那一块");
        assert!(!region.contains(70.0, 70.0), "剪掉的小块");
        assert!(!region.contains(120.0, 20.0), "两个形状都没盖住");
    }

    /// 区域不必是矩形：圆、带洞的环、任意闭合路径都能声明。
    #[test]
    fn region_shapes_cover_circles_and_paths() {
        let lua = mlua::Lua::new();
        let content = lua
            .load(
                r##"
                return {
                    regions = {
                        { name = "circle", shape = "circle", cx = 50, cy = 50, radius = 20 },
                        {
                            name = "ring", x = 0, y = 0, w = 100, h = 100,
                            prune = { shape = "circle", cx = 50, cy = 50, radius = 10 },
                        },
                        {
                            name = "tri", shape = "path",
                            commands = { {"M", 0, 0}, {"L", 40, 0}, {"L", 0, 40}, {"Z"} },
                        },
                    },
                    { type = "rect", x = 0, y = 0, w = 10, h = 10, color = "#FF000000" },
                }
            "##,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let document = parse_document(
            &content,
            (Some(200.0), Some(100.0)),
            &mut ImageCache::default(),
        )
        .expect("读得出来");
        assert_eq!(document.regions.len(), 3);

        let circle = &document.regions[0];
        assert!(circle.contains(50.0, 50.0));
        assert!(circle.contains(68.0, 50.0), "贴着边也算在圆里");
        assert!(!circle.contains(20.0, 20.0));

        let ring = &document.regions[1];
        assert!(ring.contains(5.0, 5.0), "环的外圈");
        assert!(!ring.contains(50.0, 50.0), "中间挖掉的圆");

        let triangle = &document.regions[2];
        assert!(triangle.contains(10.0, 10.0));
        assert!(!triangle.contains(30.0, 30.0), "斜边外面");
    }

    /// `label` / `text_block` / `static_shape` / `static_image` / `panel` 都能从元素表解析出来。
    #[test]
    fn static_controls_are_parsed_from_the_content_table() {
        let dir = std::env::temp_dir().join("cloudime-script-controls");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image_path = dir.join("dot.png");
        Pixmap::new(2, 2).unwrap().save_png(&image_path).unwrap();

        let lua = mlua::Lua::new();
        let source = format!(
            r##"
            return {{
                width = 200, height = 120,
                {{ type = "label", x = 4, y = 4, size = 14,
                   runs = {{ {{ text = "云朵", color = "#FF0000FF" }}, {{ text = "输入法" }} }} }},
                {{ type = "text_block", x = 4, y = 24, text = "第一行\n第二行",
                   size = 10, line_spacing = 4, color = "#FF333333" }},
                {{ type = "static_shape", shape = "circle", cx = 20, cy = 60,
                   radius = 8, color = "#FFFF0000" }},
                {{ type = "static_image", x = 40, y = 60, w = 20, h = 10,
                   path = [[{}]] }},
                {{ type = "panel", x = 100, y = 4, w = 90, h = 100,
                   children = {{
                       {{ type = "static_shape", shape = "round_rect", x = 4, y = 4,
                          w = 40, h = 20, radius = 6, color = "#FF00FF00" }},
                   }} }},
            }}
            "##,
            image_path.display()
        );
        let content = lua.load(&source).eval::<mlua::Table>().unwrap();
        let document = parse_document(
            &content,
            (Some(200.0), Some(120.0)),
            &mut ImageCache::default(),
        )
        .expect("读得出来");
        assert_eq!(document.elements.len(), 5);

        match &document.elements[0] {
            Element::Label(label) => {
                assert_eq!(label.runs.len(), 2);
                assert_eq!(label.runs[0].color, Color::rgba(0, 0, 255, 255));
                assert_eq!(label.runs[1].color, Color::rgb(0, 0, 0), "缺省黑色");
                assert_eq!(label.slot, FontSlot::Candidate);
            }
            other => panic!("不是 label：{other:?}"),
        }
        match &document.elements[1] {
            Element::TextBlock(block) => {
                assert_eq!(block.text, "第一行\n第二行");
                assert_eq!(block.line_spacing, 4.0);
                assert_eq!(block.color, Color::rgb(0x33, 0x33, 0x33));
                assert_eq!(block.slot, FontSlot::ItemNumber);
            }
            other => panic!("不是 text_block：{other:?}"),
        }
        assert!(matches!(
            &document.elements[2],
            Element::StaticShape(StaticShape::Circle { radius, .. }) if (*radius - 8.0).abs() < 0.01
        ));
        assert!(matches!(
            &document.elements[3],
            Element::StaticImage(image) if (image.width - 20.0).abs() < 0.01
                && (image.height - 10.0).abs() < 0.01
                && image.image.width() == 2
        ));
        match &document.elements[4] {
            Element::Panel(panel) => {
                assert_eq!(panel.children.len(), 1);
                assert_eq!(panel.radius, 6.0);
                assert_eq!(panel.color, Color::rgba(0xE0, 0xE0, 0xE0, 0xFF));
                assert_eq!(panel.border_width, 1.0);
                assert!(panel.fill.is_none(), "面板缺省无填充");
                assert!(matches!(
                    &panel.children[0],
                    Element::StaticShape(StaticShape::RoundRect { radius, .. })
                        if (*radius - 6.0).abs() < 0.01
                ));
            }
            other => panic!("不是 panel：{other:?}"),
        }
    }

    /// `flat_svg_button`：背景尺寸默认取 SVG 画板，区域自动生成，三种状态颜色都读出来。
    #[test]
    fn flat_svg_buttons_parse_artboard_size_colors_and_region() {
        let lua = mlua::Lua::new();
        let content = lua
            .load(
                r##"
                return {
                    width = 100, height = 100,
                    {
                        type = "flat_svg_button", x = 10, y = 10,
                        svg = [[<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20">
                                  <rect x="4" y="4" width="12" height="12"/></svg>]],
                        shape = "round_rect", radius = 3,
                        normal  = { background = "#00000000", svg = "#FF000000" },
                        hovered = { background = "#FFFF3300", svg = "#FFFFFFFF" },
                        pressed = { background = "#FFCC2900", svg = "#FFFFFFFF" },
                    },
                }
            "##,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let document = parse_document(
            &content,
            (Some(100.0), Some(100.0)),
            &mut ImageCache::default(),
        )
        .expect("读得出来");
        let Element::FlatSvgButton(button) = &document.elements[0] else {
            panic!("不是 flat_svg_button：{:?}", document.elements[0]);
        };
        assert_eq!(
            (button.width, button.height),
            (20.0, 20.0),
            "用 SVG 画板尺寸"
        );
        assert_eq!(button.region_name, "flat_svg_button_1");
        assert_eq!(button.state, ButtonState::Normal);
        assert!(
            matches!(button.shape, ButtonShape::RoundRect { radius } if (radius - 3.0).abs() < 0.01)
        );
        assert_eq!(button.normal.background, Color::rgba(0, 0, 0, 0));
        assert_eq!(button.hovered.background, Color::rgba(255, 51, 0, 255));
        assert_eq!(button.hovered.svg, Color::rgb(255, 255, 255));
        assert_eq!(button.pressed.background, Color::rgba(0xCC, 0x29, 0, 255));

        assert_eq!(document.regions.len(), 1, "按钮自动带来一个区域");
        let region = &document.regions[0];
        assert_eq!(region.name, "flat_svg_button_1");
        assert!(!region.draggable);
        assert!(matches!(
            region.shape,
            HitShape::RoundRect { x, y, width, height, radius }
                if (x - 10.0).abs() < 0.01 && (y - 10.0).abs() < 0.01
                    && (width - 20.0).abs() < 0.01 && (height - 20.0).abs() < 0.01
                    && (radius - 3.0).abs() < 0.01
        ));
    }

    /// `window_icon`：设置页标题栏同款的设备像素字形，只画不接鼠标。
    #[test]
    fn window_icons_parse_glyphs_and_colors() {
        let lua = mlua::Lua::new();
        let content = lua
            .load(
                r##"
                return {
                    width = 100, height = 100,
                    {
                        type = "window_icon", name = "max_icon", x = 13, y = 8,
                        size = 12, glyph = "maximize", color = "#FF1C1C1E",
                    },
                }
            "##,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let document = parse_document(
            &content,
            (Some(100.0), Some(100.0)),
            &mut ImageCache::default(),
        )
        .expect("读得出来");
        let Element::WindowIcon {
            x,
            y,
            size,
            glyph,
            color,
        } = &document.elements[0]
        else {
            panic!("不是 window_icon：{:?}", document.elements[0]);
        };
        assert_eq!((*x, *y, *size), (13.0, 8.0, 12.0));
        assert_eq!(*glyph, WindowGlyph::Maximize);
        assert_eq!(*color, Color::rgb(0x1C, 0x1C, 0x1E));
        assert!(document.regions.is_empty(), "静态图标不接鼠标");
    }

    /// `text_button`：文本范围 + 内边距决定最小尺寸，字体 / 阴影 / 默认键都读出来。
    #[test]
    fn text_buttons_parse_text_size_font_shadow_and_default_button() {
        let lua = mlua::Lua::new();
        let content = lua
            .load(
                r##"
                return {
                    width = 200, height = 100,
                    {
                        type = "text_button", name = "ok", x = 10, y = 10,
                        w = 10, h = 10, text = "OK",
                        text_color = "#FF112233",
                        font = { size = 20, weight = 600, italic = true },
                        background = { shape = "round_rect", radius = 5, color = "#FF445566" },
                        normal = { background = "#FF010203", text = "#FF040506" },
                        hovered = { background = "#FF070809", text = "#FF0A0B0C" },
                        pressed = { background = "#FF0D0E0F", text = "#FF101112" },
                        disabled = { background = "#FF131415", text = "#FF161718" },
                        shadow = { color = "#5A000000", offset = { x = 3, y = 7 } },
                        show_shadow = true,
                        enabled = false,
                        default_button = "enter",
                        events = { mouse_clicked = "confirm" },
                    },
                }
            "##,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let hook: crate::runtime::LayoutMeasureHook =
            Rc::new(|_text, size, _spacing, _font| Some((size * 1.5, size * 1.25)));
        let document = with_parse_measure(Some(&hook), || {
            parse_document(
                &content,
                (Some(200.0), Some(100.0)),
                &mut ImageCache::default(),
            )
        })
        .expect("读得出来");
        let Element::FlatSvgButton(button) = &document.elements[0] else {
            panic!("不是 text_button：{:?}", document.elements[0]);
        };
        assert_eq!(button.width, 54.0, "最宽一行 30 + 左右内边距各 12");
        assert_eq!(button.height, 37.0, "行高 25 + 上下内边距各 6");
        assert!(button.svg.is_empty());
        let text = button.text.as_ref().expect("文本按钮有文本");
        assert_eq!(text.text, "OK");
        assert_eq!(text.color, Color::rgb(0x04, 0x05, 0x06));
        assert_eq!(text.size, 20.0);
        assert_eq!(text.weight, 600);
        assert!(text.italic);
        assert_eq!(button.default_button, Some(DefaultButton::Enter));
        assert!(!button.enabled);
        assert!(button.show_shadow);
        assert_eq!(button.normal.background, Color::rgb(0x01, 0x02, 0x03));
        assert_eq!(button.normal.svg, Color::rgb(0x04, 0x05, 0x06));
        assert_eq!(button.hovered.background, Color::rgb(0x07, 0x08, 0x09));
        assert_eq!(button.hovered.svg, Color::rgb(0x0A, 0x0B, 0x0C));
        assert_eq!(button.pressed.background, Color::rgb(0x0D, 0x0E, 0x0F));
        assert_eq!(button.pressed.svg, Color::rgb(0x10, 0x11, 0x12));
        assert_eq!(button.disabled.background, Color::rgb(0x13, 0x14, 0x15));
        assert_eq!(button.disabled.svg, Color::rgb(0x16, 0x17, 0x18));
        let shadow = button.shadow.expect("文本按钮缺省有阴影");
        assert_eq!(shadow.offset_x, 3.0);
        assert_eq!(shadow.offset_y, 7.0);
        assert!(matches!(
            button.shape,
            ButtonShape::RoundRect { radius } if (radius - 5.0).abs() < 0.01
        ));
        assert_eq!(document.regions.len(), 1);
        assert_eq!(document.regions[0].name, "ok");
    }

    /// `text_edit`：默认胶囊尺寸 / 文本区几何 / 自动区域；有 SVG 时文本区让到旁边。
    #[test]
    fn text_edits_parse_capsule_and_text_area_geometry() {
        let lua = mlua::Lua::new();
        let content = lua
            .load(
                r##"
                return {
                    width = 320, height = 100,
                    { type = "text_edit", name = "plain", x = 10, y = 10, w = 200, h = 24,
                      text = "hello" },
                    { type = "text_edit", name = "with_icon", x = 10, y = 50, w = 300, h = 24,
                      svg = [[<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
                                <rect width="32" height="32"/></svg>]],
                      svg_align = "left", svg_color = "#FF00AA00",
                      selection_background = "#FF112233", selection_color = "#FF445566",
                      caret_color = "#FF778899" },
                }
            "##,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let document = parse_document(
            &content,
            (Some(320.0), Some(100.0)),
            &mut ImageCache::default(),
        )
        .expect("读得出来");
        assert_eq!(document.regions.len(), 2, "每个 text_edit 自动一个区域");

        let Element::TextEdit(plain) = &document.elements[0] else {
            panic!("不是 text_edit：{:?}", document.elements[0]);
        };
        assert_eq!(plain.region_name, "plain");
        assert_eq!(plain.radius, 12.0, "缺省胶囊：高的一半");
        assert!(plain.fill.is_none());
        assert!(plain.border.is_none(), "缺省用 #FFC8C8C8");
        assert_eq!(plain.border_width, 1.0);
        assert!(plain.border_width_fixed, "缺省边框固定 1 物理像素");
        assert!(plain.svg.is_none());
        assert_eq!(plain.font, FontSlot::Candidate, "缺省候选项字体");
        assert!(plain.size.is_none(), "字号缺省跟主题");
        assert!(plain.selection_background.is_none());
        assert!(plain.selection_color.is_none());
        assert!(plain.caret_color.is_none());
        assert_eq!(plain.edit_rect(), (12.0, 1.0, 176.0, 22.0));

        let Element::TextEdit(with_icon) = &document.elements[1] else {
            panic!("不是 text_edit：{:?}", document.elements[1]);
        };
        assert!(with_icon.svg.is_some());
        assert_eq!(with_icon.svg_width(), 24.0, "图标按背景高度缩放");
        assert_eq!(with_icon.edit_rect(), (30.0, 1.0, 248.0, 22.0));
        assert_eq!(with_icon.svg_tint, Some(Color::rgba(0, 170, 0, 255)));
        assert_eq!(
            with_icon.selection_background,
            Some(Color::rgba(17, 34, 51, 255))
        );
        assert_eq!(
            with_icon.selection_color,
            Some(Color::rgba(68, 85, 102, 255))
        );
        assert_eq!(with_icon.caret_color, Some(Color::rgba(119, 136, 153, 255)));

        assert!(matches!(
            &document.regions[0],
            Region { name, draggable: false, .. } if name == "plain"
        ));
    }

    /// `cloudime.image.load` 的句柄可以直接放进 `static_image`（生命周期由 Arc 持有）；
    /// 不写 `w` / `h` 时用图片自身尺寸。
    #[test]
    fn static_images_accept_a_memory_handle() {
        use crate::Runtime;

        let dir = std::env::temp_dir().join("cloudime-script-image-handle");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image_path = dir.join("dot.png");
        Pixmap::new(3, 4).unwrap().save_png(&image_path).unwrap();

        let runtime = Runtime::none();
        let lua = runtime.lua();
        let handle = lua
            .load(format!(
                "return cloudime.image.load([[{}]])",
                image_path.display()
            ))
            .eval::<mlua::AnyUserData>()
            .expect("图像句柄");
        let content = lua
            .load(
                r#"return { width = 40, height = 40,
                    { type = "static_image", x = 0, y = 0 } }"#,
            )
            .eval::<mlua::Table>()
            .unwrap();
        let element: mlua::Table = content.get(1).unwrap();
        element.set("image", handle).unwrap();
        let document = parse_document(
            &content,
            (Some(40.0), Some(40.0)),
            &mut ImageCache::default(),
        )
        .expect("句柄解析得出来");
        match &document.elements[0] {
            Element::StaticImage(image) => {
                assert_eq!((image.image.width(), image.image.height()), (3, 4));
                assert_eq!((image.width, image.height), (3.0, 4.0));
            }
            other => panic!("不是 static_image：{other:?}"),
        }
    }

    /// 图像句柄的变换方法：scale / rotate / flip / to_gray / use_path_mask。
    #[test]
    fn image_handles_expose_transformations() {
        use crate::Runtime;

        let dir = std::env::temp_dir().join("cloudime-script-image-transform");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image_path = dir.join("dot.png");
        Pixmap::new(4, 2).unwrap().save_png(&image_path).unwrap();

        let runtime = Runtime::none();
        let lua = runtime.lua();
        let handle = lua
            .load(format!(
                "return cloudime.image.load([[{}]])",
                image_path.display()
            ))
            .eval::<mlua::AnyUserData>()
            .expect("图像句柄");
        lua.globals().set("img", handle.clone()).unwrap();
        lua.load(
            r#"
            img:scale(2)                       -- 8 × 4
            img:rotate(90)                     -- 4 × 8
            img:flip("horizontal")
            img:to_gray()
            img:use_path_mask({ { "M", 0, 0 }, { "L", 4, 0 }, { "L", 4, 8 },
                                { "L", 0, 8 }, { "Z" } })
            "#,
        )
        .exec()
        .unwrap();
        let image = handle.borrow::<ImageHandle>().unwrap().snapshot();
        assert_eq!((image.width(), image.height()), (4, 8));
        let pixel = image.pixel(0, 0).unwrap();
        assert_eq!(
            (pixel.red(), pixel.green(), pixel.blue()),
            (pixel.red(), pixel.red(), pixel.red()),
            "to_gray 之后 RGB 相等"
        );
    }

    /// `svg` 元素可以给 `path` 直接读文件；文件不存在时整份内容报错。
    #[test]
    fn svg_elements_can_load_a_file() {
        let dir = std::env::temp_dir().join("cloudime-script-svg-file");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("icon.svg");
        std::fs::write(
            &path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10"/></svg>"#,
        )
        .unwrap();

        let lua = mlua::Lua::new();
        let source = format!(
            r#"return {{ width = 40, height = 40, {{ type = "svg", x = 0, y = 0, size = 20, path = [[{}]] }} }}"#,
            path.display()
        );
        let content = lua.load(&source).eval::<mlua::Table>().unwrap();
        let document = parse_document(
            &content,
            (Some(40.0), Some(40.0)),
            &mut ImageCache::default(),
        )
        .expect("读得出来");
        match &document.elements[0] {
            Element::Svg { source, .. } => assert!(source.contains("<svg")),
            other => panic!("不是 svg 元素：{other:?}"),
        }

        let content = lua
            .load(
                r#"return { width = 40, height = 40,
                    { type = "svg", x = 0, y = 0, size = 20, path = "missing.svg" } }"#,
            )
            .eval::<mlua::Table>()
            .unwrap();
        assert!(
            parse_document(
                &content,
                (Some(40.0), Some(40.0)),
                &mut ImageCache::default()
            )
            .is_err(),
            "文件不存在该报错"
        );
    }

    /// `region_contains` / `region_relation`：在工人线程上查区域镜像（含合并 / 剪除之后）。
    #[test]
    fn region_queries_answer_from_the_script_side_mirror() {
        let lua = mlua::Lua::new();
        let handle = handle(
            &lua,
            Kind::Independent,
            1,
            "面板",
            (Some(200.0), Some(100.0)),
            Rc::new(RefCell::new(Vec::new())),
            Rc::new(RefCell::new(ImageCache::default())),
            Rc::new(RefCell::new(std::collections::HashMap::new())),
            None,
            None,
            None,
            serde_json::Value::Null,
            false,
        )
        .unwrap();
        lua.globals().set("win", handle).unwrap();
        lua.load(
            r#"
            win:set_content{
                width = 200, height = 100,
                regions = {
                    { name = "a", x = 0, y = 0, w = 40, h = 40 },
                    { name = "b", x = 100, y = 60, w = 40, h = 40 },
                    { name = "big", x = 0, y = 0, w = 100, h = 100 },
                    { name = "small", x = 10, y = 10, w = 20, h = 20 },
                    { name = "same", x = 0, y = 0, w = 40, h = 40 },
                },
            }

            assert(win:region_contains("a", 10, 10) == true)
            assert(win:region_contains("a", 150, 10) == false)
            assert(win:region_contains("missing", 10, 10) == nil)

            assert(win:region_relation("a", "b").relation == "disjoint")
            assert(win:region_relation("big", "small").relation == "contains")
            assert(win:region_relation("big", "small").contains == "a")
            assert(win:region_relation("small", "big").contains == "b")
            assert(win:region_relation("a", "same").relation == "coincide")
            assert(win:region_relation("a", "missing") == nil)

            -- 合并 / 剪除之后镜像同步更新
            win:combine_region("a", { x = 60, y = 0, w = 20, h = 20 })
            assert(win:region_contains("a", 65, 5) == true)
            win:prune_region("a", { x = 0, y = 0, w = 5, h = 5 })
            assert(win:region_contains("a", 2, 2) == false)
            assert(win:region_relation("a", "same").relation == "intersect")
            "#,
        )
        .exec()
        .unwrap();
    }
}
