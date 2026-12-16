# 脚本接管并重绘候选窗口 / 悬浮工具栏 / 状态切换提示（计划）

状态：**仅记录为后续可能进行的计划，尚未实施**（2026-12-16）。

本文件整理目标、当前限制、需要改造的模块与分阶段方案，供后续排期时评估；当前代码与文档仍按现有脚本能力工作。
回滚参考点：输入法仓库 tag `backup-2026-12-15-script-runtime`（提交 `a7e52354`）。

## 1. 目标与非目标

目标：允许用户 Lua 脚本选择“完全接管”下列三类 Server 窗口的内容绘制与交互，而不仅是往内置布局里塞少量数据：

| 窗口 | 期望接管内容 |
|---|---|
| 候选窗口 | 整体布局、候选行/拼音行/Tip 行的绘制、自定义图标/颜色/字体、鼠标悬停/点击/滚轮/右键、显示/隐藏、尺寸与动画 |
| 悬浮工具栏 | 自定义按钮/图标/文本/布局、点击动作、显示隐藏、拖拽/贴边/全屏隐藏行为、提示文本 |
| 状态切换提示 | 显示内容、图标/文本/布局、时长、出现/消失动画、定位约束 |

非目标（至少第一阶段不做）：

- 不把候选生成、排序、组句、上屏等 Engine/Core 逻辑交给脚本；候选窗口的输入语义仍应由现有 Router / Engine 主导，除非以后单独设计“输入也完全交给脚本”。
- 不让脚本直接跑在 UI 线程或输入线程上；脚本仍受独立脚本线程、指令预算、超时和热加载约束。
- 不恢复已删除的旧 v1 元素表 / `set_content` / `update_content` 那一套脚本窗口 API；新能力必须建立在当前 AppLayout / CloudUI 和 ScriptWindow 宿主模型上。
- 不要求每个脚本都接管窗口；只有显式声明提供者的脚本才生效，其他脚本和内置界面照常工作。

## 2. 当前限制

### 2.1 候选窗口

当前链路：

```text
Router 生成 Frame
  → CandidateWindow::set_content(frame, badges)
  → RenderData + row 生成固定布局
  → SharedPainter（CloudUI renderer）绘制
  → UpdateLayeredWindow 显示
```

脚本目前能做的只有：

- `key` 返回 `commit` / `passthrough`，看 `highlight` / `app` 等载荷。
- `candidates` 返回 `order` / `display` / `adjust` / `notice` / `online` / `theme`。
- `cloudime.candidate.width()/height()`、`set_min_width`、`set_page_size`、`set_scale`、`redraw`。
- `cloudime.v_mode.register` 追加 V 模式候选。
- 全局主题 `cloudime.get_theme()` / `apply_theme()` 影响内置配色。

限制：

- `RenderData` / `row` 是 Rust 固定布局，脚本不能替换候选窗控件树、行样式、字体、图标、按钮、分页器、滚动/多列布局。
- 没有候选窗鼠标事件（hover / click / wheel / right click）回传脚本的通道。
- 脚本不能隐藏内置候选窗，也不能阻止内置候选项绘制；`notice` / `online` 只是固定位置的附加文本。
- 候选窗的显示位置、DPI、阴影、层级、高亮切换动画、折叠/展开过渡都在 `CandidateWindow` 内部固定实现。
- 使用 `in_process_candidates` 的宿主（UWP / Shell 等）在 TSF DLL 内用 GDI 自绘候选窗，数据来自 `Frame`；只在 Server UI 侧接管会导致这些宿主仍显示内置候选窗，或需要在协议中携带自定义场景 / 在该会话禁用进程内候选窗。
- 现有的脚本独立窗口是普通顶层窗口（`top_most = false`），候选窗在 topmost 层；脚本窗口不能通过叠加方式覆盖或伪装成候选窗。

### 2.2 悬浮工具栏

当前 `StatusBar` 完全由原生代码控制：

- 按钮来自 `data/icons-arrangement.cfg` 与 `status/icons/*.svg`。
- 按钮顺序、状态映射、Tooltip 由 `ui/status/arrangement.rs`、`placement.rs`、`tools.rs` 实现。
- 点击动作固定映射为 `StatusAction`（中英、全半角、标点、简繁、设置、下载词典、特殊字符等）。
- 位置持久化、贴边、全屏隐藏、`WM_NCHITTEST` / `MA_NOACTIVATE` 等由 `StatusBar` / `Placement` 处理。

