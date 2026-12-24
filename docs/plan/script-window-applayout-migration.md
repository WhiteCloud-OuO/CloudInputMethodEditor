# 脚本窗口迁到 Cloud UI 应用窗口宿主（AppLayout）

状态：已完成（2026-12-14），基于 `0.2.1-dev`；迁移在 `feat/script-window-applayout` 分支完成。

## 1. 目标与边界

把 `cloudime.window.create` 建出来的**脚本独立窗口**从 IME 旧 UI 栈
（`crates/cloudime-ui/src/script_window/`）整体迁到 `cloud-ui` 的应用窗口宿主：

- 窗口由 `cloud-ui` 的 `WindowOptions` / `Application` / `Context` 管理；
- 窗口内容改为 Cloud UI `AppLayout`（`app.json` + `pages/*.json` + `View` / `Document`）；
- 标题栏、最小化 / 最大化 / 还原 / 关闭、拖动、边缘缩放、任务栏图标都由
  `cloud-ui` 应用窗口宿主提供，不再由脚本 JSON 自己画；
- 文本编辑、列表、滚动、焦点、IME 尽量复用 `cloud-ui` 现有控件和文本宿主。

**明确接受的不兼容**：

- 旧的脚本 v2 页面树（`version: 2` + `page` + 自定义 `window_icon` /
  `flat_svg_button` 标题栏）不再作为脚本窗口布局格式；
- 依赖旧脚本窗口控件细节的脚本需要改写布局；
- `cloudime.window.*` 的 Lua API 尽量保留同名入口，但内部改为 AppLayout 语义；
- 旧 `cloudime-ui::ScriptWindow` 在迁移完成后删除，不做长期双栈。

不做：

- 不把候选窗 / 状态条 / 状态提示迁到 Cloud UI 应用宿主；它们继续走 IME 旧栈；
- 不做跨平台；
- 不在这一轮迁辅助窗口 / 内置对话框以外的 IME 资产（可作为后续阶段）。

## 2. 迁移前现状与所有者（历史基线）

> 下表是 2026-12-14 迁移前的模块职责，其中 `page_layout.rs` 与 `crates/cloudime-ui/src/script_window/` 均已删除；
> 中间各节的「剩余」条目已由末尾「兼容残留清理」完成。

| 位置 | 当时职责 |
|---|---|
| `crates/cloudime-script/src/window.rs` | Lua 参数 → `WindowRequest` / `Document`；窗口句柄方法 |
| `crates/cloudime-script/src/page_layout.rs` | 脚本 v2 页面树 → `Document`（本次迁移后退役） |
| `apps/windows/server/src/dispatch/script.rs` | 脚本事件派发、窗口请求取走 |
| `apps/windows/server/src/ui/` | Server UI 线程：候选窗、状态条、脚本窗口请求 |
| `crates/cloudime-ui/src/script_window/` | 旧脚本窗口壳：分层窗、文本宿主、列表、滚动、区域、拖拽 |
| `crates/cloud-ui/src/app/` | Cloud UI 应用窗口宿主：`run_native` / `Application` / `Context` / `WindowOptions` |
| `crates/cloud-ui/src/app_layout.rs` | AppLayout JSON、`LayoutEvent`、文本字段 / 列表状态 |
| `crates/cloud-ui/src/view/` | 控件树、主题、标题栏、文本编辑、列表、滚动页 |

CloudUI 是主仓库；凡涉及 `cloud-ui` / `cloud-ui-render` / `cloud-ui-core` 的改动，
先在 `D:\Programming\RUST\CloudUI` 完成并验证，再同步本仓库副本。

## 3. 宿主架构（先做 Phase 0 决策）

`cloud-ui` 的 `run_native` 自带消息循环，而 Server 已经有一条 UI 线程消息循环
（候选窗 / 状态条 / 状态提示也在上面）。二选一，不能靠嵌套 `run_native` 混过去：

### 方案 A：专用 CloudUI 脚本宿主线程（推荐先验证）

