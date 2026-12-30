# cloud-ui 独立应用宿主（2026-10-28）

> **2026-12-14**：`crates/cloudime-ui` 已删除，Server / IDS / SSI / 设置程序与脚本窗口全部改用 `crates/cloud-ui`；本文保留为历史设计记录，现行 CloudUI 文档以 CloudUI 主仓库 `docs/design/` 与本仓库 `docs/notes/crate-notes.md` 为准。

> Cloud UI 的主仓库已迁到 `D:\Programming\RUST\CloudUI`：控件、渲染层、`apps/cloud-ui-demo` 与 Cloud UI 文档都在那边开发。
> 本文出现的 `apps/cloud-ui-demo` 路径、`cargo run -p cloud-ui-demo` 命令均指 CloudUI 仓库里的对应目录。
> 本文保留输入法集成的视角（`auxiliary` 等 IME 分支）；通用 Cloud UI 设计以 CloudUI 仓库的 `docs/design/cloud-ui-app.md` 为准。
>
> 2026-12-08 全量同步后：本文描述的 IME 旧 UI 栈已改名为 `crates/cloudime-ui`（Rust 路径 `cloudime_ui`）；
> 新 CloudUI（`AppLayout` / 新控件 / 自绘文本编辑）是 `crates/cloud-ui`。本文历史路径里的 `crates/cloud-ui` 指旧 IME UI。
>
> **2026-12-14**：`cloudime-ui` 的 `script_window` 已删除；脚本独立窗口 / 辅助窗口 / 同步消息与文本输入对话框
> 由 Server 的 CloudUI 宿主线程处理（`apps/windows/server/src/ui/script_host/`）。本文提到
> `script_window` / `ScriptWindows` / `script` 特性的内容均为历史说明；当前 Cloud UI 集成架构见
> `docs/notes/crate-notes.md` 的“crates/cloudime-script”“crates/cloudime-ui”“crates/cloud-ui”几节。
>
> 2026-12-08 文本编辑迁移：`text_edit` 的 windowless RichEdit 宿主已删除，`text_edit` / `text_box`
> 改由 `text_edit::SelfDrawnTextHost` 承载；本文里 “RichEdit 宿主 / `text_edit/` 目录” 的描述是历史记录，
> 当前实现见 `docs/notes/crate-notes.md` 的“文本编辑宿主”。

目标：把 `cloud-ui` 从“Server 进程内的 IME 悬浮窗壳”扩展成 **Windows 专用的应用 UI 库**，
让独立 exe 也能复用它，方向类似 egui / gpui，但**不做跨平台**。

## 分层

```text
cloud-ui-core      页面树、布局、尺寸（无 Windows / 脚本依赖）
cloud-ui-render    Document -> 位图（字体、主题、SVG、图片）
cloud-ui           窗口壳、消息循环、Painter、输入、命中、文本宿主
  ├─ app/          普通应用窗口宿主（本次新增；含 run_host / AppHost）
  ├─ view/         无 Lua 的控件树 + 主题
  ├─ text_edit/    windowless RichEdit 宿主（历史；现为自绘文本宿主）
  ├─ layered/      分层窗口贴图（IME 悬浮窗继续用）
  └─ auxiliary/    辅助窗口 / 资产 / 焦点（IME 悬浮窗继续用）
cloudime-ui        IME 旧 UI 栈（候选窗 / 状态条 / 状态提示 / 资产模型 / 对话框；script_window 已删除）
```

## 本次落地：普通窗口宿主

`crates/cloudime-ui/src/app/`：

- `WindowOptions`：标题、初始客户区尺寸（逻辑点）、最小尺寸、`decorations`（`System` / `None`）、
  `top_most`（缺省 false）、`movable`（是否允许用户拖动 / 缩放，缺省 true）、
  `shadow` / `corner_radius`（无边框时用）、`caption_height`（自绘标题栏拖动区）。
- `Application`：`update(&mut Context)` + `view(&Context) -> Document`。
- `Context`：事件列表、客户区尺寸、DPI、`request_redraw()`、`close()`、`region_screen_rect(name)`
  （上一帧某个区域在屏幕上的矩形，给辅助窗口定位）、`shadow_margin()`。
- `AppEvent`：尺寸变化、窗口移动（`Moved`）、鼠标移动 / 离开、按键、滚轮、键盘、字符输入、焦点，
  `RegionClicked(name)`（普通按钮 / 区域在按下并松开时派；单选按钮 / 复选框 / 开关在按下时派）、
  `RegionDoubleClicked(name)`（左键双击同一区域，名字与 `RegionClicked` 相同）、
  `RadioButtonChanged { name, group, value }`（单选按钮从未选中变成选中；同组其他按钮由应用置 false），以及
  `TextChanged` / `TextFocusChanged` / `TextKey`（`View::text_edit`）。
- `run_native(options, app)`：`Decorations::System` 注册普通 `WS_OVERLAPPEDWINDOW | WS_EX_APPWINDOW` 窗口；
  `Decorations::None` 改成分层弹出窗（`WS_POPUP | WS_EX_LAYERED`），四周留阴影白边、内容完全自绘。
  两条路径都跑 `GetMessage` / `DispatchMessage` 消息循环，`WM_PAINT` 时把 `Document` 渲染成位图；
  系统边框走 `StretchDIBits`，无边框走 `UpdateLayeredWindow`。
- DPI：进程设 PerMonitorV2，处理 `WM_DPICHANGED` / `WM_GETMINMAXINFO`。
- 线程：和现有 `cloud-ui` 一样只在 UI 线程使用，`Application` 不要求 `Send`。

示例程序：

```text
apps/cloud-ui-demo/     # 无边框窗口 + 自绘标题栏 + 主题切换 + 滚动日志列表 + 列表盒 + 单行/多行编辑 + 多窗口 + 托盘 + 窗口蒙版
```

运行：

```text
cargo run -p cloud-ui-demo
```

示例有自己的独立安装包（`apps/cloud-ui-demo/installer/`），但**不混进云朵输入法安装包**；
输入法安装包仍只装 `apps/windows` 下的 Server / TSF / 设置程序。

## 轻依赖拆分

新增 `crates/cloud-ui-types`：

- `LayoutMode`、`ItemNumberStyle`；
- `ThemeFile` / `ThemeColor` / `CandidateTheme` / `BarTheme` / `TipTheme` 与读写方法。

`cloudime-platform` 依赖它并 re-export，原有配置代码不用改。
`cloud-ui` 默认只依赖 `cloud-ui-types` + `cloud-ui-render`；
`auxiliary` / `auxiliary_window_template` / `independent_window_template` 收进 `ime` 特性，
`cloudime-platform` 变成可选依赖。历史方案里的 `script = ["ime", "dep:cloudime-script"]` 与
`cloudime-ui` 的 `script` 特性已删除；Server 使用 `cloudime-ui` 的 `ime` 特性，脚本窗口由
CloudUI 脚本宿主线程处理。

## 无 Lua 的 view 层

新增 `crates/cloudime-ui/src/view/`：

