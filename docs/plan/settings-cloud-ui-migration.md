# 设置程序迁到 cloud-ui：逐页缺口与迁移计划

状态：计划（2026-11-29），未开始实现。
前提决策（2026-11-29 已定）：

- 设置程序宿主迁到 `cloud-ui` 的 `run_native`（普通 Win32 窗口 + `View` / `Document`），不再用 windows-reactor / WinUI 3；
- 文件打开 / 另存直接调 `IFileOpenDialog` / `IFileSaveDialog`，不再依赖 `rfd`；
- 消息框、文本输入、列表选择用 `cloud-ui::dialog` 的 `MessageDialog` / `TextInputDialog` / `TextListDialog`；
- 字体 / 颜色用 comdlg32（`ChooseFontW` / `ChooseColorW`），打印不做。

Cloud UI 是主仓库：第 5 节的库改动先提交到 `D:\Programming\RUST\CloudUI`，验证后再同步回本仓库；本计划里的文件路径默认指本仓库。

## 0. 术语

计划里反复出现几个名字相同、含义不同的类型，先约定清楚：

| 写法 | 实际是什么 | 位置 |
|---|---|---|
| `cloud_ui::View` | **控件树构建器**：`View::new(width, height)` 后调 `column` / `row` / `label` / `button` / `switch` / `drop_down_button` 等方法往里加节点，最后 `build(measure)` 生成一帧 `Document`。它是**一次性**的，不是应用状态，也不是某个单独控件 | `crates/cloud-ui/src/view/mod.rs` |
| `Application::view` | 应用每帧的回调：`fn view(&mut self, ctx: &Context) -> Document`。与上面的构建器同名但不是一回事 | `crates/cloud-ui/src/app/mod.rs` |
| `View::xxx`（计划里的写法） | 给 `cloud_ui::View` **新增一个方法**（并在 `view/mod.rs` 的 `Widget` 枚举里加对应变体），例如 `View::paragraph` / `View::table` / `View::image` | 同上 |
| `Widget` | `View` 内部记录控件的枚举；`build` 把它翻译成 `Document` | `crates/cloud-ui/src/view/mod.rs` |
| `Document` | 一帧要画的内容：`Element` 列表 + 命中区域 + 文本编辑 / 列表的挂载点；交给 `Painter` 出位图 | `crates/cloudime-render/src/document.rs` |
| `Element` | 渲染器的最小绘制单元：矩形、文字、SVG、图片、滚动条等 | 同上 |
| `Context` | cloud-ui 应用在 `update` / `view` 里拿到的每帧上下文：尺寸、DPI、`hwnd`、事件、`measure_text`、`request_redraw` 等 | `crates/cloud-ui/src/app/mod.rs` |
| `windows_reactor::View` | **现在**设置程序（WinUI 3）用的元素类型；`pages/input.rs` 里的 `fn view(...) -> View` 返回的是它，迁移后会被删掉 / 改写 | `apps/windows/settings/src/panel/pages/*` |
| `ViewContext<Settings>` | 现在 windows-reactor 的回调上下文；迁移后换成 cloud-ui 的 `Context` + `AppEvent` | `apps/windows/settings/src/panel/*` |

因此计划里的「`View` 能力缺口」统一指 **cloud-ui 的控件构建器缺哪些方法 / 布局能力**，例如：

- 「`View` 没有给任意节点设置宽度的 API」= 现在宽高写死在控件样式里，`cloud-ui-core` 的 `Node.width` / `grow` 没暴露出来；
- 「`View` 没有图片控件」= `cloudime-render` 有 `Element::StaticImage`，但构建器没有 `image()` 方法；
- 「`View` 每次重建」= `Application::view` 每帧重新搭一棵树，与现在 `page_content` 的做法一致。

## 1. 目标与边界

目标：

- 设置程序的窗口、导航、页面、表单全部由 `cloud-ui` 自绘，风格与候选窗 / 悬浮工具栏同源；
- 配置读写、热加载、Server 重启、单实例、窗口位置记忆等行为不变；
- 迁移完成后删掉 `windows-reactor`、`rfd` 与 WinUI 相关依赖。