- Server 启动一个 `ScriptUiHost` 线程，线程内跑 `cloud-ui` 的消息循环；
- Lua 工人线程的 `WindowRequest` 经通道送到宿主线程；
- 宿主线程用 `Context::open_window` 建每个脚本窗口；
- 窗口鼠标 / 键盘 / 文本事件经通道回到 Lua 工人线程；
- 候选窗 / 状态条仍在原 Server UI 线程，互不改动。

风险：TSF / COM 每线程 STA、IME 光标与候选窗跨线程、窗口焦点与 z-order。
Phase 0 先做一个最小窗口 + 自绘文本编辑 + IME 输入的 spike 验证。

### 方案 B：让 CloudUI 使用 Server 现有消息循环

- 给 `cloud-ui` 抽出 `AppHost::create_window` / `pump`，不强制自带 `run_native` 循环；
- Server UI 线程继续自己的 `MsgWaitForMultipleObjects` 循环，同时 pump CloudUI；
- 需要把 CloudUI 的动画定时器 / 重绘 / 文本光标接入 Server 循环。

风险：修改 CloudUI 公共宿主接口，影响设置程序；只有在方案 A 的 TSF/焦点问题无法接受时采用。

Phase 0 结论写入本文件后再进入任务 1。

### Phase 0 结论（2026-12-13）

已在 CloudUI 仓库加入 spike：`crates/cloud-ui/examples/script_host_spike.rs` +
`script-host-spike.json`，用独立线程跑 `run_native` + `AppLayout`，真机验证：

- `AppLayout` **不是 `Send`**：必须在宿主线程里读布局、建 `Application`、跑消息循环；
  主线程只能传路径 / 数据，不能把 `AppLayout` move 进线程；
- 独立线程的 `run_native` 能正常创建 CloudUI 应用窗口，标题栏 / 最大化可用；
- `text_edit` 在 CloudUI 应用宿主里可以输入，CloudIME 的 TSF 组句和候选窗正常出现，
  空格上屏后 `LayoutEvent::TextChanged` 正常回调；
- `list_box` 选中、`text_button` 关闭、窗口关闭后线程退出都正常。

**采用方案 A：专用 CloudUI 脚本宿主线程。** 后续任务按“宿主线程内建 AppLayout +
通道收发请求 / 事件”实现；Server 候选窗 / 状态条仍留在原 UI 线程。

## 4. 迁移后的脚本契约

### 4.1 布局

脚本窗口的 `layout` 指向 Cloud UI `AppLayout` JSON，而不是脚本 v2 页面树：

```lua
local win = cloudime.window.create{
    name = "记事本",
    width = 960,
    height = 640,
    layout = cloudime.layout_path("notepad.json"), -- AppLayout
    data = { notes = { ... } },
}
```

AppLayout 的窗口字段（`title` / `size` / `title_bar` / `show_*` / `allow_resize` /
`corner_radius`）直接决定窗口壳。脚本不再手写标题栏按钮。

### 4.2 Lua API 映射

保留入口，语义改为 AppLayout：

| 现有 API | 迁移后 |
|---|---|
| `cloudime.window.create` | 建 CloudUI 应用窗口；`layout` 为 AppLayout |
| `win:create_auxiliary` / `create_dialog` / `message_dialog` / `text_input_dialog` | 用 `Context::open_window` / `cloud-ui::dialog` |
| `win:show` / `hide` / `close` / `focus` | `WindowId` / `Context` 等价方法 |
| `win:set_content` | **移除或降级为测试专用**；布局走 AppLayout |
| `win:load_layout` / `set_data` | `AppLayout` 重载 / 数据重建 |
| `win:update_content` / `*_at` | `AppLayout` 数据绑定或静态内容更新 |
| `win:set_text` / `get_text` / `*_at` | `AppLayout` 文本字段状态 |
| `text_list` / `list_box` 方法 | AppLayout 列表状态；`text_list` 用单列 list_box |
| `set_visible` / `set_scroll` / `draw` | AppLayout 节点 API |
| 窗口事件 | `AppEvent` / `LayoutEvent` → 现有 Lua `window` 事件载荷（`action` / `handler` / `control` / `index` / `text` …） |

