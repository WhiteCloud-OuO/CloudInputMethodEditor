# 设置程序迁到 cloud-ui：逐页缺口与迁移计划

状态：已完成（2026-11-29 初稿；2026-12-07 按 CloudUI 现状复核；2026-12-09 原型补齐、壳与 8 页全部迁到 CloudUI；2026-12-13 随 0.2.0 发布）。本仓库 8 页已全部迁移完成，旧 WinUI 面板与 `windows-reactor` / `rfd` 依赖已删除，下文第 2 / 4 节保留迁移前盘点作为历史记录。

前提决策（2026-11-29 已定）：

- 设置程序宿主迁到 `cloud-ui` 的 `run_native`（普通 Win32 窗口 + `View` / `Document`），不再用 windows-reactor / WinUI 3；
- 文件打开 / 另存直接调 `IFileOpenDialog` / `IFileSaveDialog`，不再依赖 `rfd`；
- 消息框、文本输入、列表选择用 `cloud-ui::dialog` 的 `MessageDialog` / `TextInputDialog` / `TextListDialog`；
- 字体 / 颜色优先复用 CloudUI 的 `QuickColorBox` / `QuickFontBox` 复合控件（自绘辅助窗口、系统字体枚举、HSV + RGBA 选色）；comdlg32（`ChooseFontW` / `ChooseColorW`）只作备选；打印不做。
- 界面按 CloudUI `BasicRules.md` 的规则写成 JSON：窗口、页面、容器、控件、静态文字与 `{{...}}` 绑定放在 `app.json` + `pages/*.json`；Rust 只保留状态、事件处理、数据来源，以及暂时无法用 JSON 表达的动态内容。

视觉 / 交互决策（2026-12-09 已定）：

- **导航**：顶部横向 `button_slide_rail`，保留现有 8 个分节顺序；最小客户区 680×580，导航字号 12、高度 40，默认 960 宽正常。
- **图标**：导航文字前加 emoji（`⌨️输入`、`🔤候选`……），不做 8 个 SVG 分类图标，也不做图标+文字按钮；窗口 / 任务栏图标继续用 `cloudime.ico`。
- **主题**：固定浅色，不跟随系统深色，也不做 `Theme::dark`；系统强调色 / 高对比度映射后续单独评估。
- **标题栏**：用 CloudUI 自绘标题栏（拖动、双击最大化、边缘缩放、贴边吸附、任务栏图标都有）；暂不补 Win11 Snap Layouts 弹层与标题栏右键系统菜单。

CloudUI 是主仓库：第 5 节的库改动先提交到 `D:\Programming\RUST\CloudUI`，验证后再同步回本仓库。本计划里的文件路径默认指本仓库，CloudUI 仓库路径用 `CloudUI/…` 标注。

## 0. 复核摘要（2026-12-07）

计划制定后 CloudUI 发生了三类变化：

1. **界面主路径变成 JSON。** `cloud-ui` 增加 `AppLayout`：一个窗口对应 `app.json`，页面容器用 `scrollable_page.subpage` 绑定独立页面文件；`BasicRules.md` 已经把它列为强制规则。迁移不再是“每页写一份 Rust `View`”，而是“`app.json` + `pages/*.json` + 一个 `app.rs` 处理事件”。
2. **原计划 P0 全部完成，并多出一批计划里没有的控件。** 尺寸 API、`text_block`、表格、ComboBox、数字输入都已落地；另外新增 `hint_box`、`active_panel`、`button_slide_rail`、`self_drawing_panel`、`list_box` 行模板、`calendar_box`、`table` JSON 节点、`responsive` / `breakpoints` / `layout.wrap`、`build_with_measure`。2026-12 又补上数据驱动集合、通用 `visible` / `enabled`、`table` 单元格嵌套节点、`View::image` + JSON `image`，并把 `QuickColorBox` / `QuickFontBox` 抽进 `cloud-ui`、提供 `color_box` / `font_box` JSON 节点。
3. **迁移的阻塞点从“控件缺失”变成“JSON 表达能力不足”。** 控件层基本够用；集合数据绑定、通用 `visible` / `enabled`、表格单元格嵌套控件、`View::image` + JSON `image`、`color_box` / `font_box`、后台任务投递、焦点 / 键盘、语义色与文本样式都已补齐；P0 / P1 清零，只剩 P2 壳收尾。

说明（2026-12-07）：设置页后续会大改版，不再过多参考 WinUI 3 的设计元素；本文件的逐页对照只用于确认 CloudUI 能力是否够用，不作为最终视觉 / 布局规范。竖向导航 / `nav_item` 因此取消，壳继续用横向 `button_slide_rail`。

仍然缺的能力（按对迁移的阻塞程度）：

- **P0**：已清零；
- **P1**：已清零；
- **P2**：已清零。`PanelStyle` 边框、`WindowOptions::position` / 位置记忆 / 移动窗口已完成；`list_box` 行模板明确限制为静态节点，行内交互统一改用 `table`，不再补模板交互。
- **已取消**：竖向导航 / `nav_item`。当前壳继续用横向 `button_slide_rail`；后续设置页会大改版，不再按 WinUI 3 的 `NavigationView` 等设计元素逐项对标。

本仓库现状（2026-12-08 同步后；后续变化见括号）：

- `crates/cloud-ui` 已同步为 CloudUI 最新版本：含 `app_layout.rs`、`view/*` 新控件、`hint_box` / `active_panel` / `button_slide_rail`、`cloud-ui-text` 依赖。
- `crates/cloud-ui-render` / `crates/cloud-ui-text` 已引入；`crates/cloud-ui-core` / `cloud-ui-types` 已同步。
- 旧的 IME 专用栈曾在 2026-12-08 改名为 `crates/cloudime-ui`，后于 2026-12-14 随 Server / IDS / SSI / 脚本窗口迁移完成而删除；渲染器统一为 `crates/cloud-ui-render`，旧 `crates/cloudime-render` 已删除；文本编辑全部自绘（`cloud-ui-text` / `TextEditField`）。
- 设置程序已换壳并完成全部 8 页迁移（0.2.0 发布），不再是 WinUI 3。

## 0.1 术语

计划里反复出现几个名字相同、含义不同的类型，先约定清楚：

| 写法 | 实际是什么 | 位置 |
|---|---|---|
| `AppLayout` | JSON 布局加载器：读 `app.json` + 子页面，每帧 `update` / `build` 成一棵 `View` 树 | `CloudUI/crates/cloud-ui/src/app_layout.rs` |
| `cloud_ui::View` | **控件树构建器**：`View::new(width, height)` 后调 `column` / `row` / `label` / `button` 等方法往里加节点，最后 `build(measure)` 生成一帧 `Document`。它是**一次性**的，不是应用状态；页面主体现在由 `AppLayout` 生成，`View` 只用于 `custom`、测试和壳内部 | `CloudUI/crates/cloud-ui/src/view/mod.rs` |
| `Application::view` | 应用每帧的回调：`fn view(&mut self, ctx: &Context) -> Document`。通常只准备这一帧的 `data`，再调 `layout.build(...)` | `CloudUI/crates/cloud-ui/src/app/mod.rs` |
| `View::xxx`（计划里的写法） | 给 `cloud_ui::View` **新增一个方法**（并在 `view/mod.rs` 的 `Widget` 枚举里加对应变体），例如当时的 `View::image`（已落地） | 同上 |
| `Widget` | `View` 内部记录控件的枚举；`build` 把它翻译成 `Document` | 同上 |
| `Document` | 一帧要画的内容：`Element` 列表 + 命中区域 + 文本编辑 / 列表的挂载点；交给渲染器出位图 | `CloudUI/crates/cloud-ui-render/src/document.rs`（本仓库为 `crates/cloud-ui-render/src/document.rs`） |
| `Element` | 渲染器的最小绘制单元：矩形、文字、SVG、图片、滚动条等 | 同上 |
| `Context` | cloud-ui 应用在 `update` / `view` 里拿到的每帧上下文：尺寸、DPI、`hwnd`、事件、`measure_text`、`request_redraw` 等 | `CloudUI/crates/cloud-ui/src/app/mod.rs` |
| `windows_reactor::View` | **现在**设置程序（WinUI 3）用的元素类型；`pages/input.rs` 里的 `fn view(...) -> View` 返回的是它，迁移后会被删掉 / 改写 | `apps/windows/settings/src/panel/pages/*` |
| `ViewContext<Settings>` | 现在 windows-reactor 的回调上下文；迁移后换成 cloud-ui 的 `Context` + `AppEvent` | `apps/windows/settings/src/panel/*` |

因此计划里的「`View` 能力缺口」统一指 **cloud-ui 的 JSON 节点 / 控件构建器缺哪些能力**，例如：

- 「JSON 没有给任意节点设置显隐的字段」= 当时只有 `scrollable_page` 有 `visible`；2026-12 已补成通用 `visible`；
- 「JSON 没有图片节点」= 当时 `cloud-ui-render` 有 `Element::StaticImage`，但 `View` 没有 `image()`、`AppLayout` 也没有 `image` 节点；2026-12 已补齐；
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

界面组织：

- 一页一个 JSON，页面容器（`scrollable_page` / `list_box`）不写 `children`，内容放 `pages/*.json` 用 `subpage` 绑定；
- 与页面 JSON 同名的 `.rs` 文件只处理该页的数据和事件；
- 动态列表 / 动态表格行用集合绑定（`items` / `rows`），单元格内控件用 `cell` 嵌套节点，图片用 `image` 节点；只有这些仍表达不了时才用 `custom` 节点 + Rust 构建器兜底，并记入第 5 节的待补能力。

## 2. 迁移前设置程序盘点（历史记录）

> 以下描述 2026-11-29 迁移前的 WinUI 3 面板实现，相关目录 `panel/` 与依赖已删除；现行实现见 `apps/windows/settings/src/*.rs` 与 `pages/*.json`。

### 2.1 壳与窗口