不做：

- 不新增设置项，不调整现有设置的语义；
- 不做打印（`PrintDlgExW` 不引入）；
- 不改 IME 的候选窗 / 状态条（它们的 `cloud-ui` 用法不动）。

## 2. 现有设置程序盘点

### 2.1 壳与窗口

- `apps/windows/settings/src/panel/component.rs`：`Settings` 根组件，`NavigationView`（220 点宽、图标 + 文字、8 个分节）+ 右侧 `page_content`；页面用 tag 字符串切换（`"input"`、`"candidates"`…）。
- `panel/window.rs`：窗口尺寸 / 位置持久化（`%LOCALAPPDATA%\CloudIME\settings-window.toml`）、首帧前用 `WH_CBT` 钩子摆好位置、位置不在屏幕上时居中、`sane()` 校验。
- `single_instance.rs`：按窗口标题找已有实例并激活。
- `main.rs`：启动失败时用 `rfd::MessageDialog` 弹错误（此时还没有窗口）。
- `panel/controls.rs::page`：每页 = `ScrollViewer` + 24 点边距 + 24 号标题 + 内容。
- `panel/pages/*`：8 个分节页，共 9 个文件（主题页拆了预览）。

### 2.2 共享零件

`panel/controls.rs`：

- `labeled` / `labeled_top` / `field` / `field_top`：左侧定宽标签（140 点）+ 右侧控件 + 下面灰字说明；
- `note` / `error_note` / `feedback`：灰字说明、红字错误、页底提示；
- `grid_row` / `header_row` / `table` / `text_cell` / `separator`：`Grid` 列宽的表格（单元格带换行 / 省略、表头卡片底色、行分隔线）；
- `radio_row`：横排单选（`RadioButton` 组）；
- `slider_field` / `slider_field_showing`：`Slider`（260 点、步长 1）+ 右侧数值文本；
- `scroll_list`：`ListView`（无选中、最多 5 行、内部滚动）装勾选项 / 名单行；
- `bank_row`：词库行的「名称 + 移除」；
- `entry_title`：词库行摘要文本。

### 2.3 分节页清单

| tag | 文件 | 主要内容 |
|---|---|---|
| `input` | `pages/input.rs`（约 800 行） | 输入方案下拉；全键 / 双键 / 形码三套方案专属面板（动态插入）；14 个开关；3 组横排单选；12 个下拉；模糊音 / 符号映射 / 成对补全 / 双键映射等 4 个勾选列表；刷新 / 应用 / 打开目录等按钮；大量换行说明 |
| `candidates` | `pages/candidates.rs` | 本地模型下拉 + 缺模型红字；排布单选；条件开关（反向排列、紧凑窗口）；3 个滑轨 + 数值；4 个字体按钮 + 2 个补充字体按钮；2 个下拉（序号样式、鼠标选词）；2 个 `NumberBox`；3 个开关；程序名单（输入框 + 添加 + 每行删除、最多 5 行滚动）；拼音显示位置下拉 |
| `dictionaries` | `pages/dictionaries.rs` | 说明文字；生僻项开关；词库列表（名称 + 条数 + 许可证 + 移除）；导入词库按钮（多选 `.db`）；状态行 |
| `phrase` | `pages/phrase.rs` | 5 列表格（内容 / 候选 / 码 / 位置 / 操作）；启用自带短语开关；多行 `TextBox`；2 个单行 `TextBox`（含 placeholder）；`NumberBox`；添加 / 保存 / 取消按钮；状态行 |
| `translate` | `pages/translate.rs` | 翻译开关；词典下拉；学会次数滑轨；重置按钮；长说明 |
| `theme` | `pages/theme/mod.rs` + `preview.rs` | 页顶三块真渲染预览（`cloudime-render` 出 PNG）；新建主题（名字框 + 保存）；选择主题下拉 + 刷新 / 应用 / 导入 / 导出按钮；21 个颜色槽位按钮（显示 hex）；自绘 `ColorDialog`（WinUI `ContentDialog` + `ColorPicker`） |
| `scripts` | `pages/scripts.rs` | 红色免责声明；3 列表格（脚本 / 介绍 / 开关 + 删除 + 编辑）；在线脚本区域（获取 / 打开目录 / 重启服务、加载 / 失败 / 空 / 3 列表格 + 获取按钮）；全局热键开关；状态行；后台拉取与安装 |
| `debugging` | `pages/debugging.rs` | 4 列统计表 + 合计行；7 个开关；线程数滑轨；数据目录 / 日志目录 / 打包日志 / 清空日志 4 个按钮；GitHub / 帮助手册 / 致谢 3 个按钮；详细日志 / 学习 / 输入日志开关 |