- `View::new(width, height)`：根页面铺满窗口；
- 容器分两类：
  - **控件容器**（`Container`）：`panel`、`scrollable_page`；支持 `gap` / `padding`，
    `scrollable_page` 额外带固定视口、裁剪与滚动条；
  - **子页面容器**：`list_box`（`NodeKind::ListBox`，已实现）；`SubpageContainer` 预留给通用子页面，后续实现。
- 布局分组：`column` / `row` 用 `Stem`，只负责结构与布局，不算上面两类容器；
- 控件：`label`、`text_block`、`button`、`radio_button`、`check_box`、`switch`、`numeric_slide_rail`、`drop_down_button`、`self_drawing_panel`（自绘面板）、`spacer`、`text_edit`、`text_box`、`text_list`，外加整窗 `background`；
- 复合控件：下拉选择 `view::ComboBox` = `drop_down_button` + 独立列表窗口；日期选择
  `view::CalendarBox` = `drop_down_button` + 自绘日历窗口；原理见对应章节；
- 布局：`cloud_ui_core` 的 measure-arrange，文字尺寸由 `Painter::measure_text` 提供；
- 输出：`View::build(measure)` 生成 `Document`，按钮 / 列表行同时写入 `Document.regions`；
- 事件：`Context::measure_text` 给 view 用，`AppEvent::RegionClicked(name)` 让应用知道
  左键点中了哪个按钮 / 行；`AppEvent::TextChanged` / `TextFocusChanged` / `TextKey` 交回文本编辑状态。

示例已经改成用 `View` 搭页面，不再手写 `Element`。

## radio_button（单选按钮）

`View::radio_button(name, RadioButtonStyle)` 是叶子控件（`NodeKind::Control`，尺寸固定为 `diameter`）：

- 属性：`group`（分组名）、`index`（组内唯一序号，必填）、`value`（是否选中）、`enabled`（是否可交互，
  缺省 true）、`fore_color`（边框 / 填充色）、`back_color`（圆形区域底色）、
  `diameter`（边框直径，缺省 18 **物理像素**）；
- 画三层：外圆 `fore_color`、内圆 `back_color`、`value == true` 时再叠一个直径比边框小 6 **物理像素**的
  `fore_color` 填充圆；边框粗细固定 1 **物理像素**；
- 物理像素按窗口 DPI 换算成点：应用要在 `view()` 里调 `view.set_dpi(ctx.dpi())`（不调按系统 DPI）；
- 鼠标**按下**在 radio 上就派 `AppEvent::RegionClicked(name)`；如果按下前 `value == false`，再派
  `AppEvent::RadioButtonChanged { name, group, value: true }`（普通按钮仍是按下 + 松开才派 `RegionClicked`）；
- `value` 变化时填充圆在 **80ms** 内渐变：`false → true` 时半径从 0 长到（边框直径 - 6 物理像素）、
  不透明度 0 → 255；`true → false` 时反向。`View::build` 得到的 `Document.animating` 为 true 时，
  `cloud-ui` 壳每 16ms 重绘一帧，动画结束自动停；
- 同组最多一个 `true` 由应用维护：收到 `RadioButtonChanged` 后把同组其他按钮置 false。点击已经选中的按钮不会重复派 changed。
- `View::radio_group_get_value(group) -> i64` 返回这个 group 里 `value == true` 的 `index`；全为 false 返回 `-1`。
  同一个 group 里 `index` 重复时 `radio_button` 直接 panic；调用 `radio_group_get_value` 要在这一组按钮都加进 `View` 之后。
- `View::radio_group_set_value(group, index) -> bool` 把这个 group 里 `index` 的按钮设为 `true`、同组其他设为 `false`；
  状态变化时触发 80ms 动画。找不到 group / index 返回 `false`。

## check_box（复选框）

`View::check_box(name, CheckBoxStyle)` 是叶子控件（`NodeKind::Control`，尺寸固定为 `size`）：

- 属性：`value`（是否选中）、`enabled`（是否可交互，缺省 true）、`fore_color`（边框和填充色）、
  `back_color`（未选中时内部空白区域的颜色）、`line_color`（内部两条直线的颜色）、
  `check_thickness`（两条直线的线宽，缺省 1 **物理像素**）、`size`（边框边长，缺省 18 **物理像素**）、
  `radius`（圆角半径，缺省 8 **物理像素**）；
- 形状：外圈连续曲率圆角矩形用 `fore_color` 画边框，内圈同形 `back_color` 抠出未选中时的空白区域，
  边框粗细固定 1 **物理像素**；圆角不是圆弧，而是超椭圆象限（指数 4），在切点处曲率为 0，与直边平滑相接。
  `radius` 是**视觉圆角**（45° 切角与同半径圆弧一致），超椭圆角区实际沿直边延伸到约
  `1.84 × radius`（最多到边长的一半，再大就退化成整块超椭圆），这样小半径的角也能看出圆润，
  而不是被直边吃掉；
- `value == true` 时整块只画一次 `fore_color`（边框与填充同色，合并成一块，避免内圈和填充两条
  抗锯齿边在交界处留下暗缝），并画一个由两条互相垂直、端点相接的直线构成的对勾：颜色用
  `line_color`，短段约 `0.275 × size`、长段约 `0.425 × size`，线宽由 `check_thickness` 控制；
  `value == false` 时只保留边框和 `back_color` 的空白区域；
- `value` 变化时填充块在 **80ms** 内从中心长大 / 收缩，不透明度同步渐变；对勾随同一进度淡入 / 淡出。
  首次显示就选中时直接满格，不播入场动画。`View::build` 得到的 `Document.animating` 为 true 时，
  `cloud-ui` 壳每 16ms 重绘一帧，动画结束自动停；
- 鼠标**按下**就派 `AppEvent::RegionClicked(name)`；值改变时同时派
  `AppEvent::CheckBoxChanged { name, value }`，`value` 是取反后的新值；
- 复选框没有 `group` / `index` 属性，也没有 `radio_group_get_value` / `radio_group_set_value`
  这类按组设置 / 读取的方法；这些只属于单选按钮；
- 物理像素按窗口 DPI 换算成点：应用要在 `view()` 里调 `view.set_dpi(ctx.dpi())`；绘制前会吸附到设备像素网格。

`enabled == false` 时单选按钮 / 复选框 / 开关整体转成灰阶（按亮度去色）并压到一半不透明度；
数值滑轨的滑槽也这样处理，但**圆形滑块固定为 `0xff888888`（不透明中灰）**。
命中区域带一个 `disabled` 处理器，窗口壳命中后直接吞掉这次点击，不派任何 `RegionClicked` /
`*Changed` / `SlideRailChanged` 事件。

## switch（开关）

`View::switch(name, SwitchStyle)` 是叶子控件（`NodeKind::Control`，尺寸固定为 `width × height`）：

- 属性：`value`（是否打开）、`enabled`（是否可交互，缺省 true）、`border_color`（胶囊边框）、
  `back_color`（关闭时胶囊内部的空白颜色）、
  `fill_color`（打开时胶囊内部的填充色，缺省 = `border_color`）、
  `on_slider_color`（打开时滑块色，缺省 = `back_color`）、
  `off_slider_color`（关闭时滑块色，缺省 = `border_color`）、
  `width`（轨道宽度，缺省 45 **物理像素**）、`height`（轨道高度，缺省 18 **物理像素**）；