- `apps/windows/settings/src/panel/component.rs`：`Settings` 根组件，`NavigationView`（220 点宽、图标 + 文字、8 个分节）+ 右侧 `page_content`；页面用 tag 字符串切换（`"input"`、`"candidates"`…）。这是**现有实现**，迁壳后导航保持横向 `button_slide_rail`，不做 `NavigationView` 对标。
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

CloudUI 另外已有两个可复用的复合控件（已进 `cloud-ui` 库）：

- `cloud-ui/src/view/quick_color_box.rs`：`QuickColorBox`，下拉式颜色按钮 + HSV 色盘 / RGB(A) 滑轨 / 颜色预览辅助窗口；按钮显示 `#RRGGBB` 或 `#AARRGGBB`，可切换 alpha；JSON 节点是 `color_box`。
- `cloud-ui/src/view/quick_font_box.rs`：`QuickFontBox`，下拉式字体按钮 + 系统字体枚举 / 字号 / 粗体 / 斜体等辅助窗口，带示例文字预览；JSON 节点是 `font_box`。

两者已经进 `cloud-ui` 库，辅助窗口的定位 / 关闭 / 转移与 `ComboBox` / `CalendarBox` 同一套模式；状态由 `AppLayout` 管理，见第 3、4、5 节。

### 2.3 分节页清单

| tag | 文件 | 主要内容 |
|---|---|---|
| `input` | `pages/input.rs`（约 800 行） | 输入方案下拉；全键 / 双键 / 形码三套方案专属面板（动态插入）；14 个开关；3 组横排单选；12 个下拉；模糊音 / 符号映射 / 成对补全 / 双键映射等 4 个勾选列表；刷新 / 应用 / 打开目录等按钮；大量换行说明 |
| `candidates` | `pages/candidates.rs` | 本地模型下拉 + 缺模型红字；排布单选；条件开关（反向排列、紧凑窗口）；3 个滑轨 + 数值；4 个字体按钮 + 2 个补充字体按钮；2 个下拉（序号样式、鼠标选词）；2 个 `NumberBox`；3 个开关；程序名单（输入框 + 添加 + 每行删除、最多 5 行滚动）；拼音显示位置下拉 |
| `dictionaries` | `pages/dictionaries.rs` | 说明文字；生僻项开关；词库列表（名称 + 条数 + 许可证 + 移除）；导入词库按钮（多选 `.db`）；状态行 |
| `phrase` | `pages/phrase.rs` | 5 列表格（内容 / 候选 / 码 / 位置 / 操作）；启用自带短语开关；多行 `TextBox`；2 个单行 `TextBox`（含 placeholder）；`NumberBox`；添加 / 保存 / 取消按钮；状态行 |
| `translate` | `pages/translate.rs` | 翻译开关；词典下拉；学会次数滑轨；重置按钮；长说明 |
| `theme` | `pages/theme/mod.rs` + `preview.rs` | 页顶三块真渲染预览（`cloud-ui-render` 出 PNG）；新建主题（名字框 + 保存）；选择主题下拉 + 刷新 / 应用 / 导入 / 导出按钮；21 个颜色槽位按钮（显示 hex）；自绘 `ColorDialog`（WinUI `ContentDialog` + `ColorPicker`） |
| `scripts` | `pages/scripts.rs` | 红色免责声明；3 列表格（脚本 / 介绍 / 开关 + 删除 + 编辑）；在线脚本区域（获取 / 打开目录 / 重启服务、加载 / 失败 / 空 / 3 列表格 + 获取按钮）；全局热键开关；状态行；后台拉取与安装 |
| `debugging` | `pages/debugging.rs` | 4 列统计表 + 合计行；7 个开关；线程数滑轨；数据目录 / 日志目录 / 打包日志 / 清空日志 4 个按钮；GitHub / 帮助手册 / 致谢 3 个按钮；详细日志 / 学习 / 输入日志开关 |

## 3. cloud-ui 现有能力（2026-12 复核）

### 3.1 已具备

| 能力 | 位置（CloudUI） | 说明 |
|---|---|---|
| 应用壳 | `crates/cloud-ui/src/app` | `run_native`、`WindowOptions`（尺寸 / 最小宽高 / 系统或无边框 / top_most / movable / 阴影 / 圆角 / 标题栏 / 托盘 / 蒙版 / opacity / caption 高度）、`Context`（`hwnd`、`size`、`dpi`、`measure_text`、`request_redraw`、`region_screen_rect`、`open_window`、最小化 / 最大化 / 显示 / 隐藏）、`WindowId` |
| 事件 | 同上 | `Resized` / `Moved` / 鼠标 / 滚轮 / `Key` / `Text` / `RegionClicked` / `RegionDoubleClicked` / 单选 / 复选 / 开关 / 滑轨 / 下拉按钮 / `TextChanged` / `TextFocusChanged` / `TextKey` / `Tray` / `Focused` |
| JSON 布局 | `crates/cloud-ui/src/app_layout.rs` | `AppLayout`：`app.json` + `pages/*.json`、`{{...}}` 数据绑定、严格字段校验、`LayoutEvent`、`build_with_measure`；页面容器用 `subpage` |
| 布局 | `crates/cloud-ui-core` + `view/mod.rs` | flex（`row` / `column` / `wrap`）、grid、`responsive` + `breakpoints` + `min_item_width`；`set_width` / `set_height` / `set_width_percent` / `set_height_percent` / `set_width_auto` / `set_height_auto` / `set_min_width` / `set_max_width` / `set_min_height` / `set_max_height` / `set_grow` / `set_shrink` / `set_align_self` / `set_grid_column` / `set_grid_row` / `set_column_span` / `set_row_span` / `set_position_absolute`；`node_rect` 取布局结果 |
| 容器 | `view/mod.rs` | `column` / `row` / `panel`（背景 + 圆角 + 内边距 + 可选边框）、`scrollable_page`（固定 / 百分比 / 绑定高度、`subpage`、嵌套滚动取最内层）、`spacer` / `flex_spacer`、`overlay_layer`、`clipped_container`、`hit_surface` |
| 基础控件 | 同上 | `label`（normal / muted / title）、`text_block`（自动换行、`max_lines`、`ellipsis`；Rust 侧支持 `family` / `weight` / `italic`）、`button`、`radio_button`（分组、`radio_group_set_value`）、`check_box`（`enabled`）、`switch`（`enabled`、动画）、`numeric_slide_rail`（整数、最小 / 最大 / 禁用）、`drop_down_button`（按钮本体） |
| 文本编辑 | `view/text_edit.rs` | 自绘单行 `text_edit` / 多行 `text_box`；`placeholder`、`integer_range`（数字输入）、`max_length`、`ligature`、`keep_selection_on_blur`、选区色、`opacity`、`line_spacing`、`font_family`；不再使用 HWND 宿主 |
| 复合控件 | `view/combo.rs` / `calendar.rs` / `list_box.rs` | `ComboBox`：按钮 + 辅助列表窗口、过滤、`lock_items`、`enabled`；`CalendarBox`：日历辅助窗口、月份模式；`ListBox`：单选 / 复选、悬停、可变行高、`subpage` 静态行模板、横竖滚动 |
| 字体 / 颜色复合控件 | `view/quick_color_box.rs` / `view/quick_font_box.rs` | `QuickColorBox`：HSV 色盘 + 颜色预览 + RGB(A) 滑轨 + alpha 开关，按钮显示大写 `#RRGGBB` / `#AARRGGBB`；`QuickFontBox`：DirectWrite 系统字体枚举 + 字号 / 字型 + 示例预览。已从 `apps` 抽进 `cloud-ui`，JSON 节点是 `color_box` / `font_box`，支持值绑定与 `LayoutEvent::ColorChanged` / `FontChanged` |
| 数据列表 | `view/text_list.rs` | 纯文本列表：过滤、排序、选中、滚动 |
| 表格 | `view/mod.rs` | `View::table` + `TableRow::cell`（Rust 侧单元格可放任意控件、跨列）；JSON `table` 节点支持表头、行、`span`、分隔线、表头底色、`full_width`，单元格可嵌套任意节点 |
| 提示 / 浮层 | `hint_box.rs` / `view/active_panel.rs` | `hint_box`：17 物理像素提示图标、悬停显示辅助窗口、220ms 淡入淡出、边缘夹取；`active_panel`：窗口内浮层子页面、拖动 / 缩放 / 停靠 / 收缩、快照 |
| 自绘 / 导航 | `view/self_drawing_panel.rs` / `button_slide_rail.rs` | `self_drawing_panel`：矩形 / 线 / 圆 / 文字 / 命中区域；`button_slide_rail`：横向分项按钮滑轨、选中态、阻尼动画、滚轮切换 |
| 对话框 | `dialog/` | `MessageDialog`（标题 + 文本 + 图标 + 1–4 按钮，返回下标）、`TextInputDialog`、`TextListDialog`；要求调用点在 `Application::update` / 事件回调里 |
| 标题栏 | `view/title_bar.rs` | 自绘标题栏、图标按钮、弹性空隙；三个窗口按钮独立悬停前景 / 背景色 |
| 渲染 / 主题 | `crates/cloud-ui-render` + `view/theme.rs` | `render_document`、`Pixmap`、`StaticImage`、SVG；`Theme::default()` 有 background / surface / surface_alt / border / text / muted / accent / accent_text / danger / warning / card / divider / 圆角 / 字号 / 按钮高度 / 列表行高。**`Theme::dark()` / `light()` 已删除，只保留 `default()`** |
| 图片元素 | `cloud-ui-render` + `cloud-ui` | `Element::StaticImage`（`Arc<Pixmap>`）；`View::image(Arc<Pixmap>)` 与 JSON `image` 节点（`src` 路径 / `{{path}}` / `set_image` 注册名） |
| 窗口位置 | `app/mod.rs` + `placement.rs` + `window_anchor.rs` | `WindowOptions::position` / `remember_position`；绝对移动、相对位移、按句柄 / 进程 ID / 进程名锚定其它窗口；`placement::load` / `save` / `restore` |
| 面板边框 | `view/mod.rs` + `app_layout.rs` | `PanelStyle` 的 `border_width` / `border_color`；JSON `panel` 节点支持 `background` / `radius` / `border_width` / `border_color` |