## 3. cloud-ui 现有能力

| 能力 | 位置 | 说明 |
|---|---|---|
| 应用壳 | `cloud-ui/src/app` | `run_native`、`WindowOptions`（尺寸 / 最小尺寸 / 系统或无边框 / top_most / movable / 阴影 / 圆角 / 标题栏 / 托盘 / 蒙版）、`Context`（`hwnd`、`size`、`dpi`、`measure_text`、`request_redraw`、`region_screen_rect`、`focus_text`、`open_window`、最小化 / 最大化 / 显示 / 隐藏）、`WindowId` |
| 事件 | 同上 | `Resized` / `Moved` / 鼠标 / 滚轮 / `Key` / `Text` / `RegionClicked` / `RegionDoubleClicked` / 单选 / 复选 / 开关 / 滑轨 / 下拉按钮 / `TextChanged` / `TextFocusChanged` / `TextKey` / `Tray` / `Focused` |
| 容器 | `view/mod.rs` | `column` / `row`（单行 flex，**不换行、不压缩**）/ `panel`（背景 + 圆角 + 内边距）/ `scrollable_page`（**固定高度**）/ `spacer` / `background` |
| 控件 | 同上 | `label`（单行 runs）/ `button` / `radio_button`（分组、`radio_group_set_value`）/ `check_box`（`enabled`）/ `switch`（`enabled`、动画）/ `numeric_slide_rail`（整数、最小 / 最大 / 禁用）/ `drop_down_button`（只有按钮本体：文本 + 箭头，**没有选项列表**） |
| 列表 | `view/list_box.rs` | 单列列表盒：每行 `title` + `detail` + 点击动作名；选中 / 悬停；行虚拟化；**行内不能放按钮 / 开关** |
| 文本列表 | `view/text_list.rs` + `text_list.rs` | 单列纯文本列表：过滤、排序、选中、滚动；行内无控件 |
| 文本编辑 | `view/text_edit.rs` | 单行 `text_edit`、多行 `text_box`（RichEdit 宿主、内部滚动条、自动换行开关）；无 placeholder |
| 对话框 | `dialog/` | `MessageDialog`（标题 + 文本 + 图标 + 1–4 按钮，返回下标）、`TextInputDialog`、`TextListDialog`；要求调用点在 `Application::update` / 事件回调里（`current` 上下文） |
| 标题栏 | `view/title_bar.rs` | 自绘标题栏、图标按钮、弹性空隙 |
| 渲染 / 主题 | `painter` + `view/theme.rs` | `RenderSettings`、`measure_text`、`render_document`；`Theme` 有 background / surface / surface_alt / border / text / muted / accent / accent_text / 圆角 / 字号 / 按钮高度 / 列表行高 |
| 图片 | `cloudime-render` | 有 `Element::StaticImage`（`Arc<Pixmap>`），但 `View` 没有图片控件 |

## 4. 逐页缺口

> 记号：✅ 现有直接可用；🟡 需要组合 / 小改；🔴 需要新增 cloud-ui 能力。
> 长说明统一用 `View::text_block` + `auto_text_wrapping`（本轮已加），不再逐页重复。

### 4.1 输入（input）

