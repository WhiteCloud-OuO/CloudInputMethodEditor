# SSI 迁移到 Cloud UI AppLayout（2026-12-23）

状态：阶段 0–4 已完成（CloudUI 扩展 + 同步回本仓库 + SSI 改成 `app.json` + `SsiApp` 后端；旧 `ui.rs` / `app/chrome.rs` 已删；全量测试、clippy、fmt 通过，已部署本机并启动冒烟）。方案 B：先在 CloudUI 主仓库扩展 AppLayout / 控件，再同步回本仓库，最后把 SSI 改成纯 `app.json` + Rust 后端状态，不再有 `custom` 自绘节点或手写 `Document`。

## 1. 目标

- `apps/windows/ssi` 的界面结构全部写在 `src/app.json`，Rust 只保留 `Application` 状态、事件处理、数据来源（`pages/glyphs/styles.tsv`）、输入注入、剪贴板、日文变体与花体转换逻辑。
- SSI 中删除手写 `Document` / `Element` / `Region` 的绘制层（`ui.rs`、`app/chrome.rs`），改用 Cloud UI 标题栏、`button_slide_rail`、`text_edit`、`text_button`、`label`、`panel`、`tile_grid` 等内置节点。
- 迁移后保持现有行为与外观：7 个页面、546 个符号、日文变体切换、制表符页字体槽、符号左键输入/右键复制/悬停码位、13 种花体样式、输入框在花体页临时激活并聚焦、`✿` 与 13 种样式不倒退。
- Cloud UI 的扩展先在 `D:\Programming\RUST\CloudUI` 实现、测试、写文档（含 demo 验证），再同步到本仓库 `crates/cloud-ui`。

## 2. 非目标

- 不修改 Server / TSF / 协议 / 输入法核心。
- 不迁移 IDS、设置页或脚本窗口。
- 不改变 `apps/windows/ssi/assets/*.tsv` 的数据格式与数量；不重新生成旧 VFB 数据。
- 不把 SSI 的数据逻辑（kana / fancy / inject）搬进 Cloud UI。

## 3. 基线

- SSI 当前入口：`apps/windows/ssi/src/main.rs`；窗口、标签栏、网格、花体页都在 `src/app/mod.rs`；手绘小部件在 `src/ui.rs`、`src/app/chrome.rs`。
- 当前 UI 使用 `TextEditField`（`src/app/mod.rs` 的 `input_field`）单独同步 IME/焦点；AppLayout 的 `text_edit` 已有自绘编辑框、IME preedit/commit、`layout.focus`。
- CloudUI 现成能力：`WindowOptions` / `layout.window()`、`title_bar`、`button_slide_rail`、`text_button`、`text_edit`、`label`、`text_block`、`panel`、`flex/grid/responsive`、`LayoutEvent`、`data` 绑定。
- 当前缺口（实现依据）：
  - `AppLayout` 没有适合 SSI 的数据驱动方格；`custom` + `self_drawing_panel` 只是动态内容例外，方案 B 不使用。
  - `text_button` JSON 只有 `type/name/text/enabled`，不能逐节点设置字体大小、颜色、选中态。
  - `label` 的 `color`/`size`、`button_slide_rail` 的 `text_size` 不支持数据绑定；`button_slide_rail` 的 `padding` / `gap` / `radius` / `thumb_inset` 未暴露。
  - `AppLayout` 没有 hover / right-click 的控件事件，也没有公开的 `blur` 清焦点接口。

## 4. 兼容与状态归属

- `AppLayout` 继续拥有：`button_slide_rail` 选中项、`text_edit` 编辑状态/焦点/IME、列表/弹出窗状态、输入框文本同步。
- SSI 后端继续拥有：当前页、当前花体样式、输入框文本（`TextChanged` 回写）、结果、kana 模式、状态行消息、目标窗口句柄、`pending_activate`。
- `tile_grid` 的 `selected` 由数据控制（后端在 data 中给出每项布尔值），点击只发事件，不在控件内部保存选中项；`hovered` 只用于绘制和事件通知。
- 旧路径：迁移完成后删除 `src/ui.rs`、`src/app/chrome.rs`、`TextEditField` 字段与手写 `Document`；保留 `data.rs` / `fancy.rs` / `kana.rs` / `inject.rs` / `fonts.rs` / `theme.rs`。