旧脚本里直接用 v2 `events` / `regions` 的位置需要改成 AppLayout 的控件事件；
事件载荷形状尽量不变，减少 Lua 代码改动。

### 4.3 控件

优先用 Cloud UI 已有控件：

- `text_edit` / `text_box`：`TextEditField` / AppLayout 自绘文本；
- `text_list`：单列 `list_box`（AppLayout 的 `list_box` / 行模板）；
- `list_box`：AppLayout 列表；
- 滚动：`scrollable_page` / list 内部滚动；
- 按钮：`button` / `text_button`；
- 标题栏：`WindowOptions` + `View::title_bar`，脚本不再画。

## 5. 分阶段任务

### Phase 0：宿主 spike（不合并业务改动）

- 在 CloudUI 做最小 Application：无边框标题栏 + 一个 `text_edit` + 一个 `list_box`；
- 跑在**独立线程**，用通道收事件；验证：
  - 标题栏拖动 / 最大化 / 最小化 / 关闭；
  - 自绘文本编辑的 IME 组句、候选窗、光标位置；
  - 多窗口 / 焦点 / z-order；
  - 关闭后线程退出与资源释放。
- 结论写回本文件，确定方案 A 或 B。

### 任务 1：CloudUI 脚本宿主线程

文件：
- `apps/windows/server/src/ui/`（启动 / 生命周期）
- 新模块 `apps/windows/server/src/ui/script_host.rs`（或等价）
- `crates/cloudime-script/src/window.rs`（请求 / 事件类型）
- `crates/cloud-ui/src/app/`（若需要公开 `AppHost`）

最小改动：
- 宿主线程拥有 CloudUI 消息循环和 `WindowId` 表；
- `WindowRequest::Create` → CloudUI `WindowOptions` + `Application`；
- `Show` / `Hide` / `Close` / `Focus` → `WindowId` 方法；
- 窗口事件回传 Lua 工人线程；
- Server 原有候选 / 状态条 UI 线程不动。

验证：脚本建窗、显示、关闭；日志无泄漏；窗口只出现一个。

**完成（2026-12-13）**

- CloudUI 新增 `run_host` / `AppHost` / `HostWake`（无初始窗口的消息循环）与
  `WindowId::show` / `hide`；同步进本仓库 `crates/cloud-ui`。
- 新模块 `apps/windows/server/src/ui/script_host/`：
  - `ScriptHostHandle` 实现 `ScriptWindowSink`，把 `Create` / `SetContent` / `Show` /
    `Hide` / `Close` / `Focus` 投到专用宿主线程；
  - 第一次 `Show` 才建 CloudUI 窗口（之前只登记），`Hide` 保留窗口状态；
  - 窗口获得 / 失去焦点、关闭回传 `ScriptWindowEvent`（`Focus` / `Blur` / `Closed`）；
  - 同步对话框仍委托给原 UI 线程（任务 5 再迁）。
- 布局接入之前，没有 `Document` 的窗口先显示一块 AppLayout 占位页（CloudUI 标题栏 +
  关闭按钮）；有旧 `Document` 的先按原内容显示，标题栏由脚本内容自己画。
- 真机：忽略测试 `script_host_opens_and_closes_a_real_window` 建出 480×320 的
  `CloudUIAppWindow`，标题栏 / 关闭正常，`WM_CLOSE` 后收到 `Closed`。
- 本轮尚未迁移的请求（文本、列表、区域、辅助窗口等）只记 debug 日志。

### 任务 2：AppLayout 加载与数据绑定

文件：
- `crates/cloudime-script/src/window.rs`
- 新模块 `crates/cloudime-script/src/app_layout_bridge.rs`
- `crates/cloud-ui/src/app_layout.rs`（仅缺能力时）