- ✅ 开关、横排单选、勾选、按钮、页面纵向滚动。
- 🟡 输入方案下拉：`drop_down_button` 只有按钮本体，选项列表要按 demo 的「应用级下拉列表」自己拼（独立窗口 + `list_box`）。
- 🟡 方案专属面板动态插入：`View` 每次重建，按当前方案只添加对应面板即可（现有页也是这个做法）；但面板卡片（`scheme_card`：边框 + 圆角 + 内边距）要自己用 `panel` 拼，`PanelStyle` 没有边框。
- 🟡 勾选列表（模糊音 / 符号映射 / 成对补全 / 双键表）：`check_box` 行 + 固定高度滚动容器；`scroll_list` 的「列表内滚动、页面滚动不受影响」需要在 cloud-ui 里补一个固定高度的可滚动控件容器（`scrollable_page` 是页面级、宽度 100%）。
- 🔴 左侧 140 点标签列 + 右侧控件：`View` 没有给任意节点设置宽度的 API（只有控件样式里的固定宽），要补 `View` 的尺寸 / 伸缩 API。
- ✅ 长说明文字：`text_block` + `auto_text_wrapping`，`max_lines` / `ellipsis` 控制行数与省略号。

### 4.2 候选（candidates）

- ✅ 开关、单选、滑轨（`numeric_slide_rail` 整数、可禁用；右侧数值用 `label` 拼）。
- 🟡 下拉（本地模型 / 序号样式 / 鼠标选词 / 拼音位置）。
- 🔴 字体按钮（4 + 2）：按钮本身可用，点开要 `ChooseFontW`（comdlg32 封装，owner 用 `Context::hwnd`）；按钮上显示「字族 + 字号」的长文本需要省略。
- 🟡 数字输入：`TextEditStyle.numeric_mode` 已有输入限制；候选框最小宽度 / 展开后最大宽度
  按页接 `text_edit` + 提交 clamp。
- 🔴 程序名单：输入框 + 添加 + 每行「名称 / 删除」+ 最多 5 行滚动；`list_box` 行内放不了按钮，需要表格 / 行内控件能力。
- ✅ 条件禁用：`switch` / `drop_down_button` 都有 `enabled`；`ComboBox` 禁用时也不产生命中区域。
- 🟡 缺模型红字说明：`label` + 红颜色（`Theme` 目前没有 danger 色，可先用固定色）。

### 4.3 词库（dictionaries）

- ✅ 开关、说明文字、状态行。
- 🟡 词库列表行（名称 + 条数 + 许可证 + 移除按钮）：同 4.2 的「行内控件」。
- 🔴 导入词库（多选 `.db`）：`IFileOpenDialog` 封装（多选、过滤器、owner）。

这一页依赖最少，建议作为第一个迁移试点。

### 4.4 短语（phrase）

- ✅ 多行 / 单行编辑框（RichEdit 宿主）、按钮、状态行。
- ✅ 5 列表格：`View::table` + `TableRow::cell`（内容 / 候选 / 码 / 位置 / 操作），
  单元格可放按钮、文本块（自动换行 / 省略）。
- 🟡 候选位置：`numeric_mode` 已有输入限制；1–9 的 clamp 在页面层接 NumberBox 封装。
- 🟡 placeholder：`text_edit` 无 placeholder，空态提示要另加 `label` 或补样式字段。
- 🟡 表单「编辑中」状态切换按钮（保存 / 取消）：按钮按状态重建即可。

### 4.5 翻译（translate）

- ✅ 开关、滑轨、按钮、长说明（换行缺口同上）。
- 🟡 词典下拉。

### 4.6 主题（theme）

- 🟡 新建 / 保存、下拉选择、4 个操作按钮：按钮 + 输入框 + 下拉可拼。
- 🔴 页顶预览：用 `cloudime-render` 的 `Renderer` 出 PNG / `Pixmap`，但 `View` 没有图片控件；需要 `View::image`（映射到 `Element::StaticImage`）。
- 🔴 21 个颜色按钮：需要「色块 + hex」按钮样式（或 `panel` + `label` + 点击区域），并接 `ChooseColorW`；`COLORREF` 没有 alpha，主题是 `#AARRGGBB`，alpha 策略待定（见 §8 第 3 条），可先固定 255。
- 🟡 窄窗口时 4~5 个按钮一行会溢出：`row` 不换行，需要按钮行换行或分组布局。

### 4.7 脚本（scripts）