## 5. TDD Route

`TDD Route: auto — strict`

- 决策：`strict`。
- 权威：新增 CloudUI 公共 JSON schema / `LayoutEvent` / 控件行为，且涉及 SSI 跨仓库迁移，属于契约与共享核心变更。
- 测试姿态：每个 CloudUI 扩展先写解析 / 绑定 / 布局 / 命中 / 事件测试，再接入 SSI；SSI 加 `app.json` 数据校验与关键行为测试。
- 验证命令：CloudUI 仓库与 CloudIME 仓库各自跑 fmt / clippy / workspace tests；最后本机部署做 UI 回归。

## 6. 实施步骤

### 阶段 0：定契约与骨架（CloudUI 主仓库）

1. 记录 `tile_grid`、`text_button` 新字段、`LayoutEvent` 新事件的 JSON / Rust 契约到 `CloudUI/docs/design/app-layout.md`（必要时新建 `docs/design/tile-grid.md`），并更新 `BasicRules.md` 相关约定（如影响）。
2. 在 `crates/cloud-ui/src/lib.rs` 导入/导出新类型；确定 `TileGrid` 模块放在 `crates/cloud-ui/src/view/tile_grid.rs`，符合目录/文件组织规范。
3. 明确 `tile_grid` 数据项形状（初稿，编码前在 CloudUI 落测试）：
   - 节点字段：`type: "tile_grid"`、`name`、`items: "{{path}}"`、`grid_width`、`grid_height`、`tile_size`（均支持数字或数字绑定）、`padding`、`text_size` 可选。
   - 数据项：`{ "text": "...", "x": 0, "y": 0, "slot": "candidate" | "item_number", "selected": false, "kind": "glyph" | "control" }`。
   - 控件按 `grid_width/grid_height` 等比缩放并居中；按项 `x/y` 布局；`kind` 控制普通格子（背景 `background`，悬停 `surface_alt` + 强调色描边，字号随格宽）与右侧控制按钮（`surface_alt`，选中 `accent/accent_text`，字号较小）。
   - 事件：左键 `TileGridClicked { name, index }`，右键 `TileGridSecondaryClicked { name, index }`，悬停变化 `TileGridHovered { name, index: Option<usize> }`。

### 阶段 1：CloudUI 基础设施扩展（CloudUI 主仓库）

4. **`text_button` 逐节点样式与选中态**
   - 扩展 `app_layout.rs` 的 `Node::Button` 允许字段：`font_size`、`background`、`hover_background`、`text_color`、`hover_text_color`、`selected`（bool 或绑定）、`selected_background`、`selected_text_color`；颜色字段支持主题 token 与 `#RRGGBB/#AARRGGBB`。
   - `build_node` 解析 `selected` 并写入 `ButtonStyle`；缺省颜色继续走 `theme.button()`；`enabled` 语义保持。
   - 测试：JSON 解析、主题 token、选中态绑定翻转、禁用/悬停颜色、严格字段校验。

