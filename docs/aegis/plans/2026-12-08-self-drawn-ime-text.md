# 路线 B：IME 自绘文本与渲染器统一（2026-12-08）

状态：主体完成（2026-12-08）。内置对话框、脚本窗口、独立窗口的文本编辑都已改为自绘；剩下真机回归与文档收尾。

## 1. 目标

- 让 `crates/cloud-ui-render` 成为唯一渲染器，删除旧的 `crates/cloudime-render`。
- 让脚本窗口、独立窗口、内置文本输入框、旧 `cloudime-ui` 的文本编辑不再依赖 windowless RichEdit。
- 文本编辑统一走 `cloud-ui-text::Editor` + `cloud-ui-render::Renderer::shape_text` + 自绘元素。
- 保持 Lua `cloudime.window` / `cloudime.ui` 的文本 API、脚本窗口布局、IME 输入法与现有交互语义不变。

## 2. 非目标

- 不做设置页迁移；设置页仍是 WinUI 3。
- 不重写脚本窗口的 Lua 布局模型（`Document` / `Element` / `ListBox` / `SelfDrawingPanel` 保持）。
- 不把脚本窗口改成 `AppLayout` / `View` 页面；只替换文本编辑宿主与元素绘制。
- 不改变候选窗 / 状态条的主题与绘制 API。

## 3. 当前基线

- `crates/cloudime-render` 已在 2026-12-08 删除；为让 RichEdit 宿主先编译，旧 `TextBox` / `TextEdit` / `TextEditPlacement` / `TextBoxScroll` / `SvgAlign` 暂时合并进 `cloud-ui-render`。
- 2026-12-08 起：`dialog/text_input`、`script_window`、`app`（独立窗口）都已改用自绘文本；`view/text_edit` 只保留自绘路径。
- `crates/cloudime-script` 的 `window.rs` 直接构造 `Element::TextEdit` / `Element::TextBox`，并通过请求对象更新文本 / 光标 / 选区。
- `crates/cloud-ui-render` 已提供 `Renderer::shape_text`，可把文本整形为 `cloud_ui_text::ShapedText`。
- `crates/cloud-ui-text` 已有 `Editor` / `Cursor` / `layout_shaped` / `TextLayout`。

## 4. 目标架构

```text
Lua / 旧 cloudime-ui / 脚本窗口
        │
        ├── Document 元素（布局 / 背景 / 列表 / 面板）
        │
        ├── dialog::text_editor::TextEditor / SelfDrawnTextHost（cloudime-ui 新模块）
        │     ├── cloud_ui_text::Editor（文本、光标、选区、undo）
        │     ├── view::text_edit::add_self_drawn + TextShaper / Renderer::shape_text（几何 / 绘制）
        │     └── text_tsf（TSF 文本存储 / IMM32 组合串）与 clipboard / text_menu
        │
        └── cloud-ui-render 绘制 Document
```

- `Element::TextBox` / `Element::TextEdit` 保留为**布局 / 命中 / 区域名 / 样式标记**，不再承载 RichEdit 宿主。
- 文本、选区、光标由 `add_self_drawn` 在每帧追加为普通 `Element`。
- 键盘 / IME / 焦点 / 滚动由文本框宿主统一处理；`BlockingPanel` 的 `set_filter` 让它先拦消息。
- 已完成：删除旧 `crates/cloudime-render`；兼容文本模型暂留 `cloud-ui-render`，自绘迁移完成后删除。
- 实际落地：内置 `TextInputDialog` 已改用从 CloudUI 同步的 `TextEditor` + `add_self_drawn`；
  阶段 0 的 `self_drawn_text.rs` 原型已删除（功能被完全取代）。

## 5. 兼容边界

必须保持：

- Lua `cloudime.window` 的 `text_edit` / `text_box` 属性、`get_text` / `set_text` / `focus` / 选区 API。
- 脚本窗口的 `Document::text_edits()` / `text_boxes()` 语义（路径、区域名、裁剪、滚动）。
- 内置 `TextInputDialog` 的同步模态行为。
- 旧 `cloudime-ui` 独立窗口的文本编辑、选区、剪贴板、右键菜单。
- IME：TSF / IMM32 组合串、候选窗定位、数值 / 密码模式关闭输入法。

## 6. TDD 路线

`TDD Route: auto — strict`