### 3.2 仍然缺的能力

无。

竖向导航 / `nav_item` 不再做：壳继续使用横向 `button_slide_rail`，后续设置页大改版也不再按 WinUI 3 的 `NavigationView` 设计对标。

`list_box` 行模板不再补控件交互：模板只允许静态节点，行内需要按钮 / 开关时统一改用 `table`。

## 4. 逐页缺口（迁移前盘点，历史记录）

> 以下逐页对照写于 2026-11-29 / 12-07，相关 WinUI 页面与控件已由 `apps/windows/settings/src/*.rs` + `pages/*.json` 取代；
> 后续逐页迁移与验收记录见 §6–§7。

> 记号：✅ 现有直接可用；🟡 需要组合 / 小改 / `custom` 兜底；🔴 需要新增 cloud-ui 能力。
> 长说明统一用 `text_block` + `auto_text_wrapping`（JSON `auto_wrap` 缺省 true），不再逐页重复。

### 4.1 输入（input）

- ✅ 开关、横排单选、勾选、按钮、页面纵向滚动。
- ✅ 输入方案下拉：`combo_box` 已内置按钮 + 选项列表（可编辑过滤、禁用、辅助窗口），不再需要应用自己拼 `list_box`。
- ✅ 方案专属面板：静态面板放 `panel`，用通用 `visible` 绑定按当前方案显隐；运行时新增面板仍走 `add_active_panel`。
- ✅ 面板卡片：`panel` 支持背景 / 圆角 / 内边距 / 边框（`border_width` / `border_color`），不需要 `self_drawing_panel` 或表格拼。
- ✅ 勾选列表（模糊音 / 符号映射 / 成对补全 / 双键表）：嵌套 `scrollable_page`（固定高度）+ `check_box` 行；滚轮按最内层滚动目标路由，页面滚动与列表滚动不打架。项目数固定时可直接写 JSON。
- ✅ 左侧 140 点标签列：JSON `width` / `set_width`。
- ✅ 长说明文字：`text_block` + `auto_wrap`，`max_lines` / `ellipsis` 控制行数与省略号。

### 4.2 候选（candidates）

- ✅ 开关、单选、滑轨（`numeric_slide_rail` 整数、可禁用；右侧数值用 `label` 拼）。
- ✅ 下拉（本地模型 / 序号样式 / 鼠标选词 / 拼音位置）：`combo_box`；固定项目直接写 JSON，动态项目用 `items: "{{path}}"` 绑定。
- ✅ 字体按钮（4 + 2）：JSON `font_box` 节点 + `QuickFontBox`（系统字体枚举、字号 / 字型、示例预览、`LayoutEvent::FontChanged`）。按钮上「字族 + 字号」的长文本支持 `{{...}}` 绑定，超长省略仍需自己截断。
- ✅ 数字输入：`text_edit` + `integer_range`，候选框最小宽度 / 展开后最大宽度按页接 `text_edit` + 提交 clamp。
- ✅ 程序名单：输入框 + 添加 + 每行「名称 / 删除」+ 最多 5 行滚动；行用 `table.rows` 绑定，操作列用单元格嵌套按钮。
- ✅ 条件禁用：`switch` / `check_box` / `radio_button` / `numeric_slide_rail` / `drop_down_button` / `combo_box` / `calendar_box` 的 `enabled` 已支持 `{{...}}`。
- ✅ 缺模型红字说明：JSON `label` / `text_block` 支持 `color: "danger"` / hex、`weight`、`size`。

### 4.3 词库（dictionaries）

- ✅ 开关、说明文字、状态行。
- ✅ 词库列表行（名称 + 条数 + 许可证 + 移除按钮）：动态行用 `table.rows` 绑定，移除按钮放单元格嵌套节点。
- 🟡 导入词库（多选 `.db`）：`IFileOpenDialog` 封装（多选、过滤器、owner），在应用侧。

这一页静态部分依赖最少，仍建议作为第一个迁移试点；动态列表用 `table.rows` 绑定 + 单元格按钮即可，不再需要 `custom` 行。

### 4.4 短语（phrase）

- ✅ 多行 / 单行编辑框、按钮、状态行。
- ✅ 5 列表格：内容 / 候选 / 码 / 位置四列直接写，操作列按钮用 `table` 单元格嵌套节点。
- ✅ 短语表格分页：每页最多 50 条，带上一页 / 下一页与总数提示；增删改后自动回到对应页。
- ✅ 候选位置：`text_edit` + `integer_range`，1–9 的 clamp 在页面层接 NumberBox 封装。
- ✅ placeholder：`text_edit` / `text_box` 均有 `placeholder`。
- ✅ 表单「编辑中」状态切换按钮（保存 / 取消）：按钮文案可绑定，节点显隐用通用 `visible`。

### 4.5 翻译（translate）

- ✅ 开关、滑轨、按钮、长说明。
- ✅ 词典下拉：`combo_box`，`items` 可直接绑定 data 里的词典数组。
- ✅ 已在 `CloudUI/apps/settings-demo/src/pages/translate.json` 完整迁移，含 hint box、重置确认对话框，可作页面样板。

### 4.6 主题（theme）

- 🟡 新建 / 保存、下拉选择、4 个操作按钮：按钮 + 输入框 + 下拉可拼。
- ✅ 页顶预览：JSON `image` 节点；预览位图可用 `AppLayout::set_image` 注册，或把生成的文件路径通过 `src: "{{path}}"` 绑定。
- ✅ 21 个颜色槽位：JSON `color_box` 节点 + `QuickColorBox`（HSV 色盘 + 预览 + RGB(A) 滑轨 + `LayoutEvent::ColorChanged`），颜色值可直接写回主题。
- ✅ 颜色槽使用 alpha：`color_box` 设置 `"use_opacity": true`，按 `#AARRGGBB` 读写，不再固定 255。
- ✅ 窄窗口时按钮行溢出：`layout.wrap` + `responsive` / `breakpoints` 已可用。

### 4.7 脚本（scripts）

- ✅ 开关、按钮、状态行、免责声明文字。
- ✅ 红色加粗免责声明：JSON `text_block` 支持 `color` / `weight` / `size` / `line_spacing`。
- ✅ 3 列表格 + 每行「开关 + 删除 + 编辑」：JSON 表格单元格支持嵌套节点，开关 / 按钮直接放单元格。
- 🟡 在线脚本：后台线程拉取 `index.json` / 安装，用 `Dispatcher` 把结果投递回 UI 线程（CloudUI 已提供）；设置页需要接事件与安装状态。
- ✅ 窄窗口按钮行溢出：同 4.6。

### 4.8 调试（debugging）

- ✅ 开关、滑轨、按钮。
- ✅ 4 列统计表 + 合计行：文本表格 + `span` 可直接写；行数来自运行时统计时用 `table.rows: "{{path}}"` 绑定。
- ✅ 两组按钮行 + 长说明。
- ✅ 数据目录 / 日志目录 / 打包日志 / 清空日志 / GitHub / 帮助手册 / 致谢：外部打开与日志打包逻辑可直接复用 `controls.rs`。

### 4.9 壳

- ✅ 导航：继续用横向 `button_slide_rail`，不做竖向导航 / `nav_item` / `NavigationView` 对标；后续设置页会大改版，壳结构到时再定。
- 🟡 图标来源（可选）：WinUI `Symbol`（Segoe Fluent Icons 字形）不可用；需要图标时用 SVG（`StaticImage` / `View::image`）或自绘，改版后不一定会用图标。
- ✅ 字体 / 颜色选择：`font_box` / `color_box` JSON 节点已可用，辅助窗口由 `AppLayout` 管理；不再需要 `ChooseFontW` / `ChooseColorW`。
- ✅ 文件选择：暂用系统 `IFileOpenDialog` / `IFileSaveDialog`（应用侧封装），不自绘；CloudUI 自绘文件对话框方案记录在 `CloudUI/docs/design/self-drawn-file-dialog.md`，暂不实现。
- ✅ 页面滚动：`scrollable_page` + 固定 / 绑定高度 + `subpage`；窗口大小变化时每帧按 `ctx.size()` 重算高度即可，不需要专门接 `Resized`。
- ✅ 窗口位置 / 尺寸持久化：`WindowOptions::position` / `remember_position` 与 `WindowId` / `Context` 的 `position` / `set_position` 已可用；尺寸持久化仍由应用侧按 `ctx.size()` 写配置。
- ✅ 单实例：按窗口标题 `FindWindowW` + 激活，可直接移植。
- ✅ 启动失败提示：此时没有窗口，保留 `MessageBoxW`（user32）即可。
- ✅ 键盘 / 焦点：cloud-ui 已有统一 Tab 顺序、Space / Enter 激活与方向键；**不绘制键盘焦点框**，焦点只用于事件路由。设置页需要把 `ControlActivated` / `ControlStep` 接到业务状态。
- ✅ 主题：`Theme` 已有 `danger` / `warning` / `card` / `divider` 语义色与 JSON 文本样式；卡片底色、分隔线、错误红可以直接用 token。
- ✅ 清单：CloudUI 在 `run_native` 里调 `SetProcessDpiAwarenessContext(PerMonitorV2)`，设置 exe 不再需要嵌 PerMonitorV2 + comctl32 v6 的自定义 manifest。

## 5. 需要先补的 cloud-ui 能力（在 CloudUI 仓库做）

每一项都要带单测，并在 `apps/cloud-ui-demo` / `apps/settings-demo` 里能单独看到效果。

### 5.1 已完成

P0：