5. **新增 `tile_grid` 视图控件与 AppLayout 节点**
   - 在 `view/tile_grid.rs` 实现 `View::tile_grid(name, style, items)`：自绘背景/格子/文字/选中/悬停，按 `FontSlot` 选字体槽，登记每格区域（`规则：区域名 `"{name}#{index}"`），通过 `View::pointer` 计算悬停。
   - 在 `AppLayout` 增加 `Node::TileGrid`、`TileItemSpec`、`BindingList<TileItemSpec>` 数据绑定与 `validate_data` 支持；每帧从 data 解析 items；项文本/字段类型错误按严格校验报错。
   - 在 `LayoutState` 保存上一帧各格矩形/当前悬停项；`handle_at` 处理：
     - 左键 `RegionClicked` → `LayoutEvent::TileGridClicked`；
     - 右键 `MouseButton::Right` 松开 → `LayoutEvent::TileGridSecondaryClicked`（不干扰 text_edit 右键菜单）；
     - `MouseMoved/MouseLeft` → 悬停变化时 `LayoutEvent::TileGridHovered`。
   - 测试：几何缩放/居中、数值/整页 items 绑定、字体槽、点击/右键/悬停事件、指针离开清除悬停、空列表、严格校验错误。

6. **补齐少量 AppLayout 绑定/外观字段**
   - `label` / `text`：`size`、`color`、`font_family` 支持 `{{path}}` 绑定（用于状态行的强调色 / 字号等）；`text_block` 同步 `color`/`size` 绑定如适用。
   - `button_slide_rail`：JSON 暴露 `padding`、`gap`、`radius`、`thumb_inset`；`text_size` 支持数字绑定（SSI 在窄窗口按宽度动态缩小字号）。
   - 新增 `AppLayout::blur()`（清文本与控件焦点并发对应 `TextFocusChanged`/`FocusChanged`）或等价公共方法，供 SSI 离开花体页时释放输入框。
   - 若 SSI 输入框外观与现有 `Theme::text_edit()` 有差异，优先在 SSI 构造的 `Theme` 上覆盖 `input_height` 等；仍无法表达时再补 `text_edit` 的节点级外观字段（避免无依据扩 API）。
   - 测试：绑定校验/缺失报错、动态 `text_size`、blur 后焦点事件、`button_slide_rail` 解析字段。

7. **CloudUI 文档与演示验证**
   - 更新 `D:\Programming\RUST\CloudUI\docs\design\app-layout.md`（节点表、`text_button` 字段、`tile_grid`、新 `LayoutEvent`、焦点与绑定说明）与相关设计文档。
   - 在 `apps/cloud-ui-demo` 增加最小演示/手动验证（或现有 demo 页面嵌入一个 `tile_grid` + 样式按钮组），确认 hover、选中、右键事件与缩放。
   - CloudUI 仓库跑：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --locked`；按约定在 CloudUI 提交 scoped commit。

### 阶段 2：同步 CloudUI 到 CloudIME

8. 将 CloudUI 相关改动同步到 `crates/cloud-ui`（以及如涉及的 `cloud-ui-render`/`cloud-ui-core`/`cloud-ui-text`）：按内容合并，保留本仓库 IME 集成差异，不覆盖未提交的无关改动。
9. 更新 `docs/notes/crate-notes.md` 的 CloudUI 同步记录；在本仓库跑 fmt / clippy / 对应 crate 测试，确认同步无回归。

### 阶段 3：SSI 迁移

10. **新增 `apps/windows/ssi/src/app.json`**
    - `window`：标题「特殊字符输入器」，`size: [620, 700]`，`minimum_width: 540`，`minimum_height: 580`，`title_bar: true`，`show_close: true`，`show_maximize: false`，`show_minimize: false`，`allow_resize: true`，`corner_radius: 12`，背景随主题（不写死 `background`）。
    - 根 `page`：`padding: 16`，纵向布局：
      - `button_slide_rail` 名 `tabs`，7 个标题，`width: "100%"`、`height: 30`、`text_size: "{{tab_text_size}}"`、`padding: 3`、`gap: 2`；
      - 内容面板（`grow: 1`，`background: "surface"`，`radius: 12`，`padding: 12`）内按 `visible` 切换：
        - 符号页：`tile_grid` 名 `glyphs`，`items: "{{glyphs}}"`，`grid_width`/`grid_height` 绑定全局 `grid_box`（456 × 403），`tile_size` 28；
        - 花体页：标签、`text_edit` 名 `ssi.input`、4 列 `grid` 的 13 个 `text_button`（`style-0`…`style-12`，文本 `{{style_labels.N}}`，`selected: "{{style_selected.N}}"`，`font_size: 15`，颜色用主题 token）、结果行（只读 `text_block` 单行省略号 + `copy` 按钮）。
      - 底部状态 `label`：文本 `{{status}}`，`color: "{{status_color}}"`，`size: 12`。
