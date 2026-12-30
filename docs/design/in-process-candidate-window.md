---
title: 进程内候选窗Rz-band 宿主 / 全屏游戏）
---

2026-12-12。TSF DLL 在宿主进程里自绘候选窗，补上 Server 的 uiAccess 分层窗盖不住的那一层。
参考青简 `apps/windows/tsf/src/com/candidates/` 与 `docs/design/candidate-ui.md`。

## 0. 术语

- **常规候选窗口**：Server 进程里由 cloud-ui 渲染的 uiAccess 分层窗R`server/src/ui/`）。普通桌面应用默认用它；
  有圆角、阴影、主题皮肤与配置字体，以及完整的鼠标交互。
- **特殊候选窗口**：TSF DLL 在宿主应用进程内用 GDI 画的候选窗R`apps/windows/tsf/src/com/candidate_window/`）。
  给开始菜单 / 任务栏搜索这类高 z-band 系统界面宿主与 `[candidate] in_process_programs` 名单里的程序用；
  外观是直角、无阴影、1 物理像素角标色边框，功能上尽量向常规候选窗口看齐R角标、序号样式、拼音行与光标、
  翻译 Tip、在线翻译、页码、辅助码、主题配色与配置字体，见 §6）。两者共用同一份 `Frame` / 选词链路，
  只是渲染方不同。

## 1. 要解决什么

CloudIME 的候选窗一直是 **Server 进程里的 uiAccess 分层窗**R`server/src/ui/layered`）：普通桌面应用、
UWP / 商店应用都盖得住，主题皮肤也只在那里画。有两条路它盖不住 / 画不出：

1. **高 z-band 宿主**：开始菜单R`StartMenuExperienceHost.exe`）、任务栏搜索RWin11 `SearchHost.exe` /
   `SearchExperienceHost.exe`，Win10 `SearchApp.exe` / `SearchUI.exe`）、Shell 浮层R`ShellExperienceHost.exe` /
   `ShellHost.exe`）、`TextInputHost.exe`、`ApplicationFrameHost.exe`。这些窗口的 z-band 比普通顶层窗高。
2. **声明 UI-less 又不画的宿主**R部分无边框全屏游戏 / 引擎）：`BeginUIElement` 回
   `pbShow=FALSE` 后宿主自己不画，现有 P1 按规范语义不兜底，结果完全没有候选。

这条路线：**DLL 用 GDI 在宿主进程里画一扇分层窗，owner 设成宿主 HWND**。分层窗跟宿主同一合成层，
z-band 跟着宿主走；Server 仍然负责排序、上屏、选词状态，只是不再摆自己那扇窗。

## 2. 与现有 UI-lessRP1）的关系

`docs/design/game-compat-tsf-uielement.md` 的 P1 让宿主**读候选串自己画**；本条是让 DLL **替宿主画**。
两者互斥，优先级：

| 宿主状态 | 候选窗由谁画 |
|---|---|
| 系统界面宿主 + `in_process_candidates = true` | DLL 进程内窗R本条；宿主回 `pbShow=FALSE` 时也不让位——搜索 / 开始菜单并不自己画） |
| 程序在 `in_process_programs` 名单里 | DLL 进程内窗R本条；同上，UI-less 游戏只是不显示系统元素） |
| `host_draws`，且不在以上两类 | 宿主RP1，DLL 只交 UIElement） |
| 其余 | Server 的 uiAccess 窗R不变） |

进程内窗建不出来R建窗 / 贴图失败）时退回 Server 窗：宁可被盖住，也好过完全没有候选。

## 3. 数据流

```
按键 → Server 回 Frame
        ├─ DLL 缓存最新帧RUiElementState.frame）
        ├─ report_caret 量到光标矩形
        ├─ 判定宿主 / 程序是否走进程内自绘
        ├─ 是：同步刷新进程内窗R位置 + 内容），并给 Server 发 HideCandidates
        └─ 否：照旧 PositionCandidates，Server 摆自己的窗
```

- **不新开 IPC**：帧仍走 `KeyResult` / `Update` / `Poll`，选中仍走 `UiElementAction`
  R`Select(index)` → `Finalize`，右键 `Abort`），与宿主 UIElement 同一条链路；上屏文本仍由
  轮询那一拍写文档R`Shared::take_ui_commit`）。
- 进程内路径**不报 `PositionCandidates`**，每帧补一条 `HideCandidates` 让 Server 收起它那扇
  R`HideCandidates` 会清 `last_rect`，顺带避免旧位置被复用）。
