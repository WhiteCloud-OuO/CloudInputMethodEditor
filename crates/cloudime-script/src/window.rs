//! 脚本窗口：`cloudime.window.create` / `cloudime.window.create_auxiliary` 的请求与句柄。
//!
//! 脚本在**工人线程**上跑，窗口在 CloudUI 脚本窗口宿主线程上：两边不能互相调用，这里只把
//! 脚本要的东西读成普通数据（[`Request`]），由 Server 在派发结束后取走、交给宿主线程执行。
//!
//! 窗口内容统一走 CloudUI AppLayout JSON 布局（[`LayoutSpec`]）；旧 v1 元素表 / 内联
//! `set_content` 已删除。

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Cursor, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use cloud_ui_render::{Color, FontSlot, InstanceInfo};

use crate::runtime::ScriptInstanceId;

use crate::mlua;

/// 窗口编号：脚本那一侧只当句柄的一部分，UI 线程按它认窗口。
pub type WindowId = u32;

#[derive(Clone, Copy, Default)]
struct CachedListBoxState {
    selected: Option<i32>,
    scroll: usize,
}

thread_local! {
    /// UI 线程派回来的列表盒状态镜像；查询接口读它，避免为读一个整数再走一次同步回环。
    static LIST_BOX_STATES: RefCell<HashMap<(WindowId, String), CachedListBoxState>> =
        RefCell::new(HashMap::new());

}

pub(crate) fn forget_window(id: WindowId) {
    LIST_BOX_STATES.with(|states| {
        states.borrow_mut().retain(|(window, _), _| *window != id);
    });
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

/// 脚本侧看到的编辑框文本缓存：`(窗口编号, 控件名) → 最近一次文本`。
/// UI 线程通过 `text_changed` 事件刷新，`get_text` 直接读它（不阻塞工人线程）。
pub(crate) type TextCache = Rc<RefCell<HashMap<(WindowId, String), String>>>;

/// 篮子里的一个文件：唯一标识符、路径与文件名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BasketFileInfo {
    /// 篮子分配的唯一标识符。
    pub id: String,

    /// 文件路径。
    pub path: PathBuf,

    /// 文件名（不含目录）。
    pub name: String,
}

/// 篮子的三种读写形式（Lua 里写 `stream` / `text` / `binary`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BasketIoMode {
    /// 数据流。
    Stream,

    /// 纯文本（UTF-8）。
    Text,

    /// 二进制字节。
    Binary,
}

impl BasketIoMode {
    /// 解析 Lua / 配置里的写法。
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "stream" => Some(Self::Stream),
            "text" => Some(Self::Text),
            "binary" => Some(Self::Binary),
            _ => None,
        }
    }

    /// 规范名称。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stream => "stream",
            Self::Text => "text",
            Self::Binary => "binary",
        }
    }
}

/// 篮子读写的载荷：数据流字节、纯文本或二进制字节。
#[derive(Debug, Clone)]
pub enum BasketData {
    /// 数据流的整段字节（游标由 Lua 侧 `BasketStream` 维护）。
    Stream(Vec<u8>),

    /// 纯文本。
    Text(String),

    /// 二进制字节。
    Binary(Vec<u8>),
}

/// 脚本窗口里对篮子的一次同步调用。
#[derive(Debug, Clone)]
pub struct BasketRequest {
    /// 篮子所在的窗口。
    pub window: WindowId,

    /// 篮子控件名。
    pub name: String,

    /// 调用哪个方法。
    pub method: BasketMethod,
}

/// 篮子句柄上的方法。
#[derive(Debug, Clone)]
pub enum BasketMethod {
    /// 当前文件列表。
    Files,

    /// 当前拿出的文件标识符。
    Picked,

    /// 丢弃文件并释放占用。
    Discard { id: String, save: bool },

    /// 取消内存更改并重新加载。
    Reload { id: String },

    /// 清空篮子。
    Clear { save: bool },

    /// 按当前逻辑内容复制副本到绝对路径。
    CloneToFile { id: String, path: String },

    /// 拿出（选中）文件。
    PickUp { id: String },

    /// 读取当前拿出的文件。
    ReadFile { mode: BasketIoMode },

    /// 写当前拿出的文件（只改内存）。
    SaveFile {
        mode: BasketIoMode,
        data: BasketData,
    },

    /// 把内存更改写回文件系统。
    Synchronize { id: String },
}

/// 篮子同步调用的返回值。
#[derive(Debug, Clone)]
pub enum BasketResult {
    /// 没有返回值（操作成功）。
    Unit,

    /// 文件列表。
    Files(Vec<BasketFileInfo>),

    /// 当前拿出的文件标识符。
    Picked(Option<String>),

    /// 读取到的内容。
    Data(BasketData),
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
    /// 建这块窗口的脚本运行实例编号。
    pub script_instance: ScriptInstanceId,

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
}

/// 辅助窗口（宿主名下的资产）的创建参数。
#[derive(Debug, Clone)]
pub struct AuxiliarySpec {
    /// 建这件辅助窗口的脚本运行实例编号。
    pub script_instance: ScriptInstanceId,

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

    /// 是否模态：显示时禁用宿主输入，隐藏 / 关闭后恢复。
    pub modal: bool,

    /// 是否每次显示都居中盖在宿主内容区上（覆盖自动贴边与 `gap`）。
    pub center: bool,