11. **重写 `apps/windows/ssi/src/app/mod.rs` 后端**
    - `main.rs` 解析 `app.json`（`AppLayout::parse(include_str!("app.json"))`），从 `layout.window()` 取 `WindowOptions`，再设置 `top_most`、`no_activate`、`shadow`、`render_settings`、`icon` 等；主题仍走 `theme::load()`，必要时覆盖 `input_height: Some(34.0)`。
    - `SsiApp` 保存 `layout: AppLayout`、数据状态与目标句柄；删除 `input_field`、`ui`/`chrome` 模块引用；`Application::update` 调 `layout.update(ctx)` 处理 `LayoutEvent`：
      - `ButtonSlideRailSelectedIndexChanged`（`tabs`）→ `set_page`；
      - `TileGridClicked` / `TileGridSecondaryClicked` / `TileGridHovered`（`glyphs`）→ 符号输入/右键复制/悬停状态；
      - `ButtonClicked` → `style-N`、`copy` 等；
      - `TextChanged` → `input` 与 `result` 刷新；
      - 花体页切换：入页 `ctx.set_no_activate(false)` + 延迟激活 + `layout.focus("ssi.input")`，离页 `ctx.set_no_activate(true)` + `layout.blur()`。
    - 保留原始 `AppEvent::MouseMoved/MouseLeft` 仅用于 `view.pointer(x, y)`（悬停态）；不再维护 `glyph_rects`。
    - `Application::view` 构造 `data`（页切换布尔、`tab_text_size`、当前页规范化 glyph items、kana 显示/选中、13 个样式标签/选中、输入、结果、状态文本/颜色）并调 `layout.build`；不再手工创建 `Document`。
    - `data.rs` 的全局 `grid_box` 坐标归一化到相对原点（`x - min_x`、`y - min_y`）；`fancy::label` / `kana::apply` 逻辑复用；补充 `app.json` 数据校验测试（`layout.validate_data(&data)`）。
12. **删除旧绘制层并更新文档**
    - 删除 `apps/windows/ssi/src/ui.rs`、`apps/windows/ssi/src/app/chrome.rs`，清理 `mod.rs` 中 `Document` / `Element` / `Region` / `FontSlot` 引用与旧测试。
    - 更新 `apps/windows/ssi/assets/README.md`、`docs/user/tools/special-symbols.md`（若界面行为/文案有可感知变化）和 `docs/notes/crate-notes.md` 的 SSI 章节（AppLayout 迁移、tile_grid 字段、13 样式与 JSON 同步注意）。
    - 保持 `glyphs.tsv` 的 `✿` 与 13 行 `styles.tsv` 不变；测试中继续断言数量与字符。

### 阶段 4：验证与收尾

13. CloudIME 仓库检查：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`$env:CLOUDIME_UIACCESS=0; cargo test --workspace --locked`（至少 `cargo test -p cloudime-windows-symbols --locked`），按需检查 32 位 target。
14. 本机部署 `powershell -NoProfile -ExecutionPolicy Bypass -File apps\windows\scripts\push-local.ps1 -SkipExplorer`，手动回归：
    - 启动、置顶、不抢焦点时点击符号注入到目标程序；标题栏关闭；
    - 7 个标签点击 / 滚轮切页；窄窗口标签字号缩小；
    - 符号 hover 状态码位、左键输入、右键复制；日文假名三态显示/隐藏与选中态；制表符页宋体-PUA 字体；
    - 花体页窗口允许激活并聚焦输入框、IME 输入、13 样式切换与选中态、结果截断与复制；离开花体页恢复不抢焦点；
    - 当前已修复的滚轮切页滑块即时跟随不回归（Cloud UI 内部 View 动画仍被最终 `Document.animating` 传播）。
15. 检查无旧路径残留：SSI 无 `Document::empty`、无 `Element::`、无 `Region::new`、无 `custom` 节点、无 `TextEditField`；表单数据 TSV 仍是唯一数据源。

## 7. 验证与风险

- 风险 1：CloudUI 与 CloudIME 均有未提交本地改动，跨仓库同步需按文件内容合并，不能整目录覆盖；CloudUI 先形成 scoped commit，再同步。
- 风险 2：`tile_grid` 事件与 `AppLayout` 现有 left click / text_edit 右键菜单路径相交，需用测试锁定：右键落在编辑框 vs 格子的分流、hover 离开清除、点击事件只发一次。
- 风险 3：SSI 切到花体页时 `text_edit` 第一帧才建出来，`layout.focus` 需要在节点存在后的下一帧重试并 `request_redraw`；离开时用 `blur()` 防止后台继续收 IME。
- 风险 4：`styles.tsv` 数量与 `app.json` 的 13 个 `style-N` 按钮是静态对应关系；用 `validate_data` / 单元测试保证数据缺项会直接暴露。
- 风险 5：主题由 IME 候选主题映射，JSON 颜色优先使用 CloudUI 主题 token；`button_slide_rail` 颜色若未暴露 token 则沿用 `Theme::button_slide_rail()` 默认值，避免写死 hex 与主题脱节。