- 组句结束 / 失焦 / 停用 / 断线：`Shared::end_composing` / `reset` 收起窗口；`reset` 直接释放窗口
  R换宿主时重建）。

## 4. 配置与协议

- `[candidate] in_process_candidates = true`：系统界面宿主自动走进程内自绘R设置页名字：**使用文本服务框架绘制候选窗口**）。
- `[candidate] in_process_programs = [...]`：程序名单Rexe 文件名，不区分大小写），给无边框全屏游戏用；
  同时固定带上 Windows 10 / 11 系统界面宿主：`SearchApp.exe` / `SearchUI.exe` / `SearchHost.exe` /
  `SearchExperienceHost.exe` / `StartMenuExperienceHost.exe` / `ShellExperienceHost.exe` / `ShellHost.exe` /
  `TextInputHost.exe` / `ApplicationFrameHost.exe` / `SystemSettings.exe`R`DEFAULT_IN_PROCESS_PROGRAMS`）。
  新用户由配置模板一次写全；老配置打开设置页时把缺的补进名单并写回，这 10 项在页面上只能关开关、不能删除
  R删 = 关掉，记进 `in_process_disabled`）。
- `[candidate] in_process_disabled = []`：名单里被设置页每行开关关掉的程序；`InputSettings.in_process_excluded`
  通知 DLL 连系统界面宿主的自动判断也不走，交回 Server 画。
- `InputSettings` 新增三项R协议 **27**）：
  - `in_process_candidates: bool`；
  - `in_process_for_app: bool`RServer 按会话 exe 名对照名单）；
  - `candidate_style: CandidateStyle`：候选 / 拼音 / 序号 / Tip 字族、字号R点）、字重、背景 / 文字 / 高亮 / 高亮文字 /
    序号 / 高亮序号 / 角标 / 页码 / 边框 / 拼音 / 拼音光标 / Tip 注解 / 额外内容色RARGB）、圆角 / 内边距 / 行距、最小宽度、
    展开网格每格最大宽度、紧凑横排、竖排自动反向、序号写法。
- 样式来源：Server 侧 `RouterConfig::candidate_style()` 读当前主题R含脚本临时主题）的
  `CandidateTheme`，字体族 / 字号取 `[candidate]` 的 `candidate_font` / `pinyin_font` / `item_number_font`；
  1 物理像素边框用主题里的**角标色**R`candidate.badge`）。TSF 进程读不到用户主题目录RAppContainer 更读不到），
  所以这些都随 `InputSettings` 下发；DLL 只负责按字族建 GDI 字体，没装该字族时由 GDI 回退。

## 5. 窗口

- `apps/windows/tsf/src/com/candidate_window/`：
  - `mod.rs`：窗口生命周期、`place`R光标下方，放不下翻上方，上下都放不下摆到光标左右侧，最后夹进工作区）；
  - `paint.rs`：GDI 字体 / 布局 / 落笔R竖排、横排、`columns > 0` 的网格、拼音行与光标、页码、Tip 分段、辅助码）；
  - `canvas.rs`：top-down 32bpp DIB + `UpdateLayeredWindow`；**直角矩形、无阴影**R`radius = 0`，不补圆角 alpha）；
  - `host.rs`：Shell 进程名单R当前进程名 + 视图窗口所属进程名各算一次）、工作区、DPI。
- 样式：`WS_POPUP`，`WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`，owner = 宿主 HWND。
  `WM_MOUSEACTIVATE` 回 `MA_NOACTIVATE`。
- 每线程一扇窗RSTA 单线程，放在 `composition::Shared` 里）；换宿主重建。
- 外观：直角矩形、1 物理像素边框R角标色）、无阴影；竖排高亮条与常规候选窗口一致，铺满整行
  R左右各缩进半个内边距），不是只包住候选文字；横排 / 网格仍按格子宽度高亮。
  **右侧有面板时Ru 模式键位映射 / V 模式说明）**，竖排高亮条改成距窗口左沿 4 物理像素、距分隔线也是
  4 物理像素，两边留白一样宽。
- 宽度：按常规候选窗口那套算——候选项内容宽与 `[candidate] candidate_box_minimum_width`
  的最小宽度取大者R`CandidateStyle.min_width`），不再用固定的 120。
- 摆位：贴光标下方；下方放不下翻上方；上下都放不下时按常规窗口那套摆到光标左 / 右侧R`Placement::Side`），
  左右也放不下才贴边裁掉。竖排反向只认“落在光标上方”。