- ✅ 开关、按钮、状态行。
- 🔴 3 列表格 + 每行「开关 + 删除 + 编辑」：表格 + 行内控件。
- 🔴 在线脚本：后台线程拉取 `index.json` / 安装，要把结果送回 UI 线程；`cloud-ui` 的 `Context` 没有跨线程投递（现有 settings 用 windows-reactor 的 `spawn_background`）。
- 🟡 红色加粗免责声明：`label` 有颜色 / 字号，没有字重；先用颜色 + 字号强调。
- 🟡 窄窗口按钮行溢出（同 4.6）。

### 4.8 调试（debugging）

- ✅ 开关、滑轨、按钮。
- 🔴 4 列统计表 + 合计行（同表格缺口）。
- 🟡 两组按钮行 + 长说明（换行 / 溢出同上）。
- 🟡 数据目录 / 日志目录 / 打包日志 / 清空日志 / GitHub / 帮助手册 / 致谢：外部打开与日志打包逻辑可直接复用 `controls.rs`。

### 4.9 壳

- 🔴 左侧导航：`NavigationView` 的图标 + 文字 + 选中态 + 悬停；cloud-ui 没有导航控件，需要「导航项」控件（或表格 + 选中样式）。
- 🟡 图标来源：现有用 WinUI `Symbol`（Segoe Fluent Icons 字形）；cloud-ui 的字体槽没有这个字体，建议改用 SVG（`FlatSvgButton` / `StaticImage`）或单独给图标字体一个槽。
- 🟡 页面滚动：`scrollable_page` 要固定高度，窗口大小变化时重建（`AppEvent::Resized`）。
- 🔴 窗口位置 / 尺寸持久化：`WindowOptions` 没有初始位置；需要在 `run_native` 建窗前摆位（cloud-ui 加 `position` 选项），或接受首帧闪一下。
- 🟡 单实例：按窗口标题 `FindWindowW` + 激活，可直接移植。
- 🟡 启动失败提示：此时没有窗口，`MessageDialog` 用不了，保留 `MessageBoxW`（user32）即可。
- 🔴 键盘 / 焦点：cloud-ui 只有文本框能获得焦点，没有 Tab 顺序、焦点框、空格 / 回车激活；设置程序的可访问性会明显退化，需要补基础焦点模型。
- 🟡 主题：`Theme` 有 `surface` / `surface_alt` / `border`，但没有 `danger` / `warning` 这类语义色；卡片底色、分隔线、错误红要在迁移时约定映射到哪个字段（或补 token）。
- 🟡 清单：设置 exe 仍要嵌 PerMonitorV2 + comctl32 v6（系统字体 / 颜色对话框的主题外观）；现在的 `build.rs` 是给 windows-reactor 的清单打补丁，迁壳后要改成直接 `embed-manifest`。

## 5. 需要先补的 cloud-ui 能力（在 CloudUI 仓库做）

按优先级；每项都要带单测，并在 `apps/cloud-ui-demo` 里能单独看到效果。

### P0：没有它页面根本搭不出来

> 状态：P0 1–5 的代码能力、单测与 demo 入口均已到位；CloudUI 的 demo 顶部「P0 控件」按钮
> 会打开独立测试窗口，覆盖尺寸 API、text_block、表格、ComboBox、numeric_mode、CalendarBox
> 与自绘面板。

1. **`View` 尺寸 / 伸缩 API**
   `View::set_width(id, f32)` / `set_height` / `set_grow` / `set_align_self`，或 `NodeId` 上的链式方法。
   已完成：`set_width` / `set_width_percent` / `set_height` / `set_height_percent` / `set_min_width` /
   `set_max_width` / `set_min_height` / `set_max_height` / `set_grow` / `set_shrink` / `set_align_self`
   全部返回 `&mut View`；140 点标签列、表格列、导航栏宽度都可以直接搭。

2. **`View::text_block` 与 `auto_text_wrapping`**
   `TextBlockStyle { size, slot, color, line_spacing, auto_text_wrapping, max_lines, ellipsis }` +
   `View::text_block(text, style)`；自动换行按控件宽度折行（中文逐字、ASCII 按词，显式 `\n` 优先），
   宽度来自 `set_width` / `set_width_percent` / 父容器；`max_lines > 0` 只保留前几行，`ellipsis`
   在截断时补「…」。测量与绘制共用渲染器的 `wrap_text_limited`。
   现状：已完成（`View::text_block` + 渲染器 `TextBlock.width/auto_text_wrapping/max_lines/ellipsis`）。