最小改动：
- 脚本 `layout` 用 `AppLayout::parse` / `parse_with_sources`；
- `data` → AppLayout 数据；
- `set_data` / `load_layout` / `set_visible` / `set_scroll` 映射；
- `set_content` 停止作为脚本窗口主路径。

验证：静态 AppLayout 窗口、`{{...}}` 绑定、列表重复、可见性、滚动。

**完成（2026-12-13）**

- `cloudime-script` 新增 `LayoutSpec { path, data }` 与
  `WindowRequest::LoadLayout` / `SetData` / `SetScroll`；
- `layout_file::file_kind` 只读顶层字段区分 AppLayout（顶层同时有 `window` 与 `page`）和旧布局：
  - AppLayout：`create` 送 `Create` + `LoadLayout`，尺寸取 `window.size`；
  - 旧 v1 / v2：仍走原解析，送 `Create` + `SetContent`，迁移期兼容；
- `win:load_layout` / `win:set_data` 在 AppLayout 窗口上改为送请求，布局与 `{{...}}` 绑定在宿主线程解析；
- `win:set_scroll(name, offset)` 映射到 `AppLayout::set_scroll_offset`；
- `win:set_visible` 在 AppLayout 上明确报错，提示改用 `visible = "{{路径}}"` + `set_data`；
- 宿主 `ScriptWindowApp` 持有 `Data`，`LoadLayout` / `SetData` / `SetContent` 经窗口级通道投递并在下一帧落地；
- 真机：AppLayout 窗口显示标题栏 + `{{name}}` 标签 + `{{title}}` 编辑框 + `{{rows}}` 列表，
  `SetData` 后第二帧内容同步更新。

剩余：`set_visible` 的节点级 API 与旧 `*_at` / 列表 / 文本方法留到任务 3 / 6。

### 任务 3：文本 / 列表 API

文件：
- `crates/cloudime-script/src/window.rs`
- `crates/cloud-ui/src/app_layout.rs` / `view/text_edit.rs`（缺字段时）
- `lua.md` / `docs/design/script.md`

最小改动：
- `win:set_text` / `get_text` / `*_at` / `focus_text` / `select_all` /
  `replace` / `clear` 接 AppLayout 文本字段；
- `add_item` / `remove_item` / `find_item` / `get_selected_index` 等接列表状态；
- 文本事件语义与旧载荷对齐。

验证：记事本单行 / 多行编辑、列表增删、选中切换、IME 输入、复制粘贴。

**完成（2026-12-13，第一批）**

- CloudUI `AppLayout` 新增公开方法：`text` / `set_text`、`list_items` / `set_list_items`；
  `list_box` 构建时优先用 `set_list_items` 的覆盖行，并缓存最近一帧的解析结果；
- `AppLayout::set_text` 不修改 `last_external`，脚本写入后下一帧不会被节点里的旧文本覆盖，
  但绑定数据变化时仍由数据接管（与用户编辑同一套规则）；
- 宿主新增 `WindowUpdate::Text` / `ListItems` / `ListSelected` / `FocusText` / `SelectAll` /
  `Replace`，`SetText` / `ClearText` / `FocusText` / `SelectAll` / `ReplaceText` /
  `ListBoxSelect` / `SetListItems` 在 AppLayout 窗口上落到 `AppLayout` 状态；
- 脚本新增 `win:set_list_items(name, items)`（AppLayout `list_box` 运行时换行）；
  `win:set_text` / `get_text` / `focus_text` / `select_all` / `replace` / `clear` 继续走原请求；
- Windows 未显示前调用 `set_text` / `set_list_items` 会先记在登记表里，`Show` 建窗口时一起应用；
- 真机：`SetText` 写入编辑框、`SetListItems` 换三行、`ListBoxSelect` 选中第二行均正常。

剩余：`*_at` 路径 API、`text_list` 增删与 `get_item` 仍只支持旧页面树；AppLayout 请用
`list_box` + `set_data` / `set_list_items`。文本 / 列表事件写回 Lua 在任务 4 接。

### 任务 4：窗口事件与动作