限制：

- Lua 没有任何工具栏 API、事件或渲染入口；最多通过全局主题影响颜色。
- 不能增删按钮、改图标/布局/宽度、显示脚本文本或自定义面板。
- 不能接收点击/拖动/悬停事件，也不能动态隐藏/替换内置按钮。
- 没有读取和切换中英、Caps、全半角、标点、简繁等完整状态的动作 API（脚本只在部分事件载荷里看到状态）。
- 状态条在 `reconcile_status` 中按 `show_status_bar && ime_active && !disabled` 固定决定显隐。

### 2.3 状态切换提示

当前 `StatusTip`：

- 固定使用 `StatusIcons` 的前 4 个状态图标，按状态绘制。
- `show_status_change_tip` 只有 off / switched / all 三种配置。
- 1 秒后自动隐藏，窗口 `WS_EX_TRANSPARENT` 鼠标穿透，位置按光标/状态栏避让。

限制：

- 没有状态变化事件订阅，脚本不知道何时切换了哪些状态。
- 不能自定义文本/图标/控件、时长、动画、位置和尺寸。
- 不能替换或关闭内置提示（只能改全局配置关掉）。

## 3. 需要新增的公共能力

### 3.1 统一脚本 UI Surface / 场景协议

不要继续往 `ScriptActions` 的 `notice` / `online` / `theme` 字段上堆字段；建议新增一层与脚本窗口 AppLayout 平行的“脚本接管窗口场景”协议，内容包括：

- 场景根：尺寸约束、背景/圆角/阴影/点击穿透策略、可选动画。
- 控件/图元：矩形、圆角、文本（字体槽/字号/颜色/对齐/换行）、SVG/图标、图片、按钮/热区、列表/候选行；可复用 CloudUI / AppLayout 子集或定义精简只读 Document 场景。
- 每个可交互热区带稳定 id / action 名称，用于宿主命中测试并回传事件。
- 场景版本号 / 数据修订号：脚本只提交新场景，Host 线程负责缓存、测量、布局、光栅化和提交位图。

推荐先复用现有 CloudUI 的布局/绘制基础而不是新写渲染器：

- 如果采用 `AppLayout` 子集，可以复用 `crates/cloud-ui` 的布局/文本/主题能力，以及 `ui/script_host` 的线程边界。
- 候选窗口 / 状态条 / 状态提示都属于无激活、分层、锚定窗口，不能直接套普通 AppLayout 窗口的标题栏、激活和文本编辑行为；需要抽一个无窗口壳的 `SurfaceDocument` / 场景构建入口，或在 CloudUI 里增加专用 surface API。
- 任何 `cloud-ui` 公共 API 改动按 CloudIME 约定先在 `D:\Programming\RUST\CloudUI` 原型验证，再同步回本仓库对应 crate。

### 3.2 Provider 注册与生命周期

脚本需要一种声明“我接管某个 surface”的方式：

- 新 manifest 字段或专用注册 API（加载期声明，例如 `surface = "candidate" | "status_bar" | "status_tip"` / `cloudime.surface.register`），不与普通 `trigger_condition` 强绑定。
- 允许多个脚本竞争同一 surface 时定义优先级和冲突规则；只允许一个生效 provider，其他记录日志并回退内置。
- Provider 脚本报错、超时、禁用、删除、热加载时立即恢复内置 surface；旧 provider 的迟到事件/场景丢弃。
- 脚本 provider 需要常驻实例：候选窗 provider 可能每个按键都收到状态，状态条/provider 在状态变化时收事件；需要决定放入后台常驻 worker 还是专用脚本线程，避免阻塞输入。

### 3.3 事件与动作通道

需要定义从 Host/Router 到脚本 provider 的事件，以及从脚本回到 Host 的动作：

- 共同：`provider_mount` / `unmount`、显示/隐藏、DPI/缩放变化、主题变化、退出/禁用、错误回退。
- 候选窗：
  - 候选快照（候选列表 `text/display/pinyin/weight/kind`、高亮、分页、拼音/预编辑、组句模式、app、候选窗矩形、caret）。
  - 用户交互：鼠标进入/离开/移动/左键/右键/滚轮、点击候选/翻页/展开、键盘导航引起的选中变化（如果保留内置键盘语义）。
  - 脚本动作：提交候选、翻页、上屏文本、关闭候选窗、申请重画、打开其他脚本窗口等（需要避免与现有 key/commit 语义冲突）。