3. **表格**
   已完成：`View::table(TableStyle, |table| …)`，支持表头（可选底色）、数据行、整行内容、
   分隔线；单元格用 `TableRow::cell` / `label` / `text_block` / `blank`，可跨列（`cell_span`）。
   列宽沿用 `GridTrack`，表格内部列间距为 0、横向间隔由 `cell_padding` 提供，表头底色能连成一条；
   列请用 `Fixed` / `Percent` / `Fraction`（单元格撑满列宽，`Auto` 会按整表宽度计量）。
   仍需按页接：各设置页的行内容与空状态。

4. **下拉选择（combo）**
   已完成：`view::ComboBox` = `drop_down_button` + 辅助列表窗口（内置 `text_list`）。
   状态持有 `items` / `selected` / `expanded` / 已提交文字 / 过滤串；每帧 `sync(ctx)` +
   `handle(ctx, event)`，`take_changed()` 返回新下标、`take_text_changed()` 返回提交的新文字；
   `close()` 收起列表；
   支持 `set_enabled`（禁用时不产生命中区域）、`lock_items`（缺省 true，展开期间锁住列表快照；
   关掉后改 `items` 立刻刷新）、`button.editable = true` 输入过滤与自由文本提交（Enter / 失焦提交，
   Esc 取消）；列表窗口 `no_activate`，展开时不抢焦点；列表高度随可见项数变化、主窗口 `Resized`
   重新定位；鼠标在列表内滚轮时主窗口把滚轮转给列表（一格 3 行）。
   仍需按页接：外部改 `items` / `selected` 与 `take_changed` 写配置。

   同类复合控件 **日期选择（calendar）** 也已完成：`view::CalendarBox` = `drop_down_button`
   （强制 `editable = false`）+ `no_activate` 辅助窗口，窗口内容是一块 `View::self_drawing_panel` 自绘面板
   （月份标题、上一月 / 下一月、星期行、固定 6 行日期）。`selected` / `expanded` / `enabled` /
   `placeholder`；每帧 `sync()` + `handle(ctx, event)`，`take_changed()` 返回一次新日期；
   `CalendarStyle` 提供格子边长、内边距、行高、字号、每周第一天与星期标签，颜色取自 `Theme`。
   点相邻月份日期 / Esc / 点回主窗口 / 失焦都会收起；禁用时不产生命中区域。
   滚轮在日历窗口上切上一月 / 下一月；鼠标移到 `<` / `>` 上显示与选中日期圆形同尺寸的高亮圆。
   多个下拉式辅助窗口同一时间只保留一个，打开前先 `close()` 其他窗口；`Focused(false)` 先看
   `GetForegroundWindow()`，前台仍是 owner 或辅助窗口时不收起。

5. **数字输入**
   已完成宿主层能力：`TextEditStyle.numeric_mode`（只对单行 `text_edit`）只接受数字、最左侧 `-`
   与最多一个且左侧有数字的 `.`；不建 TSF / 输入法；键入在宿主 `wndproc` 里于 `TxSendMessage`
   前过滤；粘贴 / 程序赋值先 `trim()` 再整段校验，非法时保持原文本；删除产生的 `.2` / `-.2`
   等中间态允许，提交时由 `NumberBox` 修正。windowless RichEdit 收不到 `EN_MSGFILTER`，
   过滤点只能是宿主窗口过程。P0 采用这条路线，不单独做 `View::number_box`；min / max / step
   与提交 clamp 由设置页的 NumberBox 封装在 `TextChanged` / `TextKey` 上完成。
   占位提示仍未做，当前 3 个字段都自带值，不阻塞接线。

### P1：影响观感与体验