- 形状：胶囊轨道（圆角半径 = 高度 / 2）用 `border_color` 画边框；关闭时内圈铺 `back_color`，
  打开时内圈铺 `fill_color`；`fill_color` 与 `border_color` 相同时不再叠内圈，避免交界处出现暗缝；
- 圆形滑块直径 = 高度 - 6 **物理像素**，居中在胶囊的圆头里；`value == true` 时在右端、用
  `on_slider_color`，`value == false` 时在左端、用 `off_slider_color`；
- `SwitchStyle::sync_colors()` 重新同步颜色：填充 = 边框，打开滑块 = 背景，关闭滑块 = 边框；
- `value` 变化时填充不透明度在 **240ms** 内 0 ↔ 255；圆形滑块在左右圆头之间用 ease-out 平移
  （初速最快、末速为 0），同时滑块颜色按 R / G / B / A 分量分别插值：
  `false → true` 是 `off_slider_color → on_slider_color`，`true → false` 反向。
  `Document.animating` 为 true 时壳每 16ms 重绘一帧，动画结束自动停；
- 鼠标**按下**就派 `AppEvent::RegionClicked(name)` 和
  `AppEvent::SwitchChanged { name, value }`，`value` 是取反后的新值；
- 物理像素按窗口 DPI 换算成点：应用要在 `view()` 里调 `view.set_dpi(ctx.dpi())`；绘制前吸附到设备像素网格。

## numeric_slide_rail（数值滑轨）

`View::numeric_slide_rail(name, NumericSlideRailStyle)` 是叶子控件（`NodeKind::Control`，
尺寸为 `width × 18`）：

- 属性：`value` / `minimum` / `maximum`（都是 `i64`，`value` 夹在范围内）、
  `enabled`（是否可交互，缺省 true）、`width`（滑槽宽度，缺省 120 **物理像素**）、
  `sliding_slot_color`（滑槽颜色）、`slider_color`（滑块颜色）；
- 底层滑槽：胶囊矩形，高度固定 6 **物理像素**、圆角 3，垂直居中；
- 顶层滑块：圆形，直径 18 **物理像素**，圆心在 `[9, width - 9]` 之间按
  `(value - minimum) / (maximum - minimum)` 线性移动；`minimum == maximum` 时停在最左端；
- **只有滑块写命中区域**（圆形）；滑槽不响应鼠标；
- 在滑块上按下并拖动时，窗口壳按鼠标 x 换算出 `minimum..=maximum` 之间的 `i64` 新值，派
  `AppEvent::SlideRailChanged { name, value }`；拖动期间鼠标捕获在窗口上，移出控件也能继续；
- 物理像素按窗口 DPI 换算成点：应用要在 `view()` 里调 `view.set_dpi(ctx.dpi())`。

## drop_down_button（下拉式按钮）

`View::drop_down_button(name, DropDownButtonStyle)` 是叶子控件（`NodeKind::Control`，
尺寸为 `width × height`）：

- 属性：`text`（文本）、`editable`（显示 windowless edit 还是标签）、`expanded`（箭头方向）、
  `width`（缺省 220 **点**）、`height`（缺省 32 **点**）、`radius`（缺省 6 **点**）、
  `background` / `text_color` / `chevron_color`、`size`（字号，点）；宽高 / 圆角 / 文字内边距 / 箭头随 DPI 自动缩放；
- 结构：一个圆角矩形底色；中间的标签或 windowless edit；右侧两条**等长、互相垂直、端点相接**的
  1 **物理像素**直线（单条长 7.5 点，随 DPI 缩放）；
- `editable == true` 时生成 `Element::TextEdit`（名字 `name/edit`，由 RichEdit 宿主承载），
  隐藏标签；`editable == false` 时生成 `Element::Text` 标签，不生成 edit 宿主。两者文本都来自 `text`；
  标签文本超出可用宽度时按字符截断并补 `…`；windowless edit 保留完整文本，由 RichEdit 自己裁剪 / 滚动；
- 箭头：`expanded == true` 时朝上（／＼），`false` 时朝下（＼／）；
- 命中区域是整块圆角矩形，但 `editable == true` 时把 windowless edit 的宿主区域从区域里**剪除**；
  点编辑区不会切换展开，点其它区域（背景 / 箭头 / 文字边距）会在按下时派 `RegionClicked` +
  `AppEvent::DropDownButtonChanged { name, expanded }`；
- 编辑文本变化走 `AppEvent::TextChanged { name: "name/edit", text }`，应用把新文本写回 `text`；
- 宽高、圆角、文字内边距与箭头按点写并随 DPI 自动缩放；只有描边线宽固定 1 物理像素。应用要在 `view()` 里调 `view.set_dpi(ctx.dpi())`。

原型阶段只切换箭头；下拉式列表的完整复合实现见下一节。

## drop_down_list（下拉式列表，复合控件）

下拉式列表不是 `View` 里的单个 widget，而是由 **`drop_down_button` + 一个独立列表窗口** 组成的
复合控件。`view::ComboBox` 已按这个模式实现（每帧 `sync(ctx)` + `handle(ctx, event)`，
`take_changed()` / `take_text_changed()` 取结果）；下面是底层流程，自建下拉式控件时仍适用。
参考实现是 `apps/cloud-ui-demo/src/main.rs` 的 `Demo::open_list_window` /
`Demo::position_list_window` / `Demo::close_list_window` 和 `ListPopup`。

### 组成

- **按钮**：`View::drop_down_button(name, style)`；应用自己保存 `text` 和 `expanded`。
- **列表窗口**：一个 `run_native` 独立子窗口，用 `Context::open_window` 创建；内容只有文本列表，
  没有标题栏、没有列表边框，带圆角 / 阴影，`top_most: true`、`movable: false`。
  注意它不是 `AuxiliaryWindowTemplate` 资产，而是 demo 级独立窗口。
- **选择通道**：`Rc<RefCell<Option<String>>>`（UI 线程共享）。列表窗口点行写入，
  主窗口在 `update` 里取走并写回下拉按钮的 `text`。
- **生命周期**：`Option<WindowId>` 保存当前列表窗口，`Rc<Cell<bool>>` 防止重复打开；
  列表窗口的 `Drop` 复位打开标记。

### 打开流程

1. 应用收到 `AppEvent::DropDownButtonChanged { name, expanded: true }`；
2. 用 `Context::region_screen_rect(name)` 取按钮**上一帧**的屏幕矩形（内容坐标 → 屏幕物理像素）。
   这个方法必须在 `update` 里调用；`Context` 里带着区域快照，`view` 里拿不到；
3. 调 `ctx.open_window` 建列表窗口：

   ```rust
   WindowOptions {
       decorations: Decorations::None,
       top_most: true,
       movable: false,
       shadow: true,
       corner_radius: 8.0,
       size: (按钮宽度点, 列表高度点),
       ..WindowOptions::default()
   }
   ```