- `AppEvent` / `LayoutEvent` → Lua `window` 事件；
- 控件 `events` → `event.handler`；
- 窗口按钮 / Esc / 关闭 / 焦点 / 失焦；
- 候选窗需要的 `caret` / `focus` 与脚本窗口焦点桥接。

验证：点击按钮、列表、文本、关闭、最大化、最小化全链路。

**完成（2026-12-13，第一批）**

- CloudUI `AppLayout` 解析节点上的 `events`（事件名 → 处理器名），并提供
  `handler(control, action)` / `focused_text()`；事件名沿用旧脚本窗口写法。
- 宿主把 `LayoutEvent` 映射成 `ScriptWindowEvent`：
  - `ButtonClicked` → `clicked`（`control` / `region` / `handler`）；
  - `TextChanged` → `text_changed`（`text`）；
  - `TextFocusChanged` / `FocusChanged` → `focused` / `unfocused`；
  - `ListSelected` / `ListSelectionChanged` → `selected_index_changed`（`index`）；
  - `CheckBoxChanged` / `SwitchChanged` / `RadioButtonChanged` / `NumericSlideRailChanged` /
    `ButtonSlideRailSelectedIndexChanged` / `ComboChanged` / `ControlStep` → `value_changed`；
  - `ComboTextChanged` → `text_changed`；
  - 文本控件有焦点时 `AppEvent::Key`（按下）→ `key_pressed`（`key` + `modifier`）。
- 窗口获得 / 失去焦点继续回 `focus` / `blur`；标题栏关闭由 CloudUI 窗口壳处理，销毁后回
  `closed`；脚本按钮名 `close` 仍可直接关窗。
- `AppLayout` 的 `events` 表在子页面 / 列表行模板里同样按完整控件名记录。
- 真机忽略测试：`SetText` 后发 `WM_CHAR`，收到 `text_changed`（control = `title`）；
  两次 Tab + Space 激活「保存」按钮，收到 `clicked` 且 `handler = "on_save"`。

剩余：`calendar_box` / `color_box` / `font_box` / `ActivePanel` 的事件暂未映射；原始鼠标
点击 / 悬停仍由 AppLayout 内部消费，不额外回 Lua。

### 任务 5：辅助窗口与对话框

- `create_auxiliary` → `Context::open_window`（`top_most` / owner / position）；
- 消息 / 文本输入 / 文本列表对话框 → `cloud-ui::dialog`；
- 脚本同步返回语义保持。

验证：在线翻译窗口、消息框、文本输入框、焦点返回。

**完成（2026-12-13，第一批）**

- 辅助窗口已在 CloudUI 宿主里实现：
  - `CreateAuxiliary` 登记 owner / gap，独立窗口用宿主索引校验；
  - 第一次 `Show` 在宿主右侧按 gap 摆放，右侧放不下改左侧，纵向夹在工作区；
  - 窗口 `top_most = true`、`movable = false`、`allow_resize = false`、无标题栏；
  - 辅助窗口可继续用 `SetContent` / `LoadLayout` / `SetData` / `SetText` / `SetListItems`；
  - 宿主关闭 / 用户关掉宿主时，名下辅助窗口一起关闭并回 `Closed`；
  - `create_auxiliary` 的 `layout` 也支持 AppLayout（送 `LoadLayout`），旧布局仍走 `SetContent`。
- 真机忽略测试：宿主 480×320、辅助 200×120，辅助外框贴在宿主右侧；关闭宿主后辅助收到 `Closed`。
- 同步消息 / 文本输入对话框已迁到宿主：
  - `ScriptHostHandle::message_dialog` / `text_input_dialog` 投 `HostCommand`，等窗口回信；
  - 宿主把请求作为 `WindowUpdate` 发给所有者窗口，在 `Application::update` 的当前窗口上下文里调
    `cloud-ui::MessageDialog` / `TextInputDialog`，同步返回结果；
  - 所有者已关闭时分别回 `0` / `default_text`；
  - 真机截图确认文本输入对话框在宿主窗口上方弹出，默认文本全选；
  - 自动化测试覆盖所有者不存在时的回退值。