- 竖排反向排列：窗口摆到光标上方且 `[candidate] auto_reverse_candidate_order` 开着时，候选 1 在最下面
  R贴近光标），往上递增；拼音行也移到底部，Tip / 页码那一行放到最上面，与常规窗口一致。
- 键盘切换高亮：候选高亮条在 120ms 内从旧位置滑到新位置R16ms 定时器重画），与常规窗口的
  `HighlightAnimation` 观感一致；换页 / 窗口尺寸变化时直接跳过去，不跨页滑动。
- 帧刷新：按键那一拍由 `KeyResult.frame` 直接画；脚本异步回来的在线翻译 / 提示没有按键可搭，靠 DLL
  每 80ms 一次的 `Poll` 回包补画R`CandidateWindow::refresh` 按上次锚点重画，帧没变就跳过）。
  常规窗口那边是 Server 在脚本回调落地时自己 `reconcile_candidates` 刷新。
- 拼音行：字族 / 字号取 `[candidate] pinyin_font`；按 `Frame.preedit` 分段R`Typed` 拼音色、`Rest` 角标色、
  `Corrected` 加删除线、颜色用额外内容 `extra`），`frame.cursor` 处画一根拼音行高的光标R`pinyin_caret` 色）。
- Tip / 页码：竖排与横排R关闭“更紧凑的候选窗口”）都是**同一行**，Tip 靠左、页码靠右；页码一直显示
  R单页也是 `1/1`），这一行的高度恒定为 Tip 与序号里高的那个，窗口高度不随页数变化。
  横排开启紧凑布局时，Tip 放窗口右上角R拼音行右侧），页码放在候选行右侧。
- 翻译 Tip 按段画：词性斜体、`;` 与读音括号用 `tip_meta`，释义按学没学会取 `tip_learned` / `tip_fresh`，
  预算不够时逐段截断加 `…`。
- 附加文字行：屏幕提示R`notice`）在拼音行下面单独一行R反向排列时在拼音行上方）；在线翻译
  R前缀“在线 / 在线翻译失败：”+ 正文，正文里的 `\n` 分行、前缀只在第一行）与通用 `Frame.hints` 跟在
  Tip / 页码那一行外侧，反向排列时换到 Tip 行上方，整体与常规窗口的上下顺序一致。窗口按最长的提示 / 翻译 /
  提示行加宽R上限约 420 逻辑像素），超出才截断加 `…`。内置 u 模式提示已改走下面的说明面板，不再用 `hints`。
- 颜色：主题色带 alphaR高亮 `F0`、文字 `D8`…），GDI 画不出 alpha，先按 alpha 混到窗口底色上
  R高亮格子里的文字混到混过的高亮底色上）再画；整窗仍不透明。
- 多释义选择屏R`tip_choices`）：顶部一行画词条R代替拼音行），候选行换成各条释义——序号 + 释义 +
  `(词性)` 注解，高亮是“第几条释义”，不画 Tip 与页码，也不展开网格；数字键选、`Esc` 退出由 Server 处理。
- 展开网格：`columns > 0` 时按 `candidate_item_maximum_width`R`CandidateStyle.max_cell_width`，
  逻辑像素、随 DPI 放大）给每格封顶，超出的候选截断加 `…`；网格里不画序号R与常规窗口一致）。
- 竖排反向：DLL 把“当前是否反向”通过 `UiElementState.reversed` 报给 Server，上下键方向跟着视觉翻转
  R否则反向排列时按键方向会反）。

### 5.1 不参与鼠标交互

特殊候选窗口**完全不响应鼠标**：

- `WM_NCHITTEST` 一律回 `HTTRANSPARENT`：左键 / 右键、悬停、滚轮全部**穿透给下面的宿主窗口**，
  点候选窗不会误点断宿主正在做的事R搜索列表照常滚、宿主照常点）。
- DLL 不装低层鼠标钩子、不 `SetCapture`、不处理 `WM_MOUSEMOVE` / `WM_LBUTTONUP` / `WM_RBUTTONUP` /
  `WM_MOUSEWHEEL`；协议里也没有特殊窗口的鼠标动作R`CandidateAction` 只有宿主 UIElement 的
  `Select` / `Finalize` / `Abort`）。
- 代价是特殊窗口里不能用鼠标选词、悬停不跟手、滚轮不翻页；这些一律走键盘：
  `↑` / `↓`R反向排列时方向跟着视觉走）、`PageUp` / `PageDown`、`Tab` 展开等。
- 原因：搜索 / 开始菜单这类 AppContainer 宿主的输入路由不受我们控制——早期实现里指针移动与滚轮
  会被宿主拿去滚动它自己的列表，表现为“高亮跟随不灵敏、滚轮偶尔生效”，与其做半套，不如整窗穿透。