- 悬浮工具栏：
  - 状态快照（中英、Caps、全半角、简繁、标点、当前 app、是否输入态、是否全屏隐藏）、显示/隐藏、点击命中 id、拖动结束位置、悬停。
  - 脚本动作：切换输入状态、打开设置/下载/特殊字符、请求显示/隐藏/更新场景、拖动持久化等。
- 状态切换提示：
  - 状态变化事件（旧/新状态、changed items、anchor 光标矩形、状态栏矩形、DPI、捕获/丢失输入态）。
  - 脚本动作：返回场景/文本/图标、显示时长、是否穿透、定位偏好。

事件通道必须异步，不能让 UI 线程同步等脚本：

- Host 已有场景时直接绘制缓存；脚本处理事件后提交新场景（带 revision），Host 在下一拍应用。
- 涉及候选窗首帧/按键同步链路时，允许“先用上一次缓存场景，随后更新”，或只在视觉层接管并保留内置输入延迟要求；不能每帧 `recv_timeout` 等 Lua。

### 3.4 线程与性能约束

这是能否落地的核心，必须在设计阶段定死：

- 脚本继续在 `cloudime-script-main` / 后台脚本池 worker 上运行；UI 线程不执行 Lua，输入线程不等待渲染。
- 场景构建/测量在 UI 或 `MeasureService` 上做，脚本线程只提交数据；场景尺寸/命中结果由 Host 计算后随事件回传。
- 候选窗可能每个按键/鼠标移动都刷新，必须支持场景缓存、差量或节流，禁止每帧同步过脚本线程。
- 保证现有输入延迟：脚本 provider 超时/忙碌时不能阻塞 TSF KeyResult；候选窗必须可退回内置渲染。
- 保留现有指令预算与 timeout；大场景数据限制大小/控件数/图层数，防止脚本拖垮 UI 线程。

## 4. 三类窗口各自需要的改造

### 4.1 候选窗口

涉及文件：

- `apps/windows/server/src/ui/candidates/mod.rs`
- `apps/windows/server/src/ui/candidates/render_data.rs`
- `apps/windows/server/src/ui/candidates/row.rs`
- `apps/windows/server/src/ui/mod.rs`
- `apps/windows/server/src/dispatch/script.rs`、`script_auto.rs`、`script_host.rs`、`mod.rs`
- `crates/cloudime-script/src/runtime.rs`、`window.rs`、`lib.rs`
- 若支持进程内候选窗：`apps/windows/tsf/` 候选窗绘制与 `crates/cloudime-platform/src/protocol/` 的 `Frame` 扩展

要做的事：

1. 决定“接管”的范围：
   - **视觉接管**：仍由 Router/Engine 生成候选与处理按键提交，脚本只接管候选窗整个视觉和鼠标热区（点击仍需映射成选择/翻页/提交动作）。
   - **视觉 + 鼠标交互接管**：脚本接收候选窗鼠标/滚轮/右键并返回动作；键盘仍走现有 TSF/Router 路径。
   - **完全输入接管**：连键盘选择、分页、鼠标选词都交给脚本；这会显著扩大协议和状态边界，建议不作为第一阶段。
2. 为 `CandidateWindow` 增加 `RenderMode::BuiltIn | RenderMode::Script`：
   - 内置模式保持现有 `RenderData` 路径完全不变。
   - 脚本模式接收 Provider 的 declarative scene，由 Host 测量/布局并以相同的 layered window 提交；保留位置锚定、DPI、阴影、显示/隐藏、全屏抑制、过渡动画外壳，但内容由场景决定。
   - 场景变化需要沿用或替代现有的 `set_content` 去重/过渡帧逻辑。