    /// 接不接鼠标（`true` 才在创建时声明 `able_to_get_focus`）。
    pub interactive: bool,

    /// 要不要阴影。
    pub shadow: bool,
}

/// 对话框实例的外观属性（脚本侧 DTO）。
///
/// 与 `cloud-ui` 的 `dialog::DialogStyle` 一一对应；两边都依赖 `cloud-ui-render`，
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

/// 系统「另存为」文件对话框的一条过滤器：界面上的名字 + 扩展名列表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDialogFilter {
    pub label: String,
    /// 扩展名；`"txt"` / `".txt"` / `"*"` 都行，空列表显示 `*.*`。
    pub extensions: Vec<String>,
}

/// 脚本同步系统「另存为」文件对话框请求（`cloudime.window.save_file_dialog`）。
#[derive(Debug, Clone)]
pub struct SaveFileDialogRequest {
    /// 宿主脚本窗口；`None` = 没有宿主窗口（不依赖脚本窗口也能弹）。
    pub owner: Option<WindowId>,
    pub title: String,
    pub default_name: Option<String>,
    pub default_dir: Option<String>,
    pub default_extension: Option<String>,
    pub filters: Vec<FileDialogFilter>,
}

/// 脚本对窗口的一次操作：工人线程产出，CloudUI 宿主线程按顺序执行。
#[derive(Debug, Clone)]
pub enum Request {
    /// 建一块独立窗口（布局随后用 [`Request::LoadLayout`] 送）。
    Create(WindowId, WindowSpec),

    /// 建一件辅助窗口（宿主名下的一件资产）。
    CreateAuxiliary(WindowId, AuxiliarySpec),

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

    /// 显示；`position` 是内容区左上角的屏幕坐标（点），`None` = 上次的位置 / 光标旁。
    Show(WindowId, Option<(f32, f32)>),

    /// 收起。
    Hide(WindowId),

    /// 销毁（独立窗口连名下资产一起放掉）。
    Close(WindowId),

    /// 把逻辑焦点指定给这件辅助窗口 / 交还给宿主；独立窗口则是拿键盘焦点。
    Focus(WindowId),

    /// 把键盘焦点交给某个 `text_edit` / `text_box` 控件。
    FocusText { id: WindowId, name: String },

    /// 设置某个 `text_edit` / `text_box` 的文本（按控件名找）。
    SetText {
        id: WindowId,
        name: String,
        text: String,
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

    /// 设置 `list_box` 的选中项；`-1` 表示取消选择。
    ListBoxSelect {
        id: WindowId,
        name: String,
        index: i32,
    },
}

/// 窗口句柄是「独立窗口」还是「辅助窗口」（同一套方法，落点不同）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Independent,
    Auxiliary,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Independent => "window",
            Self::Auxiliary => "auxiliary",
        }
    }
}

/// 窗口尺寸上下限（点）。
const MIN_SIZE: f32 = 8.0;
const MAX_SIZE: f32 = 2048.0;