### 5.2 u 模式键位映射并入主窗口

u 模式的符号窗口原来会另开一扇“辅助窗口”画键位映射；在搜索 / 开始菜单里这扇窗被宿主盖住，等于没有。
现在特殊候选窗口把面板合进同一扇窗：

- 触发：Server 在 `Frame.symbol_aux` 里带上当前分类的 `KeyMapLayout`R4 排键盘格 + `footer` 提示，
  `symbol = true`），只在 `u_mode.is_symbol()` 时非空R`u@` 拆字 / `u#` 码点态不显示符号面板）；常规候选窗口忽略该字段，仍用辅助窗口。
- 版面：左侧仍是符号分类列表；右侧是键位映射——每格左上角是键名、上方是 Shift 符号、下方是普通符号
  R假名 / 西里尔字母用 `fallback_family` 里的补充字体）；中间一条 1 物理像素竖线R角标色）分隔，
  竖线从窗口最上沿画到最下沿R与窗口相接）。面板顶部与窗口内边距对齐，窗口宽度 = 左侧内容 + 间隔 +
  分隔线 + 间隔 + 面板宽度；高度取两者较大者。反向排列时左侧内容整体下移，拼音行仍贴着窗口底部。
- 字号：符号RShift / 普通）比键位映射参考的比例**大 3 点**，键名R左上角字母）**大 1 点**；分类提示在
  键名基础上再**大 4 点**。
- 字体：符号优先用**拼音字体**R`CandidateStyle.pinyin_family`，与常规窗口辅助窗口一致），GDI 缺字
  R`GetGlyphIndicesW` 给 0xFFFF）时才换 `fallback_family` 的补充字体；日文假名固定直接用日文字体
  R`fallback_first`）。
- 分类提示R假名“按下Tab切换 / 平假名/片假名”、西里尔字母“Ё/ё 在前斜杠键”、制表符/箭头
  “按下Tab切换 / 制表符/箭头”）画在**最后一排 Z 键左边**被半格错开留出的空白里，以 Z 键格子为基准
  垂直居中；按宽度折行、最多 3 行R假名与制表符/箭头在“按下Tab切换”后显式换行）。
- **不再重复显示**：DLL 显示特殊窗口时把 `UiElementState.in_process` 报给 Server，Server 收起自己的
  u 模式辅助窗口。普通桌面应用不走特殊窗口，辅助窗口照旧。
- **V 模式 / 高级计算 / U 模式提示的说明面板**也并进来了：`Frame.v_help` 带标题、正文段落与退出提示R文本原样下发，
  DLL 按自己的字体折行），特殊窗口在右侧画一栏——分隔线、标题用候选色、正文用额外内容色、退出提示用
  角标色；面板最小宽度 360、正文折行上限 520 逻辑像素。Server 的独立说明窗口按同一个
  `in_process`R`Host::in_process`）收起。

> **双拼 / 五笔的“键位映射参考”不接入特殊候选窗口。** 它仍由 Server 的独立辅助窗口提供
> R`key_map_reference` / 组合键控制，普通桌面应用正常显示）；在搜索 / 开始菜单这类宿主里这扇窗会被盖住，
> 这是已知限制。特殊窗口只合并 u 模式符号窗口的键位映射，因为那是它自己的一屏内容。

## 6. 与常规候选窗口的功能对齐

### 6.1 已对齐

- 候选、序号写法、来源角标、高亮R含 120ms 滑动）、竖排自动反向、键盘翻页与数字键选词；
- **拼音行**：`[candidate] pinyin_font` 的字族 / 字号，`Typed` / `Rest` / `Corrected` 分段样式
  RRest 用角标色、Corrected 画删除线），`frame.cursor` 处的光标R`pinyin_caret` 色）；
- **页码**：`hide_page` 没开就一直画R单页也是 `1/1`），底部一行高度恒定，窗口高度不随页数变；
- **翻译 Tip**：按段画R词性斜体、`;` / 读音括号用 `tip_meta`，释义按 learned 取色），逐段截断加 `…`；
- **在线翻译**：正文 `\n` 分行，前缀只在第一行；
- **屏幕提示**、**通用额外按键提示**、**多释义选择屏**R词条 + 词性注解 + 数字键 / Esc）；
- **辅助码**：两头补 `[` `]`，`auxiliary_typed` 已敲部分画下划线，宽度计入候选格；
- 展开网格：不画序号、每格按 `max_cell_width` 封顶并截断加 `…`；
- u 模式符号窗口的键位映射合并进主窗口R右侧键盘面板）、u 模式提示R裸 `u` / `u@` / `u#`）经 `Frame.v_help`
  合并进主窗口右侧说明面板、`UiElementState.in_process` 收起 Server 辅助窗口；