4. 保存返回的 `WindowId`，用 `SetWindowPos` 把列表窗口的**客户区左上角**放到按钮左下角下方：
   - 列表窗口内容区宽度 = 按钮宽度；
   - `x = 按钮屏幕 left - ctx.shadow_margin()`（内容区左侧与按钮左侧对齐）；
   - 通常 `y = 按钮屏幕 bottom + 8 - ctx.shadow_margin()`；
   - 若窗口底部超出工作区，改放到按钮正上方：`y = 按钮屏幕 top - 列表高度 - 8 - ctx.shadow_margin()`。

   阴影留白必须从外框坐标里减掉，否则分层窗口的可见内容会比按钮低一截。间隔 8 是**物理像素**，
   `region_screen_rect` 返回的也是物理像素，不需要再乘 DPI。
5. 列表窗口的 `view` 只放文本列表：
   - 列表名（region 前缀）和行名规则是 `列表名#原下标`；
   - `TextListStyle::show_border = false`，和窗口圆角背景融为一体；
   - 列表窗口自己记 `MouseMoved` / `MouseLeft`，每帧 `view.pointer(x, y)`，行用 `hover` 颜色高亮；
   - 点击行时把文本写进共享选择通道，然后 `InvalidateRect(owner_hwnd)` 唤醒主窗口，
     再 `ctx.close()` 关掉自己。

### 收起、移动与主题

- **收起**：收到 `DropDownButtonChanged { expanded: false }` 时调用保存的 `WindowId::close()`，
  清掉 `WindowId` / 打开标记；列表窗口的 `Drop` 也会复位打开标记。
- **跟随主窗口移动**：主窗口 `WM_MOVE` 会派 `AppEvent::Moved`；应用收到后重新用
  `region_screen_rect` + 8px 间隔 `SetWindowPos` 列表窗口。
- **禁止拖动**：列表窗口 `movable: false`。窗口壳的 `WM_NCHITTEST` 不返回 `HTCAPTION`，
  并吞掉 `WM_SYSCOMMAND` 的 `SC_MOVE` / `SC_SIZE`，用户不能移动它。
- **主题**：共享一个 `Rc<Cell<bool>>` 浅色标记；主窗口换主题时更新标记并
  `InvalidateRect` 列表窗口，列表窗口按标记选 `Theme::light()` / `dark()`，背景 / 文字 / 悬停色一起变。
- **窗口移动 / 尺寸变化**：移动监听 `AppEvent::Moved`；如果按钮所在布局会随窗口尺寸变化，
  还需要在尺寸变化后重排辅助窗口（demo 当前只处理移动）。
- **焦点 / 互斥**：主窗口 `Focused(false)` 时先看 `GetForegroundWindow()`；前台仍是主窗口或列表窗口
  就不收起，只有焦点真正离开这一组窗口才收起。同一宿主有多个下拉式辅助窗口时，打开一个前先
  `close()` 另一个，避免两个顶层弹出窗互抢焦点 / z-order。

### 和 windowless edit 的关系

- `editable == true` 时按钮里的 `TextEdit` 名字是 `name/edit`；`TextChanged` 把新文本写回 `text`；
- 列表选中的文本也写回同一个 `text`，所以标签模式和编辑模式看到的内容一致；
- 按钮的命中区域已经把 edit 宿主区域剪掉，点编辑文字不会展开列表。

### 复用时要注意

- `view::ComboBox` 已把这条模式收进框架（选择 / 过滤 / 自由文本）；需要纯列表时仍可按上面的流程自建。
- 列表窗口是独立的 `run_native` 窗口；如果要并入 IME 的辅助窗口资产体系，需要改用
  `AuxiliaryWindowTemplate` 那一套生命周期 / 模态 / 焦点管理。
- 列表窗口是 `top_most`，主窗口是分层窗口；普通主窗口不一定需要 `top_most`。
- `WindowOptions::movable` 是这一轮新增的，缺省 `true`；列表窗口显式设 `false`。

## calendar_box（日期选择，复合控件）

`view::CalendarBox` 与下拉式列表同源：`drop_down_button`（强制 `editable = false`）+
一个 `no_activate` 辅助窗口。窗口内容是一块 `View::self_drawing_panel` 自绘面板：

- 状态：`selected` / `expanded` / `enabled` / `placeholder`；每帧 `sync()` + `handle(ctx, event)`，
  `take_changed() -> Option<CalendarDate>` 返回一次新日期；`close()` 收起日历；
- 焦点：`Focused(false)` 时前台仍是主窗口或日历窗口就不收起；与 ComboBox 同处一个宿主时，
  打开一个前先 `close()` 另一个；
- 面板画月份标题、上一月 / 下一月、星期行与固定 6 行日期；选中日强调色圆点，今天画 2 物理像素圆环，
  悬停格子用 `surface_alt`；相邻月份的日期弱化显示，点它同样选中并收起；
- 区域名是 `按钮名/prev`、`按钮名/next`、`按钮名/day/YYYY-MM-DD`；
- 滚轮在日历窗口上：向上切上一月、向下切下一月（事件 `delta` 的 `1.0` = 一格，累计处理高精度滚轮）；
  主窗口在指针位于日历窗口内时把滚轮转给日历；
- 鼠标移到 `<` / `>` 上时画一个与选中日期圆形同尺寸的 `surface_alt` 圆形高亮；
- 位置：窗口内容区右侧与按钮右侧对齐，宽度取 `CalendarStyle::width()`（与 demo 的辅助窗口宽度一致，
  作为最小宽度）；通常位于按钮正下方，间隔 **8 物理像素**；下方放不下时翻到按钮正上方，间隔同样
  **8 物理像素**；按按钮屏幕矩形和辅助窗口实际尺寸计算，阴影留白取辅助窗口自己的值；
- `CalendarStyle` 提供格子边长、内边距、标题 / 星期行高度、字号、每周第一天与星期标签；
  颜色取自 `Theme`，`date_format` / `month_format` 可换文字格式；
- 日历窗口尺寸固定，`Resized` 只重新摆位；`set_enabled(false)` 时按钮变灰且不产生命中区域。

## self_drawing_panel（自绘面板）

`View::self_drawing_panel(name, SelfDrawingPanelStyle, |panel| …)` 在每次 `build` 时按面板实际尺寸调用闭包，
`panel.rect` / `line` / `circle` / `text` / `text_centered` 直接生成元素，`panel.region`
登记局部命中区域，`View` 展开时平移到文档坐标并裁剪。面板内部裁剪，缺省填满父容器；
需要固定尺寸时用 `set_width` / `set_height`。日历面板就是用它画的。

## 主题

`view::Theme` 是一套独立应用的颜色 / 字号 / 圆角，不读 IME 的 `ThemeFile`：

- 颜色：`background` / `surface` / `surface_alt` / `border` / `text` / `muted` / `accent` / `accent_text` /
  `button_background_color` / `button_border` / `button_text_color` / `button_text_color_hovered`；
  `button()` 用它们做常态 / 悬停的填充、边框与文字；
- 尺寸：`radius` / `font_size` / `title_size` / `muted_size` / `button_height` / `row_height`；
- `Theme::dark()` / `Theme::light()` 两套缺省值，`Default` 是深色；
- 派生样式：`title()` / `label()` / `muted()` / `button()` / `radio_button()` / `check_box()` / `switch()` /
  `numeric_slide_rail()` / `drop_down_button()` / `panel()` / `list_box(height)` /
  `text_list()` / `text_edit()` / `text_box(height)` / `scrollable_page(height)`。
  换主题 = 换一本 `Theme` 再重建一帧，控件样式跟着走。