/// 给一个窗口句柄装上方法：布局 / 数据 / 文本 / 列表 / 显示与关闭。
///
/// 句柄是一张普通表（`kind` / `name` / `width` / `height` 只是给人看的），方法闭包里带着编号。
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle(
    lua: &mlua::Lua,
    kind: Kind,
    id: WindowId,
    name: &str,
    size: (Option<f32>, Option<f32>),
    requests: Rc<RefCell<Vec<Request>>>,
    texts: TextCache,
    basket_hook: Rc<RefCell<Option<crate::runtime::BasketHook>>>,
    initial_layout: Option<PathBuf>,
    initial_data: serde_json::Value,
) -> mlua::Result<mlua::Table> {
    let handle = lua.create_table()?;
    handle.set("id", id)?;
    handle.set("kind", kind.as_str())?;
    handle.set("name", name)?;
    handle.set("width", size.0)?;
    handle.set("height", size.1)?;

    // 最近一次布局文件与数据上下文：`set_data` 只重跑布局，不再读文件。
    let layout_path = Rc::new(RefCell::new(initial_layout));
    let layout_data = Rc::new(RefCell::new(initial_data));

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
    let current_path = layout_path.clone();
    let current_data = layout_data.clone();
    handle.set(
        "load_layout",
        lua.create_function(
            move |_lua, (this, path, data): (mlua::Table, String, Option<mlua::Table>)| {
                let data = match data {
                    Some(data) => lua_to_json(mlua::Value::Table(data))?,
                    None => current_data.borrow().clone(),
                };
                let size = crate::layout_file::app_size(Path::new(&path))?;
                if let Some((width, height)) = size {
                    this.set("width", width)?;
                    this.set("height", height)?;
                }
                *current_path.borrow_mut() = Some(PathBuf::from(&path));
                *current_data.borrow_mut() = data.clone();
                layout_requests.borrow_mut().push(Request::LoadLayout(
                    id,
                    LayoutSpec {
                        path: PathBuf::from(path),
                        data,
                    },
                ));
                Ok(())
            },
        )?,
    )?;

    let data_requests = requests.clone();
    let data_path = layout_path.clone();
    let data_state = layout_data.clone();
    handle.set(
        "set_data",
        lua.create_function(move |_, (_this, data): (mlua::Table, mlua::Table)| {
            let data = lua_to_json(mlua::Value::Table(data))?;
            if *data_state.borrow() == data {
                return Ok(());
            }
            *data_state.borrow_mut() = data.clone();
            if data_path.borrow().is_none() {
                return Ok(());
            }
            data_requests.borrow_mut().push(Request::SetData(id, data));
            Ok(())
        })?,
    )?;

    handle.set(
        "set_visible",
        lua.create_function(
            move |_, (_this, path, _visible): (mlua::Table, String, bool)| -> mlua::Result<()> {
                Err(mlua::Error::RuntimeError(format!(
                    "AppLayout 不支持 set_visible({path})；请在节点上写 visible 绑定再用 set_data 改值"
                )))
            },
        )?,
    )?;

    let scroll_requests = requests.clone();
    handle.set(
        "set_scroll",
        lua.create_function(
            move |_, (_this, name, offset): (mlua::Table, String, f32)| -> mlua::Result<()> {
                scroll_requests
                    .borrow_mut()
                    .push(Request::SetScroll { id, name, offset });
                Ok(())
            },
        )?,
    )?;

    handle.set(
        "get_selected_index",
        lua.create_function(move |_, (_this, name): (mlua::Table, String)| {
            Ok(cached_list_box_selected(id, &name))
        })?,
    )?;

    handle.set(
        "get_scroll_offset",
        lua.create_function(move |_, (_this, name): (mlua::Table, String)| {
            Ok(cached_list_box_scroll(id, &name))
        })?,
    )?;

    let list_box_requests = requests.clone();
    handle.set(
        "list_box",
        lua.create_function(move |lua, (_this, name): (mlua::Table, String)| {
            let handle = lua.create_table()?;

            handle.set(
                "scroll_to",
                lua.create_function(
                    move |_, (_this, _index): (mlua::Table, usize)| -> mlua::Result<()> {
                        Err(mlua::Error::RuntimeError(
                            "list_box.scroll_to 尚未支持：CloudUI AppLayout 暂不提供按行滚动，请用 set_scroll 或数据绑定"
                                .to_owned(),
                        ))
                    },
                )?,
            )?;

            let select_requests = list_box_requests.clone();
            let select_name = name.clone();
            handle.set(
                "set_selected_index",
                lua.create_function(move |_, (_this, index): (mlua::Table, i32)| {
                    cache_list_box_selected(id, &select_name, index);
                    select_requests.borrow_mut().push(Request::ListBoxSelect {
                        id,
                        name: select_name.clone(),
                        index,
                    });
                    Ok(())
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

            let properties_name = name.clone();
            let properties = lua.create_table()?;
            properties.set(
                "__index",
                lua.create_function(move |_, (this, key): (mlua::Table, String)| {
                    match key.as_str() {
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
            let newindex_requests = list_box_requests.clone();
            let newindex_name = name;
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
                            newindex_requests.borrow_mut().push(Request::ListBoxSelect {
                                id,
                                name: newindex_name.clone(),
                                index,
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

    let list_box_select_requests = requests.clone();
    handle.set(
        "set_selected_index",
        lua.create_function(move |_, (_this, name, index): (mlua::Table, String, i32)| {
            cache_list_box_selected(id, &name, index);
            list_box_select_requests
                .borrow_mut()
                .push(Request::ListBoxSelect { id, name, index });
            Ok(())
        })?,
    )?;

    let basket_lookup = basket_hook;
    handle.set(
        "basket",
        lua.create_function(move |lua, (_this, name): (mlua::Table, String)| {
            basket_handle(lua, id, name, basket_lookup.clone())
        })?,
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
    let close_texts = texts.clone();
    handle.set(
        "close",
        lua.create_function(move |_, _this: mlua::Table| {
            forget_window(id);
            close_texts
                .borrow_mut()
                .retain(|(window, _), _| *window != id);
            close_requests.borrow_mut().push(Request::Close(id));
            Ok(())
        })?,
    )?;

    let focus_requests = requests.clone();
    handle.set(
        "focus",
        lua.create_function(move |_, (_this, focus): (mlua::Table, Option<bool>)| {
            if focus == Some(false) {
                return Err(mlua::Error::RuntimeError(
                    "CloudUI 宿主不支持主动失焦（win:focus(false)）；请改用 hide() 或关闭窗口"
                        .to_owned(),
                ));
            }
            focus_requests.borrow_mut().push(Request::Focus(id));
            Ok(())
        })?,
    )?;
    Ok(handle)
}

/// `win:basket(name)` 返回的篮子句柄：文件与读写方法都同步转到 UI 线程执行。
fn basket_handle(
    lua: &mlua::Lua,
    window: WindowId,
    name: String,
    hook: Rc<RefCell<Option<crate::runtime::BasketHook>>>,
) -> mlua::Result<mlua::Table> {
    let handle = lua.create_table()?;
    handle.set("name", name.clone())?;

    let files_hook = hook.clone();
    let files_name = name.clone();
    handle.set(
        "files",
        lua.create_function(move |lua, _this: mlua::Table| {
            match call_basket(&files_hook, window, &files_name, BasketMethod::Files)? {
                BasketResult::Files(files) => basket_files_table(lua, &files),
                other => Err(unexpected_basket_result("files", other)),
            }
        })?,
    )?;

    let picked_hook = hook.clone();
    let picked_name = name.clone();
    handle.set(
        "picked",
        lua.create_function(move |_, _this: mlua::Table| {
            match call_basket(&picked_hook, window, &picked_name, BasketMethod::Picked)? {
                BasketResult::Picked(id) => Ok(id),
                other => Err(unexpected_basket_result("picked", other)),
            }
        })?,
    )?;

    let discard_hook = hook.clone();
    let discard_name = name.clone();
    handle.set(
        "discard",
        lua.create_function(
            move |_, (_this, id, save): (mlua::Table, String, Option<bool>)| {
                let result = call_basket(
                    &discard_hook,
                    window,
                    &discard_name,
                    BasketMethod::Discard {
                        id,
                        save: save.unwrap_or(false),
                    },
                )?;
                expect_basket_unit(result, "discard")
            },
        )?,
    )?;

    let reload_hook = hook.clone();
    let reload_name = name.clone();
    handle.set(
        "reload",
        lua.create_function(move |_, (_this, id): (mlua::Table, String)| {
            let result = call_basket(
                &reload_hook,
                window,
                &reload_name,
                BasketMethod::Reload { id },
            )?;
            expect_basket_unit(result, "reload")
        })?,
    )?;

    let clear_hook = hook.clone();
    let clear_name = name.clone();
    handle.set(
        "clear",
        lua.create_function(move |_, (_this, save): (mlua::Table, Option<bool>)| {
            let result = call_basket(
                &clear_hook,
                window,
                &clear_name,
                BasketMethod::Clear {
                    save: save.unwrap_or(false),
                },
            )?;
            expect_basket_unit(result, "clear")
        })?,
    )?;

    let clone_hook = hook.clone();
    let clone_name = name.clone();
    handle.set(
        "clone_to_file",
        lua.create_function(move |_, (_this, id, path): (mlua::Table, String, String)| {
            let result = call_basket(
                &clone_hook,
                window,
                &clone_name,
                BasketMethod::CloneToFile { id, path },
            )?;
            expect_basket_unit(result, "clone_to_file")
        })?,
    )?;

    let pick_hook = hook.clone();
    let pick_name = name.clone();
    handle.set(
        "pick_up",
        lua.create_function(move |_, (_this, id): (mlua::Table, String)| {
            let result = call_basket(&pick_hook, window, &pick_name, BasketMethod::PickUp { id })?;
            expect_basket_unit(result, "pick_up")
        })?,
    )?;

    let read_hook = hook.clone();
    let read_name = name.clone();
    handle.set(
        "read_file",
        lua.create_function(
            move |lua, (_this, mode): (mlua::Table, String)| -> mlua::Result<mlua::Value> {
                let mode = parse_basket_mode(&mode, "read_file")?;
                let result = call_basket(
                    &read_hook,
                    window,
                    &read_name,
                    BasketMethod::ReadFile { mode },
                )?;
                let BasketResult::Data(data) = result else {
                    return Err(unexpected_basket_result("read_file", result));
                };
                match data {
                    BasketData::Stream(bytes) => Ok(mlua::Value::UserData(
                        lua.create_userdata(BasketStreamHandle::new(bytes))?,
                    )),
                    BasketData::Text(text) => {
                        Ok(mlua::Value::String(lua.create_string(text.as_bytes())?))
                    }
                    BasketData::Binary(bytes) => {
                        Ok(mlua::Value::String(lua.create_string(&bytes)?))
                    }
                }
            },
        )?,
    )?;

    let save_hook = hook.clone();
    let save_name = name.clone();
    handle.set(
        "save_file",
        lua.create_function(
            move |_, (_this, mode, data): (mlua::Table, String, mlua::Value)| {
                let mode = parse_basket_mode(&mode, "save_file")?;
                let data = parse_basket_data(mode, data)?;
                let result = call_basket(
                    &save_hook,
                    window,
                    &save_name,
                    BasketMethod::SaveFile { mode, data },
                )?;
                expect_basket_unit(result, "save_file")
            },
        )?,
    )?;

    let sync_hook = hook;
    handle.set(
        "synchronize",
        lua.create_function(move |_, (_this, id): (mlua::Table, String)| {
            let result = call_basket(&sync_hook, window, &name, BasketMethod::Synchronize { id })?;
            expect_basket_unit(result, "synchronize")
        })?,
    )?;

    Ok(handle)
}

fn call_basket(
    hook: &Rc<RefCell<Option<crate::runtime::BasketHook>>>,
    window: WindowId,
    name: &str,
    method: BasketMethod,
) -> mlua::Result<BasketResult> {
    let hook = hook.borrow().clone().ok_or_else(|| {
        mlua::Error::RuntimeError("篮子操作需要 UI 线程（没有安装脚本窗口后端）".to_owned())
    })?;
    hook(&BasketRequest {
        window,
        name: name.to_owned(),
        method,
    })
    .map_err(mlua::Error::RuntimeError)
}

fn basket_files_table(lua: &mlua::Lua, files: &[BasketFileInfo]) -> mlua::Result<mlua::Table> {
    let table = lua.create_table()?;
    for (index, file) in files.iter().enumerate() {
        let entry = lua.create_table()?;
        entry.set("id", file.id.clone())?;
        entry.set("path", file.path.to_string_lossy().into_owned())?;
        entry.set("name", file.name.clone())?;
        table.set(index + 1, entry)?;
    }
    Ok(table)
}

fn parse_basket_mode(text: &str, method: &str) -> mlua::Result<BasketIoMode> {
    BasketIoMode::parse(text).ok_or_else(|| {
        mlua::Error::RuntimeError(format!(
            "{method} 的读写形式只支持 stream / text / binary，写的是 {text}"
        ))
    })
}

fn parse_basket_data(mode: BasketIoMode, value: mlua::Value) -> mlua::Result<BasketData> {
    match mode {
        BasketIoMode::Text => {
            let mlua::Value::String(text) = value else {
                return Err(mlua::Error::RuntimeError(
                    "save_file(\"text\") 需要字符串".to_owned(),
                ));
            };
            let text = text
                .to_str()
                .map_err(|_| {
                    mlua::Error::RuntimeError(
                        "save_file(\"text\") 需要合法的 UTF-8 文本".to_owned(),
                    )
                })?
                .to_string();
            Ok(BasketData::Text(text))
        }
        BasketIoMode::Binary => match value {
            mlua::Value::String(bytes) => Ok(BasketData::Binary(bytes.as_bytes().to_vec())),
            _ => Err(mlua::Error::RuntimeError(
                "save_file(\"binary\") 需要字符串（Lua 字符串可含任意字节）".to_owned(),
            )),
        },
        BasketIoMode::Stream => match value {
            mlua::Value::String(bytes) => Ok(BasketData::Stream(bytes.as_bytes().to_vec())),
            mlua::Value::UserData(userdata) => {
                let stream = userdata.borrow::<BasketStreamHandle>().map_err(|_| {
                    mlua::Error::RuntimeError(
                        "save_file(\"stream\") 需要字符串或 read_file(\"stream\") 返回的数据流"
                            .to_owned(),
                    )
                })?;
                Ok(BasketData::Stream(stream.bytes().to_vec()))
            }
            _ => Err(mlua::Error::RuntimeError(
                "save_file(\"stream\") 需要字符串或 read_file(\"stream\") 返回的数据流".to_owned(),
            )),
        },
    }
}

fn expect_basket_unit(result: BasketResult, method: &str) -> mlua::Result<()> {
    match result {
        BasketResult::Unit => Ok(()),
        other => Err(unexpected_basket_result(method, other)),
    }
}

fn unexpected_basket_result(method: &str, result: BasketResult) -> mlua::Error {
    mlua::Error::RuntimeError(format!("{method} 返回了意外的结果：{result:?}"))
}

/// `read_file("stream")` 返回的数据流：内存字节缓冲 + 游标。
struct BasketStreamHandle {
    cursor: Cursor<Vec<u8>>,
}

impl BasketStreamHandle {
    fn new(bytes: Vec<u8>) -> Self {
        Self {
            cursor: Cursor::new(bytes),
        }
    }

    fn bytes(&self) -> &[u8] {
        self.cursor.get_ref()
    }
}

impl mlua::UserData for BasketStreamHandle {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method_mut("read", |lua, this, count: Option<usize>| {
            let data = this.cursor.get_ref();
            let start = (this.cursor.position() as usize).min(data.len());
            let count = count.unwrap_or(data.len() - start).min(data.len() - start);
            let chunk = data[start..start + count].to_vec();
            this.cursor.set_position((start + count) as u64);
            lua.create_string(&chunk)
        });

        methods.add_method_mut("write", |_, this, data: mlua::LuaString| {
            this.cursor
                .write_all(&data.as_bytes())
                .map_err(|error| mlua::Error::RuntimeError(format!("写入数据流失败：{error}")))?;
            Ok(())
        });

        methods.add_method_mut(
            "seek",
            |_, this, (offset, whence): (i64, Option<String>)| {
                let target = match whence.as_deref().unwrap_or("set") {
                    "set" | "start" | "begin" => {
                        let offset = u64::try_from(offset).map_err(|_| {
                            mlua::Error::RuntimeError("seek 的绝对位置不能是负数".to_owned())
                        })?;
                        SeekFrom::Start(offset)
                    }
                    "cur" | "current" => SeekFrom::Current(offset),
                    "end" => SeekFrom::End(offset),
                    other => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "seek 的 whence 只支持 set / current / end，写的是 {other}"
                        )));
                    }
                };
                this.cursor
                    .seek(target)
                    .map(|position| position as i64)
                    .map_err(|error| mlua::Error::RuntimeError(format!("定位数据流失败：{error}")))
            },
        );

        methods.add_method("position", |_, this, ()| Ok(this.cursor.position() as i64));

        methods.add_method_mut("set_position", |_, this, position: u64| {
            this.cursor.set_position(position);
            Ok(())
        });

        methods.add_method("bytes", |lua, this, ()| {
            lua.create_string(this.cursor.get_ref().as_slice())
        });
    }
}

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

/// `create{…}` 的参数：`name` / `width` / `height` / `interactive` / `shadow`。
pub(crate) fn parse_window(
    options: &mlua::Table,
    script_instance: ScriptInstanceId,
) -> mlua::Result<WindowSpec> {
    let name = options
        .get::<Option<String>>("name")?
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "脚本窗口".to_owned());
    Ok(WindowSpec {
        script_instance,
        name,
        width: size(options, "width", 240.0)?,
        height: size(options, "height", 120.0)?,
        interactive: options.get::<Option<bool>>("interactive")?.unwrap_or(false),
        shadow: options.get::<Option<bool>>("shadow")?.unwrap_or(true),
    })
}

/// `create_auxiliary{…}` 的参数：`owner` 必给，尺寸 / 间隙可选。
pub(crate) fn parse_auxiliary(
    options: &mlua::Table,
    id: WindowId,
    script_instance: ScriptInstanceId,
) -> mlua::Result<AuxiliarySpec> {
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
        script_instance,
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
        modal: options.get::<Option<bool>>("modal")?.unwrap_or(false),
        center: options.get::<Option<bool>>("center")?.unwrap_or(false),
        interactive: options.get::<Option<bool>>("interactive")?.unwrap_or(false),
        shadow: options.get::<Option<bool>>("shadow")?.unwrap_or(true),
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

/// 脚本系统另存为对话框实例：`cloudime.window.save_file_dialog{…}` 的返回值。
pub struct SaveFileDialogHandle {
    owner: Option<WindowId>,
    title: String,
    default_name: String,
    default_dir: String,
    default_extension: String,
    filters: Vec<FileDialogFilter>,
    hook: Rc<RefCell<Option<crate::runtime::SaveFileDialogHook>>>,
    shown: bool,
}

impl SaveFileDialogHandle {
    pub(crate) fn new(
        options: &mlua::Table,
        hook: Rc<RefCell<Option<crate::runtime::SaveFileDialogHook>>>,
    ) -> mlua::Result<Self> {
        let owner = match options.get::<mlua::Value>("owner")? {
            mlua::Value::Nil => None,
            _ => Some(dialog_owner(options, "save_file_dialog")?),
        };
        let mut filters = Vec::new();
        if let Some(table) = options.get::<Option<mlua::Table>>("filters")? {
            for item in table.sequence_values::<mlua::Table>() {
                let item = item?;
                let label = item
                    .get::<Option<String>>("label")?
                    .unwrap_or_else(|| "文件".to_owned());
                let extensions = match item.get::<Option<mlua::Table>>("extensions")? {
                    Some(list) => list
                        .sequence_values::<String>()
                        .collect::<mlua::Result<Vec<_>>>()?,
                    None => Vec::new(),
                };
                filters.push(FileDialogFilter { label, extensions });
            }
        }
        Ok(Self {
            owner,
            title: options.get::<Option<String>>("title")?.unwrap_or_default(),
            default_name: options
                .get::<Option<String>>("default_name")?
                .unwrap_or_default(),
            default_dir: options
                .get::<Option<String>>("default_dir")?
                .unwrap_or_default(),
            default_extension: options
                .get::<Option<String>>("default_extension")?
                .unwrap_or_default(),
            filters,
            hook,
            shown: false,
        })
    }

    fn show(&mut self) -> mlua::Result<Option<String>> {
        if self.shown {
            return Err(mlua::Error::RuntimeError(
                "save_file_dialog 已经 show 过，不能再 show".to_owned(),
            ));
        }
        let hook = self.hook.borrow().clone().ok_or_else(|| {
            mlua::Error::RuntimeError(
                "save_file_dialog 需要 UI 线程（没有安装对话框后端）".to_owned(),
            )
        })?;
        self.shown = true;
        hook(&SaveFileDialogRequest {
            owner: self.owner,
            title: self.title.clone(),
            default_name: (!self.default_name.trim().is_empty()).then(|| self.default_name.clone()),
            default_dir: (!self.default_dir.trim().is_empty()).then(|| self.default_dir.clone()),
            default_extension: (!self.default_extension.trim().is_empty())
                .then(|| self.default_extension.clone()),
            filters: self.filters.clone(),
        })
        .map_err(mlua::Error::RuntimeError)
    }

    fn ensure_editable(&self) -> mlua::Result<()> {
        if self.shown {
            return Err(mlua::Error::RuntimeError(
                "save_file_dialog 已经 show 过，属性不能再改".to_owned(),
            ));
        }
        Ok(())
    }
}

impl mlua::UserData for SaveFileDialogHandle {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("owner", |_, this| Ok(this.owner));
        fields.add_field_method_get("title", |_, this| Ok(this.title.clone()));
        fields.add_field_method_set("title", |_, this, value: String| {
            this.ensure_editable()?;
            this.title = value;
            Ok(())
        });
        fields.add_field_method_get("default_name", |_, this| Ok(this.default_name.clone()));
        fields.add_field_method_set("default_name", |_, this, value: String| {
            this.ensure_editable()?;
            this.default_name = value;
            Ok(())
        });
        fields.add_field_method_get("default_dir", |_, this| Ok(this.default_dir.clone()));
        fields.add_field_method_set("default_dir", |_, this, value: String| {
            this.ensure_editable()?;
            this.default_dir = value;
            Ok(())
        });
        fields.add_field_method_get("default_extension", |_, this| {
            Ok(this.default_extension.clone())
        });
        fields.add_field_method_set("default_extension", |_, this, value: String| {
            this.ensure_editable()?;
            this.default_extension = value;
            Ok(())
        });
    }

    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method_mut("show", |_, this, ()| this.show());
    }
}

/// Lua 数据表 → JSON 数据上下文。
/// Lua 数据表 → JSON：只接受字符串 / 数字 / 布尔 / 表，数组和对象不能混用。
pub(crate) fn lua_to_json(value: mlua::Value) -> mlua::Result<serde_json::Value> {
    match value {
        mlua::Value::Nil => Ok(serde_json::Value::Null),
        mlua::Value::Boolean(value) => Ok(serde_json::Value::Bool(value)),
        mlua::Value::Integer(value) => Ok(serde_json::Value::from(value)),
        mlua::Value::Number(value) => serde_json::Number::from_f64(value)
            .map(serde_json::Value::Number)
            .ok_or_else(|| mlua::Error::RuntimeError("数字不是有限值".to_owned())),
        mlua::Value::String(text) => Ok(serde_json::Value::String(text.to_str()?.to_owned())),
        mlua::Value::Table(table) => table_to_json(table),
        other => Err(mlua::Error::RuntimeError(format!(
            "数据上下文只接受字符串 / 数字 / 布尔 / 表，收到 {}",
            other.type_name()
        ))),
    }
}

fn table_to_json(table: mlua::Table) -> mlua::Result<serde_json::Value> {
    let length = table.raw_len();
    let mut array = Vec::with_capacity(length);
    for index in 1..=length {
        let value: mlua::Value = table.raw_get(index as i64)?;
        array.push(lua_to_json(value)?);
    }
    let mut object = serde_json::Map::new();
    for pair in table.pairs::<mlua::Value, mlua::Value>() {
        let (key, value) = pair?;
        match key {
            mlua::Value::Integer(index) if index >= 1 && index as usize <= length => continue,
            mlua::Value::String(key) => {
                object.insert(key.to_str()?.to_owned(), lua_to_json(value)?);
            }
            other => {
                return Err(mlua::Error::RuntimeError(format!(
                    "数据表的键只能是字符串或连续整数，收到 {}",
                    other.type_name()
                )));
            }
        }
    }
    if !object.is_empty() && !array.is_empty() {
        return Err(mlua::Error::RuntimeError(
            "数据表不能同时混用数组下标和字符串键".to_owned(),
        ));
    }
    if object.is_empty() {
        Ok(serde_json::Value::Array(array))
    } else {
        Ok(serde_json::Value::Object(object))
    }
}

pub(crate) fn lua_data(value: mlua::Value) -> mlua::Result<serde_json::Value> {
    lua_to_json(value)
}

fn parse_position(table: &mlua::Table) -> mlua::Result<(f32, f32)> {
    Ok((point_value(table, "x")?, point_value(table, "y")?))
}

fn point_value(table: &mlua::Table, key: &str) -> mlua::Result<f32> {
    table
        .get::<Option<f32>>(key)?
        .ok_or_else(|| mlua::Error::RuntimeError(format!("show 的位置要给全：缺 {key}")))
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

    /// 窗口在屏幕上移动了；载荷带 `window_x` / `window_y` / `width` / `height`。
    Moved,

    /// 窗口尺寸变了；载荷带 `window_x` / `window_y` / `width` / `height`。
    Resized,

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

    /// 篮子的 `files_dropped`：收下了拖入的文件（`event.files` 是文件列表）。
    FilesDropped,

    /// 篮子的 `basket_warning`：有文件被忽略（`event.path` / `event.message`）。
    BasketWarning,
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
            Self::Moved => "moved",
            Self::Resized => "resized",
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
            Self::FilesDropped => "files_dropped",
            Self::BasketWarning => "basket_warning",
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
            "moved" => Self::Moved,
            "resized" => Self::Resized,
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
            "files_dropped" | "on_files_dropped" => Self::FilesDropped,
            "basket_warning" | "on_basket_warning" | "warning" => Self::BasketWarning,
            _ => return None,
        })
    }
}

/// 脚本窗口事件的出口：宿主线程产出，工人线程按 `window` 事件派发。
///
/// `Arc`：多个窗口 / 宿主共享同一个回调，且要跨线程移动。
pub type ScriptWindowEvents = Arc<dyn Fn(ScriptWindowEvent) + Send + Sync>;

/// 一次窗口鼠标 / 键盘事件：UI 线程 → 工人线程（经 `Work` 通道）。
#[derive(Debug, Clone)]
pub struct ScriptWindowEvent {
    /// 这块窗口所属的脚本运行实例编号。
    pub script_instance: ScriptInstanceId,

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

    /// `moved` / `resized` 时内容区左上角的屏幕坐标（点）；其它事件是 `None`。
    pub window_x: Option<f32>,

    /// `moved` / `resized` 时内容区左上角的屏幕坐标（点）；其它事件是 `None`。
    pub window_y: Option<f32>,

    /// `moved` / `resized` 时内容区尺寸（点）；其它事件是 `None`。
    pub width: Option<f32>,

    /// `moved` / `resized` 时内容区尺寸（点）；其它事件是 `None`。
    pub height: Option<f32>,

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

    /// `calendar_box` 变更时的 ISO 日期（`YYYY-MM-DD`）。
    pub date: Option<String>,

    /// `color_box` 变更时的颜色（`#AARRGGBB`）。
    pub color: Option<String>,

    /// `font_box` 变更时的字体摘要（`字体名, 字号,代码`）。
    pub font: Option<String>,

    /// `files_dropped` 时本次收下的文件。
    pub files: Vec<BasketFileInfo>,

    /// `basket_warning` 时被忽略的文件路径。
    pub path: Option<String>,

    /// `basket_warning` 时的警告说明。
    pub message: Option<String>,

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
    payload.set("script_instance", event.script_instance.raw())?;
    payload.set("action", event.action.as_str())?;
    payload.set("x", event.x)?;
    payload.set("y", event.y)?;
    payload.set("window_x", event.window_x)?;
    payload.set("window_y", event.window_y)?;
    payload.set("width", event.width)?;
    payload.set("height", event.height)?;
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
    payload.set("date", event.date.clone())?;
    payload.set("color", event.color.clone())?;
    payload.set("font", event.font.clone())?;
    if matches!(event.action, WindowAction::FilesDropped) {
        payload.set("files", basket_files_table(lua, &event.files)?)?;
    } else {
        payload.set("files", mlua::Value::Nil)?;
    }
    payload.set("path", event.path.clone())?;
    payload.set("message", event.message.clone())?;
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
    fn windows_default_to_shadow() {
        let lua = mlua::Lua::new();
        let options = lua.load("return {}").eval::<mlua::Table>().unwrap();
        let spec = parse_window(&options, ScriptInstanceId::from_raw(1)).unwrap();
        assert!(spec.shadow);
        assert_eq!(spec.script_instance, ScriptInstanceId::from_raw(1));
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

    #[test]
    fn basket_events_carry_files_and_warnings() {
        let lua = mlua::Lua::new();
        let mut event = ScriptWindowEvent {
            script_instance: ScriptInstanceId::from_raw(1),
            window: 2,
            name: "篮子窗口".to_owned(),
            action: WindowAction::FilesDropped,
            x: 0.0,
            y: 0.0,
            window_x: None,
            window_y: None,
            width: None,
            height: None,
            element: None,
            region: None,
            control: Some("drop".to_owned()),
            instance: None,
            index: None,
            item_key: None,
            child_action: None,
            handler: Some("on_files_dropped".to_owned()),
            text: None,
            key: None,
            modifier: None,
            value: None,
            date: None,
            color: None,
            font: None,
            files: vec![BasketFileInfo {
                id: "file-1".to_owned(),
                path: PathBuf::from(r"C:\tmp\a.txt"),
                name: "a.txt".to_owned(),
            }],
            path: None,
            message: None,
            delta: None,
            ctrl: false,
            alt: false,
            shift: false,
        };
        let payload = event_payload(&lua, &event).unwrap();
        assert_eq!(payload.get::<String>("action").unwrap(), "files_dropped");
        let files: mlua::Table = payload.get("files").unwrap();
        assert_eq!(files.len().unwrap(), 1);
        let file: mlua::Table = files.get(1).unwrap();
        assert_eq!(file.get::<String>("id").unwrap(), "file-1");
        assert_eq!(file.get::<String>("name").unwrap(), "a.txt");
        assert_eq!(file.get::<String>("path").unwrap(), r"C:\tmp\a.txt");

        event.action = WindowAction::BasketWarning;
        event.files.clear();
        event.path = Some(r"C:\tmp\locked.txt".to_owned());
        event.message = Some("文件正被其它程序占用，已跳过".to_owned());
        let payload = event_payload(&lua, &event).unwrap();
        assert_eq!(payload.get::<String>("action").unwrap(), "basket_warning");
        assert!(matches!(
            payload.get::<mlua::Value>("files").unwrap(),
            mlua::Value::Nil
        ));
        assert_eq!(payload.get::<String>("path").unwrap(), r"C:\tmp\locked.txt");
        assert_eq!(
            payload.get::<String>("message").unwrap(),
            "文件正被其它程序占用，已跳过"
        );
    }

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
    fn the_window_event_payload_carries_delta_and_element() {
        let lua = mlua::Lua::new();
        let event = ScriptWindowEvent {
            script_instance: ScriptInstanceId::from_raw(7),
            window: 3,
            name: "面板".to_owned(),
            action: WindowAction::Wheel,
            x: 12.5,
            y: 8.0,
            window_x: Some(120.0),
            window_y: Some(80.0),
            width: Some(640.0),
            height: Some(480.0),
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
            date: Some("2026-12-14".to_owned()),
            color: Some("#FF112233".to_owned()),
            font: Some("微软雅黑, 12,B".to_owned()),
            files: Vec::new(),
            path: None,
            message: None,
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
        assert_eq!(payload.get::<u64>("script_instance").unwrap(), 7);
        assert_eq!(payload.get::<f32>("window_x").unwrap(), 120.0);
        assert_eq!(payload.get::<f32>("window_y").unwrap(), 80.0);
        assert_eq!(payload.get::<f32>("width").unwrap(), 640.0);
        assert_eq!(payload.get::<f32>("height").unwrap(), 480.0);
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
        assert_eq!(payload.get::<String>("date").unwrap(), "2026-12-14");
        assert_eq!(payload.get::<String>("color").unwrap(), "#FF112233");
        assert_eq!(payload.get::<String>("font").unwrap(), "微软雅黑, 12,B");
        assert_eq!(payload.get::<u32>("id").unwrap(), 3);
        assert_eq!(payload.get::<i32>("delta").unwrap(), 120);
        assert_eq!(payload.get::<usize>("element").unwrap(), 2);
        assert_eq!(payload.get::<f32>("x").unwrap(), 12.5);
    }
}