6. **`View::image`**：`Element::StaticImage` 已有，暴露成 `View` 控件（`Arc<Pixmap>` 或 PNG 字节），主题预览需要。
7. **后台任务 → UI 线程投递**：`Context::spawn_background` 或一个 `Dispatcher`（post 闭包 / 事件），在线脚本拉取与安装需要。
8. **焦点与键盘**：Tab 顺序、焦点框、Space / Enter 激活、方向键切换单选 / 滑轨；至少覆盖开关、单选、复选、按钮、下拉。
9. **导航项**：`View::nav_item(icon, label, selected, hover)`，或给表格加「选中行」样式后在设置里自建。
10. **固定高度滚动容器**：装勾选列表 / 程序名单，页面滚动与列表内滚动不打架。
11. **主题 token**：`card` / `divider` / `danger`（错误红）/ `warning`，以及禁用态颜色。
12. **字重**：`LabelStyle` 加 `weight` 或新增粗体字体槽（表头、免责声明）。

### P2：壳与收尾

13. `WindowOptions::position`（首帧位置，配合单实例与位置记忆）。
14. `ButtonStyle::enabled` 与下拉按钮禁用态。
15. `View` 的按钮行换行布局（`row` 的 `wrap` / 均匀分布）。

## 6. 迁移阶段

每个阶段都遵守：**先在 CloudUI 做原型 → 本仓库集成 → 跑两边检查**。

### 阶段 0：CloudUI 原型（1~2 天）

- 在 `apps/cloud-ui-demo` 里加一个「设置」示例页：窗口 + 左侧导航 + 页面滚动 + 标题 + 一组表单（标签列、段落、表格、下拉、数字框）。
- P0 1–5 的能力、单测与 demo 入口已到位；CloudUI demo 里点「P0 控件」逐项操作。
- 退出标准：demo 里能完整操作一遍、截图与现有设置页对照不别扭；`cargo fmt/clippy/test` 通过。

### 阶段 1：壳与表单零件（本仓库）

- 设置程序换 `run_native`：窗口标题、最小尺寸、系统边框、图标、位置 / 尺寸记忆、单实例。
- 移植 `controls`：`field` / `note` / `feedback` / `radio_row` / `slider_field` / `table` / `scroll_list`。
- 接三套系统能力：`IFileDialog` 封装、`ChooseFontW`、`ChooseColorW`（owner = `Context::hwnd`，失败与取消分开返回）。
- 退出标准：空白设置窗口 + 导航 + 一个占位页可跑；系统对话框在本机可弹出。

### 阶段 2：按页迁移（依赖从少到多）

顺序与理由：

1. **词库**：开关 + 列表 + 文件多选，验证 `IFileDialog` 与行内按钮。
2. **翻译**：下拉 + 滑轨 + 换行段落。
3. **调试**：表格 + 按钮组 + 后台日志打包。
4. **短语**：表格 + 多行编辑 + 数字框，验证表单状态。
5. **候选**：字体对话框 + 数字框 + 程序名单 + 禁用态。
6. **输入**：三套动态面板 + 大量勾选列表 + 下拉，验证最复杂的布局。
7. **主题**：预览图片 + 21 个颜色槽位 + `ChooseColorW`。
8. **脚本**：表格行内控件 + 后台任务 + 消息框确认。

每页的完成标准：

- 行为与现状一致（逐项对照 `docs/user/settings/preferences.md`）；
- 写回 `config.toml` 的键与值不变、注释保留（`toml_edit`）；
- 窄窗口（最小 540×580）不溢出；125% / 150% / 200% 缩放下文字与控件不错位；
- 键盘能完成主要操作（若 P1 焦点项已做）。

### 阶段 3：收尾

- 删 `windows-reactor`、`rfd`、`color_dialog`、`font_dialog` 的 WinUI 版本（逻辑搬进新封装）；
- `build.rs` 改成 `embed-manifest`，嵌 PerMonitorV2 + comctl32 v6；
- 删 `windows` feature 里不再需要的项（保留 `Win32_UI_Controls_Dialogs` / `Win32_Graphics_Gdi` / `Win32_System_Com` / `Win32_Storage_FileSystem` 等实际用到的）；
- 安装包只换 exe，注册表与 TSF 部分不动。

## 7. 验证矩阵

自动化：