3. 在 `CandidatesSink` / `UiCommand` 增加脚本场景更新与鼠标事件通道；`CandidateEvents` 增加 hover/click/wheel/right-click 的脚本事件来源。
4. 暴露完整候选状态快照给 provider（不能只靠 `candidates` 的 `candidate_context` 触发），并定义候选动作回传（select/commit/page/redraw/close）。
5. 处理 `in_process_candidates`：
   - 方案 A：provider 激活时该会话禁用进程内候选窗，统一使用 Server 侧脚本候选窗。
   - 方案 B：扩展 `Frame` / 协议，把脚本场景或场景 id 传给 DLL，由进程内候选窗绘制；改动大、需要 DLL 版本同步。
   推荐先 A 并记录可观测警告，B 作为后续优化。
6. 兼容性：没有 provider / provider 加载失败 / provider 卸载时立即切回 `BuiltIn`。

### 4.2 悬浮工具栏

涉及文件：

- `apps/windows/server/src/ui/status/mod.rs`、`arrangement.rs`、`placement.rs`、`tools.rs`、`tooltip.rs`
- `apps/windows/server/src/ui/mod.rs`、`ui/command.rs`
- `apps/windows/server/src/dispatch/status/mod.rs`、`status/view.rs`、`status/sink.rs`
- `crates/cloudime-script/src/runtime.rs`、`lib.rs`

要做的事：

1. 在 `StatusBar` 之上增加脚本 provider 模式：内置图标配置作为 fallback；脚本模式使用场景渲染，窗口拖动/贴边/全屏隐藏/层级/DPI 等仍由 `StatusBar` 与 `Placement` 统一负责，避免每个脚本重复实现 Win32 细节。
2. 定义状态栏事件与动作 API：
   - 事件：状态快照、点击某个热区、拖动结束、显示/隐藏、DPI 变化、hover/leave（tooltip 可由场景或工具提示提供）。
   - 动作：切换中英、全半角、简繁、标点、Caps 对应行为（或至少暴露状态切换接口供脚本调用），打开设置/下载/特殊字符，更新位置，隐藏工具栏。
3. 读取状态完整接口：目前脚本无法直接拿到全部状态，需要新增 `cloudime.status.current()` 或随事件提供；避免让脚本通过 `get_curr_config()` 猜。
4. 保留 `status_pos` 持久化、全屏隐藏、`show_status_bar` 开关与 `ime_active && !disabled` 显隐条件；脚本只能决定“内容/可交互热区”，不能破坏这些系统行为。
5. 点击命中由场景热区 id 驱动，未命中区域保持原窗口拖动/穿透/不抢焦点行为；确保 `MA_NOACTIVATE` 与 `WM_NCHITTEST` 不退化。

### 4.3 状态切换提示

涉及文件：

- `apps/windows/server/src/ui/status_tip/mod.rs`
- `apps/windows/server/src/ui/mod.rs`、`ui/command.rs`
- `apps/windows/server/src/dispatch/status/mod.rs`、`status/sink.rs`
- `crates/cloudime-script/src/runtime.rs`、`lib.rs`

要做的事：

1. 在 `check_status_tip` 判定状态变化时，将变化摘要（old/new、changed items、caps、anchor、status rect、DPI）发给状态提示 provider。
2. `StatusTip` 增加脚本场景模式：默认 1 秒生命周期、位置避让约束、鼠标穿透仍由 Host 控制；脚本可返回场景、文本/图标，覆盖显示时长与锚点偏好（限制在合理范围）。
3. Provider 缺失/超时/报错回退现有前 4 图标提示；`show_status_change_tip = off` 时仍按配置完全关闭。
4. 保持 `WS_EX_TRANSPARENT` / `MA_NOACTIVATE` / 自动隐藏计时器，不允许状态提示抢焦点或阻塞输入。
5. 这个面改动最小，适合作为第一个验证 declarative scene 协议的试点。

## 5. 其他需要同步修改的地方

- `crates/cloudime-script`：
  - 场景数据结构（Lua table ↔ Rust scene JSON/struct，类似 `window.rs::lua_data` 但限制更严格）。
  - Provider 注册 API、场景版本、事件载荷、动作表解析、预算/超时、加载期注册校验。
  - runtime 注册表记录 provider 归属脚本实例 id；热加载时释放旧 surface。
- `crates/cloudime-platform`：
  - 若走进程内候选窗方案 B，需要扩展 `protocol`（`Frame` 或独立自定义场景消息），并同步 `PROTOCOL_VERSION` 与 DLL。
  - 若只走 Server 方案 A，则不需要改 TSF 协议。