- `create_dialog` 资产与文本列表对话框尚未迁移（脚本里很少用）。

### 任务 6：示例与文档

- 重写 `Scripts/test-caret-window/layouts/*.json` 为 AppLayout；
- 重写 `Scripts/notepad/layouts/notepad.json` 为 AppLayout；
- 更新 `lua.md`、`docs/design/script.md`、`docs/notes/crate-notes.md`、
  `Scripts/template.lua`；
- 旧 v2 脚本窗口字段标注退役。

验证：i 模式运行两个示例；记事本编辑 / 自动保存 / 关闭。

**完成（2026-12-13，第一批）**

- `Scripts/notepad` 已整体迁到 AppLayout：
  - 布局改为 `window` + `page`：左侧搜索 + `list_box`，右侧标题 / 新建 / 删除 / 正文 / 状态；
  - 标题栏、最小化、最大化、关闭交给 CloudUI 窗口壳，脚本不再画三个自定义按钮；
  - 列表行改走 `{{rows}}` 数据绑定 + `list_box` 选中，不再用 `text_list` 增删；
  - 保存 / 搜索 / 新建 / 删除 / 自动保存逻辑保留；`closed` / `unfocused` 继续强制保存；
  - `notepad_script` 测试改成检查 `LoadLayout` / `Show`，保存测试去掉图标依赖；
  - 真机：随包布局在宿主里正常显示双栏记事本。
- `lua.md` / `docs/design/script.md` / crate-notes 的 AppLayout、事件表、数据绑定规则已同步。
- 剩余：`Scripts/test-caret-window` 已在本批重写为 AppLayout；旧 v2 解析器删掉前它仍走兼容路径。

**完成（2026-12-14，第二批）**

- `Scripts/test-caret-window` 整体迁到 AppLayout：
  - 主窗口改为 `window` + `page`：标题 / 说明 / 搜索框 / 普通输入框 / 确定 / 取消 / 禁用 /
    多行编辑框 / 状态说明；标题栏与关闭交给 CloudUI；
  - 列表盒窗口改为 `list_box` + `items` 绑定，行模板 `test-list-box-row.json` 是 AppLayout 静态行；
  - 脚本用 `manual` → `caret` 建窗并按光标摆位，`window` 事件按 `event.handler` 关窗 / 开列表；
  - 删除旧 `shared/test-list-box-row.lua`（AppLayout 行模板不支持行内脚本）；
  - `caret_window_script` 测试改为检查 `Create` / `LoadLayout` / `Show` / `Close`；
  - 真机截图确认主窗口布局与控件正常显示。

### 任务 7：退役旧脚本窗口

- 删除 `crates/cloudime-ui/src/script_window/` 中独立窗口路径与相关测试；
- `cloudime-ui` 只保留辅助窗口 / 候选窗 / 状态条需要的部分；
- 删除脚本 v2 页面树解析器（`page_layout.rs`）或降级为内部过渡；
- 更新架构图与 `docs/design/cloud-ui-app.md`。

验证：workspace 测试、clippy、fmt；安装包与真机。

**完成（2026-12-14，第一批）**

- 删除 `crates/cloudime-ui/src/script_window/` 整个模块，`cloudime-ui` 不再带 `script` 特性，
  也不再依赖 `cloudime-script`；
- `ScriptWindowEvents` 类型移到 `cloudime-script`，宿主线程只依赖脚本 crate；
- Server 的 UI 线程删掉 `ScriptWindows` / `ScriptWindow` / 对话框命令，`UiHandle` 只负责候选窗、
  状态条和状态提示；脚本窗口请求只走 `ScriptHostHandle`，宿主启动失败时用
  `NoopScriptWindowSink` 丢弃，不再回退旧栈；
- `main.rs` 的启动顺序改成：候选 UI 线程 + 独立脚本宿主线程，两者互不依赖；
- `cloudime-ui` 的对话框样式转换删掉脚本 DTO 分支，自绘文本宿主保留给旧对话框 / 备用路径。