1. **`View` 尺寸 / 伸缩 API**：`set_width` / `set_width_percent` / `set_width_auto` / `set_height` / `set_height_percent` / `set_height_auto` / `set_min_width` / `set_max_width` / `set_min_height` / `set_max_height` / `set_grow` / `set_shrink` / `set_align_self` / `set_grid_column` / `set_grid_row` / `set_column_span` / `set_row_span` / `set_position_absolute`，全部返回 `&mut View`。
2. **`View::text_block` 与自动换行**：`TextBlockStyle { size, slot, family, weight, italic, color, line_spacing, auto_text_wrapping, max_lines, ellipsis }`；测量与绘制共用 `wrap_text_limited`。
3. **表格**：`View::table` + `TableStyle` + `TableRow::cell` / `label` / `text_block` / `blank` / `cell_span`；JSON `table` 节点，单元格支持文字与嵌套节点；`TableStyle.cell_justify` / JSON `table.cell_align`（`start` / `center` / `end`）让单元格撑满整行高度、内容纵向居中（设置页程序名单的标签与右侧开关/按钮对齐）。
4. **下拉选择（combo）**：`ComboBox` + 辅助列表窗口；`sync` / `handle` / `take_changed` / `take_text_changed` / `close` / `set_enabled` / `lock_items`；JSON `combo_box` 节点。
5. **数字输入**：`TextEditStyle.numeric_mode` + JSON `text_edit.integer_range`；不单独做 `View::number_box`，min / max / step 与提交 clamp 由页面封装。

P1 / P2 中已完成的部分：

- **浅色主题**：`Theme::dark()` / `light()` 已删除，只保留 `Theme::default()`；全部调用点改为 `default()`，dialog 不再按窗口背景选主题，demo 里的深 / 浅切换按钮已移除。
- **固定高度滚动容器**：`scrollable_page` 任意高度 + `subpage`，嵌套滚动按最内层目标路由。
- **字重（Rust 侧）**：`TextBlockStyle.weight` / `family` / `italic`。
- **按钮行换行**：`layout.wrap`、`responsive`、`breakpoints`。
- **后台任务投递**：`Context::dispatcher()` / `post(value)` + `take_user_events()`；`Dispatcher` 可跨线程克隆，窗口销毁后自动丢弃。
- **焦点与键盘**：Tab / Shift+Tab 统一顺序、Space / Enter 激活、方向键切换单选 / 滑轨；隐藏 / 禁用控件跳过，`LayoutEvent::{ControlActivated, ControlStep, FocusChanged}` 交给应用；**不再绘制焦点框**，视觉由控件自身选中 / 悬停 / 光标表达。
- **语义色 + JSON 文本样式**：`Theme` 增加 `danger` / `warning` / `card` / `divider`；JSON `text` / `label` / `text_block` 支持 `color` 主题色 token / hex、`size`、`weight`、`italic`、`font_family`、`line_spacing`。

原 5.2 P0 已补齐（2026-12）：

- 集合数据绑定：`list_box.items` / `combo_box.items` / `table.header` / `table.rows` 可写 `{{path}}` 指向 data 数组，数组元素形状在校验阶段检查，构建时每帧重建（含列表行动作登记）；
- 通用 `visible` 绑定：所有流式节点（`active_panel` 除外）都支持 `visible` bool / `{{path}}`，隐藏时整棵子树不建、不占尺寸也不产生 flex / grid 间距；
- `enabled` 绑定：`radio_button` / `check_box` / `switch` / `numeric_slide_rail` / `drop_down_button` / `combo_box` / `calendar_box` 的 `enabled` 支持 `{{path}}`，禁用后转灰、不产生命中区域；
- `table` 单元格嵌套节点：`{ "cell": [ …nodes… ] }`、`{ "cell": { …node… } }` 或直接写节点对象；单元格里的控件名自动加 `table.rows[row][col]/` 前缀，静态行与 `rows` 绑定都支持；
- `View::image(Arc<Pixmap>)` + JSON `image` 节点：`src` 支持相对布局文件的路径与 `{{path}}` 文本绑定，`name` 引用 `AppLayout::set_image` 注册的运行时位图；按路径解码后缓存。

计划之外新增、已经可用的能力：

- `AppLayout` + `subpage` 页面组织、严格绑定校验、`LayoutEvent`、`build_with_measure`；
- `QuickColorBox` / `QuickFontBox` 复合控件：已从 `apps` 抽进 `cloud-ui`，提供 `color_box` / `font_box` JSON 节点、颜色 / 字体值绑定与 `LayoutEvent::ColorChanged` / `FontChanged`；
- `list_box.subpage` 静态行模板（每行数据 = 全局 data + `title` / `detail` / `action` / `index`，行高自动；只允许静态节点，动态控件在解析期报错；支持 `multiple` 复选）；
- `hint_box`、`active_panel`、`button_slide_rail`、`self_drawing_panel`、`calendar_box`；
- `text_edit` 的 `placeholder` / `max_length` / `ligature` / 选区色 / 透明度 / 行距；
- 标题栏悬停色、窗口 opacity、最小宽高、`caption_height`；
- `MessageDialog` / `TextInputDialog` / `TextListDialog`。

### 5.2 CloudUI 侧剩余清单（2026-12-07）

P0 / P1 / P2 已清零。

不再做：

1. **`list_box` 行模板内控件交互**：行模板改为只允许静态节点（解析期 `LayoutError`）；行内按钮 / 开关统一改用 `table`，或把行直接放进 `scrollable_page`。
2. **竖向导航 / `nav_item`**：壳继续使用横向 `button_slide_rail`；后续设置页会大改版，不再按 WinUI 3 的 `NavigationView` 等设计元素对标。

已完成（2026-12-07）：

- `WindowOptions::position` 首帧定位 + `remember_position` 位置记忆 + `WindowId::position` / `set_position` / `move_by` / `set_position_relative_to`；`Context` 同样有对应接口。
- `PanelStyle` 增加 `border_width` / `border_color`；JSON `panel` 节点支持 `background` / `radius` / `border_width` / `border_color`，边框只作用于通用 `panel` / `View::panel`，不影响按钮、输入框、表格线或 `active_panel` 自带边框。
- `list_box` 行模板静态校验：只允许 `label` / `text_block` / `image` / `panel` / `stem` / `spacer` / `flex_spacer`；发现按钮、开关、编辑框等动态控件时返回带文件与节点路径的 `LayoutError`。

已完成（2026-12-08）：

- `check_box_with_label` / `radio_button_with_label` / `switch_with_label`：基础控件 + 静态文字 + 整行命中层；点文字 / 行内空白即可切换，标签本身不产生事件。
- `text_edit` / `text_box` 的 `read_only` 与 `enabled` 合并为 `accessibility`：`full` / `read_only` / `disabled`，支持 `{{path}}` 绑定；禁用时转灰、不进焦点顺序、不响应鼠标。
- `button` / `text_button` / `icon_button` / `button_slide_rail` 增加 `enabled`；数值滑轨原有 `enabled` 保持不变。
- `table` 增加 `row_template`：`rows: "{{path}}"` 绑定对象数组，模板里的 `{{...}}` 按行对象解析，行内允许按钮 / 开关 / 编辑框。
- 按钮 / 复选框 / 开关 / 单选 / 数值滑轨补统一 `LayoutEvent`：`ButtonClicked` / `CheckBoxChanged` / `SwitchChanged` / `RadioButtonChanged` / `NumericSlideRailChanged`；鼠标和键盘都走同一套事件。
- `AppLayout::focus` 焦点转移，`scroll_offset` / `set_scroll_offset` / `scroll_by` 滚动跳转。
- `WindowOptions::icon`：支持 exe 图标资源 / `.ico` 文件 / 内嵌字节；`settings-demo` 暂时使用 CloudIME 图标。

已知限制（不算待补能力，迁移时确认是否要升级）：

- 焦点移动到滚动页外的控件时不会主动滚动到可见区；可用 `AppLayout::focus` + `set_scroll_offset` / `scroll_by` 手动跳转。
- `QuickColorBox` / `QuickFontBox` 的辅助窗口在 125%–200% DPI、多显示器下的定位还需要手测。
- 颜色 alpha 已确定使用（`use_opacity: true` / `#AARRGGBB`），具体到主题配置格式的映射待确认。

#### 5.2.1 当前结论（2026-12-07）

页面主体控件已经足够：集合绑定、表格单元格嵌套、通用 `visible` / `enabled`、`View::image` / JSON `image`、浅色主题都已落地。按页面看：

| 页面 | 现在能否只靠 JSON + 数据绑定 | 仍缺的 CloudUI 能力 |
|---|---|---|
| 翻译 | ✅ 已完成样板 | 无 |
| 词库 | ✅ 静态部分 + 动态行用 `table.rows` + 单元格按钮 | 文件多选是应用侧 `IFileDialog`，不算 CloudUI |
| 短语 | ✅ 5 列表格 + 单元格按钮 + 编辑框 | 无 |
| 调试 | ✅ 表格 / 开关 / 滑轨 / 按钮 | 日志打包用 `Dispatcher` 把后台结果投递回 UI |
| 候选 | ✅ 程序名单 `table.rows`、字体按钮 `font_box`、错误红字 `color: "danger"` | 无 |
| 输入 | ✅ 动态面板用通用 `visible`；Tab / 键盘焦点、卡片边框已可用（不画焦点框） | 无 |
| 主题 | 🟡 预览用 `image`；21 个色槽用 `color_box`；新建 / 保存 / 下拉可用 | 页面接线；无 P1 能力缺口 |
| 脚本 | 🟡 3 列表格 + 单元格控件、后台投递、红色加粗免责声明都可用 | 页面接在线拉取 / 安装事件 |
| 壳 | ✅ 横向 `button_slide_rail` 已跑通；焦点 / Tab、首帧位置 / 位置记忆已可用 | 不再做竖向导航；改版后壳结构再定 |

结论：

