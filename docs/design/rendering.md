# UI 与自绘渲染器当2026-09-13）

## 起因

主题功能提上日程，同时有人建议用 Flutter 一类框架做 UI。
这篇记录调研结论与选定的方向：**候选窗、状态条这类「显示面」用一个 Rust 自绘渲染器输出位图，壳只负责贴位图。**
当2026-12 更新：0.2.0 起设置程序也迁到 Cloud UI 自绘窗口，Server / IDS / SSI / 脚本窗口同样统一使用 Cloud UI 渲染；
下文「设置程序不自绘」等结论是 2026-09-13 当时的方案记录。）在此之前定过「Windows 候选窗改 Direct2D + DirectWrite」，被本方向取代当见末节）。

## 输入法的 UI 分两种

| 种类 | 例子 | 要求 | 结论 |
|---|---|---|---|
| 显示面 | 候选窗、悬浮状态条 | 无边框、不抢焦点、置顶、按键后毫秒级出现；输入只有点击与拖拽 | 只画矩形 / 阴影 / 渐变 / 文字，适合自绘 |
| 控件面 | 设置程序 | 表单、表格、滚动、文本框、无障碍 | 2026-09 调研时保留原生；0.2.0 起由 Cloud UI 自绘控件库承担 |

现有代码量当2026-09-13）：Core 15,655 行；Windows 候选窗 + 状态条 + 托盘 2,057 行、设置程序 1,491 行。
壳与设置程序加起来不到总量两成，大头在 Core；能收拢的只有显示面的绘制部分。

## 调研当2026-09-13）