- 决策：`strict`。
- 权威：本次迁移涉及文本编辑行为、Lua 契约、IME 输入法，属于迁移 / 共享核心 / 契约变更。
- 测试姿态：先写文本宿主布局 / 光标 / 选区 / 滚动测试，再迁移调用方；每个阶段保留旧测试作为回归。
- 验证：`cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、真机脚本窗口 / 候选窗 / 输入法。

## 7. 任务

### 阶段 0：文本宿主基础（本轮）

已完成（2026-12-08）：

- 新增 `crates/cloudime-ui/src/self_drawn_text.rs`：`SelfDrawnTextStyle`、`layout()`、`layout_text()`，用 `cloud-ui-text::layout_shaped` + `Renderer::shape_text`。
- 增加显式换行、选区、自动换行三组测试；`cloudime-ui` 已临时同时依赖 `cloud-ui-render` / `cloud-ui-text`，旧 RichEdit 路径未动。
- 下一步：在同一模块上实现 `SelfDrawnTextHost`，再接入内置 `TextInputDialog` / 脚本窗口。

原始任务：

- 在 `crates/cloudime-ui` 增加 `self_drawn_text` 模块：
  - `SelfDrawnTextStyle`（字体、字族、连字、行距、换行）。
  - `layout()`：用 `cloud-ui-text::layout_shaped` + `Renderer::shape_text`。
  - `layout_text()`：临时 `Editor` 的便捷入口。
- 增加布局 / 光标 / 选区测试。
- 不删除旧 RichEdit 路径；先让新宿主可编译、可测试。

### 阶段 1：自绘文本元素与录入

已完成（2026-12-08，基础部分）：

- `SelfDrawnTextHost`：`Editor` + 样式 + 布局缓存 + 焦点 / 光标闪烁。
- `SelfDrawnTextHost::append()`：生成背景 / 边框 / 文字 / 选区 / 光标 / placeholder / preedit 元素，外层用 `SelfDrawingPanel` 裁剪。
- 键盘：退格 / 删除 / 左右 / Home / End / Ctrl+A / 撤销 / 重做 / Enter 换行。
- 鼠标：`press()` 在内容区内命中光标，支持 Shift 扩展选区。
- 剪贴板与组合串：`copy` / `cut` / `paste` / `set_preedit` / `commit_preedit` / `cancel_preedit`。
- 测试：文字、选区、placeholder、显式换行、自动换行、键盘编辑、鼠标命中。

已落地到内置 `TextInputDialog`（2026-12-08）：

- 从 CloudUI 同步完整实现，不再使用阶段 0 的原型：
  - `dialog/text_editor.rs`：`TextEditor`（键鼠 / 剪贴板 / 撤销 / 右键菜单 / 光标闪烁 / TSF / IMM32）。
  - `view/text_edit.rs`：`TextGeometry` + `add_self_drawn` + `push_scroll_target`（文字 / 选区 / 字形簇 / 光标 / 滚动条）。
  - `view/shaper.rs`：`TextShaper` / `MeasureShaper` / `PainterShaper`。
  - `text_tsf/`、`clipboard.rs`、`text_menu.rs`：TSF 文本存储、剪贴板、右键菜单。
- `BlockingPanel` 增加 `FilterAction` / `set_filter` / `clear_filter`，嵌套消息循环先把键盘 / IME / 计时消息交给编辑器；
  打开对话框时把键盘焦点放到对话框窗口。
- `TextEditStyle` 增加 `family` / `ligature` / `placeholder` / `line_spacing` / `opacity`，旧 RichEdit 路径不动。
- `self_drawn_text.rs` 原型已删除，由 `add_self_drawn` 取代。

待做：

- 真机回归：内置对话框、脚本窗口、独立窗口的文本输入 / 选区 / 滚动 / IME。

### 阶段 2：脚本窗口

已完成（2026-12-08）：

- 新增 `text_edit/self_drawn.rs` 的 `SelfDrawnTextHost`：一块弹出的分层宿主窗，内部是
  `cloud_ui_text::Editor`，绘制走 `view::text_edit::add_self_drawn_content`（只画文字 / 选区 / 光标，
  背景 / 边框 / 内部滚动条仍由脚本窗口的文档元素画），贴图走 `Painter::render_text_field`。
- `script_window` 的 `TextEditWindow.host` 从 windowless RichEdit 换成 `SelfDrawnTextHost`；
  摆位、显隐、焦点、`text_edits()` / `text_boxes()`、内部滚动条、`WM_TEXT_*` 事件契约保持不变。
- `text_edit::EditHost` 抽出一层最小公共接口（`set_input_blocked` / `move_by`），
  `CurrentWindow::edit_hosts`、对话框模态屏蔽、dialog 拖拽跟随同时支持 RichEdit 与自绘宿主。
- 保留 Lua 请求 / 事件语义：文本变化、选区、焦点、`set_selection_background`、数字 / 密码模式。
- 已知差异：渲染器目前没有字重 / 斜体 / 下划线 / 删除线，`font_flag` 在自绘文本里暂时不生效；
  `passkey` 只接受 ASCII 字母 / 数字 / 半角标点并关闭输入法（旧宿主是任意文本 + 显示掩码）。
- 评审加固（2026-12-08）：TSF 文本存储改为按控件名取事件、每条消息 / `WM_PAINT` / 计时器都收；
  输入法写入按差异区间回写编辑框（保留撤销历史），类型校验拒绝时强制同步镜像；输入法 profile 切换
  重建 TSF / IMM32 后端；宿主销毁只在仍持有焦点时清全局 TSF 状态；粘贴 / 赋值统一换行，
  方向键移动光标会跟随滚动；鼠标捕获在抬起 / 捕获丢失时必定释放。

### 阶段 3：独立窗口与旧 View

已完成（2026-12-08）：

- `app/mod.rs` 的 `EditHost` / `EditScrollOwner` 从 `TextHostWindow` 换成 `SelfDrawnTextHost`；
  滚动范围 / `set_scroll` / 焦点 / 事件仍走同一套接口。
- 删除 `crates/cloudime-ui/src/text_edit` 里整个 windowless RichEdit 实现（`mod.rs` 的
  `ITextServices` / `ITextHost` / TSF 适配、`text_store.rs`、`tsf.rs`），只保留 `numeric.rs`
  与自绘宿主；`EditHost` 公共 trait 也随之折叠为具体的 `SelfDrawnTextHost`。
- `CurrenWindow::edit_hosts`、对话框模态屏蔽、dialog 拖拽跟随直接收集 `Rc<SelfDrawnTextHost>`。
- 已知差异：渲染器没有字重 / 斜体 / 下划线 / 删除线，Lua `font_flag` 暂不生效。

### 阶段 4：cloudime-script

- `cloudime-script/src/window.rs` 继续输出 `Element::TextEdit` / `Element::TextBox` 作为布局 / 命中 / 滚动标记；
  宿主由 UI 侧决定（脚本窗口已自绘，独立窗口待迁移），Lua 侧不改。
- 保留 `get_text` / `set_text` / `focus` / 选区 / 数字模式 / 密码模式。
- 更新脚本窗口测试。

### 阶段 5：渲染器统一

已完成（2026-12-08）：

- `cloudime-ui` / `cloudime-script` / IDS / SSI / settings 的依赖与 `cloud_ui_render` 引用已切到 `cloud-ui-render`。
- `crates/cloudime-render` 已从 workspace 与磁盘删除。
- 为保持 RichEdit 宿主可编译，旧 `TextBox` / `TextEdit` / `TextEditPlacement` / `TextBoxScroll` / `SvgAlign` 暂时合并进 `cloud-ui-render`，作为迁移期兼容层。

待做：

- `cloud-ui-render` 里的 `TextBox` / `TextEdit` / `TextEditPlacement` / `TextBoxScroll` / `SvgAlign` 现在承担
  文本控件的布局 / 命中 / 滚动条标记，**不是** RichEdit 宿主；等脚本窗口 / 独立窗口找到等价元素后再删。
- 保留 `cloud-ui-render` 的候选窗 / 状态条 / `shape_text` API。

### 阶段 6：回归

- 全部 workspace 测试。
- 真机：候选窗、状态条、脚本窗口、独立窗口、内置对话框、IDS、SSI。
- 重点：IME 组合串、候选窗定位、选区颜色、滚动条、数值 / 密码模式。

## 8. 验证

- `cargo test -p cloudime-ui` / `-p cloudime-script` / `--workspace`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo fmt --all -- --check`
- 真机脚本窗口 `text_edit` / `text_box` 输入、选区、滚动、IME。
- 候选窗 / 状态条视觉回归。