剩余：`cloudime-script` 的旧 v2 页面树解析器（`page_layout.rs`）、旧 `text_list` / 路径 API 与
相关测试仍保留，作为迁移期兼容；下一批删除并更新 `docs/design/cloud-ui-app.md`。

**第二批第 1 步（2026-12-14）**

- `window.rs` 删除路径 / 自绘面板旧 API：`set_text_at` / `get_text_at` / `update_content_at` /
  `set_draw_at` / `update_draw_at` / `insert_draw_at` / `remove_draw_at` /
  `update_region_at` / `remove_region_at`；
- `set_visible` 保留为明确报错；`set_scroll` 只保留 AppLayout 分支；
- 删除只测这些旧 API 的 `subpage_script` / `list_box_layout` 测试与自绘面板原地更新测试；
- `page_layout` 暂留并 `#[allow(dead_code)]`，作为最后一步删除的过渡；
- `lua.md` / `docs/design/script.md` 标明路径 API 已退役。
- 全 workspace 测试 / clippy / fmt 通过。

**第二批第 2 步（2026-12-14）**

- `list_box` 收窄到 AppLayout 需要的 `scroll_to` / `set_selected_index` /
  `get_selected_index` / `get_scroll_offset` 与 `selected_index` / `scroll_offset` 属性；
- 删除 `list_box.get_item` / `get_item_count` 与旧 `scroll_to` / `set_selected_index` 页面分支；
- 删除列表虚拟窗口 `register_list_scroll` / `auto_list_scroll` / `LIST_SCROLL_*`；
- 删除子页面脚本机制：`ensure_subpage_instances` / `dispatch_subpage_event` /
  `WINDOW_HANDLES` / `SUBPAGE_*`，`load_layout` / `set_data` 不再维护 `PageLayout` 状态；
- `handle` 去掉 `initial_page` 参数；`page_layout` 只剩 v2 布局加载 / 渲染用途，下一步删除。

**第二批第 3 步（2026-12-14）**

- 删除 `crates/cloudime-script/src/page_layout.rs`（139 KB，含全部页面树测试）；
- `layout_file::read` 遇到无 `window` 的 `version: 2` 直接报错，只保留旧 v1 元素表；
- `load_layout_document` 只返回 `Document`，删除 `LoadedLayout.page`；
- 删除依赖 v2 布局的 window / runtime 测试；`lua_data` 的 Lua → JSON 辅助函数移到 `window.rs`；
- `lua.md` / `docs/design/ui-layout.md` / crate-notes 标注 v2 已退役。

到此，脚本独立窗口只支持 CloudUI AppLayout；旧 v1 元素表 `set_content` 仍留作迁移期兼容。

**文档整理（2026-12-14）**

- `lua.md`：移除“旧 v2 页面树仍能读 / 重跑页面树 / v2 子页面事件载荷”等过期说明，统一写明 AppLayout
  仍是 `version: 2`（顶层 `window` + `page`）、旧 v2 页面树已退役、旧 v1 元素表仅迁移期兼容；
  修正 `text_list` / `list_box` 下标说明，并标注旧 v1 原地更新接口尚未迁到 CloudUI 宿主。
- `docs/design/script.md`：同步 AppLayout 规则、句柄方法表、事件载荷与旧 v1 限制。
- `docs/design/ui-layout.md` / `docs/design/self-drawing-panel.md` / `docs/design/text-box.md` /
  `docs/design/windows.md` / `docs/design/cloud-ui-app.md`：标记历史设计文档，删除或改写把 v2 /
  旧 `script_window` 当作当前实现的指引。
- `docs/notes/crate-notes.md`、`docs/contributing.md`：同步当前 crate 职责与脚本窗口宿主落点。

**剩余请求 / 事件边界收敛（2026-12-14）**

- 新增 `AppLayout::clear_text_selection`，接通脚本 `select_all(name, false)`；
- `CalendarChanged` / `ColorChanged` / `FontChanged` 映射到 `value_changed`，分别带
  `event.date` / `event.color` / `event.font`；