- CloudUI：新控件单测（尺寸、换行、表格列宽、下拉选中、数字校验、焦点顺序）；demo 现有测试继续通过；
- 本仓库：`cargo test -p cloudime-windows-settings` 现有的配置往返测试保留；新增文件对话框过滤 / 取消 / 错误的纯逻辑测试（把 Win32 调用包在 trait 后面以便注入）。

手测（每页）：

- 修改每一项 → 关掉窗口重开 → 值与 `config.toml` 一致；
- 打开设置时 Server 正在跑：改项后热加载生效；
- 主题页：预览与真实候选窗 / 状态条 / 提示一致；导入 / 导出 / 新建 / 应用主题；
- 脚本页：在线获取（断网 / 空列表 / 有列表）、安装、删除确认、重启服务；
- 词库：导入多选、移除内置词库（拒绝）、坏文件提示；
- 字体 / 颜色对话框：owner 正确（不会跑到设置窗口后面）、取消不写配置；
- 最小窗口 + 高 DPI + 多显示器（窗口在副屏时对话框 owner 正确）；
- 单实例：重复启动激活已有窗口；
- 启动失败（故意缺运行库）仍能弹出提示。

## 8. 风险与开放问题

1. **键盘可访问性**：不补焦点模型，设置程序只能鼠标操作，属于明显退化；建议 P1 必须做。
2. **图标**：WinUI `Symbol` 字形换成 SVG 还是加图标字体槽，需要先看 `assets` 里现成图标是否够用。
3. **颜色 alpha**：`ChooseColorW` 没有 alpha；主题的 `#AARRGGBB` 是否有实际 alpha 需求（目前都是不透明？）要先确认。
4. **窄窗口按钮溢出**：`row` 不换行；按钮组需要 `wrap` 或按宽度分组。
5. **页面滚动 + 列表滚动**的滚轮路由：嵌套后要明确「指针在列表里滚列表、否则滚页面」。
6. **窗口首帧位置**：不加 `WindowOptions::position` 会看到窗口先居中再跳；位置记忆是现有行为，不能退化。
7. **主题预览性能**：每次改色重渲染三块位图，需要缓存与按需刷新（现在 WinUI 版本也是每次重建，先保持一致）。
8. **清单与系统对话框外观**：迁壳后如果忘了 comctl32 v6，字体 / 颜色对话框会退回老式外观。
9. **rfd 移除顺序**：启动失败提示先保留 `MessageBoxW`，不要为了删依赖把它也换掉。
10. **CloudUI 与 IME 的主题差异**：`view::Theme` 的两套颜色与 WinUI 的深浅主题不是一一对应，需要一张映射表并接受细微差异。

## 9. 提交拆分

CloudUI（先做）：

1. `feat(view): 暴露节点尺寸与伸缩`
2. `feat(view): text_block 自动换行`
3. `feat(view): 表格与单元格`
4. `feat(view): 下拉选择组件`
5. `feat(view): 数字输入`
6. `feat(view): 图片控件`
7. `feat(app): 后台任务投递`
8. `feat(view): 焦点与键盘导航`
9. `feat(theme): 卡片 / 分隔线 / 危险色`
10. `feat(demo): 设置页原型`

本仓库（每个阶段一个提交）：

1. `refactor(settings): 换 cloud-ui 应用壳`
2. `refactor(settings): 表单零件与系统对话框封装`
3. 按页提交：`refactor(settings): 迁移词库页` … `refactor(settings): 迁移脚本页`
4. `chore(settings): 移除 windows-reactor 与 rfd`

## 10. 参考

- `apps/windows/settings/src/panel/{component.rs,controls.rs,window.rs}`
- `apps/windows/settings/src/panel/pages/*`
- `crates/cloud-ui/src/view/{mod.rs,list_box.rs,text_list.rs,text_edit.rs,theme.rs}`
- `crates/cloud-ui/src/app/mod.rs`
- `crates/cloud-ui/src/dialog/*`
- `crates/cloud-ui-core/src/page.rs`（`Grid` / `GridTrack` / `node.grid_column`）
- `docs/design/cloud-ui-app.md`、`docs/design/view-controls.md`（CloudUI 仓库）