- **可以立即开始迁移全部 8 页**：P1 能力已清零；脚本页只差在线拉取 / 安装的页面接线。
- **页面结构不需要再加通用控件**：P2 已清零；`list_box` 行模板限制为静态节点，行内交互统一用 `table`。后续设置页大改版会重新定壳与视觉，不再按 WinUI 3 设计逐项对标。

## 6. 迁移阶段

每个阶段都遵守：**先在 CloudUI 做原型 → 本仓库集成 → 跑两边检查**。

### 6.0 阶段 -1：同步 CloudUI 到本仓库（已完成，2026-12-08）

- `crates/cloud-ui` 已同步 CloudUI 最新版本（含 `app_layout.rs`、`view/*` 新控件、`hint_box` / `active_panel` / `button_slide_rail`、`QuickColorBox` / `QuickFontBox`）。
- 新增 `crates/cloud-ui-render`（新渲染器）与 `crates/cloud-ui-text`（自绘文本编辑核心）。
- IME 旧 UI 栈从 `crates/cloud-ui` 改名为 `crates/cloudime-ui`（包名 `cloudime-ui`）；Server / IDS / SSI 的依赖与 `cloudime_ui::` 引用已改为 `cloudime-ui` / `cloudime_ui::`。
- `crates/cloud-ui-render` 已是统一渲染器：候选窗、状态条、脚本窗口的 `TextBox` / `TextEdit` 元素由它提供，作为文本控件的布局 / 命中 / 滚动条标记（不再有 RichEdit 宿主）。
- `cloud-ui-core` / `cloud-ui-types` 已同步；旧 `cloudime-ui` / `cloud-ui-render` 与新的 `cloud-ui` / `cloud-ui-render` 共用同一份 core / types。
- 验证：`cargo check --workspace`、`cargo test --workspace`（`CLOUDIME_UIACCESS=0`）通过；旧 IME 测试与新 `cloud-ui` 测试全绿。
- 退出标准已满足：本仓库能用新版 `cloud-ui` 编过，现有 IME 窗口不回归；下一步是设置程序换壳和逐页迁移。
- 2026-12-09 CloudUI 把积压的库改动整理成 6 个提交后复核：`cloud-ui` / `cloud-ui-text` 内容与本仓库一致（`app_layout.rs` 仅 fixture 路径不同）。当时 `cloud-ui-render` 在本仓库多了旧 `TextBox` / `TextEdit` / `SvgAlign` / `TextBoxScroll` 文本宿主标记；这些标记已随 2026-12-14 脚本窗口 AppLayout 收口删除，现已与上游对齐。

> 这一步预计是整层同步，不是几个文件；排期要单独算。

### 6.1 阶段 0：CloudUI 原型

- 已有：`apps/settings-demo` 的壳（窗口 + 横向 `button_slide_rail` 导航 + 页面切换 + 滚动）、翻译页完整迁移、主题页预览（`image` + `set_image`）、脚本页表格行内控件、hint box、重置确认对话框。
- 2026-12-09 补完 8 页可操作原型（数据全部是演示值，文件 / 服务 / 注册表未接）：
  - 输入：输入方案下拉 + 三套方案面板（`visible` 切换）、简拼 / 模糊音 / 混合输入 / 英文纠错、符号映射与成对补全、状态提示等；
  - 候选：本地模型、排布、三个滑轨、四个 `font_box`、序号样式、最小宽度、程序名单（`table` + 文本输入 + 增删）；
  - 词库：生僻项开关、第三方词库表格（名称 / 说明 / 移除）、导入按钮；
  - 短语：5 列表格 + 分页 + 增删改表单（多行 `text_box`、`integer_range`）；
  - 主题：21 个 `color_box`（alpha）+ 新建 / 刷新 / 应用 / 导入 / 导出 + 预览图；
  - 脚本：免责声明、脚本表格（开关 / 删除 / 编辑）、在线脚本加载与获取、全局热键；
  - 调试：统计表、7 个开关、线程数滑轨、日志 / 数据目录按钮组。
- 校验：`apps/settings-demo` 新增 `layout_and_demo_data_validate` 测试，加载全部页面并检查 `validate_data`，改 JSON 后 `cargo test -p settings-demo` 能直接报出漏掉的绑定。
- 仍未接：真实配置 / 文件 / 服务、系统文件对话框、后台任务（脚本在线获取、日志打包）与主题预览的真实渲染；这些属于本仓库逐页迁移阶段。
- 退出标准：demo 里能完整操作一遍、截图与现有设置页对照不别扭；`cargo fmt/clippy/test` 通过。

### 6.2 阶段 1：壳与表单零件（已完成，2026-12-09）

- 设置程序换 `run_native`：标题「云朵输入法 设置」、最小 680×580、自绘标题栏、图标 `Resource(1)`、位置 / 尺寸记忆、单实例。
- `app.json` + `pages/*.json`：顶部横向导航 + 8 个 `scrollable_page`（`subpage`）；除词库页外都是占位页。
- 表单零件以 JSON 形式落地：词库页用了字段行（`label` + `hint_box` + 控件）、说明（`text_block` muted）、表格（`table`）、操作按钮与状态行（`label` 绑定）；`radio_row` / `slider_field` / `scroll_list` 在逐页迁移时按同样形状使用。
- 系统文件对话框：`src/file_dialog.rs` 封装 `IFileOpenDialog` / `IFileSaveDialog`，owner = `Context::hwnd()`，`Selected` / `Cancelled` / `Failed` 分开返回；词库页两个按钮分别验证多选导入与另存。
- 窗口几何从旧的 `settings-window.toml` 换成 `settings-window.json`（客户区坐标 + DIP 尺寸）；旧文件不迁移，首次按默认尺寸居中。
- 旧的 WinUI 面板 / 颜色对话框 / `windows-reactor` / `rfd` 已从该 crate 移除；`build.rs` 不再铺 Windows App Runtime，也不再补 comctl32 v6 清单。
- 退出标准已满足：设置窗口 + 横向导航 + 占位页可跑；打开 / 另存对话框在本机可弹出，取消与失败分开返回。

### 6.3 阶段 2：按页迁移（依赖从少到多）

顺序与理由：

1. **词库**（已完成 2026-12-09）：开关 + 列表 + 文件多选，验证 `IFileDialog` 与行内按钮（`table.rows` 绑定 + 单元格嵌套按钮）。
2. **翻译**（已完成 2026-12-09）：下拉 + 滑轨 + 换行段落；`[translate]` 的 enabled / dictionary / need_times，重置写 `reset_counter`。
3. **调试**（已完成 2026-12-09）：统计表 + 7 个开关 + 线程数滑轨 + 日志 / 数据目录操作；日志打包走 PowerShell `Compress-Archive`。
4. **短语**（已完成 2026-12-09）：5 列表格 + 分页 + 增删改表单；写 `Phrases\Phrase.db` 的 `user` 表，自带短语开关写 `[phrase] use_default_phrases`。
5. **候选**（已完成 2026-12-09）：4 个主字体 `font_box` + 2 个补充字体、排布 / 序号样式 / 鼠标选词 / 拼音显示位置下拉、程序名单、本地模型与缺文件提示；非全键拼音时「展示更多候选项 / 鼠标选词 / 展开宽度」按配置置灰。
6. **输入**（已完成 2026-12-09）：三套动态面板 + 模糊音 / 符号映射 / 成对补全勾选列表 + 下拉；双键 / 形码的方案、辅助码、键位映射写各自目录的 `use_input_scheme.cfg`，改完把 `input_schemes` 原样再写一次触发 Server 重读，应用方案额外重启服务。
7. **主题**（已完成 2026-12-09）：三块真渲染预览（同一套 `cloud-ui-render`，字体取候选页配置）+ 21 个 `color_box`（含 alpha）+ 新建 / 保存 / 刷新 / 应用 / 导入 / 导出；应用写 `[theme] curr_theme` 并重启服务。
8. **脚本**（已完成 2026-12-09）：表格行内开关 / 删除 / 编辑 + 在线脚本获取与安装 + 全局热键；在线列表与安装在后台线程，用 `Dispatcher` 投回 UI 线程；删除走 `MessageDialog` 确认。

每页的完成标准：

- 行为与现状一致（逐项对照 `docs/user/settings/preferences.md`）；
- 写回 `config.toml` 的键与值不变、注释保留（`toml_edit`）；
- 窄窗口（最小 680×580）不溢出；125% / 150% / 200% 缩放下文字与控件不错位；
- 键盘能完成主要操作（若 P1 焦点项已做）。

### 6.4 阶段 3：收尾（已完成 2026-12-09）

- 已删 `windows-reactor`、`rfd`、`color_dialog`、`font_dialog` 的 WinUI 版本（颜色 / 字体由 `QuickColorBox` / `QuickFontBox` 接管）；
- `build.rs` 只保留图标嵌入与版本 / 构建标识；**没有**再嵌自定义 manifest —— CloudUI 在 `run_native` 里调 `SetProcessDpiAwarenessContext(PerMonitorV2)`，启动失败提示的 `MessageBoxW` 用系统默认外观；
- `windows` feature 已收窄到实际用到的项（Foundation / Security / System_Com / System_Threading / UI_Shell / UI_Shell_Common / UI_WindowsAndMessaging）；
- 安装包只换 exe，注册表与 TSF 部分不动；release 构建已验证，Inno Setup 打包待发版时执行。

## 7. 验证矩阵

自动化：

- CloudUI：新控件 / 新 JSON 字段单测（尺寸、换行、表格列宽、下拉选中、数字校验、集合绑定、显隐 / 禁用、单元格嵌套、图片；焦点顺序在补焦点后加）；demo 现有测试继续通过；
- 本仓库：`cargo test -p cloudime-windows-settings` 现有的配置往返测试保留；新增文件对话框过滤 / 取消 / 错误的纯逻辑测试（把 Win32 调用包在 trait 后面以便注入）。
- `QuickColorBox` / `QuickFontBox`：库内单测 + `color_box` / `font_box` JSON 绑定测试；demo 改用 JSON 节点后继续通过。
- 两个仓库都跑 `cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`。