## scrollable_page（可滚动页面，控件容器）

`scrollable_page` 的中文名是**可滚动页面**，类型是**控件容器**（与子页面容器并列的两类容器之一），
不是临时演示控件。它和 `panel` 同属控件容器，只是额外带视口裁剪、滚动偏移与滚动条；
当前已实现的子页面容器是 `list_box`（列表盒），通用 `SubpageContainer` 仍预留。

`View::scrollable_page(name, style, state, |ui| { ... })` 是固定视口高度的垂直滚动容器：

- 生成一块 `Element::SelfDrawingPanel`（`clip = true`），子控件摆在面板自己的图层里，
  超出视口的部分由渲染器的图层裁剪自然切掉，滚动条（轨道 + 滑块）画在子控件之后；
- `ScrollablePageState { offset }` 是共享滚动句柄（`ScrollHandle`），应用建一次、每帧 `clone()`
  传入；`View` 按内容高度夹紧后回写；
- `View::build` 会记录 `ScrollablePageMetrics { rect, content_height, viewport_height }`，
  之后用 `View::scrollable_page_metrics(name)` 读取；`rect` / `viewport_height` 现在是客户区的矩形与高度；
- 子内容放在**客户区**（Client Area）里：客户区从控件矩形四边内缩 `client_gap`
  （缺省 4，与列表盒的 `content_gap` 一致），右侧再让出滚动条宽度；子内容裁剪在客户区，
  滚动时也不会画到客户区与控件边界之间的间隙里；
- 拖动滚动条 / 滚轮是窗口壳内建的（只在竖向滚动条上响应滚轮），应用不用自己接鼠标；
  滚轮一格按**最大滚动范围的 10%**（`WHEEL_STEP_RATIO`）移动，按滚动条百分比而不是可见行 / 控件数；
  `list_box` / `text_list` 按行 stride、多行 `text_box` 按 `page/4`；
  这些滚轮目标都走 140 ms ease-out 平滑动画（`SCROLL_ANIMATION` 与 16ms 动画计时器），连续滚轮会延长目标；
  拖动滚动条仍然即时跟手；
- 启用滚动条时内容区右侧预留 `scrollbar_width`（`content_padding`），内容不会被滚动条盖住；
- 面板里的按钮 / 列表行区域会平移到文档坐标并按面板矩形裁剪，滚出视口的行不再可点；
- `ScrollablePageStyle` 管视口高度、内边距、间隙、底板、圆角与滚动条颜色；
  `Theme::scrollable_page(h)` 给一套缺省值。

它承载**任意内容**；行列表用 `list_box`（整行显示、间隙平均、选中 / 悬停）。
嵌套的 `scrollable_page` 也支持：子面板坐标是相对上一层面板的，
`Document::text_edits()` / `text_boxes()` 会把 `clip` 合并成最内层可见区域。

## 列表盒（子页面容器）

`View::list_box(name, items, style, state)` 是已实现的**子页面容器**（`NodeKind::ListBox`），
生成 `Element::ListBox`，行由子页面式的行模板展开：

- 行由 `ListItem` 描述：`title`、可选右侧 `detail`、可选点击名 `action`；
- `ListBoxState` 保存 `selected`、竖向 `scroll` 与水平 `h_scroll`（都是 `ScrollHandle`）。
  应用建一次、每帧 `clone()` 传入：`selected` 归应用，滚动偏移由窗口壳直接写；
  行内容超宽时底部出现水平滚动条；
- 可点击行按 `action` 写 `Document.regions`，应用收到 `RegionClicked(action)`；
- 悬停取自 `View::pointer(x, y)`，渲染时按指针位置算行号；
- 行高 / 间隙 / 圆角 / 选中色 / 悬停色都在 `ListBoxStyle` 里，`Theme::list_box(h)` 给一套缺省值；
- 可见行不够填满视口时，`auto_item_gap_averaging`（缺省 true）把剩余高度平均进行间隙：
  行永远完整显示，不会在顶部 / 底部露出半行；需要保留固定 gap 时把它设为 false。
  行内容由渲染器的 `paint_scroll` 吸附到行首，滚到底时则按从下往上的整行窗口显示。
- `scrollable_page` 是给任意内容的控件容器；**行列表**请用 `list_box`（子页面容器），
  才会得到上面这套整行 / 均匀间隙规则。
- 滚动条拖拽 / 滚轮是**窗口壳内建**的（列表盒、文本列表、可滚动页面、多行编辑框都一样）：
  `View::build` 把每条滚动条的几何与共享句柄登记到 `Document.scroll_targets`，
  `cloudime_ui::app` 在按下 / 拖动 / 滚轮时直接改偏移并重绘。指针压在控件上时滚轮被壳吃掉，
  应用收不到 `MouseWheel`；**滚轮只作用在竖向滚动条上**，横向只能拖拽。
  应用只管数据与选中，不用自己写鼠标几何。

## 文本列表（叶子控件）

`View::text_list(name, items, query, sort, style, state)` 是**叶子控件**（`NodeKind::Control`，
不是容器）：数据只有一组字符串，没有子页面、没有行内控件。它同样生成 `Element::ListBox`，
渲染器负责行裁剪与滚动条；过滤 / 排序在 `cloud_ui_render::visible_items` 里做，与脚本窗口的
`text_list` 共用同一套顺序。

- 高度：`TextListStyle.auto_height` 缺省 true，按可见行数算高度，并让项目到上下边框的间隙
  等于项目间隙 `gap`；`auto_height = false` 且给了 `height` 时才是固定视口（滚动由窗口壳处理）。
  宽度：`TextListStyle.width` 为 `None` 时铺满父容器，给 `Some(w)` 时固定宽度（截断效果要靠它）。
- `gap` 缺省 2（点），是项目之间的间隙；固定高度时 `content_gap` 才是边框到内容的间隙。
  `show_border` 缺省 true，设为 false 后不画边框，也不占边框内缩。
- 行间隙：固定视口装不下全部行时，和列表盒一样把剩余高度平均进可见行之间，
  行始终完整显示、相邻行垂直空隙相等；悬停与命中都按这份平均后的位置计算。
- 长文本：`TextListStyle.allow_text_wrapping = true`（缺省）时一行放不下就截断并在末尾补“…”；
  `false` 时不截断，底部出现水平滚动条；滚动条由窗口壳内建拖拽，滚轮只竖向响应。
  脚本窗口里横向可以拖滑块（滚轮同样只竖向）。
- `query` 做模糊匹配（子序列，大小写不敏感；整串相等 > 前缀 > 子串 > 子序列），
  `sort` 控制没有查询时是否按文本排序；有查询时按分数、同分再按 `sort` / 原顺序。
- `TextListState.selected` 用 **`items` 原下标**（过滤后仍指向同一项）；`View` 内部换算成可见行。
- 可见行写 `Document.regions`，名字是 `名字#原下标`，应用收到 `RegionClicked("名字#3")`；
  双击同一行收到 `RegionDoubleClicked("名字#3")`；悬停同样取自 `View::pointer`。
- 选中 / 悬停行底色固定在可视宽度，横向滚动时只移动文字，左右圆角始终完整。
- `Theme::text_list()` 给一套缺省样式（行高、内边距、选中 / 悬停色）。