- **Flutter 桌面窗口控制**：无边框仍是开放需求 [flutter #71042](https://github.com/flutter/flutter/issues/71042)，透明 / 置顶靠
  [window_manager](https://github.com/leanflutter/window_manager)、flutter_acrylic 这类插件，Windows 上走未公开的 `SetWindowCompositionAttribute`当[flutter #96732](https://github.com/flutter/flutter/issues/96732)）。能做但脆。
- **Avalonia当C#，Skia 自绘）**：`ShowActivated=false` + `Topmost` + `TransparencyLevelHint` 是一等属性，能做不抢焦点的置顶窗
  当[讨论 #15805](https://github.com/AvaloniaUI/Avalonia/discussions/15805)）。是排除 WebView 之后最顺的现成框架，但要常驻 .NET 进程当NativeAOT 后仍几十 MB）。
- **WebView当Tauri 等）**：已排除，WebView 渲染不受控，且依赖 WebView2 运行时当水杉 issue #68 就是缺它）。
- **一个被修正的判断**：「候选窗必须原生」说得太死。Windows 候选窗已经由 Server 进程画、DLL 走 IPC 发帧，
  启动成本只付一次，延迟就是那趟 IPC；所以「常驻进程 + 自绘」在架构上成立。自绘渲染器正是利用这一点，而且不需要引入框架。

## 主题的两条路

主题 = 颜色、字体、圆角、阴影、透明、渐变、布局。

1. **共用主题模型 + 各自的渲染器**当Rime 的做法：一份 YAML，各前端各画各的）。已知痛点是特性长期不对齐。原「D2D 重写」属于这条。
2. **一个渲染器**。显示面一套代码、像素级一致，主题只做一次，用户可以自己写主题文件分享。

选第 2 条。

## 方案

一个 Rust crate 负责布局 + 绘制：Core 的协议 `Frame` 先由 Server 转成 `CandidateView`，再经页面树
当拼音行 / 候选行或格 / 底部信息）生成 `Document`，输出一张 BGRA 位图与命中区域表；壳只做两件事：
把位图贴上窗口、把点击 / 拖拽坐标传回来。

| 壳 | 贴位图的方式 | 改动 |
|---|---|---|
| Windows | 分层窗口 `UpdateLayeredWindow` 本来就吃位图，`crates/cloud-ui/src/layered/` 的合成器换成贴渲染器输出 | 比 D2D 改动更小 |

技术选型：

- 2D 栅格 `tiny-skia`：纯 Rust，CPU。候选窗 2 倍屏几百乘几百像素，亚毫秒；不上 GPU当vello / wgpu 对这个尺寸是负担）。
- 文字 `cosmic-text`：fontdb 找字体 + rustybuzz 整形 + swash 栅格，带回退链与彩色 emoji。**这是唯一的技术风险点。**
- 主题文件 JSON当三个窗口的 21 个颜色；见 [theme.md](theme.md)），随包给内置主题，用户目录可加。

## spike：先验证再投入

在分支 `renderer-spike` 上做，目标是画一行「云朵输入法 hello 🙂 日本語」加圆角与柔和阴影，截图与原生并排比较。要回答四个问题：

1. **彩色 emoji**：Apple Color Emoji 是 sbix 位图，Segoe UI Emoji 是 COLRv0，swash 声称都支持，眼见为实。
2. **中日字形回退**：Han 统一编码下必须带 locale，否则会给中文画日式字形；确认 cosmic-text 按 zh-CN / ja-JP 选到正确的字族。
3. **字体库加载**：fontdb 扫全系统字体几百毫秒、几十 MB，要改成按需加载几个家族。
4. **文字观感**：Windows 上是灰度抗锯齿没有 ClearType，与原生并排看能否接受当Flutter、部分配置的 Chrome 也是灰度）。

验收：四条都过，且首帧渲染耗时与内存不劣于现有实现，就把候选窗与状态条换到渲染器；任一条不过，退回原生绘制当Windows 走 D2D）。

## spike 结果当2026-09-13 晚）

调研期手上只有 macOS 真机，以下结果都在它上面取；它们约束的是渲染器本体当字体、字距、gamma），壳侧接线见下节。

代码：`crates/cloud-ui-render`当渲染器）、`examples/preview.rs`当离线出 PNG + 量宽度）。对比方法：原生应用里敲 `nihao` 抓真实候选窗截图；同一帧人工抄进样例，渲染成 PNG 并排；再装进壳抓真机。

| 验收 | 结果 |
| --- | --- |
| 彩色 emoji | 过。Apple Color Emoji当sbix）经 swash 出 RGBA 位图，👋 🙂 与原生一致 |
| 中日字形回退 | 过。locale `zh-CN` 下汉字全部落到 PingFang SC当含「日本語」「骨直曜」），没拿 Hiragino 画中文；假名落到 PingFang HK |
| 字体按需加载 | 过。5 个文件 67 张面，release 1.5–4 ms当mmap，只解析名字表与 cmap）；预览工具整进程峰值 RSS 16 MB |
| 文字观感 | 过。补了三样才对齐，见下；Windows 真机结果见下节 |

首帧：2 倍屏 266×300 pt 一帧 release 1 ms当首帧 6 ms，含字形栅格缓存冷启动）。壳内字体库 3.8 ms。

**对齐原生要补的三样**当都是系统字体栈对系统字体默默做的事）：

1. **光学字号 `opsz`**：SF 是变量字体，CoreText 在 20 pt 以下用 opsz = 17当Text 视觉尺寸），cosmic-text 只设 `wght`，落在缺省的 28当Display），
   小字号英文窄 16–24%。补法：给 cosmic-text 打补丁 `FontSystem::set_optical_size`当shaper 位置与 swash 栅格都带 opsz），放在 [qingjian-team/cosmic-text](https://github.com/qingjian-team/cosmic-text) 的 `qingjian-opsz` 分支当基于 0.19.0，一个提交），workspace `[patch.crates-io]` 钉 rev；上游收了就回 crates.io。
   补丁是全局一个值，字体实例缓存没按它分键；候选窗几种字号都在 20 pt 以下落同一档，够用，做主题字号可调时要改成按字号分键。
2. **`trak` 字距表**：SF 按字号给每个字形加减间距当11 pt +12、12 pt 0、16 pt −40 个字体单位，值 / upem × 字号 = 点），PingFang 没有正常轨。
   渲染器自己解析 `trak`当`fonts/trak.rs`），按字形所用字体各查各的。补完后「hello」「ni'hao」「1/6」「phr. you change」三个字号的宽度与 `NSAttributedString.size()` 到小数点后两位相等。
3. **笔画加深**：系统字体栈对抗锯齿有一层 gamma，线性混合出来的字偏细，深色背景尤其明显。主题里加 `text_gamma`当缺省 0.85），放大并排看笔画粗细一致。

调研期真机又过了一遍：纠错后的拼音行当当时的删除线 + 淡色剩余，现已不做删除线）、开着候选窗切系统深浅色、配置字体热切换；1 倍外接屏没设备没验。
假名原先落到 PingFang HK，原因是 ヒラギノ角ゴシック W3 字重 300 被 cosmic-text 的字重匹配筛掉，换 W4 后落 Hiragino Sans。
笔画加深用极性相关的覆盖率 gamma 不是我们独创：[muri #71](https://github.com/MattJackson/muri/issues/71) 得出同样结论当系统字体平滑按前景 / 背景极性调），
[skip.house](https://skip.house/blog/macos-font-rendering) 提到 Patrick Walton 逆向出了字体膨胀公式当pathfinder），以后想逐像素对齐可以查它。

字体可选：`[general] font` 指定字族名，壳按字族名找到字体文件交给渲染器只加载那几个文件，系统字体仍在后面当回退；没装就退回系统字体并记日志。

**结论**：四条都过，位图渲染器可以投入使用；Windows 上的落地见下节。
主题以后要放图片 / 动图 / 花边：渲染器输出就是一张位图，装饰只是多叠几层，不用换底子。

## Windows 落地当2026-09-15，真机已验）

- **壳**：`crates/cloud-ui/src/painter/`，候选窗口与悬浮状态条共用一份渲染器当字体库与字形缓存一份）；`cloud_ui::layered::present` 把渲染器出的预乘 RGBA 位图换成 BGRA 后 `UpdateLayeredWindow` 贴上，阴影由渲染器画当`Shadow::panel()`，分层窗口没有系统阴影）。倍数取 DPI / 96。
  两个窗口只有这一条绘制路径；字体库加载失败当渲染器建不起来）时都不绘制、不显示，并记日志。
- **状态条**：`render_status` 画一排 `StatusCell::Icon`：整份 `<svg>` 源码交给 `svg.rs`当resvg 解析 + 光栅化成 `BUTTON_SIZE` = 20 pt 方按钮，按 SVG 宽高比等比缩放居中），按钮之间与四周各留 `BUTTON_GAP` = 6 pt，没有文字格也没有分隔线；返回位图与各按钮右边界供点击命中。按钮的顺序、显隐与图标来自 exe 旁 `data\icons-arrangement.cfg`当Server 侧 `ui/status/arrangement.rs` 解析，`pos=-1` 不显示）。resvg 关掉默认特性：图标里没有文字，不引入系统字体扫描、svgz 解压与光栅图解码当usvg 因此一个可选特性都没开）；源码解析不了就让整帧渲染报 `RenderError::InvalidSvg`。
- **配置**：`[general] font` 经 `CandidateSink::configure` 送到 UI 线程，装上时与热加载变了时各送一次；字族名按 DirectWrite 的系统字体集合找文件当`cloud_ui_render::system_fonts`），设置程序的「字体」框也从它列字族。
- **候选行类型**：壳直接用渲染器的 `Row` / `Tone`，不再有自己的一份。
- **高亮条移动动画**：展示模型当`Frame::highlight_animation`：起点矩形 + 缓动进度）让渲染器在旧 / 新两行当矩阵里是两格）的矩形之间逐边插值，三种布局都先把各行 / 各格的高亮矩形量好、画在文字之前，并把这份矩形放进 `Rendered::highlight_rects` 交给壳；壳按当前视觉位置续滑、按约 16 ms 的 `WM_TIMER` 重算进度原地重贴，约 150 ms 的 ease-out 后收尾；高亮没变的新帧不打断动画，翻页 / 新查询 / 隐藏直接画或取消。纯展示，不涉及协议，不改窗口位置大小。

真机结果当Windows 11 26200，2026-09-15）：候选窗口深色 / 浅色、竖排 / 横排、Segoe UI Emoji当COLRv0）彩色、阴影，悬浮状态条与矢量齿轮，「字体」设置项与热切换当换成 Maple Mono NF CN 立即生效），均通过。灰度抗锯齿与微软雅黑回退看着与原生绘制没有可感差异；Yu Gothic 回退与首帧耗时没有单独测。
排查中顺带发现并修掉的与渲染器无关的问题：TSF DLL 动态链 `vcruntime140.dll`，AppContainer 进程当任务栏搜索等）读不到系统里那份时整个 DLL 加载失败、系统切回上一个输入法，已改成静态 CRT当仓库根 `.cargo/config.toml`）。

## 不做的事

- 2026-09-13 的调研结论曾写「设置程序不自绘」；0.2.0 起已改为统一使用 Cloud UI 自绘窗口当见顶部更新说明）。
- 不引入 Flutter / WebView：输入法界面统一维护在 Cloud UI 自绘库，不额外引入前端工具链。

## 与既有计划的关系

- 「Windows 候选窗 + 状态条改 Direct2D + DirectWrite」已被本方向取代，作废。
- `candidate-ui.md` 里「每个平台用原生绘制」与「Windows 用 Direct2D」两句已按本文修正。