2026-12-07 最近一次 CloudUI 验证：`cargo fmt --all --check`、workspace clippy、`cargo test --workspace` 全绿（`cloud-ui` 293 个测试），`settings-demo` / `quickcolorbox` / `quickfontbox` / `hello` debug 启动无 panic；集合绑定、`visible` / `enabled`、表格单元格嵌套、图片节点、`Theme::dark` 删除、`color_box` / `font_box`、后台任务投递、焦点 / 键盘（无焦点框）、语义色 / 文本样式、首帧位置 / 位置记忆 / 锚定窗口、面板边框、`list_box` 静态行模板 / 复选均有对应改动 / 单测。

手测（每页）：

- 修改每一项 → 关掉窗口重开 → 值与 `config.toml` 一致；
- 打开设置时 Server 正在跑：改项后热加载生效；
- 页面 JSON 校验：缺字段、类型错误、未知字段、`subpage` 路径错误都要直接报错，不静默兜底；
- 动态列表：空列表、超长列表、列表增减、滚动后点击行；
- 主题页：预览与真实候选窗 / 状态条 / 提示一致；导入 / 导出 / 新建 / 应用主题；
- 脚本页：在线获取（断网 / 空列表 / 有列表）、安装、删除确认、重启服务；
- 词库：导入多选、移除内置词库（拒绝）、坏文件提示；
- 字体 / 颜色弹窗（`QuickFontBox` / `QuickColorBox`，或保留的系统对话框）：跟随主窗口 / 按钮定位、Esc 与点击外部关闭、取消不写配置；
- 最小窗口 + 高 DPI + 多显示器（窗口在副屏时字体 / 颜色弹窗不跑到屏外）；
- 单实例：重复启动激活已有窗口；
- 启动失败（故意缺运行库）仍能弹出提示。

### 7.1 迁移验收记录（2026-12-09）

已覆盖：

- 8 页全部接真实数据：输入 / 候选 / 词库 / 短语 / 翻译 / 主题 / 脚本 / 调试；写回 `config.toml` 保留注释。
- 壳：680×580 最小客户区页面不溢出；单实例第二次启动只保留一个进程；几何写回 `settings-window.json`。
- 文件对话框：打开（多选）/ 另存、取消与失败分开返回。
- 主题：三块真渲染预览随颜色草稿变化；「应用主题」真机点击成功：`curr_theme` 保持 `Default.json`，输入法服务进程从 `22888` 换成 `27460`，状态行提示“已应用并重启”。
- 脚本：在线列表获取成功（3 个）；安装「在线查询（有道+汉典）」生成 `Scripts\online-search\`（验证后已删除）；删除确认框可取消；开关写 `[script] disabled`。
- 脚本失败与空列表：把 `CLOUDIME_SCRIPT_INDEX` 指向关闭端口 → 红字“网络请求失败”；本地 HTTP 返回 `{"version":2,"scripts":[]}` → 显示“线上仓库暂时没有脚本。”。
- Server 热加载：Server 运行期间把 `candidate_count` 9→8→9，日志两次出现 `配置已热加载`，间隔约 0.8 秒。
- 测试 29 个；两个仓库 `fmt` / `clippy` / `test` 全绿。
- `cargo-build.ps1` release 构建成功，产出 `target\release\cloudime-settings.exe` 等；release 版启动、页面与主题预览正常。

未覆盖 / 需真机补：

- **多显示器**：暂时没有第二块屏幕，未测；以后接不同缩放的副屏时，把设置窗口拖过去检查导航、表单、主题预览与颜色弹窗。
- **Inno Setup 打包**：release 产物已就绪，安装包脚本待发版时执行。

DPI 已由用户在真机上切到 150% / 200% 检查：导航、表单、主题预览与颜色弹窗定位正常。

### 7.2 后续体验项（2026-12-10）

- 已完成：按钮悬停过渡与两套配色、脚本页表格换行重叠、MessageDialog 悬停动画、滑轨 emoji 字号、主题页预览固定 / 白底、新建主题改单行输入对话框、删除脚本改用 query 图标、hint 紧跟标签、文本 / 图标按钮边框像素对齐、面板 / 列表盒 / 输入框等带边框控件的物理像素吸附、标题栏窗口按钮悬停淡入发黑（颜色插值改预乘 alpha）、新建主题对话框输入框反复全选、带标签控件的自动列网格与标签截断（输入-模糊音 / 符号映射 / 成对补全）、输入页设置项包裹（透明边框面板、单行项等高 44、控件垂直居中）、输入页 ≤3 项下拉改单选组（输入方案 / 全角半角 / 双键与形码的键位映射参考）。
- **等待验证：hint 图标悬停光标在箭头 / I 型之间闪烁**。debug 与 release 均无法复现；临时光标诊断代码已撤除，release 已换回干净版本。后续如再次出现，记录页面名、DPI 与是否同时出现 hint 浮层，再按当时环境复测。

## 8. 风险与开放问题

1. **键盘可访问性（更新）**：焦点模型、Tab 顺序、Space / Enter 与方向键已补齐；CloudUI 不再绘制键盘焦点框，视觉由控件自身状态表达。剩余是各页把 `ControlActivated` / `ControlStep` 接到业务函数，并逐页手测。
2. **图标**：图标按钮与文字按钮完全分离；不做“SVG 图标 + 文字”的混合按钮。文本按钮只用文字（可使用 emoji），不能放 SVG；图标按钮只放图标。
3. **颜色 alpha**：主题页颜色槽确定使用 alpha：`color_box` 设置 `use_opacity: true`，按 `#AARRGGBB` 读写；不再固定 255，剩余只是 alpha 到主题配置格式的具体映射。
4. **窄窗口按钮溢出**：已由 `layout.wrap` / `responsive` / `breakpoints` 解决；仍需逐页验证换行后的间距。
5. **页面滚动 + 列表滚动**：滚轮已按“指针在列表里滚列表、否则滚页面”路由；嵌套 `scrollable_page` 要在每页实测。
6. **窗口首帧位置**：`WindowOptions::position` 与 `remember_position` 已补齐，窗口创建时就在目标位置；迁移时不要再加临时 `WH_CBT` 钩子。
7. **主题预览性能**：每次改色重渲染三块位图，需要缓存与按需刷新（现在 WinUI 版本也是每次重建，先保持一致）。
8. **清单与系统对话框外观**：文件对话框仍走系统；字体 / 颜色若改用 `QuickFontBox` / `QuickColorBox`，不受 comctl32 外观影响，但要保证弹窗定位与 DPI；若保留 `ChooseFontW` / `ChooseColorW`，仍需嵌 comctl32 v6。
9. **rfd 移除顺序**：启动失败提示先保留 `MessageBoxW`，不要为了删依赖把它也换掉。
10. **CloudUI 与 IME 的主题差异**：P1.2 后 CloudUI 只保留浅色 `view::Theme`；IME 候选窗 / 状态条仍用 `cloud_ui_types::ThemeFile`（可能含深浅），需要一张浅色映射表，并明确设置程序不跟随系统深色。
11. **副本同步成本（已完成 2026-12-08）**：本仓库的旧 IME UI 栈已改名 `crates/cloudime-ui`，新 `crates/cloud-ui` / `cloud-ui-render` / `cloud-ui-text` 已同步；旧 `crates/cloudime-render` 已删除，候选窗 / 状态条元素留在 `cloud-ui-render`，文本编辑已全部改为自绘。后续只需防止 IME 侧回归。
12. **JSON 表达能力的剩余缺口（更新）**：集合绑定、行内控件、显隐 / 禁用、图片、文本样式 / 主题语义色、面板边框已补齐，P0 / P1 / P2 清零；`list_box` 行模板限制为静态节点，行内交互统一用 `table`。竖向导航 / `nav_item` 已取消，后续设置页大改版不按 WinUI 3 设计对标。迁移时若仍有页面需要 `custom`，应逐项记录原因，避免回退成 Rust 构建器。
13. **`list_box` 行模板限制为静态节点（更新）**：模板里的按钮 / 开关 / 编辑框等动态控件会在解析期报 `LayoutError`；需要行内交互时用 `table`，或把行直接放进 `scrollable_page`。整行点击 / 选中仍由 `list_box` 负责。
14. **JSON 校验严格是双刃剑（新增）**：`{{...}}` 路径写错会在 debug 断言；迁移时要保证每页 data 完整，避免运行时 panic。
15. **QuickColorBox / QuickFontBox 的页面接入（更新）**：库化与 JSON 节点已完成；主题页颜色槽确定使用 alpha（`use_opacity: true`，`#AARRGGBB`），剩余风险是设置页接线、125%–200% DPI 下辅助窗口定位，以及 alpha 在主题配置格式里的具体映射。

## 9. 提交拆分

CloudUI（先做）：

已提交：

1. `feat(view): 暴露节点尺寸与伸缩`
2. `feat(view): text_block 自动换行`
3. `feat(view): 表格与单元格`
4. `feat(view): 下拉选择组件`
5. `feat(view): 数字输入`
6. `feat(layout): JSON 页面布局与子页面`
7. `feat(view): 提示盒 / 浮层面板 / 按钮滑轨`
8. `feat(list-box): 行模板`
9. `feat(render): TextBlock 字族覆盖`
10. `feat(layout): hint_box 文本样式与子页面`

已提交（2026-12-09，工作树里积压的 11–20 合并成 6 个提交）：

11. `feat(dialog): MessageDialog 换用新填充圆底图标并新增示例`
12. `feat(render): 图片解码支持 HEIF/HEIC，统一圆角与滚动条规格`
13. `feat(text): 编辑核心支持段落缩进与取消缩进`
14. `feat(ui): 数据驱动控件、焦点导航与窗口位置能力`（数据驱动列表 / 表格行模板、节点显隐 / 禁用、表格单元格嵌套、图片节点、Theme::dark 移除、QuickColorBox / QuickFontBox 库化、后台任务投递、焦点导航、语义色、首帧位置 / 位置记忆 / 锚定移动）
15. `feat(settings-demo): 接入窗口图标与位置记忆，补表格与图片示例`
16. `docs: 同步布局、控件与自绘文件对话框设计`