## 文本编辑

`View::text_edit(name, text, style)` 生成 `Element::TextEdit`，`View::text_box(name, text, style)`
生成多行 `Element::TextBox`；真正的输入由 `crates/cloudime-ui/src/text_edit/` 的 windowless RichEdit
宿主负责（与脚本窗口同一份实现）：

- 宿主的 `owner` 是应用窗口，`WS_EX_TOPMOST` 跟随 `WindowOptions::top_most`；
  不置顶时 `raise()` 用 `HWND_TOP`，不会浮到别的应用上面；
- 每帧 `AppWindow::sync_text_edits` 同时处理 `Document::text_edits()` 与 `text_boxes()`：
  坐标 = 内容区坐标 × DPI + 阴影白边，再 `ClientToScreen`；
- 多行宿主建好后先 `ensure_layout()` 并回写 `TextBox.h_scroll` / `v_scroll`，渲染器才画内部滚动条；
  `sync_text_edits` 把两条滚动条登记到窗口壳：拖拽直接写 RichEdit 的滚动位置，
  滚轮（文本区由宿主转 `WM_TEXT_WHEEL`，滚动条带上由主窗口收）只滚竖向；
- `TextEditStyle.auto_line_wrap` 缺省 `true`；多行框设为 `false` 时不换行，内容超宽出现底部水平滚动条；
- `TextEditStyle.numeric_mode = true`（只对单行）只允许数字、最左侧 `-` 与最多一个且左侧有数字的 `.`；
  不建 TSF / 输入法，键入在宿主 `wndproc` 里于 `TxSendMessage` 前过滤；粘贴 / 赋值先 `trim()` 再整段校验，
  非法时保持原文本；删除产生的 `.2` / `-.2` 等中间态允许，由 NumberBox 提交时修正。
  windowless RichEdit 收不到 `EN_MSGFILTER`，所以过滤点只能是宿主窗口过程；
- 滚动容器里的编辑框按 placement 的 `clip` 收窄宿主矩形，完全滚出视口就隐藏；
- `AppEvent::TextChanged { name, text }` 把新文本交给应用（文本仍以应用状态为准），
  `TextFocusChanged` / `TextKey` 分别报焦点与按键；
- 主题切换导致宿主颜色变化时，按颜色重建宿主（`EditColors` 比较）；
- 文本编辑框仍要求应用每帧用自身状态重建 `View`，宿主只做投影，不持有应用数据。

## 无边框窗口与置顶

`WindowOptions` 加了三组开关：

- `decorations: Decorations`：`System`（缺省，系统边框 / 标题栏 / 任务栏项）或 `None`（无边框分层窗口）。
- `top_most: bool`（缺省 false）：直接加 `WS_EX_TOPMOST`；IME 侧两类窗口模板另有 `set_top_most(bool)`，
  内部用 `SetWindowPos(HWND_TOPMOST / HWND_NOTOPMOST)`，建好之后也能改。
- `shadow` / `corner_radius`：只在无边框时生效。阴影复用 `cloud-ui-render` 的 `Shadow::panel()`，
  在内容四周留出 `Shadow::panel().margin()` 的透明边；圆角同时写进主题（`Painter::set_corner_radius`），
  可见底板用 `View::background_rounded(color, radius)` 画。

无边框路径的细节：窗口尺寸 = 内容尺寸 + 两侧阴影白边；`UpdateLayeredWindow` 的目标点是
**窗口左上角**（位图已经包含白边，传内容区坐标会让窗口每帧往右下漂一个白边宽度）；
阴影白边内的 `WM_NCHITTEST` 回 `HTTRANSPARENT`（点到阴影等于点穿）；标题栏拖动 / 双击靠
`WindowOptions::caption_height`，不设时整块客户区都算普通内容。其余输入坐标统一减掉白边再除 DPI 缩放。
`decorations: System` 时这些逻辑全部不参与。

## 自定义标题栏

`View::title_bar(title, style, maximized)` 是一行普通控件，不依赖窗口模板：

- 标题 + 右侧三个图标按钮；默认最小化 / 最大化 / 还原使用设备像素字形，关闭按钮使用 SVG；
- 图标资产：`Images/SVG/减号.svg`、`最大化.svg`、`还原窗口.svg`、`打叉.svg` 仍在编译期用
  `include_str!` 读进 `view/title_bar.rs`；关闭始终用 SVG，其余三个在 `pixel_icons = false` 时作为 fallback；
- 默认 `TitleBarStyle::pixel_icons = true`：最小化 / 最大化 / 还原生成 `Element::WindowIcon`，
  渲染器按当前 DPI 把图标盒取整到设备像素，线宽统一为 `round(1.2 × DPI/96)` 个像素；
  三个字形共用同一线宽，不经过 SVG 等比缩放，因此不会出现“最小化 2px、最大化 1px”；
- 关闭图标和 `pixel_icons = false` 的自定义 SVG 走 `Element::Svg`：形状用 `fill="currentColor"`，
  生成时把 `IconButtonStyle::icon` / `hover_icon` 写进根节点 `color`，`tint` 留空，所以 SVG 自己的
  填充色（包括多色）会参与显示，只有 `currentColor` 部分跟随主题变（深色白、浅色深）；
- 按钮动作名：`MINIMIZE_ACTION` / `MAXIMIZE_ACTION` / `CLOSE_ACTION`，应用在
  `RegionClicked` 里分别调 `Context::minimize()` / `toggle_maximize()` / `close()`；
- `WindowOptions::caption_height: Some(h)` 告诉窗口层标题栏高度：这一段里**没有命中区域**
  的地方 `WM_NCHITTEST` 回 `HTCAPTION`（可拖动、双击最大化 / 还原）；落在任意
  `Document.regions` 上的地方回 `HTCLIENT`，按钮才能收到点击；标题栏以下照旧 `HTCLIENT`；
- 无边框窗口带标题栏时窗口样式补 `WS_MINIMIZEBOX | WS_MAXIMIZEBOX`；不加 `WS_THICKFRAME`，
  避免系统边框和系统命中区；
- 最大化：`WM_GETMINMAXINFO` 把 `ptMaxPosition` / `ptMaxSize` 设成当前显示器工作区；
  宿主检测 `IsZoomed` 后把阴影白边当 0、`render_document` 不再画阴影，内容贴满窗口；还原后恢复；
- 窗口命令（最小化 / 最大化 / 关闭）在 `Context` 里只排队，`WM_PAINT` 的借用结束后才执行
  `ShowWindow` / `DestroyWindow`；否则 `ShowWindow` 同步发 `WM_SIZE` 会重入 `APP_WINDOW` 的 `RefCell`；
- `Theme::title_bar()` 给深浅两套：关闭按钮悬停红底白叉，其余按钮悬停换底色；标题栏背景留空时透出窗口背景；
- SVG 路径（关闭 / 自定义 fallback）保持抗锯齿；最小化 / 最大化 / 还原的 fallback SVG 用
  `IconButtonStyle::anti_alias = false`，在根节点注入 `shape-rendering="crispEdges"`（resvg 关闭形状 AA）；
  默认的像素字形本身就不走 AA。

## 多窗口