- `apps/windows/server/src/ui/script_host`：
  - 可参考已有的 AppLayout 宿主线程、窗口表、事件回传模型；但候选/状态条/状态提示是独立窗口线程资源，不一定能直接复用 `AppHost` 的普通窗口生命周期。优先复用场景构建/测量和线程通信模式，窗口外壳仍留在 `ui/candidates` / `ui/status` / `ui/status_tip`。
- `crates/cloud-ui` / `cloud-ui-render`：
  - 如需要 headless 场景布局/渲染入口或自定义 surface API，先在 `CloudUI` 原型验证，再同步到本仓库；不要为脚本直接暴露无约束的底层绘制命令。
- 文档与示例：
  - `lua.md`（脚本作者 API）
  - `Scripts/template.lua`（清单/注册骨架）
  - `docs/design/script.md`（触发、事件、动作、窗口）
  - `docs/design/windows.md`（窗口模型、surface）
  - `docs/notes/crate-notes.md`（实现要点）
- 配置/设置页：
  - 是否需要在设置页展示当前脚本 provider、启停开关、错误回退状态；最小方案可只通过 `[script] disabled` 和日志处理，不新增配置。

## 6. 分阶段建议

### Phase 0：设计决策与原型（不接正式入口）

- 定 surface 场景格式：复用 AppLayout 子集 vs 独立精简 scene。
- 定候选窗“视觉接管 / 鼠标接管 / 完全输入接管”三档边界。
- 定 `in_process_candidates` 策略（先方案 A 禁用回退，还是扩协议）。
- 用 CloudUI prototype 验证 headless/无激活 layered surface 渲染、热区事件、DPI、阴影。
- 明确性能预算（每帧/事件延迟、场景大小、重画频率）。

### Phase 1：通用 Surface 基础设施 + 状态切换提示试点

- 定义 provider 注册、场景提交/回退、事件通道、错误恢复。
- 在 `StatusTip` 接入脚本场景模式并保留内置 fallback。
- 验证状态变化事件、定时隐藏、穿透、位置避让、热加载。

### Phase 2：悬浮工具栏

- 接入状态栏 provider 模式、热区点击、状态读取/切换 API。
- 保留拖动/贴边/全屏隐藏/位置持久化。
- 保证内置 `icons-arrangement.cfg` 在没有 provider 时行为不变。

### Phase 3：候选窗口

- 先做 Server 侧候选窗脚本视觉接管（`RenderMode::Script` + 鼠标事件），保留内置输入语义。
- 处理 `in_process_candidates`（方案 A 禁用回退 / 方案 B 协议扩展）。
- 全量性能/延迟/回退/热加载验收。

### Phase 4：完善与文档

- provider 冲突策略、设置页展示（可选）、场景限制/防滥用、错误日志。
- 更新 `lua.md` / `template.lua` / design / crate-notes，补示例脚本与回归测试。

## 7. 验收要点与风险

验收最低要求：

- 没有 provider 时，三类窗口的现有行为、配置、性能与视觉完全不变。
- provider 启用后，三类窗口可由脚本重绘并接收对应交互；provider 报错、超时、禁用、热加载、删除后自动恢复内置界面。
- 候选窗接管不阻塞 TSF 输入延迟；高频按键/鼠标移动下场景更新有节流/缓存，不出现输入线程等待 Lua。
- `in_process_candidates` 宿主行为明确且无旧帧残留/重复窗口。
- DPI、多屏、全屏隐藏、阴影、窗口定位、鼠标穿透、状态条拖动等系统行为保持正确。
- 更新全部相关文档与回滚路径。

主要风险：

- **性能与线程**：候选窗是高频路径，任何同步场景往返都会放大输入延迟，必须声明式缓存 + 异步更新。
- **输入语义归属**：视觉接管与输入接管边界不清会导致候选状态和 Engine 状态不一致。
- **进程内候选窗**：跨 DLL 协议改动成本高，且老 DLL 兼容需要协议版本控制。
- **API 面积与安全**：场景协议过大等于重开旧元素表；建议严格限制控件/字段，复用现有 AppLayout/CloudUI 并有大小与数量上限。
- **多脚本竞争**：provider 冲突、热加载顺序和回退需要单独定义规则。