仍需做：

17. `feat(demo): 设置页原型补全`

本仓库（每个阶段一个提交）：

1. `chore(ui): 同步 CloudUI 最新 cloud-ui / cloud-ui-render / cloud-ui-text`（已完成 2026-12-08）
2. `refactor(settings): 换 CloudUI 应用壳与系统文件对话框`（已完成 2026-12-09；同时移除旧 WinUI 面板、`windows-reactor` 与 `rfd`）
3. 按页提交：`refactor(settings): 迁移词库页` … `refactor(settings): 迁移脚本页`

## 10. 参考

CloudUI：

- `CloudUI/crates/cloud-ui/src/app_layout.rs`
- `CloudUI/crates/cloud-ui/src/view/{mod.rs,list_box.rs,text_list.rs,text_edit.rs,theme.rs,combo.rs,calendar.rs,hint_box.rs,active_panel.rs,button_slide_rail.rs,self_drawing_panel.rs}`
- `CloudUI/crates/cloud-ui/src/app/mod.rs`
- `CloudUI/crates/cloud-ui/src/dialog/*`
- `CloudUI/crates/cloud-ui-core/src/page.rs`（`Grid` / `GridTrack` / `node.grid_column`）
- `CloudUI/crates/cloud-ui-render/src/{image.rs,heif.rs}`（图片解码 / HEIF / 缓存入口）
- `CloudUI/docs/design/app-layout.md`、`CloudUI/docs/design/view-controls.md`、`CloudUI/docs/design/list-box.md`、`CloudUI/BasicRules.md`
- `CloudUI/apps/settings-demo/`（壳 + 翻译页样板 + 主题 / 脚本局部示例）
- `CloudUI/crates/cloud-ui/src/view/{quick_color_box.rs,quick_font_box.rs}`（颜色 / 字体复合控件、辅助窗口、系统字体枚举、HSV/RGBA 选色）
- `CloudUI/apps/quickcolorbox/`、`CloudUI/apps/quickfontbox/`（`color_box` / `font_box` JSON 节点 demo）
- `CloudUI/apps/picture-box/`（图片盒原型：fit / zoom / pan 与效果管线；`View::image` 只复用 `cloud-ui-render` 的解码与 `StaticImage`，不反向依赖应用）

本仓库：

- `apps/windows/settings/src/panel/{component.rs,controls.rs,window.rs}`
- `apps/windows/settings/src/panel/pages/*`
- `docs/notes/crate-notes.md`（`crates/cloudime-ui` 与 CloudUI 主仓库的同步约定）

## 11. P1 实施步骤

P1 四组能力（P1.1 后台投递、P1.2 文本样式 / 语义色、P1.3 焦点键盘、P1.4 Quick 控件）已全部完成；当前只剩 P2 壳收尾。每一项都先在 CloudUI 做原型 + 单测，再在 `settings-demo` 验证。

### 11.1 后台任务 → UI 线程投递（已完成）

目标：任意后台线程能安全地把结果送回 UI 线程，窗口不卡住。

已完成（2026-12-07）：

- `crates/cloud-ui/src/app/mod.rs` 增加窗口级 `Arc<Mutex<VecDeque<UserEvent>>>` 和 `WM_APP + 0x52` 消息。
- `AppWindow` 保存后台队列与 `user_events: Vec<UserEvent>`；`wndproc` 收到消息后 drain 到 `user_events` 并请求重绘。
- `paint` / `pump` 构造 `Context` 时把 `user_events` 交给 `Context`；应用用 `ctx.take_user_events()` 取。
- `Context::dispatcher() -> Dispatcher`；`Dispatcher: Clone + Send + Sync`，只持有 `WindowId` + `Weak` 队列，窗口销毁后 `post` 直接丢弃。
- `Dispatcher::post(value)` 先入队再 `PostMessageW`；`Context::post(value)` 是便捷入口。
- `UserEvent` 支持 `downcast_ref` / `downcast_mut` / `into_inner`。
- 单测覆盖跨线程 post、两种事件类型、队列顺序、`UserEvent` 解包。
- 文档 `docs/design/app-host.md` 增加后台投递示例。

待做（settings 接入时）：

1. 在线脚本拉取 / 安装：后台线程 `post(ScriptFetchResult)`，`update` 里取事件更新列表 / 状态。
2. 日志打包、数据目录统计等耗时操作同样走 `Dispatcher`。
3. 确认 `Context` / `View` / `AppLayout` 不跨线程；后台线程只拿 `Dispatcher`。

验收：后台工作期间 UI 仍可交互；结果只通过 `take_user_events` 进入 UI 线程。

### 11.2 主题语义色 + JSON 文本样式（已完成）

目标：JSON 文本能直接写颜色 / 字号 / 字重 / 字族，主题提供 `danger` / `warning` / `card` / `divider`。只保留浅色主题，不再维护深色。

已完成（2026-12-07）：

- `view/theme.rs` 删除 `Theme::dark()` / `light()`，只保留 `impl Default for Theme`；全部调用点改为 `Theme::default()`，dialog 不再按窗口背景选主题，相关死代码与 demo 切换按钮已删除。
- `Theme` 增加 `danger` / `warning` / `card` / `divider`（只用 `default()`）。
- `app_layout.rs` 增加颜色 token：`text` / `muted` / `accent` / `accent_text` / `background` / `surface` / `surface_alt` / `border` / `danger` / `warning` / `card` / `divider`，同时保留 `#RRGGBB` / `#AARRGGBB`。
- 新增 `TextStyleSpec`：基础 `style` + `color` / `size` / `weight` / `italic` / `font_family` / `line_spacing`；`text` / `label` / `text_block` 已放开这些字段。
- `LabelStyle` 增加 `family` / `weight` / `italic`；`label` 字重非 400 时用 `Element::StyledText` 输出，`text_block` 直接走现有 `weight` / `family` / `italic` / `line_spacing`。
- 文档 `docs/design/app-layout.md` / `view-controls.md` / `app-host.md` 已补颜色 token 与文本样式表。
- 单测覆盖 token / hex / 非法颜色与字重、`StyledText` 字重、`TextBlock` 颜色 / 字号 / 行距；代码里不再有 `Theme::dark`。

待做（页面迁移时）：

1. 候选页缺模型红字用 `color: "danger"`。
2. 脚本 / 输入页免责声明用 `color` + `weight`。
3. 卡片 / 分隔线按 `card` / `divider` 映射，逐页确认浅色观感。

验收：页面 JSON 不改结构就能出错误红字和加粗说明；未知颜色 / 字重直接报错。

### 11.3 焦点与键盘（已完成）

目标：Tab 顺序覆盖所有交互控件，Space / Enter / 方向键可操作；隐藏 / 禁用控件跳过。焦点只用于键盘路由，不画视觉焦点框。

已完成（2026-12-07）：

- `app_layout.rs` 增加 `FocusKind` / `FocusEntry`；`build_node` 按构建顺序记录可聚焦控件，隐藏与 `enabled == false` 跳过；文本编辑与普通控件共用 `focus_order`。
- `LayoutState` 新增 `focused_control`；与现有 `focused_text` 统一由 `cycle_focus` 切换。
- 键盘处理：
  - `Tab` / `Shift+Tab`：统一顺序循环，文本 / 非文本互相切换；
  - `Space` / `Enter`：按钮 / 开关 / 复选 / 单选发 `ControlActivated`；`combo_box` / `calendar_box` / `color_box` / `font_box` 直接开合辅助窗口；
  - 方向键：单选组内移动、`numeric_slide_rail` 发 `ControlStep`、`button_slide_rail` 移动选中。
- 鼠标点击同步焦点，点击空白清焦点；新增 `LayoutEvent::FocusChanged`。
- **焦点框已取消**：原先的 `View::set_focus_ring` 与 accent 四段 Rect 已删除；焦点视觉由控件自身的选中 / 悬停 / 编辑光标表达。
- `settings-demo` 已把 `ControlActivated` / `ControlStep` 接到翻译页的开关、重置按钮与学习次数滑轨；`hello` 示例可用 Tab + Space 触发按钮。
- 单测覆盖焦点顺序 / 禁用跳过 / 文本与控件循环；焦点框测试已删除。

待做（页面迁移时）：

1. 各页把 `ControlActivated` / `ControlStep` 与鼠标事件统一到同一业务函数。
2. 焦点进入滚动页底部控件时，按实际页面确认是否需要自动滚动到可见区（目前由布局裁剪，不主动滚动）。

验收：不碰鼠标可以完成翻译页主要操作；隐藏控件不出现在 Tab 顺序里；界面上不出现额外的键盘焦点边框。

### 11.4 QuickColorBox / QuickFontBox 库化（已完成）

目标：主题 21 个颜色槽、候选 4 + 2 个字体按钮不再依赖 app 模块复制或 comdlg32。

已完成（2026-12-07）：

- `QuickColorBox` / `QuickFontBox` 从 `apps/quickcolorbox/src/quickcolorbox.rs` / `apps/quickfontbox/src/quickfontbox.rs` 抽到 `crates/cloud-ui/src/view/quick_color_box.rs` / `quick_font_box.rs`；`cloud-ui` 不反向依赖 `apps`。
- 公共 API 与 `FontSelection { family, size, bold, light, italic, underline, strike, code, summary }` 已导出。
- 色盘的 `tiny-skia` 绘制下沉到 `cloud-ui-render`（`hsv_wheel_pixmap` / `checkerboard_pixmap`），`cloud-ui` 不新增图形依赖；字体枚举继续用 `cloud-ui-render::system_fonts`。
- `AppLayout` 增加 JSON 节点：
  - `color_box`：`name`、`color`（或 `value`）、`use_opacity`；
  - `font_box`：`name`、`family`、`size`、`bold`、`light`、`italic`、`underline`、`strike`，都可绑定。