`Context::open_window(options, app)` 在同一个 UI 线程上再开一块窗口：

- 所有窗口共用一个 `run_native` 消息循环；线程本地表是 `WINDOWS`（HWND → `AppWindow`），
  窗口过程按 HWND 找自己那块，不再假设线程上只有一个窗口；
- 每块窗口有自己的 `Application`、`Painter`、`Document`、RichEdit 宿主、标题栏和窗口命令；
- `open_window` 返回 `WindowId`，可用 `is_open` / `close` / `focus` / `show` / `hide` / `is_maximized`；
- 不需要初始窗口的宿主用 `run_host(init, on_idle)`：消息循环由库跑，`init` 拿到可跨线程的
  `HostWake`，每次 `wake()` 在宿主线程调一次 `on_idle`；`AppHost::open_window` 建窗口，
  `AppHost::quit()` 退出。Server 的脚本窗口线程用这条入口；
- `WindowId::scroll_by(delta)` 让辅助窗口按格平滑滚自己的竖向滚动条（owner 不能直接碰它的 `AppWindow`）；
  新窗口先登记，等调用它的那一帧 `WM_PAINT` 借用结束再统一 `ShowWindow`（`PENDING_SHOW`），
  避免同步焦点消息重入父窗口的 `RefCell`；`run_host` 的回调不在绘制里，`AppHost::open_window` 直接显示；
- 新窗口按父窗口所在显示器的工作区居中，DPI 跟父窗口；不设 owner，任务栏各自一项；
- `WM_NCDESTROY` 把自己的表项摘掉，最后一个窗口销毁时才 `PostQuitMessage`；
- 窗口销毁时先把 `edits` / `retired` 宿主摘出来，离开借用后再析构；`text_edit` 的宿主注册表
  改成 `Weak`，不会自己把宿主续命到线程退出（原先会在进程退出时触发 TLS AccessError）。

## 窗口蒙版

窗口蒙版是独立窗口的一项属性，不是控件，也不进 `Document`：

- `WindowOptions::mask: Option<WindowMask>` 是初始值；`Context::set_mask(Option<WindowMask>)` 在运行时开关；
- `WindowMask { color }`：RGB 是蒙版颜色，`a` 是整体不透明度；`WindowMask::dim(0.35)` 是 35% 黑色；
- 实现是一块独立的顶层分层窗口（owner = 应用窗口），盖在客户区上方、所有 RichEdit 宿主上方；
  它不属于 `WINDOWS` 表，不影响布局、区域点击和焦点；
- 跟随客户区：`WM_SIZE` / `WM_MOVE` / `WM_DPICHANGED` 重新摆放；无边框窗口扣掉阴影白边，
  圆角用和窗口背景同一套 `tiny-skia` 几何生成预乘 RGBA 位图（`rounded_rect_pixmap`），
  经 `UpdateLayeredWindow` 逐像素贴上（最大化时按 0 圆角）；不用 `SetWindowRgn` 的硬区域，
  所以圆角抗锯齿边缘和背景对齐，不会漏出未覆盖的像素；
- 不参与输入：`WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`，`WM_NCHITTEST` 回 `HTTRANSPARENT`，
  `WM_MOUSEACTIVATE` 回 `MA_NOACTIVATE`；鼠标落到下面的按钮 / 编辑框，键盘焦点不变；
- 蒙版在上面时不再抬 RichEdit 宿主（`set_bounds` 用 `SWP_NOZORDER`、跳过 `raise`），避免每帧
  z-order 来回切导致编辑框背景闪；连续重复的 `WM_MOUSEMOVE` 按坐标去重，避免贴图 / 重绘互相触发；
- 隐藏 / 最小化时蒙版和 RichEdit 宿主一起收起（`hide_owned`），恢复后下一帧再同步；
- 系统边框窗口只盖客户区，不盖系统标题栏；要连标题栏一起变暗就用 `Decorations::None` 自绘标题栏；
- 示例：demo 的“窗口蒙版”按钮；蒙版开着时仍能点击按钮、输入文字。

## 模态辅助窗口与蒙版的配合

辅助窗口的**模态**机制见 `docs/design/windows.md` §4.1：`Asset::set_modal(true/false)`，
同一所有者同时只允许一件模态辅助窗口。独立应用按下面的顺序配蒙版：

1. 先 `Context::set_mask(Some(WindowMask::dim(0.35)))` 给独立窗口蒙版；
2. 再创建 / 显示辅助窗口；
3. 辅助窗口出来后 `set_modal(true)`；
4. 辅助窗口销毁后 `set_modal(false)`（销毁会自动取消）并 `Context::set_mask(None)`。

蒙版管**视觉变暗**，模态管**挡住所有者输入**，两者不自动联动；只蒙版不模态、或者模态但自绘遮罩都可以。

Cloud UI 内置 **dialog**（`AuxiliaryWindowTemplate::dialog` / 脚本 `create_dialog`）走另一条路：
它创建即模态、自动压模态栈顶，`DialogOptions::mask = true` / `mask = true` 时自动向所有者要蒙版，
销毁前自动恢复原蒙版并让上一件模态恢复；调用方不需要手动 `set_modal` / 关蒙版。
详见 `docs/design/windows.md` §4.1.1。

对话框都是类：`MessageDialog::new(title, text, icon, buttons)` / `TextInputDialog::new(title, text, allow_multiline, default_text)`
/ `TextListDialog::new(title, text, items)` 建实例，先改 `style` 里的字体 / 颜色等属性，再 `show()`。
`show` 在 `Application::update` / `view` 里同步阻塞、自动禁用当前窗口：消息对话框返回按钮下标，
文本输入对话框返回字符串，文本列表选择对话框返回选中项下标（0 起；取消 / 关闭 / 空列表 / 未选中返回 `-1`）。
消息对话框的 `buttons` 1–4 个，没有标题栏关闭按钮；文本列表对话框每次显示都从未选中（-1）开始，
点行只更新选中项，滚轮滚动列表，“确定”返回选中项，“取消”返回 `-1`，双击一行等同选中并确定。

打开对话框时：

- 所有者名下的 RichEdit 宿主是独立顶层窗口，`EnableWindow` 管不到；宿主列表由窗口进入
  `current` 上下文时携带（`CurrentWindow.edit_hosts`），`dialog::BlockingPanel` 逐个
  `set_input_blocked(true)` 并放掉键盘焦点，关闭时恢复屏蔽前的焦点。
- 对话框面板可以拖动：对话框与所有者按相同位移移动，所有者保持模态（仍不响应鼠标 / 键盘）；
  编辑框宿主和窗口蒙版作为独立顶层窗口由对话框带着一起走（`TextHostWindow::move_by`）。
- 辅助窗口类在 `WM_SETCURSOR` 里恢复箭头光标，编辑框宿主的 I 型光标不会残留到面板上。
- `dialog` 的完整契约见 `docs/design/windows.md` §4.1.1。


## 通知区域（托盘）图标

`WindowOptions::tray: Option<TrayOptions>` 在窗口创建时注册图标，窗口销毁时摘掉：

- 图标用 `LoadImageW` 按 `SM_CXSMICON` 取 exe 内嵌的应用图标（`winresource` 写入的资源 ID 1），
  取不到退回 `IDI_APPLICATION`；`TrayOptions::tooltip` 为空时用窗口标题；