## 9. 风险

- **RichEdit 语义差异**：换行、Tab、undo、右键菜单、输入法组合串需要逐项对齐。
- **选区 / 滚动**：旧 `TextBoxScroll` 使用整数 0–100 语义，新宿主是像素偏移，需要适配。
- **脚本 API**：Lua 文本变化 / 选区事件必须在自绘宿主里重新派发。
- **窗口分层**：RichEdit 是独立子窗口，自绘文本直接进 `Document`，需要确认裁剪、面板层级和输入法光标定位。
- **候选窗 / 状态条**：新渲染器 ListBox / 文本整形有改动，必须做视觉回归。

## 10. 退休

最终删除：

- `crates/cloudime-render`（已删除）
- `cloudime-ui/src/text_edit` 的 windowless RichEdit 模块（已删除；只留 `numeric.rs` 与 `self_drawn.rs`）
- `cloudime-ui/src/app` / `view` 的旧文本宿主（已改用 `SelfDrawnTextHost`）
- `cloudime-script` 对 `Element::TextEdit` / `TextBox` 的 RichEdit 依赖（Lua 侧只保留布局标记）

保留：

- `Document` / `Element` / `ListBox` / `SelfDrawingPanel` 等布局模型；`Element::TextEdit` / `TextBox`
  继续作为文本控件的布局 / 命中 / 滚动条标记（不再是 RichEdit 宿主）。
- `cloud-ui-render` 的候选窗 / 状态条 / `shape_text`。
- `cloud-ui-text::Editor` 作为唯一文本编辑核心。