- `LayoutState` 持有两个 map；`update` 调 `sync` / `handle` / `reposition`；新增 `LayoutEvent::ColorChanged { name, color: Rgba }` / `FontChanged { name, selection: FontSelection }`，以及 `color_box_color` / `font_box_selection` getter。
- `quickcolorbox` / `quickfontbox` 两个 demo 已改用 JSON 节点，`app.rs` 不再注册 `custom` 或复制控件模块。
- 单测覆盖颜色解析 / 绑定、字体属性绑定、控件模块自身行为；两个 demo 启动通过。

待做（设置页迁移时）：

1. 主题页 21 个颜色槽用 `color_box` + 逐字段绑定（或 `{{theme.colors.*}}`），设置 `"use_opacity": true`，把 `LayoutEvent::ColorChanged` 的 `#AARRGGBB` 写回配置。
2. 候选页 4 + 2 个字体按钮用 `font_box`，把 `LayoutEvent::FontChanged` 写回配置。
3. 手测辅助窗口在 125% / 150% / 200% DPI 与多显示器下的定位；确认 alpha 值在主题配置格式里的具体映射。

验收：主题页和候选页只用 JSON 节点 + 数据绑定；`cargo test` 与两个 demo 手测通过。

### 11.5 P1 完成标准

- P1 四组能力（文本样式 / 语义色、后台投递、焦点键盘、Quick 控件）已全部完成；
- 四组能力都有 CloudUI 单测，`settings-demo` 能单独演示；
- P1.2 只验收浅色主题；深色主题不在本轮范围；
- `cargo fmt --all --check`、workspace clippy、`cargo test --workspace` 全绿；
- 设置页迁移时 P1 能力不再需要 `custom` 兜底；
- 键盘可以完成至少：Tab 遍历、开关 / 复选 / 单选 / 按钮激活、滑轨调整、下拉打开与选择。

### 11.6 P2.1 窗口位置（已完成）

已完成（2026-12-07）：

- `WindowOptions::position`：初始**可见界面**（客户区，不含阴影白边）左上角（物理像素）；`None` 时保持工作区居中，创建后首次 `ShowWindow` 前就在目标位置，不会先居中再跳。
- `WindowOptions::remember_position`：指定一个位置记忆文件，启动时自动读回（优先级低于显式 `position`），拖动结束 / 窗口销毁时写回；存的是可见界面坐标，旧坐标不在任何显示器上时忽略并回到居中。
- `WindowId::position` / `WindowId::set_position` 与 `Context::position` / `Context::set_position`：运行时读取 / 移动窗口，坐标口径同样是可见界面，不含阴影白边。
- 相对位移：`WindowId::move_by(delta)` / `Context::move_by(delta)`。
- 锚定其它窗口：`WindowId::set_position_relative_to(&target, anchor, offset)` / `Context::set_position_relative_to(...)`；`WindowTarget` 支持窗口句柄、进程 ID、进程名（不区分大小写、可省略 `.exe`），`AnchorPoint` 支持四角与中心对齐；两边都按可见界面计算（外部窗口用 DWM 可见边界，本进程 CloudUI 窗口再扣自绘阴影）。
- `cloudime_ui::placement::load` / `save` / `restore`：位置文件读写的公开接口；文件只存 `{"x":…,"y":…}`。
- 单测覆盖显式坐标 / 居中、位置文件往返、损坏文件、离屏坐标、四角 / 中心对齐与进程名匹配；`hello` 示例加了位置记忆、「移到左上角」、「右移 40」、「锚定自身」按钮，`settings-demo` 启动时也读取 / 保存 `%LOCALAPPDATA%\CloudUI\settings-demo-window.json`。

验收：设置程序启动能恢复上次位置；拔掉副屏后仍落在可见工作区；运行时可绝对移动、相对位移、按进程名 / 进程 ID / 句柄锚定其它窗口。

### 11.7 P2.2 PanelStyle 边框（已完成）

已完成（2026-12-07）：

- `PanelStyle` 增加 `border_width` / `border_color`；`border_width = 0`（缺省）不画边框。
- 边框画成圆角环（`Element::Path`，外圈 + 反向内圈），背景透明时也不会把内部填满；`active_panel` 的 `draw_border` 复用同一套 `ring_path`。
- JSON `panel` 节点新增 `background` / `radius` / `border_width` / `border_color`，颜色支持主题 token 与 `#RRGGBB` / `#AARRGGBB`。
- 只影响通用 `panel` / `View::panel`；按钮、输入框、表格线、`active_panel` 自带边框不变。
- 单测覆盖边框路径、无边框不产生多余元素、JSON 字段解析与非法颜色；`settings-demo` 调试页加了带边框的卡片示例。

验收：页面 JSON 能直接写卡片式面板与分隔线，不新增 Rust `custom`。

### 11.8 list_box 静态行模板与复选（已完成）

已完成（2026-12-07）：

- `list_box.subpage` 行模板只允许静态节点：`label` / `text_block` / `image` / `panel` / `stem` / `spacer` / `flex_spacer`；可以带 `{{...}}` 文本和 `visible` 数据绑定。
- 按钮、开关、编辑框、下拉、颜色 / 字体框、嵌套 `list_box` / `scrollable_page` / `table` / `self_drawing_panel` / `custom` 等动态控件在解析期返回 `LayoutError`，错误里带 `list_box` 名、模板文件、节点路径和类型。
- 行模板内所有元素只负责显示，不参与鼠标 / 键盘交互；整行点击 / 选中 / 悬停 / 滚动由 `list_box` 自己处理。
- 新增 `multiple: true` 复选：点击行切换该行，可同时选中多行；`selected` 支持数字数组，单选模式写多个下标会报错；复选变化发 `LayoutEvent::ListSelectionChanged { name, selected }`，单选保持 `ListSelected`。
- 复选模式每行左侧自动画复选框：选中行填强调色 + 对勾，未选中行画边框；点击复选框或行其它位置都切换该行。尺寸 / 左边距 / 间距来自 `Theme::list_box` 的 `checkbox_size` / `checkbox_left` / `checkbox_gap`；横向滚动时复选框随行内容一起移动，不再压住文字。
- 复选模式取消整行选中底色 / 文字高亮，选中只由复选框表达；复选框切换沿用 `check_progress` 的 80ms 填充 / 收回动画，悬停底色保留。
- `ListBoxState.selected` 改为 `Vec<usize>`，新增 `multiple` 字段；`AppLayout` 提供 `list_selected_indices` / `set_list_selected_indices`。
- 单测覆盖顶层按钮与嵌套开关拒绝、复选解析 / 切换 / 事件、单选替换、多行选中绘制、复选框像素。

验收：行模板里写假控件时在加载阶段就失败，不再出现“画出来但点不动”；`list_box` 可单选或复选。

### 11.9 滚动条统一与根页面不滚动（已完成）

已完成（2026-12-07）：

- 根页面**不再支持滚轮滚动，也不绘制滚动条**；内容超出窗口时直接裁剪。需要滚动时在根页面放显式 `scrollable_page`。`page.scroll` 仅保留兼容，不改变行为。
- `scrollable_page` / `list_box` / `text_list` / 多行 `text_box` 统一滚动条规格：
  - 厚度 6pt、四边内缩 2pt、圆角为厚度一半；
  - 轨道 `rgba(120,120,130,60)`、滑块 `rgba(160,160,175,160)`；
  - 轨道最大长度避开圆角：垂直 = 控件内部高度 - 4 - 圆角半径 × 2；水平 = 控件内部宽度 - 4 - 圆角半径 × 2；同时有两条滚动条时互相让位；
  - 滑块最短长度 = 厚度 × 1.5；
  - 水平滚动条使用同样的厚度、颜色、内缩和圆角。
- 公共常量放在 `cloud-ui-render::control`，各控件共用；内容区右侧 / 底部预留“厚度 + 内缩”。
- 单测覆盖可滚动页面 / 列表盒 / 文本列表 / 多行编辑框的滚动条几何与像素颜色；根页面无滚动目标。

验收：设置页里所有滚动条外观一致；根页面不再滚动，也不会出现滚动条。

### 11.10 控件圆角统一为 6（已完成）

已完成（2026-12-07）：

- `cloud-ui-render` 新增 `CONTROL_RADIUS = 6.0`，作为控件外框统一圆角。
- 以下控件缺省样式与 `Theme` 构造都改为 6：
  - 单行 / 多行编辑框；
  - 文本按钮；
  - SVG 扁平按钮 / 标题栏图标按钮（原本就是 6）；
  - `list_box`；
  - `text_list`；
  - `scrollable_page`；
  - `panel`；
  - `drop_down_button`（ComboBox 按钮随之统一）。
- 行选中底色、复选框等内部小圆角保持原有独立字段。
- 列表盒 / 文本列表的行背景圆角统一为 `4pt`；修复选中行右侧圆角被内容层裁成直角的问题。

验收：这些控件不再分别使用 8 / 10 / 12，外框圆角全部为 6pt；行背景圆角统一 4pt 且选中状态保持圆角。

### 11.11 窗口圆角与开关尺寸（已完成）

已完成（2026-12-07）：

- 独立窗口 `WindowOptions::corner_radius` 缺省改为 `8`；`AppLayout` 的 `window` 缺省值、QuickColorBox / QuickFontBox、ComboBox / CalendarBox 辅助窗口也统一为 8。
- 辅助窗口（候选窗 / 状态条等 `auxiliary_window_template`）沿用渲染主题的 8pt 圆角。
- 开关去掉独立 `width` 字段：轨道宽度固定为 **高度 × 2 + 2 物理像素**，`View::switch`、测量、绘制与命中区域共用 `SwitchStyle::width()`。

验收：独立窗口和辅助窗口圆角一致为 8；开关修改高度后宽度自动按 2×高度+2 跟随。