- `TrayOptions::new(tooltip).menu(vec![TrayMenuItem::new(id, label), …])` 配右键菜单，
  菜单项只有文字，没有分隔线 / 勾选 / 禁用状态；
- 左键单击 / 双击 / 右键 / 菜单项都以 `AppEvent::Tray(TrayEvent)` 交回应用，
  `TrayEvent::Menu(id)` 里的 `id` 就是 `TrayMenuItem::id`；
- 显示 / 隐藏窗口由应用自己决定：`Context::show()` / `Context::hide()`，和最小化 / 最大化一样
  先排队，窗口借用结束后再 `ShowWindow`；显示时会顺带还原最小化的窗口；
- 窗口隐藏或最小化时没有 `WM_PAINT`，托盘消息里会当场跑一遍 `Application::update`（只跑 update，
  不渲染），否则菜单里的“显示窗口 / 退出”永远不会生效；窗口可见时仍走正常的一帧；
- 主窗口隐藏 / 最小化 / 不在前台时它不能当前台窗口（或会被强行提到前面），`TrackPopupMenuEx` 会一弹就收；
  这时菜单改用一个离屏（-32000, -32000）的 1×1 `WS_POPUP | WS_EX_TOOLWINDOW` 窗口做 owner，
  弹完把前台还给原窗口；主窗口本来就是前台时仍用它做 owner；
- 监听 `TaskbarCreated` 广播，Explorer 重启后自动重新 `NIM_ADD`；
- 示例：`apps/cloud-ui-demo` 的托盘菜单“显示窗口 / 隐藏到托盘 / 退出”，左键 / 双击显示窗口。

## 独立应用打包（示例）

参考实现在 `apps/cloud-ui-demo/installer/`，与 `apps/windows/installer/`（输入法安装包）完全分开：

- `apps/cloud-ui-demo/build.rs`：`embed_manifest` 嵌 PerMonitorV2 DPI 感知 manifest，
  `winresource` 把 `resources/cloud-ui-demo.ico`（16–256 多尺寸）嵌进 exe；
- `installer/cloud-ui-demo.iss`：Inno Setup 7，`PrivilegesRequired=lowest`，
  按当前用户装到 `{autopf}\Cloud UI Demo`；开始菜单 + 可选桌面快捷方式；卸载删安装目录；
- `installer/build.ps1`：release 构建 → 铺 `target\installer\cloud-ui-demo\stage` → 调 ISCC；
  版本取 workspace 的 `cloud-ui-demo` 包版本，产物
  `target\installer\cloud-ui-demo\cloud-ui-demo-<版本>-windows-x86_64-setup.exe`；
- 程序不写注册表、不写用户数据，装完直接运行；示例包不随输入法安装包发布。

产品化时复制这一套，至少换 `AppId`（新 GUID，避免与示例互相覆盖）、`AppName` / exe 名 / 目录、
manifest 名、图标与数据文件清单；需要装 Program Files 或高权限时把 `PrivilegesRequired` 改成 `admin`。

## 还没做的

1. **更完整的控件层**：label / button / spacer / 列表盒 / 单行与多行文本编辑 / `scrollable_page` 与主题已进 `View`；
   通用 `SubpageContainer`、图片、列表虚拟化、滚动条拖动、按钮 hover / pressed、焦点链还没封装。
2. **普通窗口的完整语义**：系统边框与无边框自绘、自绘标题栏（最小化 / 最大化 / 还原 / 关闭）、
   多窗口、托盘图标与菜单、窗口蒙版、内置对话框（消息 / 文本输入）已有（蒙版只支持纯色半透明；
   模糊 / 渐变 / 输入拦截不做）；应用菜单、拖拽缩放与 Aero Snap 还没封装。
3. **文本编辑的边界**：单行 / 多行编辑已可输入（含 IME / 选区 / 剪贴板 / 内部滚动条），
   但显式 `focus_text` API、`Tab` 焦点切换还没接进 `View`。
4. **输入事件细节**：目前是“输入 -> 失效 -> 下一帧 update + view”，还没有事件队列预算、
   指针捕获（拖拽滚动条要用）。
5. **发布**：`apps/cloud-ui-demo` 已有独立安装包（`apps/cloud-ui-demo/installer/`，不混入输入法安装包）；
   真正产品化时再按模板换品牌、图标、数据清单与签名流程。

## 阶段

- 阶段 1（本次）：普通窗口宿主 + demo，证明 `cloud-ui` 能脱离 Server 跑。
- 阶段 2（本次）：拆出 `cloud-ui-types`；`cloud-ui` 默认不再依赖 `cloudime-platform`，
  IME 专用模块收到 `ime` 特性，`script` 连带打开 `ime`。
- 阶段 3（本次）：无 Lua 的 `View` / label / button / 行列 / 面板 / 区域点击；无边框窗口（阴影 + 圆角）
  与 `top_most` 属性。
- 阶段 4（本次）：`view::Theme`、列表盒、单行文本编辑（RichEdit 宿主从 `script_window` 抽成
  `text_edit` 模块，独立应用与脚本窗口共用）；补了布局核心“带 padding 容器给子节点减内边距”。
- 阶段 5（本次）：`scrollable_page`（可滚动页面，控件容器：`SelfDrawingPanel` 裁剪 + 区域裁剪 + 滚动条）、多行 `text_box`
  （`ensure_layout` + 内部滚动条回写）；渲染器的编辑框 placement 会合并裁剪面板的 clip。
- 阶段 6（本次）：自绘标题栏（`View::title_bar` + 四个 SVG 图标：减号 / 最大化 / 还原窗口 / 打叉）、`caption_height`
  拖动区、最小化 / 最大化 / 还原 / 关闭窗口命令；顺手修了 `UpdateLayeredWindow` 位置漂移。
- 阶段 7（本次）：多窗口——线程本地 `WINDOWS` 表、`Context::open_window` / `WindowId`、
  最后一个窗口关闭才退出消息循环；修了 `text_edit` 宿主表强引用导致的 TLS 退出崩溃。
- 阶段 8（本次）：独立应用打包——示例 manifest / 图标、Inno Setup 按用户安装与卸载、
  `build.ps1` 一键 release + stage + 出 setup；不混入输入法安装包。
- 阶段 9（本次）：通知区域图标——`WindowOptions::tray` / `TrayOptions` / `TrayMenuItem`，
  左键 / 双击 / 右键 / 菜单项经 `AppEvent::Tray` 回应用，`Context::show` / `hide`，
  隐藏 / 最小化时的 `pump` 与离屏菜单 owner，`TaskbarCreated` 重新注册。
- 阶段 10（本次）：窗口蒙版——`WindowMask` / `WindowOptions::mask` / `Context::set_mask`，
  独立顶层分层窗口覆盖客户区，点击穿透，跟随移动 / 缩放 / DPI，隐藏与最小化一起收起。

## 边界

- 只做 Windows；不引入 macOS / Linux 后端。
- 现有 IME 悬浮窗路径不变：Server 继续开 `script`，继续走 `IndependentWindowTemplate` /
  `ScriptWindows`。
- `cloud-ui` 不反向依赖 `apps/windows/server`。