- `TextPreedit` / `ActivePanelChanged` / `ActivePanelLayerChanged` / `ControlActivated` 明确不转发到 Lua；
- `focus(false)`、`list_box:scroll_to` 直接报 Lua 错；AppLayout 窗口调用旧 v1 原地更新接口
  （`update_content` / `set_button_background` / `set_selection_background` / 区域编辑 / `set_modal`）
  当场报错；旧 v1 窗口排队后由宿主按请求类型记警告并忽略；
- `script_host::apply_request` 不再用通配分支静默吞请求，所有未迁请求都按项显式警告；
- `lua.md` / `docs/design/script.md` / crate-notes 写入当前支持边界与事件映射。

**兼容残留清理（2026-12-14 完成）**

- 删除 `cloud-ui-render` 里旧的 `Element::TextEdit` / `TextBox`、`SvgAlign`、`TextBoxScroll`、`Document::text_edits` / `text_boxes` / `TextEditPlacement` 及对应绘制分支，渲染器与 CloudUI 上游对齐。
- 删除 `cloudime-script/src/window.rs` 的 v1 元素表解析（`parse_document` / 各 `parse_*` / `Document` 缓存）与旧窗口句柄方法（`set_content` / `update_content` / `text_list` 增删查改 / `combine_region` / `prune_region` / `region_contains` / `region_relation` / `set_button_background` / `set_selection_background` / `set_modal`）；`Request` 只保留 AppLayout 窗口需要的创建 / 布局 / 数据 / 滚动 / 文本 / 列表选中 / 显示隐藏关闭焦点请求。
- 删除 `cloudime.image.load` / `ImageCache` / `ImageHandle` 与 `LayoutMeasureHook` / `set_layout_measure`；`layout_file.rs` 只保留 `app_size`（顶层 `window` + `page` 检查与尺寸读取），非 AppLayout 布局直接报错。
- `apps/windows/server/src/ui/script_host/` 移除 `Document` 窗口路径、`document_options` 与旧请求警告分支；`lua.md` / `docs/design/script.md` / `Scripts/template.lua` / crate-notes 同步为仅 AppLayout 的脚本窗口 API。

## 6. TDD Route

- 模式：`auto`；决定：`strict`。
- 理由：跨 crate 架构迁移、公共脚本 API、窗口宿主、文本/IME、兼容性破坏。
- 验证：每个任务先有失败用例（宿主创建、AppLayout 绑定、文本/列表 API、
  窗口事件），再实现；真机验证作为完成门槛。

## 7. 验收

- `cargo test --workspace --locked`（除已知基线失败外）与 clippy / fmt 通过；
- 真机：
  - `Ctrl+Alt+N` 打开记事本，窗口由 CloudUI 标题栏管理；
  - 编辑标题 / 正文，IME 组句、候选窗、光标、复制粘贴正常；
  - 最小化 / 最大化 / 还原 / 关闭，关闭自动保存；
  - 列表选择 / 搜索 / 新建 / 删除；
  - 多个脚本窗口并存，焦点切换正确；
  - 辅助窗口 / 对话框（如在线翻译）仍可用。
- 退役证据：旧 `script_window` 独立窗口代码不再被 Server 调用，文档与示例已改。

## 8. 风险

- **消息循环所有权**：`run_native` 与 Server 现有 UI 循环冲突；Phase 0 先定方案。
- **TSF / IME 跨线程**：自绘文本在宿主线程，候选窗在 Server 线程；需验证光标与
  组句事件。
- **焦点 / z-order**：CloudUI 应用窗口是普通窗口，脚本窗口原本是 `NOACTIVATE`
  工具窗；可能与输入法焦点模型冲突。
- **兼容性**：AppLayout 是破坏性布局迁移，旧脚本必须改写；需要明确版本门禁。
- **双栈窗口**：迁移期间候选窗 / 状态条仍走旧栈，脚本窗口走新宿主；避免两者
  共用焦点 / 拖拽 / 阴影资源时互相踩。