- **说明面板Ru 模式提示 / V 模式 / 高级计算）**合并进主窗口右侧R`Frame.v_help`：标题 + 正文 + 退出提示），
  Server 的独立说明窗口在特殊窗口里收起；
- 主题配色 / 字体 / 字号 / 最小宽度 / 紧凑标记R按 `CandidateStyle` 下发）；半透明主题色按 alpha 混到底色 /
  高亮条上再画RGDI 画不出 alpha，整窗仍不透明）；
- 贴边侧放：上下都放不下时摆到光标左 / 右侧，左右也放不下才贴边裁掉。

### 6.2 还没对齐

| 功能 | 常规候选窗口 | 特殊候选窗口 |
|---|---|---|
| 出现 / 尺寸过渡 | 320ms 窗口尺寸插值（展开慢→快、收起快→慢）：展开 / 收起、多释义选择 / 以词定字 / 高级计算等模式切换，以及候选项内容 / 数量变化引起尺寸变化时共用（预渲染新内容 + 每帧带阴影面板，不改透明度） | 没有过渡动画 |
| 缩放 | `Ctrl + 滚轮` 1.2^nR-3…6），脚本 `set_scale` 也生效 | 不可用R鼠标不接入，也没有键盘入口） |
| 候选注解 | `Candidate.reading` 画在候选右侧Rgloss 色） | 不画R当前没有来源写入 `reading`） |
| 来源角标位置 | 右对齐到候选格内 | 跟在辅助码后面左对齐 |
| 紧凑横排 | 完整两行压缩细节 | 简化版RTip 右上、页码在候选行右侧） |
| 展开网格 | 额外留白 / 截断的细节处理 | 已封顶截断，但排布简化、没有动画 |
| 说明性辅助窗口 | u 模式 Tab 的特殊字符输入器仍由 Server 单独开窗 | 未合并，系统搜索这类宿主里会被盖住 |

> 鼠标交互R点击选词、悬停、右键翻译 / 放弃、中键朗读、滚轮翻页、`Ctrl + 滚轮` 缩放）按 §5.1 整体不接入；
> 外观固定直角、无阴影，不读取主题圆角 / 阴影。这两条是设计取舍，不算“没做”。

### 6.3 视觉位置差异R非缺失）

- 屏幕提示 `notice`：常规画在拼音行右侧，特殊画在拼音行下面单独一行；
- Tip / 页码 / 在线翻译在反向排列时镜像到另一侧。

## 7. 失败与恢复

| 场景 | 处理 |
|---|---|
| 建窗 / 贴图失败 | 记日志，退回 Server 候选窗R可能被盖住） |
| 宿主自己画R`host_draws`） | 不在进程内自绘配置里时只交 UIElement；在系统界面 / 名单里时 DLL 照样画R这类宿主回 `pbShow=FALSE` 但不画） |
| 宿主是普通桌面应用 | 不建窗，Server 照旧 |
| 换宿主R开始屏幕 → 搜索） | 旧窗销毁、按新宿主重建Rowner 决定 z-band） |
| 组句结束 / 失焦 / 停用 / 断线 | 收起窗口；`reset` 释放 |
| 独占全屏RD3D exclusive） | 任何窗口都盖不上去；编码强制行内显示，候选窗不出现 |
| 老 DLL / 新 Server | 协议 27，两端同源；安装器与 `push-local` 一起换 |

## 8. 验收

1. 开始菜单、任务栏搜索、商店应用里打中文：候选窗出现、跟随光标、键盘选词与翻页正确；
2. 普通桌面应用R记事本 / Chromium / QQ）：不建进程内窗，Server 候选窗行为不变；
3. UI-less 测试宿主在 `host_drawn_candidates` 名单里：仍由宿主画，不双画；
4. 名单内全屏游戏R无边框）：进程内窗出现；独占全屏时不出现、编码在行内；
5. 125% / 150% DPI、浅色 / 深色主题：字号与配色跟随，窗口夹在屏幕内；
6. 点击 / 滚轮穿透到宿主R特殊窗口不响应鼠标）；键盘选词R数字键 / 空格 / Enter）与 `Esc` 放弃正常；组句结束窗口收起；
7. 单元测试：宿主名单分类、窗口摆位、ARGB→COLORREF。
