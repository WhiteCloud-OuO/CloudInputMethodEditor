# 在云朵输入法里写 Lua 脚本

面向脚本作者的技术说明：清单怎么写、输入法给了哪些方法、事件载荷与动作表、运行环境的限制、
常见坑，以及一批可以直接抄的例子。

权威出处（改代码时以它们为准）：

| 文件 | 内容 |
|---|---|
| [`docs/design/script.md`](docs/design/script.md) | 脚本功能的设计与规则（清单、闸门、派发点） |
| [`docs/design/online-translate.md`](docs/design/online-translate.md) | “在线翻译由脚本自己实现”这一条的来龙去脉 |
| [`docs/notes/crate-notes.md`](docs/notes/crate-notes.md) | 实现要点（`crates/cloudime-script`、Server 的“用户脚本”两节） |
| [`Scripts/template.lua`](Scripts/template.lua) | 清单骨架参考（设置页“打开脚本目录”后可以拷一份） |
| [`Scripts/examples/theme-by-app/theme-by-app.lua`](Scripts/examples/theme-by-app/theme-by-app.lua) | 示例：按前台程序换主题（组合键触发 + `cloudime.foreground_app()` / `cloudime.apply_theme()`） |
| [`Scripts/examples/auto-number/auto-number.lua`](Scripts/examples/auto-number/auto-number.lua) | 示例：自动序号（`combination_key` + `none` 单键 + `cloudime.context` + `commit`“换行 + 下一条序号”） |
| [`Scripts/examples/cloud-input/cloud-input.lua`](Scripts/examples/cloud-input/cloud-input.lua) | 示例：云输入候选（`cloud_input` 异步 HTTP + `extra` 额外内容 / 角标 + `commit_with_selected`；建议 Alt+Enter） |

示例脚本在 `Scripts\examples\`（`auto-number`、`theme-by-app`、`cloud-input`、`md5` 等），
**不会被加载**；想用就拷进 `Scripts\<脚本名>\`。实际使用的脚本（小牛候选翻译、小牛整句翻译窗口、在线查询）在
[CloudIME_ScriptWarehouse](https://github.com/WhiteCloud-OuO/CloudIME_ScriptWarehouse) 的 `src\` 下；
本仓库源码的 `Scripts\examples` 只保留示例。**`Scripts\` 下安装包只装 `Scripts\template.lua`**；
示例、共享模块和实际脚本都不随包，需要时自己下载到对应脚本文件夹。脚本文档 `lua.md` 随安装包装在安装目录根部。

## 目录

1. [能做什么、在哪跑](#1-能做什么在哪跑)
2. [五分钟上手](#2-五分钟上手)
3. [脚本清单（manifest）](#3-脚本清单manifest)
4. [事件与载荷](#4-事件与载荷)
5. [返回值：动作表](#5-返回值动作表)
6. [`cloudime` 表：API 参考](#6-cloudime-表api-参考)
7. [标准库与运行环境](#7-标准库与运行环境)
8. [稳定性闸门](#8-稳定性闸门)
9. [状态与持久化](#9-状态与持久化)
10. [设置页、启用与禁用](#10-设置页启用与禁用)
11. [调试与排错](#11-调试与排错)
12. [示例集](#12-示例集)
13. [版本与边界](#13-版本与边界)

## 1. 能做什么、在哪跑

| 能做的 | 用什么 |
|---|---|
| 文本扩展、快捷输入 | `key` 事件返回 `commit` |
| 在特定应用里放行按键（游戏、终端） | `key` 事件返回 `passthrough` |
| 给候选加权 / 降权、改顺序、改显示 | `adjust` / `order` / `display` |
| 弹一行提示 | `notice` |
| 接厂商接口做在线翻译，写在候选窗底部那一行 | `http_post` + `online` |
| 异步拉云输入候选，显示在候选窗额外内容并用自定义快捷键上屏 | `trigger_condition = "cloud_input"` + `http_request` + `extra` + `commit_with_selected` |
| 调用本机 / 外部 MCP Server 的工具 | `cloudime.mcp.*`（需要 `mcp.toml`） |
| 查候选窗是否显示、高亮候选显示文本，取消 / 打断候选窗，改尺寸 / 缩放 / 一页几个 / 高亮显示 | `cloudime.candidate.*` |
| 量文字宽、截断 / 折行（按窗口宽度排版） | `cloudime.ui.*` |
| 建自己的面板 / 悬浮小窗（可点、可悬停） | `cloudime.window.*` |
| 起外部程序、读写自己的文件 | `os.execute` / `io.*` |

**跑在哪儿**：脚本引擎在 **Server 进程**里（`crates/cloudime-script`，mlua + LuaJIT），
**不在 TSF DLL 里** —— DLL 被加载进每一个应用，逻辑只留一份在 Server。

**最重要的一条**：Server 是**一个进程、一条工人线程服务所有应用**。脚本卡住不是“某个应用卡”，
而是**全都不打字**。所以有一套闸门（见[第 8 节](#8-稳定性闸门)），以及“只允许用异步 HTTP / MCP 等”这条硬规矩。

**风险自担**：设置页“脚本”页顶部的原文声明是：

> 云朵输入法提供lua脚本的执行，但不对lua脚本安全性负责。一切由lua运行导致的负面后果由用户个人自行承担。

输入法只保证两件事：脚本出错**不影响打字**（出错的那只脚本会被销毁并弹出 message dialog 提示，其他脚本与按键照旧），以及下面那几道闸门。

## 2. 五分钟上手

1. **放哪儿**：每个脚本单独一个文件夹（安装目录的 `Scripts\<脚本名>\`，与 `Phrases\`、`WordBank\` 同级）：
   入口 `.lua` 直接放文件夹根部（**只能有一个**）；这个脚本的共享 Lua / JSON 布局 / DLL / 数据分别放
   它自己的 `shared\` / `layouts\` / `dlls\` / `saved\`。路径优先用 `cloudime.shared_path` / `layout_path` /
   `dll_path` / `saved_path`，不要依赖 Server 的当前工作目录。
2. **怎么建**：设置 → 脚本 → “打开脚本目录”，在 `Scripts\` 下建一个文件夹（文件夹名就是脚本 id），
   把 UTF-8 的入口 `.lua` 放进去；`Scripts\template.lua` 可以拷一份当清单骨架。
3. **什么时候生效**：保存后约 1 秒**自动热加载**（入口 `.lua` 清单 / 正文与 `shared\*.lua` 变化、`[script] disabled` 改动都会被
   Server 的配置热加载发现；旧脚本窗口会关掉，随后重新加载）。每个脚本在运行时最多只有 1 个实例。也可以随时用任务栏“中 / 英”图标右键或
   “设置 → 脚本”页的“重启输入法服务”手动立刻重启。
4. **只加载一级脚本文件夹**：`Scripts\` 根部的 `template.lua` 是模板，**不执行**；根部其它旧版平铺
   `.lua` 不再加载；子目录里的 `.lua` 也不参与启动加载；在 `[script] disabled` 名单里的文件夹跳过
   （名单写文件夹名，不带 `.lua`）。

最小可用脚本（和模板的默认骨架一样：Ctrl+Alt+J 上屏；模板里还留了时间段的 `time_range`、
候选拼音的 `candidate_pinyin`、焦点程序的 `apps` 这几行，换触发方式时取消注释即可）：

```lua
cloudime.script{
    name        = "我的脚本",
    description = "Ctrl+Alt+J 出“云朵输入法”",
    api         = 2,
    trigger_condition     = "combination_key",
    combination_modifiers = "ctrl+alt",   -- 要哪一套修饰键（"none" = 不按）
    keys        = { "j" },                -- 具体键
    budget      = 200000,          -- 单次调用的指令数上限（只能收窄）
    timeout     = 200,             -- 单次调用的墙钟上限（毫秒）
    show_in_i_mode = false,        -- 可选：手动触发脚本也列进 i 模式
    sync        = true,            -- 同步：处理函数算完就返回
    handover    = "return",        -- 必须与 sync 一致
    on_error    = function(event, message)
        cloudime.log("出错：" .. event .. " → " .. message)
    end,
    priority    = 0,
}

-- Ctrl+Alt+J 上屏“云朵输入法”（清单已经把键筛过了）
cloudime.on("key", function()
    return { commit = "云朵输入法", notice = "脚本上屏" }
end)
```

`cloudime.log` 写进运行日志：`%LOCALAPPDATA%\CloudIME\logs\server.<日期>.log`（按天分文件、保留 7 天）。
加载失败、清单不合法、处理函数出错的原因都在里面。

## 3. 脚本清单（manifest）

每个脚本**必须在文件最前面**声明一次 `cloudime.script{…}`。缺清单、字段缺失 / 类型不对、
`api` 不认识、`sync` 与 `handover` 对不上 —— **这个脚本判无效**（跳过 + 日志写明原因，别的脚本照常）。

| 字段 | 必写 | 类型 | 语义 |
|---|---|---|---|
| `api` | **是** | 整数 | 面向的脚本 API 版本，现在只有 `2`。不认识 → 无效（`1` 是触发条件改版前的旧版，已不再接受） |
| `trigger_condition` | **是** | 字符串 | **由什么触发**，六选一：`"combination_key"` 按下组合键（收 `key`）；`"time_range"` 某个时间段（收 `time`，每段只触发一次）；`"candidate_context"` 候选窗口出现且拼音串等于指定内容（收 `candidates`）；`"cloud_input"` 云输入（**同时**收每次候选更新的 `candidates` 和脚本自己声明的上屏快捷键 `key`，快捷键完全由本脚本的 `combination_modifiers` + `keys` 定义，示例建议用 Alt+Enter）；`"focus_app"` 编辑光标位于指定程序（收 `focus`）；`"manual"` 手动触发（列在 i 模式里，运行时收 `manual` 事件；不会自动派发）。写别的 → 无效 |
| `combination_modifiers` | `combination_key` 或 `cloud_input` 时**是** | 字符串 | 要哪一套**修饰键**：`"none"`（不按修饰键，单键），或 `"ctrl"` / `"alt"` / `"shift"` / `"win"` 的任意非空组合，例如 `"ctrl+alt"` / `"ctrl+shift"` / `"win+ctrl"` / `"win+alt"` / `"win+ctrl+alt"` / `"win+ctrl+shift"` / `"win+ctrl+alt+shift"`（`+` 连接的顺序随意，大小写不敏感；单独的 `"win"` / `"shift"` 也可以）。**精确匹配**，多按一个修饰键就不算。`cloud_input` 的上屏快捷键建议写 `"alt"` + `keys = { "enter" }`（没有设置页配置项） |
| `keys` | `combination_key` 或 `cloud_input` 时**是** | 字符串数组 | 要哪几个键：`"enter"` / `"tab"` / `"space"` / `"backspace"` / `"delete"` / `"esc"` / `"left"` / `"up"` / `"right"` / `"down"` / `"home"` / `"end"` / `"pageup"` / `"pagedown"` / `"f1"`…`"f12"`，或单个字母 / 数字 / 标点（`a`–`z`、`0`–`9`、`` ` - = [ ] \ ; ' , . / ``）。可写多个；去重、忽略大小写与首尾空白。有一个不认识 → 整个脚本无效 |
| `system_hotkey` | 否 | 布尔 | `true` = 把这套组合键用 Windows 系统级热键（`RegisterHotKey`）注册：即使光标不在输入框、没有编辑焦点也能触发。缺省 `false`。为 `true` 时必须同时写 `trigger_condition = "combination_key"`、`combination_modifiers`（不能是 `"none"`）与 `keys`，否则整个脚本无效。系统热键已被系统从应用手里截走：脚本返回 `commit` 才吃掉，否则输入法把组合键重放回前台应用 |
| `time_range` | `time_range` 时**是** | 表 | `{ from = "20:00", to = "06:00" }`（本地时间，左闭右开；`from > to` 表示跨夜）。**每个时间段窗口只触发一次** |
| `candidate_pinyin` | `candidate_context` 时**是** | 字符串 | 候选窗口出现且拼音串等于它才触发；比较时忽略 `'` 与空白、不区分大小写（`Ni'Hao` = `nihao`） |
| `needs_context` | 否 | 布尔 | `true` = 每次派发前刷新 `cloudime.context`（按键前多读一次光标前文）；读前文的脚本要写它 |
| `show_in_i_mode` | 否 | 布尔 | 手动触发脚本要不要也列进 **i 模式**；缺省 `false`，不写不报错。只对带修饰键的组合键脚本有意义（`manual` 本来就在 i 模式里）；自动触发脚本写了会忽略并记警告 |
| `sync` | **是** | 布尔 | `true` = 同步（处理函数算完就返回）；`false` = 只用异步回调（配 `http_get` / `http_post` / `http_request` 或 MCP 异步调用） |
| `handover` | **是** | 字符串 | `"return"` / `"callback"`，**必须与 `sync` 一致**（`true`↔`"return"`、`false`↔`"callback"`） |
| `timeout` | **是** | 整数 | 单次调用的**墙钟上限**（毫秒，`1`–`60000`）：同步处理函数与异步回调都按它算，到点视作运行期异常（该脚本被销毁） |
| `on_error` | **是** | 函数 / `false` | 形式 `function(event, message)`：这个脚本运行期出错时先调它，随后提示异常并销毁脚本。写 `false` = 不调它，仍提示异常并销毁脚本 |
| `budget` | 否 | 整数 | 单次调用的**指令数**上限；缺省用全局 `100000000`（一亿）。**只能收窄不能放宽**（写大了按全局走并记一条日志） |
| `apps` | `focus_app` 时**是**；其余可选 | 字符串数组 | 光标在哪些程序里触发（`focus_app`）；其它触发条件下是“只在哪些应用里跑”（**exe 文件名**，大小写不敏感，如 `"notepad.exe"`）。空 / 不写 = 所有应用 / 不触发 |
| `name` | 否 | 字符串 | 日志与设置页里点名用；缺省 = 文件夹名 |
| `description` | 否 | 字符串 | 设置页列表里的一句话介绍（**扫文本**取出来，不执行脚本）；缺省显示名称 |
| `priority` | 否 | 整数 | 多个脚本要改同一项时：大的盖小的；同值按加载顺序（文件夹名） |

**自动触发 / 手动触发**：

- **自动触发**：`time_range` / `candidate_context` / `cloud_input` / `focus_app`，或 `combination_key` 且
  `combination_modifiers = "none"`（单键，比如自动序号的 `Enter`）。这类脚本**不会出现在 i 模式**，
  写了 `show_in_i_mode` 也只记一条警告。
- **手动触发**：`manual`，或带修饰键的 `combination_key`。`manual` 一直列在 i 模式里；
  组合键脚本要写 `show_in_i_mode = true` 才列进去。
- 从 i 模式运行组合键脚本时，输入法按清单**第一个** `keys` 与那套修饰键合成一次 `key` 事件，
  原来的 `cloudime.on("key", …)` 照常跑；这时 `event.highlight` 是空串（i 模式没有候选高亮）。

几条铁律：

- **一个文件夹一个脚本、UTF-8 编码**；文件夹根部必须正好有一个 `.lua`；`cloudime.on` 只能在**加载期**调
  （也就是在清单之后、文件里直接写），运行期再登记会被拒绝。
- **不许改 `cloudime` 表**：脚本拿到的是只读代理，写会报错。脚本自己的状态放普通全局变量里。
- **持久状态写当前脚本文件夹的 `saved\`**：用 `cloudime.saved_path(...)` 拿路径（会自动建子目录）；
  不要写安装目录其它位置，也别忘了**卸载会删掉安装目录整棵**（脚本和 saved 数据记得备份）。
- **不许长时间占住工人线程**：唯一允许的“等”是**异步** HTTP（`http_get` / `http_post` / `http_request`）与异步 MCP 调用
  （`mcp.start` / `stop` / `tools` / `call`，时限必给）。
- `apps` 除了当 `focus_app` 的触发条件，还会过滤 `key` / `candidates` / `time` / `manual` / `caret` / `window`
  （都按当时聚焦的程序）；`startup` 早于任何应用、异步回调在请求发出时就已经判过。
- **一个脚本只有一个触发条件**（清单的 `trigger_condition`）：Server 只把对应的事件派给它 ——
  `combination_key` 收 `key`、`candidate_context` 收 `candidates`、`cloud_input` 同时收 `candidates`
  和它自己声明的上屏快捷键 `key`、`focus_app` 收 `focus`、`time_range` 收 `time`、`manual` 收 `manual`；
  `startup` / `window` / `caret` / HTTP / MCP 回调不受它限制。
- **云输入（`cloud_input`）**：每次候选更新（任意拼音）都派 `candidates`；脚本清单里的
  `combination_modifiers` + `keys` 就是云候选上屏快捷键（建议用 `alt` + `enter`，完全由脚本定义，
  设置页没有这项设置）。只在组句里、候选窗额外内容上有内容时，按这个键才派 `key`（载荷 `cloud_commit = true`）；
  如果这个组合和输入法自己或其他脚本（含另一个云输入脚本）的快捷键冲突，则不响应云输入候选上屏（别的快捷键照常）。
  文档示例见 [12.15](#1215-云输入候选cloud_input--extra--commit_with_selected)。
- **组合键脚本**（`combination_key`）：修饰键 + 键都要声明，**精确匹配**（`ctrl` 与 `ctrl+shift`
  是两套）。**不管候选窗口开没开都收**：输入法让 DLL 在没组句时也走 TSF 的按键路径先问一趟 Server
  （脚本不吃就**重放回应用**，见 `replay_to_app`）；修饰键**本身**（`Ctrl` / `Alt` / `Shift` / `Win`）
  不会被动。`key` 载荷里的 `ctrl` / `alt` / `shift` / `win` 就是那一刻按着的修饰键。
  设置页“脚本 → 为脚本提供全局热键”打开后，带修饰键的组合还会注册成 TSF 全局热键；
  只在中文状态抢占，英文 / 禁用输入时放行，修改后自动热加载生效。
  - **系统级热键**：清单里写 `system_hotkey = true` 时，这套组合键改由 Windows `RegisterHotKey`
    注册，**不需要**打开设置页那个“为脚本提供全局热键”开关，也不受中文 / 英文状态限制；
    没有编辑焦点（桌面、游戏、不支持 TSF 的窗口）也能触发。`key` 载荷在此时没有 TSF 会话：
    `app` 取前台窗口的进程名（取不到再退回当前聚焦会话）；未组句时 `composing = false`、`highlight = ""`。
    已被注册成系统热键的组合如果被其它程序占用，注册会失败并记日志，这个脚本不会触发。
    脚本返回 `commit` 时：正在组句就走正常上屏会话写进文档，否则直接向前台窗口注入文本；
    没返回 `commit`（包括返回 `passthrough` 或空表）时输入法把组合键重放回前台应用。
  ⚠️ `Alt+Tab` / `Alt+F4` / `Win+L` / `Win+D` 这类**系统 / 外壳自己会处理的**组合，输入法根本收不到，
  声明了也没用；部分 `Win` 组合也可能被系统 / 外壳先截走，声明 `system_hotkey = true` 时若被其它程序占用会在日志里记注册失败。
  `AltGr` 就是 `Ctrl+Alt`（打字用），声明 `ctrl+alt` 要当心吃掉它。
- **单个键**（比如“光按 Enter”）：`combination_modifiers = "none"` + `keys = { "enter" }`。
  `Shift+Enter` / `Ctrl+Enter` 是另外两套组合，没声明就归应用。
- **输入法自己占用的组合键不能绑**：`Ctrl+Enter`（原样上屏）、`Ctrl+反引号`（翻译 Tip）、
  `Shift+反引号`（发音）、`Ctrl+数字`（主键盘 / 小键盘）、`Ctrl+Alt+空格`（中英切换，如果开了）、
  `Ctrl+Alt+,` / `Ctrl+Alt+.`（简繁 / 标点），以及**预留给非全拼 v/u/i 模式**的
  `Ctrl+Alt+V` / `Ctrl+Alt+U` / `Ctrl+Alt+I`。清单里写了这些组合的脚本**判无效**（日志写明是哪一个；
  `cloud_input` 的上屏快捷键也一样）；
  另外“键位映射参考”那套组合键（设置页选的那一个）在启用时也不会派给脚本。
- **在 `key` 里返回 `passthrough` 等于本来就会发生的事**；真正有意义的是 `commit` / `commit_with_selected`
  （吃掉这一键、自己上屏）—— 所以只对确实需要的输入框（多行编辑的自动序号之类）生效才好，
  `Enter` / `Tab` 被吃掉会改变输入框行为。

## 4. 事件与载荷

用 `cloudime.on(事件名, 处理函数)` 登记。现在会派发的就下面几种（别的名字登记了也不会被调）；
**只有触发条件对上的那一种会派给你**（见清单的 `trigger_condition`）：

| 事件 | 什么时候调 | 能改什么 |
|---|---|---|
| `startup` | 全部脚本加载完（**所有脚本**都收） | 只做自己的准备（开文件、发首个请求）。**返回值会被丢掉** |
| `key` | 一次按键、**引擎处理之前**（`combination_key` 脚本按清单修饰键 + 键收；`cloud_input` 脚本只在它的上屏快捷键命中、组句里且额外内容有内容时收，载荷 `cloud_commit = true`） | 见[动作表](#5-返回值动作表)全部项；`passthrough` / `commit` / `commit_with_selected` 只有这一拍认 |
| `candidates` | **引擎排完之后**（`candidate_context` 脚本拼音串要对得上清单的 `candidate_pinyin`；`cloud_input` 脚本每次候选更新都收，不限拼音） | `order` / `display` / `notice` / `adjust` / `online` / `extra` / `theme`；`passthrough` / `commit` / `commit_with_selected` 给了只记日志 |
| `focus` | 焦点**切进**清单 `apps` 里的程序（前台程序报 `SyncMode` / 第一次按键时更新；同一程序里换输入框不重复派） | `order` / `display` / `notice` / `adjust` / `online` / `extra` / `theme`；载荷 `{ app }` |
| `time` | 本地时间第一次进入清单 `time_range` 那个时间段（只有 `time_range` 脚本收；**每段只触发一次**） | `order` / `display` / `notice` / `adjust` / `online` / `extra` / `theme`；`passthrough` / `commit` / `commit_with_selected` 给了只记日志。载荷同 `cloudime.get_time()`，另加 `app`（那一刻前台程序） |
| `manual` | i 模式选中脚本后调用（只有 `manual` 脚本收；`show_in_i_mode` 的组合键脚本走 `key` 事件） | 同 `candidates`；`commit` 直接上屏并结束 i 模式，`notice` / `online` / `extra` / `theme` / `adjust` / 窗口请求照常生效。载荷 `{ app, file = 脚本文件夹名, entry = 入口文件名, source = "i_mode" }` |
| `window` | 脚本窗口上的鼠标 / 滚轮 / 焦点 / 控件动作（如 `clicked` / `double_clicked` / `text_changed` / `selected_index_changed` / `value_changed` / `key_pressed` / `focused` / `unfocused` / `scroll_changed`）与窗口几何动作（`moved` / `resized`）；篮子的 `files_dropped` / `basket_warning` | 同 `candidates`：`order` / `display` / `notice` / `adjust` / `online` / `extra` / `theme`；窗口要 `interactive`（辅助窗口还要 `aux:focus(true)`）才接鼠标 |
| `caret` | 脚本调过 `cloudime.caret()`，DLL 量到插入点之后（见下面“光标位置与安装目录”） | 同 `candidates`；载荷是插入点的屏幕矩形 + 所在显示器工作区（屏幕坐标 / 点） |
| 异步回调 | HTTP / MCP 结果回来那一拍（**所有脚本**） | 同 `candidates`；`passthrough` / `commit` / `commit_with_selected` 给了只记日志 |

主运行时与后台实例的 Lua 都跑在各自的脚本线程上：`key` / `candidates` / i 模式 `manual` 当拍同步等脚本结果，
`focus` / `caret` / `window` / `time` / `cloudime.every` / HTTP / MCP 回调异步执行，结果由下一次 tick 落地。
**自动触发脚本**（时间段 / 候选拼音 / 云输入 / 焦点程序 / 不带修饰键的单键）各自跑在后台脚本池的常驻 worker 里，拥有独立
Lua 状态（脚本自己的全局变量不会和别的脚本共享）；多个脚本按 `(priority, 加载顺序)` 合并，**后面返回的盖前面的**
（表里没写的项不动）。返回值类型严格匹配，写错记一条日志当没写。

### `key` 的载荷

| 字段 | 类型 | 说明 |
|---|---|---|
| `app` | 字符串 / `nil` | 宿主应用 exe 名（用来按应用分支） |
| `vk` | 整数 | 虚拟键码（如 `84` = `T`、`0xDE` = `'`、`13` = 回车） |
| `char` | 字符串 / `nil` | 这一键产生的字符（没有则 `nil`） |
| `ctrl` `alt` `shift` `win` `caps` `english_mode` | 布尔 | 修饰键状态 |
| `composing` | 布尔 | 是不是在组句（**这一拍是“引擎处理之前”，所以反映的是上一拍**） |
| `mode` | 字符串 | `"chinese"` / `"english"` / `"disabled"` |
| `highlight` | 字符串 | 这一刻**高亮候选的文本**（按键那一刻窗口里高亮的那条；没有候选时是空串）—— 想自己翻它就用它 |
| `cloud_commit` | 布尔 | 这一键是不是云输入候选上屏快捷键命中（只有 `cloud_input` 脚本会收到 `true`；普通 `key` 事件是 `false`） |

**组合键脚本**大多不在组句里：这类脚本要读光标前文就用 **`cloudime.context`**（不是 `cloudime.text.*`）——
清单写了 `needs_context = true` 时输入法在**没组句的每个按键之前**现刷一份，所以你按 `Enter` 时它已经包含
**上一次按键**的结果（刚敲的 `1.` 就在里面）—— 自动序号那类脚本靠的就是这个。**能不能读到取决于宿主**：
Windows 11 记事本不给光标前的文字，那里 `cloudime.context` 一直是空串（见[第 11 节](#11-调试与排错)）。
`cloudime.text.*` 那份整篇快照只随**组句**更新，组合键脚本一般用不上（可能 `nil` 或偏旧）。
⚠️ **脚本自己刚上屏的那一行，紧接着读回来可能少最后一个字符**（宿主差异，Firefox 实测）—— 靠它判断
“上一行是不是序号”时要能容忍；`Scripts/examples/auto-number/auto-number.lua` 记着自己刚写的序号来补全。

### `candidates` 的载荷

一张 **1 起**的数组（`list[1]` 是第一个候选），另有 `app`（宿主 exe 名）与 `pinyin`（本次组句拼音串）两个字段：

```lua
cloudime.on("candidates", function(list)
    for index, item in ipairs(list) do
        -- item.text    上屏的文本
        -- item.display 显示的文本（默认 = text）
        -- item.pinyin  词库读音（音节用空格连）
        -- item.weight  Core 算出来的排名权重（快捷候选没有这一项）
        -- item.kind    "chinese" / "english" / "shortcut" / "custom" / "sentence"
    end
end)
```

### 异步回调的载荷

`cloudime.http_get(url, timeout_ms, callback)`、
`cloudime.http_post(url, body, options, callback)` 与 `cloudime.http_request(url, options, callback)`
的 `callback` 收两个参数：

```lua
callback(result, candidates)
```

- `result`：成功是 `{ url = …, status = 整数, headers = { … }, body = 字符串 }`；连不上 / 超时是 `{ url = …, error = 字符串 }`。
  - `headers`：响应头表，**名字统一小写**，同名多值按出现顺序用 `, ` 连接（如 `result.headers.etag`、`result.headers["content-type"]`）。
  - `body`：**原始响应字节**（Lua 字符串不保证是 UTF-8，可含 NUL / 二进制；写文件用 `io.open(path, "wb"):write(result.body)`）。
- `candidates`：回调**这一刻**的候选表（与 `candidates` 事件那张一样，可能是空的表）。
  这张表里也带 `app`（回调那一刻**聚焦**的宿主程序名）；要按“发请求时那个应用”分支，才需要自己用闭包记下 `event.app`。

## 5. 返回值：动作表

处理函数返回一张表就是“要改的东西”。现在认这几项：

| 键 | 类型 | 意思 | 哪几拍认 |
|---|---|---|---|
| `passthrough` | `true` | 这一键**不吃**、原样交给应用（游戏里抢键就靠它） | 只有 `key` |
| `commit` | 字符串 | 吃掉这一键、**直接上屏**这段文本（当前组句作废，已选文本也丢掉） | 只有 `key` |
| `commit_with_selected` | 字符串 | 吃掉这一键、**把组句里已选文本接在前面**一起上屏（如已选「云」、给「输入法」→ 上屏「云输入法」） | 只有 `key` |
| `notice` | 字符串 | 候选窗顶部那一行右侧显示一句提示（随这一帧下发，下一次按键清） | 都认 |
| `extra` | 字符串 / 表 / `false` | 候选窗**额外内容**区：写 / 清（每行可带脚本定义的角标 `badge`） | 都认 |
| `order` | `{2, 1}` | 候选排序：1 起的下标按这个顺序排到前面，没列到的按原顺序接在后面 | 都认 |
| `display` | `{[1] = "译①"}` | 候选显示：原下标（1 起）→ 显示的文本（**上屏的仍是 `text`**） | 都认 |
| `adjust` | `{["云朵"] = 2.0}` | 加权 / 降权：词文本 → 系数（`> 1` 加权、`< 1` 降权、给 `0` 沉底） | 都认 |
| `online` | 字符串 / 表 / `false` | 候选窗**底部单独那一行**（在线翻译）：写 / 清 | 都认 |
| `theme` | 字符串 / `false` | 换主题：给名字（可带 / 不带 `.json`）**写进配置并重启输入法服务**换上，`false` 回本进程启动时配置里那份（**候选窗开着时等它关掉再换/重启**） | 都认 |

细节：

- **`order` / `display` 不绕开引擎**：它们改的是这一屏候选的布局本身，之后的方向键、数字键、空格、
  鼠标点选都按新的走；真正上屏什么仍然由引擎决定，高亮也跟着原来那个候选走。
- **`adjust` 是一整份替换**：给的是一张新表，没列到的词回到原始词频。它乘在**词频那一层**
  （结构键、读法层级、纠错与联想折扣都不动），所以“覆盖字母少的词”不会因此跑到“覆盖满的词”前面。
  写在 `key` 里当场生效（这一键的排序就用上）；写在 `candidates` / 回调里则影响**下一次查询**。
- **`extra`** 的写法：`extra = "文本"`（一行）、`extra = false`（清掉）、
  `extra = { text = "…", badge = "云" }`（一行 + 角标）、`extra = { "第一行", { text = "云候选", badge = "☁️" } }`
  （多行，每项可带可选 `badge`）。角标完全由脚本定义，云输入候选建议用 `"云"` 或 `"☁️"`；
  没有设置页选项。额外内容每次重算候选先清掉（旧拼音的云候选不会挂着），脚本在 `candidates` 事件或
  异步回调里重新写；组句结束也会清。`extra = false` 可主动清掉。
- **`commit_with_selected`**：和 `commit` 的区别只有上屏文本 —— 它把当前组句里已经选中的文本接在
  脚本给的文本前面，再一起交给应用；组句里还没选的拼音丢掉。没有已选文本时等同于 `commit`。
  同一张表里同时写 `commit` 与 `commit_with_selected` 时以后者为准。
- **`online`** 三种写法：`online = "文本"`（完成态）、`online = false`（清掉）、
  `online = { text = "…", state = "waiting" | "result" | "error" }`（`state` 不认识按 `result` 处理并记日志）。
  写进去的就是那一行的**原文**：`Ctrl + 反引号` 上屏的是它，“在线 ”这个前缀是输入法画的 —— **脚本别自己再加**。
  这一行**支持多行**（文本里有 `\n` 就按几行画，窗口跟着变高），也参与 `Ctrl + 反引号`
  （在线那条排在释义列表最前面、标 `(在线)`），详见 [`docs/design/online-translate.md`](docs/design/online-translate.md)。
- 只有那一次调用的返回值算数：**没有按键的两拍**给 `passthrough` / `commit` / `commit_with_selected` 只记一条日志。
- **`theme` 会写配置并重启输入法服务**：给名字就把它写进 `[theme] curr_theme` 再重启服务（和设置页“应用主题”同一套 —— 重启才一定换上，选择也留了下来）；`false` 回**本进程启动时**配置里那份。它与 `cloudime.apply_theme(名字)` 是同一条路，一拍里两个都给了**返回值优先**；
  **候选窗开着（正在组句）时先挂起、等候选窗关掉那一拍才换/重启**（免得正在看候选的人被打断）；
  名字找不到时按缺省主题画、记一条日志，**不写配置也不重启**（免得下次启动按缺省画）。
  ⚠️ 重启会把输入法服务换成新进程，正在打字的程序会断一下再连上（约 1–3 秒）—— 别在“每按一键”的场景里反复换主题。

## 6. `cloudime` 表：API 参考

### 加载期

```text
cloudime.script{ … }               -- 清单，必须最先调一次（见第 3 节）
cloudime.on(事件名, function(载荷) … end)   -- 登记处理函数，只能在加载期调
cloudime.v_mode.register(前缀, 候选表)      -- 登记 V 模式静态候选，只能在加载期调
```

`cloudime.v_mode.register(前缀, 候选表)`：

- `前缀`：`v` 之后要敲的串，1–16 位小写字母 `a-z`；不能是 `rq` / `sj` / `xq` / `xz`；
- `候选表`：1–128 条，每条 `{ text = "上屏文本", display = "显示文本", priority = 10 }`，
  只有 `text` 必填；`priority` 越大越靠前，缺省 `0`（范围 `-1000`–`1000`，超出会夹到边界）；
- 返回 `true` / `false`（被拒绝时写日志，不影响脚本本身）；
- 同一前缀只能注册一次（先注册者生效）；敲 `v` + 前缀时，脚本候选排在内置候选之后；
- 查询只读静态表，不执行 Lua；全键 / 双键 / 形码的 V 模式都接，但只认 `body == prefix` 精确匹配；
- 详细规则见 `docs/design/v-mode-scripts.md`。

### 随时可用

| 方法 | 说明 |
|---|---|
| `cloudime.log(消息)` | 往运行日志写一行（info 级）。`消息` 要字符串 |
| `cloudime.context` | **字段**（不是函数）：光标前文 —— 应用里已经输入、不在候选窗口里的那段文本。每次派发前刷新，第一次派发前是空串 |
| `cloudime.text.all(上限?)` | 输入框**整篇**文本 → `{ text = …, truncated = … }`；这一拍还拿不到时是 `nil`（见下） |
| `cloudime.text.before(上限?)` | 同上，但只取**光标之前**那一段 |
| `cloudime.text.after(上限?)` | 同上，但只取**光标之后**那一段（从光标那个字符起） |
| `cloudime.clipboard.settext(文本)` | 把 `文本` 写进剪贴板（覆盖原来的内容）。写不进去（被别的程序占着）**报错** |
| `cloudime.clipboard.gettext()` | 读剪贴板里的文本 → 字符串；里面没有文本（图片 / 文件 / 空）给 `nil`；打不开**报错** |
| `cloudime.clipboard.clear()` | 清空整个剪贴板（所有格式，不留下空文本）。打不开**报错** |
| `cloudime.keyboard.press(组合键)` | 模拟一次组合键，例如 `"ctrl+c"` / `"ctrl+enter"`；支持 `ctrl` / `alt` / `shift` / `win` + 一个普通键。发送前会短暂等待当前按住的修饰键（Ctrl / Alt / Shift / Win）松开，再发给前台窗口 |
| `cloudime.run(命令)` | 起外部程序，**启动就返回、不等子进程**（等同 `os.execute`） |
| `cloudime.every(间隔毫秒, 回调)` | **加载期**登记一个周期回调（`1`–`60000` 毫秒）；工人循环按最近定时器期限唤醒，到点调 `回调()`。回调按登记它的脚本清单上紧 `budget` / `timeout`，返回的动作表按“没有按键的那一拍”处理 |
| `cloudime.caret()` | 请求一次**光标位置**：DLL 在下一次按键处理完之后量插入点，结果以 **`caret` 事件**送来（不是返回值，见下） |
| `cloudime.install_dir()` | 安装目录的绝对路径（`Scripts\` / `Images\` 的上一级）；测试 / 没有安装目录时给 `nil` |
| `cloudime.install_path(相对路径)` | 安装目录里的文件绝对路径（如 `"Images/SVG/打叉.svg"`）；文件不存在给 `nil`，`..` 跑出安装目录**报错** |
| `cloudime.shared_path(文件名)` | **当前脚本文件夹** `shared\` 里的共享 Lua 绝对路径；不存在给 `nil`，跑出该目录**报错** |
| `cloudime.layout_path(文件名)` | **当前脚本文件夹** `layouts\` 里的 JSON 布局绝对路径；不存在给 `nil`，跑出该目录**报错** |
| `cloudime.dll_path(文件名)` | **当前脚本文件夹** `dlls\` 里的 DLL 绝对路径；不存在给 `nil`，跑出该目录**报错** |
| `cloudime.saved_path(相对路径?)` | **当前脚本文件夹** `saved\` 下的可写路径；自动建父目录，空参数返回 saved 根目录，`..` / 绝对路径**报错** |
| `cloudime.get_theme()` | 当前生效主题的颜色表（`{ candidate = { … }, bar = { … }, tip = { … } }`，颜色是 `#AARRGGBB`）；详见下面“主题颜色” |
| `cloudime.get_time()` | 当前**本地时间** → `{ year, month, day, hour, minute, second, weekday, unix }`；`weekday` 1 = 周一 … 7 = 周日，`unix` 是 Unix 秒（标准库的 `os.date` / `os.time` 也能用，这一份是不依赖标准库的稳定形状） |
| `cloudime.get_curr_config()` | 当前**配置**的一张表：**键名与 `config.toml` 一致**、分节同名（`candidate` / `input` / `general` / `theme` / `translate` / `status_bar` / `debugging` / `script` / `word_bank` / `phrase` / `update`）；`theme` 那一节多一个 `available`（可选主题名列表）。每次调用读的都是**当前**那份（配置热加载后跟着变） |
| `cloudime.foreground_app()` | 当前**前台程序**的 exe 名（如 `"notepad.exe"`）；没聚焦任何程序给 `nil`。**随时可问**，不必等事件 —— 事件载荷里的 `app` 也是同一个值（`key` / `candidates` / `time` / 回调都带） |
| `cloudime.apply_theme(名字)` | 换上这份主题：**写进配置 `[theme] curr_theme` 并重启输入法服务**（与设置页“应用主题”同一套；重启才一定换上、选择也留下）。名字可带 / 不带 `.json`；`false` 回本进程启动时配置里那份；名字写错按缺省主题画并记一条日志（**不写配置、不重启**）。**候选窗开着时等它关掉再换/重启** |

`cloudime.every(间隔毫秒, 回调)`：

- 只能在**加载期**登记（与 `cloudime.on` 同一个时机）；运行期再调会报错。
- 工人循环按最近定时器期限唤醒，实际触发时间通常接近设定间隔；若线程正在处理其他同步事件则顺延。
  回调执行太久时按“现在 + 间隔”排下一次，不会补跑、也不会连着触发。
- 回调不需要参数；要改窗口 / 候选 / 提示就照常调用对应 API。返回动作表时按“没有按键的那一拍”
  处理：认 `notice` / `extra` / `adjust` / `online` / `theme` / `order` / `display`，需要立即重算或改候选窗尺寸时
  调 `cloudime.candidate.redraw()` / `set_*`；`passthrough` / `commit` / `commit_with_selected` 给了只记日志。
- 适合自动保存、定时刷新这类轻量工作；不要在回调里做同步等待。

`cloudime.clipboard.*` 两条要知道的：

- 剪贴板是**全局资源**：别的程序正占着它时开头几次会失败（Server 短等重试几次，仍不行就报错）→ 建议 `pcall` 接住。
- `gettext()` 读得到**任何程序**刚放进剪贴板的东西（密码管理器复制的密码也算）—— 这是你自己写的脚本、风险自担；
  输入法不拦也不记。空的剪贴板给 `nil`（与“打不开”区分：后者报错）。
- `clear()` 调 `EmptyClipboard` 清空所有格式，比 `settext("")` 更彻底（`settext("")` 还会留一条空文本格式）。

`cloudime.keyboard.press(组合键)`：

- 组合键是 `+` 分隔的字符串，修饰键支持 `ctrl` / `alt` / `shift` / `win`，后面跟一个普通键：
  `"ctrl+c"`、`"ctrl+enter"`、`"alt+tab"`；字母大小写不敏感，也支持 `enter` / `tab` / `esc` /
  `space` / `backspace` / `delete` / 方向键 / `home` / `end` / `pageup` / `pagedown` / `f1`–`f12`。
- 发送给**当前前台窗口**。脚本里请先确认目标窗口仍然在前台；脚本窗口自己拿到焦点后，
  组合键会发给脚本窗口。
- 快捷键触发脚本时，Ctrl / Alt / Shift / Win 往往还按着；接口会先短暂等待**所有物理修饰键**松开
  （最多约 450 ms），再注入组合键，避免把 `Win+Alt+F11` / `Ctrl+Alt+Y` 里的 Win / Alt 带进 `Ctrl+C`。
- 发完后固定等约 400 ms 再返回，方便脚本紧接着读剪贴板；调用会阻塞脚本线程。
- 只用于简单的本机快捷操作；它不是自动化测试工具，也不保证所有以管理员权限运行的窗口都接收注入按键。

`cloudime.text.*` 的几件事：

- **上限按显示宽度算**：西文 / 半角 **1**、中文 / 全角 **2**；三个入口的缺省都是 **2^64-1**（等于不限）。
  超上限时**留光标附近**：`before` 从头部丢、`after` 从尾部丢、`all` 是“前一半 + 后一半”（哪边不够就多留
  另一边），返回值里 `truncated = true`。
- **可能给 `nil`**：整篇只有输入法 DLL 读得到（它在应用进程里），Server 只能等它送 ——
  **刚启动、或换了输入框 / 会话（重连）**之后第一次调用是 `nil`，**换一段组句再试**就有。DLL 的读发生在
  起组句那一键的编辑会话里、晚于按键本身，所以**起组句那一键**的脚本拿到的还是上一份。**组句结束不清快照**：
  同一段组句从第二键起、以及**下一段组句的第一键**都能拿到，而**下一段组句起始又会把新的一份送上来** ——
  快照跟着文档走（刚上屏的字也在里面；当前还没上屏的拼音不在）。
  **组合键脚本**（一般不在组句里）读前文请用 **`cloudime.context`**：清单写了 `needs_context = true` 时
  没组句的每个按键之前现刷一份，读到的是**上一次按键之后**的光标前文；`cloudime.text.*` 这份整篇快照仍只随
  **组句起始**更新（组合键脚本一般拿不到）。
- **读不到的地方永远 `nil`**：密码框与声明了私密的输入框（浏览器无痕窗口就是）、不支持读光标外范围的控件，
  以及**只把输入框暴露成“局部上下文”的宿主**（Windows 11 记事本实测：它的 TSF 上下文按选区 / 组句
  圈成局部，整篇读不到，这时一律 `nil`）。整篇最多 20 万个 UTF-16 单元（约 10 万汉字，写死不可配）；
  **没有任何脚本时完全不读**（零开销），有需要整篇的脚本时每段组句起始读一次（成本与文档大小成正比），
  有 `key` 脚本时每个按键前读一次光标前文（很短，几十个字）。

### 光标位置与安装目录

`cloudime.caret()` 是**请求**，不返回位置：Server 在下一次按键的 `KeyResult` 里请 DLL 量一次插入点，
DLL 用只读编辑会话量完发回来，Server 再派一次 **`caret`** 事件（在按键处理函数里调用时，就是这一键）。

```lua
cloudime.on("key", function(event)
    if event.vk == 0x72 then                 -- F3
        cloudime.caret()
    end
end)

cloudime.on("caret", function(pos)
    -- 屏幕坐标，单位是点（100% 缩放下 1 点 = 1 像素）
    -- pos.left / top / right / bottom                       插入点矩形
    -- pos.work_left / work_top / work_right / work_bottom   所在显示器工作区
    -- pos.scale                                             那一屏的缩放（DPI / 96）
    win:show{ x = pos.left, y = pos.top - 30 - 140 }
end)
```

- 拿不到插入点时 DLL 退回鼠标位置（一个零宽的近似矩形），所以事件总会来；不在文本输入里时位置没有意义。
- 这些值已经是**点**，可以直接喂给 `win:show{ x, y }`（不用自己乘 DPI）。
- `cloudime.install_dir()` 给安装目录绝对路径；`cloudime.install_path("Images/SVG/打叉.svg")` 给它下面
  文件的绝对路径（文件不存在给 `nil`，跑到安装目录外**报错**）。`svg` 元素的 `path` 可以直接吃这个结果。

### 主题颜色

`cloudime.get_theme()` 每次调用都读**当前生效**的主题（`cloudime.apply_theme` 换过也跟上），返回：

```lua
{
    candidate = { background, highlight, shadow, pinyin, pinyin_caret,
                  highlight_text, text, highlight_index, index, page_number,
                  badge, translate_meta, translate_learned, translate_fresh, extra },
    bar = { background, icon, shadow },
    tip = { background, icon, shadow },
}
```

颜色都是 `#AARRGGBB` 字符串，可以直接用到元素的 `color` / `tint` / 区域颜色上：

```lua
local theme = cloudime.get_theme()
local background = theme and theme.candidate.background or "#FFFFFFFF"
local text       = theme and theme.candidate.text or "#FF222222"
```

加载脚本的那一刻 Server 还没接上主题钩子，可能给 `nil`；在 `startup` / `key` / `window` 等事件里调用总是有的。

### HTTP（异步，时限必给）

```text
cloudime.http_get(url, timeout_ms, function(result, candidates) … end)

cloudime.http_post(url, body, {
    timeout_ms = 6000,                                  -- 必给，> 0，且不能超过清单里的 timeout
    headers    = { ["Content-Type"] = "application/json" },
}, function(result, candidates) … end)

cloudime.http_request(url, {
    method     = "PROPFIND",                            -- 必给：任意合法 HTTP method（GET / PUT / DELETE / PROPFIND …）
    timeout_ms = 6000,                                  -- 必给，> 0，且不能超过清单里的 timeout
    headers    = { Depth = "1", ["Content-Type"] = "application/xml" }, -- 可选
    body       = "<d:propfind/>",                       -- 可选：Lua 字符串按原始字节发送
    redirect   = "manual",                              -- 可选："follow"（缺省）或 "manual"
    auth       = { scheme = "basic", username = "u", password = "p" }, -- 可选
}, function(result, candidates) … end)
```

- **时限必给**：给 `0` 或不给直接报 Lua 错、请求不发；超过清单 `timeout` 也当场报错。
- 请求在自己的线程上跑，工人线程只收结果；**超过时限才回来的结果一律丢掉**。
- `http_post` / `http_request` 的表头名字 / 值、`method`、`redirect` 与 `auth` 在 Lua 那层先校验，不合法当场报错
  （不给后台线程 panic 的机会）；`auth` 与 `headers.Authorization` 不能同时给。
- `http_get` / `http_post` 的调用签名保持兼容；现在的结果同样带 `headers`，`body` 也按原始字节返回。
- 输入法**不解析 JSON / XML**：`result.body` 是原始字节，要抠字段就自己用 `string.match` 或带个小解析
  （脚本仓库“小牛候选翻译”里的 `example-niutrans.lua` 用最朴素的
  `:match('"tgtText"%s*:%s*"(.-)"')`）。
- 想让回调生效，清单按 `sync = false, handover = "callback"` 写（两者必须自洽：`true` 配 `"return"`）。

`http_request` 的 `redirect` 与 `auth`：

- `redirect` 缺省 `follow`：跨源重定向会由运行时丢掉 `Authorization` 等敏感头（Digest / NTLM 也不会跨源回发凭据）；
  `manual` 不跟随，3xx 的状态码、`Location` 等响应头和响应体原样交给脚本（WebDAV 模块应显式用 `manual`）。
- `auth.scheme` 支持四种：
  - `"basic"`：`{ scheme = "basic", username = "…", password = "…" }`
  - `"bearer"`：`{ scheme = "bearer", token = "…" }`
  - `"digest"`：`{ scheme = "digest", username = "…", password = "…" }` —— 第一次收到 `401` 的 Digest challenge 后
    由运行时计算摘要并重发一次（请求体可重放）；再次 `401` 直接返回状态码，不循环重试。
  - `"ntlm"`：`{ scheme = "ntlm", username = "…", password = "…", domain = "…", workstation = "…" }` ——
    `domain` / `workstation` 可选（用户名也可写 `DOMAIN\user`）；运行时在同一 HTTP/1.1 连接上完成 NTLMv2 握手
    （Type1 → Type2 → Type3）并重放请求体。只支持 NTLMv2，不支持 NTLMv1 / LM；未接 TLS 通道绑定（channel binding），
    强制 Extended Protection 的服务器可能拒绝。
- 认证凭据只在请求内存里使用，不写日志、不拼进 Lua 错误文本；`http://` 明文传输时凭据在网络上是明文的，
  除本机 / 可信内网外请用 `https://`。
- 目前**没有内建的 WebDAV API**：需要 WebDAV 的脚本在各自脚本文件夹的 `shared\webdav.lua` 里用
  `cloudime.http_request` 实现协议（XML / 路径编码 / `If-Match` 等条件头）；冲突只报告不覆盖时，用
  `If-None-Match: *` / `If-Match: <ETag>` 并由脚本检查 `412`，不要把 `http_request` 的结果当成自动同步状态。
  云朵记事本（脚本 `notepad`）带了一份私有参考实现：`shared\xml.lua`、`shared\webdav.lua`、`shared\webdav_state.lua`，
  支持 `PROPFIND` / `MKCOL` / `GET` / `PUT` / `DELETE` / `MOVE` / `COPY`、条件写入和 `saved\webdav-state.json` 冲突状态；
  其他脚本需要时从脚本仓库复制到自己脚本的 `shared\`，不要做成全局公共模块。

### MCP（异步，调用外部 MCP Server）

先在 `%APPDATA%\CloudIME\mcp.toml` 里配置要连接的 stdio MCP Server：

```toml
[[servers]]
name = "search"
command = "C:\\Tools\\mcp-search.exe"
args = []
timeout_ms = 10000
allowed_tools = ["search"]

[servers.env]
API_KEY = "..."
```

脚本里：

```lua
cloudime.mcp.servers()                          -- 同步，返回配置里的名字
cloudime.mcp.start("search", 5000, function(result) … end)
cloudime.mcp.tools("search", 5000, function(result) … end)
cloudime.mcp.call("search", "search", { query = "云朵" }, 5000, function(result) … end)
cloudime.mcp.stop("search", 5000, function(result) … end)
```

- **必须显式 `start`**：MCP Client sidecar 和外部 MCP Server 都不随输入法启动，也不会在
  `tools` / `call` 时自动拉起；没 `start` 就调用会回 `error`。
- `servers()` 只读配置，不启动进程；`start` / `stop` / `tools` / `call` 都是异步回调，必须给 `timeout_ms`。
- `start` 的结果：`{ server, started = true, client_owned }`；`client_owned = true` 表示这次是
  脚本把 sidecar 拉起来的。`stop` 的结果：`{ server, stopped = true }`。
- **脚本拉起的进程在链尾自动关**：从 `start` 开始，到这条脚本的异步任务链结束（所有 `call`
  回调都跑完、没有挂起的 MCP 请求）时，运行时会 `stop` 它启动的 Server，并关掉由 Lua 拉起的
  sidecar；不需要也可以自己提前 `stop`。
- 手动启动的 sidecar（用户自己运行 `cloudime-mcp-client.exe --config %APPDATA%\CloudIME\mcp.toml`，
  默认管道名可省略 `--pipe`）不会被脚本关掉；脚本只停自己 `start` 的 Server session。
- 参数表转成 MCP 的 JSON：字符串键 → 对象，从 1 连续的整数下标 → 数组；空表按对象处理。
- `tools` 的回调结果：`{ server, tools = { { name, description }, … } }`。
- `call` 的回调结果：`{ server, tool, content, structured, is_error, error }`。
- 失败时回调结果带 `error`（未知 Server / 未 start / 工具不在白名单 / 超时 / 外部进程退出），**不自动上屏**。
- 只能调用 `mcp.toml` 里配置的 Server 和 `allowed_tools`；脚本不能动态新增 Server。
- 一个脚本 `start` 的 Server 只给它自己这一轮任务用，别跨脚本共享；正常输入不经过 sidecar。
- JSON 的 `null` 在 Lua 表里是 `nil`（对应的键会消失）。
- 修改 `mcp.toml` 后重启 Server 生效（第一版不热加载）。

### 候选窗

| 方法 | 说明 |
|---|---|
| `cloudime.candidate.width()` | 候选窗**内容区宽度**（单位点）。不在组句 / 还没画过时是 `nil`，脚本自己回退。折行就按它来 |
| `cloudime.candidate.height()` | 候选窗**内容区高度**（单位点）。不在组句 / 还没画过时是 `nil`；用于把独立窗口摆在候选窗旁边 |
| `cloudime.candidate.is_showing()` | 候选窗当前是否**实际可见**（布尔）：Server 候选窗窗口真正显示时为 `true`，收起 / 独占全屏压制 / 还没画过时为 `false`。它由 UI 线程在显示 / 隐藏时更新，刚弹出或刚收起的那一瞬间可能有约一帧延迟；它是“窗口实际可见”，不是逻辑上的 `composing` |
| `cloudime.candidate.highlight.get_text()` | 当前**高亮候选的显示文本**（有 `display` 覆盖用覆盖后的显示文本，否则是候选文本）；没有高亮候选 / 不在候选状态时是 `nil`。它和 `key` 载荷里的 `event.highlight` 不同：后者是上屏文本（不看 `display` 覆盖） |
| `cloudime.candidate.highlight.set_text(文本)` | 改当前**高亮候选的显示文本**（只改显示，上屏仍是候选的 `text`，排序 / 学习不变）。**不带参数（`nil`）恢复默认显示**；没有高亮候选时忽略；非字符串且非 `nil` 当场报错。请求在本次事件处理结束后由 Server 落地，同一段处理里紧接着 `get_text()` 仍读到旧值，要读新值等下一次事件 / 回调 |
| `cloudime.candidate.cancel(keep_input)` | 取消 / 打断当前组句并关闭候选窗口。`keep_input` 缺省 / `false` / `nil`：取消上屏并关闭（相当于在候选窗按 `Esc`）；`true`：相当于按 `Insert`，只上屏已选文本、丢弃剩余拼音并关闭；当前候选窗状态不支持 `Insert`（以词定字 / 多释义选择 / `u` 模式非字母态 / `i` 模式脚本列表）时回退到取消上屏并关闭。没有候选窗口时无操作；`keep_input` 非布尔且非 `nil` 当场报错。请求在本次事件 / 回调结束后由 Server 落地 |
| `cloudime.candidate.redraw()` | 请 Server 把当前这一屏**重算一遍再重画**（会重新派发 `candidates`）。异步回调里改了自己的状态之后用它；在 `candidates` 里调没意义（那一拍本来就在重算） |
| `cloudime.candidate.set_min_width(点)` | 候选窗口的最小宽度（竖排、横排都生效）。范围 `0`–`2000`；**不带参数（`nil`）恢复默认** |
| `cloudime.candidate.set_page_size(5–9)` | 一页几个候选（直接改窗口高度）。不带参数恢复默认 |
| `cloudime.candidate.set_scale(倍数)` | 整个窗口按倍数缩放（等同 `Ctrl + 滚轮`）。范围约 `0.58`–`2.99`；不带参数恢复默认 |

- 单位是**点**：100% 缩放下 1 点 = 1 像素，渲染时随系统 DPI 与缩放一起放大。
- 尺寸三项**只在本次组句内有效**：组句结束回配置 / 滚轮的值（与 `Ctrl + 滚轮` 同级）。
  用户一滚滚轮就由滚轮接管缩放；脚本再设一次又会盖回来。
- `set_min_width` 竖排、横排都生效（展开成网格时窗口宽度由格子决定，不受它影响）。
- 想按窗口宽度排版（折行）：`online` / 提示那一行**左右各有 8 点内边距**，
  所以一行能用的宽度 = `width() - 16 - 前缀宽度`（见 [12.7](#127-按候选窗当前宽度折行长译文多行显示)）。
- `highlight.set_text` 改的是**显示文本**（和 `candidates` 事件返回的 `display = …` 同一条展示链），不会改变候选上屏的 `text`、排序、学习记录或 `event.highlight`；想确认改后的文本，用 `highlight.get_text()`（下一次事件 / 回调里读到）。
- `cancel(true)` 的已选文本和 `Insert` 一样交给应用上屏；没有已选文本时只丢弃组句、不写文档。`cancel()` / `cancel(false)` 不会上屏任何内容（包括已选文本）。

### 文字排版

**只能在处理函数 / 回调里用**：量尺由 Server 在脚本加载完之后才装上，加载期调 `cloudime.ui.*`
会报“量不了”；同理加载期读 `cloudime.candidate.width()` 总是 `nil`。

```text
cloudime.ui.measure(文本, 字体名?)   -- → { width = 点, height = 点 }
cloudime.ui.measure_tip(文本)        -- 同上，用“底部那一行（翻译 Tip / 在线）”的字体
```

字体名可选 `"pinyin"` / `"candidate"`（缺省）/ `"item_number"` / `"translate"`；写错当场报错。
量出来的是**点**，可以直接喂 `set_min_width`（同一个口径，装得下）。

```text
local box = cloudime.ui.truncate(文本, 行宽 [, 选项])   -- → { text, lines, truncated, width }
```

选项表 `{ mode = "ellipsis"（缺省）| "wrap", max_lines = 5, font = "candidate" }`：

- `"ellipsis"`：单行，放不下就从尾部去字、补“…”；
- `"wrap"`：按行宽贪心折行（**优先在空白处断**，中文这类没有空白的就从任意处断），
  最多 `max_lines` 行（夹到 1–20），剩下的在**末行**补“…”。

返回的 `text` 是最终文本（`"wrap"` 时里面带换行，直接写进 `online` 就按多行显示）、
`lines` 是行数、`truncated` 说明有没有截断过、`width` 是最宽一行的宽度。

### 脚本窗口

脚本可以自己建窗口：**独立窗口**（自己的生命周期）与**辅助窗口**（挂在某块脚本窗口旁边的小面板）。
两类窗口都由输入法在专用 CloudUI 宿主线程上建，和候选窗互不阻塞。
每个窗口与 `window` 事件都带 `script_instance`（这一次运行的实例编号，进程内不复用），
窗口事件只派给拥有该窗口的脚本实例。
**单实例规则**：每个脚本文件夹在运行时最多只有 1 个存活实例（例如只会存在一个云朵记事本窗口）。
手动 / 组合键脚本加载进主运行时；i 模式运行（含 `Shift+数字`）复用这一个实例，重复运行不会再开第二份。
自动触发脚本各自是后台脚本池里的**常驻实例**（独立 Lua 状态，监听自己的时间段 / 候选 / 云输入 / 焦点 / 单键事件并持续保留
自己的状态与窗口），不会随一次事件结束；窗口事件、`cloudime.every` 定时器和 HTTP / MCP 异步回调都继续交给同一个实例。
后台脚本池为每个常驻自动触发实例各预留一个 worker 线程（常驻实例另占线程，不占 `[script] worker_threads` 留给后台 / 手动实例的槽位）。
后台实例调用 `cloudime.caret()` 的请求、定时器 / 异步回调返回的候选动作（`notice` / `extra` / `adjust` / `online` / `theme` /
`order` / `display`）以及 `cloudime.candidate.redraw()` / `set_*` 都和主运行时一样落到当前候选状态；
后台 HTTP / MCP 回调的第二个参数同样拿到主运行时当前这一屏候选（候选表 + `app` / `pinyin`）。

> **布局格式（2026-12-14 起）**：窗口内容只支持 **Cloud UI AppLayout**（顶层 `version: 2` + `window` + `page`，
> `{{...}}` 数据绑定）。旧 v2 页面树、旧 v1 元素表、内联 `set_content` 与 `cloudime.image.load`
> 均已移除；布局文件不是 AppLayout 时会明确报错。AppLayout 的完整字段见 CloudUI 仓库的
> `docs/design/app-layout.md`。

**默认规则**：控件布局写在 **AppLayout JSON 文件**里，用 `cloudime.window.create{ layout = 路径 }` 或
`win:load_layout(路径)` 加载；Lua 只负责交互、数据、位置和少量属性更新。

```lua
local win = cloudime.window.create{
    name = "统计",
    layout = cloudime.layout_path("main.json"),
    data = { total = 12, rows = { "甲", "乙" } },  -- {{total}} / {{rows}} 的绑定数据
    interactive = true,                           -- 接不接鼠标（缺省 false = 鼠标穿透，纯展示）
    shadow = true,                                -- 与候选窗同源的阴影（缺省 true）
}
win:set_data{ total = 13, rows = { "甲", "乙", "丙" } }  -- 只换数据，不重读布局
win:show{ x = 100, y = 100 }      -- 屏幕坐标（点）；不写 = 上次位置 / 居中
-- win:hide()                     -- 收起（内容留着）
-- win:close()                    -- 销毁

-- 辅助窗口：挂在上面那块窗旁边（贴宿主自动选边）
local aux = cloudime.window.create_auxiliary{
    owner = win,
    layout = cloudime.layout_path("aux.json"),
    data = { note = "附注" },
    gap = 16,
    interactive = false,
}
aux:show()
```

布局文件最小示例：

```json
{
  "version": 2,
  "window": {
    "title": "统计",
    "size": [360, 240],
    "show_close": true,
    "show_maximize": true,
    "show_minimize": true,
    "allow_resize": true
  },
  "page": {
    "layout": { "direction": "column", "gap": 8, "padding": 12 },
    "children": [
      { "type": "label", "text": "共 {{total}} 条" },
      { "type": "list_box", "name": "rows", "height": 160, "items": "{{rows}}" }
    ]
  }
}
```

- `create{ name, width?, height?, interactive?, shadow?, layout?, data? }`：`width` / `height` 没写时加载 AppLayout 后以 `window.size` 为准；显式写了则覆盖布局的默认尺寸（恢复上次窗口大小用）；不写 `layout` 时先建空窗，之后再 `load_layout`。
- `create_auxiliary{ owner, name?, width?, height?, gap?, modal?, center?, interactive?, shadow?, layout?, data? }`：
  `owner` 必给（脚本建过的独立窗口句柄）；忽略布局里的标题栏字段，自动贴在宿主右侧（放不下改左侧），
  保持置顶并随宿主关闭。`modal = true` 是模态辅助窗口：显示期间宿主窗口不接受鼠标 / 键盘输入，隐藏或关闭后恢复
  （同一宿主同时只应开一个模态辅助窗口）；`center = true` 每次显示都按宿主**内容区**正中重新居中（覆盖自动贴边与 `gap`）。
- AppLayout 控件可以写 `"events": { "clicked": "on_save", "text_changed": "on_title" }`，
  宿主会把处理器名放进 `event.handler`；按钮是 `clicked`，文本是 `text_changed`，列表选中是
  `selected_index_changed`，开关 / 复选 / 滑轨 / 下拉 / 日历 / 颜色 / 字体是 `value_changed`。
  日历 / 颜色 / 字体事件分别额外带 `event.date`（`YYYY-MM-DD`）、`event.color`（`#AARRGGBB`）、
  `event.font`（`字体名, 字号,代码`）；篮子拖放收下文件是 `files_dropped`（`event.files` 列表），
  忽略文件时的警告是 `basket_warning`（`event.path` / `event.message`）。
  `TextPreedit`、`ActivePanelChanged` / `ActivePanelLayerChanged`、`ControlActivated` 目前只记宿主 debug 日志，
  不转发到 Lua。
- AppLayout 的 `text` / `items` 绑定 `{{...}}` 时，**数据是唯一来源**：优先用 `set_data` 改；
  `set_text` / `set_list_items` 是一次性写入，下一次 `set_data` / 数据变化会覆盖它。

**窗口句柄上的方法**：

| 方法 | 说明 |
|---|---|
| `win:load_layout(path, data?)` | 换 AppLayout 布局（顶层 `window` + `page`）；`data` 是 `{{...}}` 绑定数据；旧 v1 / v2 布局会报错 |
| `win:set_data(data)` | 只换 AppLayout 的绑定数据，不重读布局文件 |
| `win:set_visible(path, visible)` | 已退役，调用会报错；AppLayout 请写 `visible` 绑定再用 `set_data` 改值 |
| `win:set_scroll(name, offset)` | 设置名为 `name` 的 `scrollable_page` 垂直偏移（点） |
| `win:get_text(name)` | 读某个 `text_edit` / `text_box` 最近一次文本；控件不存在 / 还没有文本时是 `nil` |
| `win:set_text(name, text)` | 设置某个 `text_edit` / `text_box` 的文本（按控件名找，整份替换、光标放到末尾） |
| `win:set_list_items(name, items)` | 运行时替换一个 AppLayout `list_box` 的行（字符串数组；只保留标题） |
| `win:select_all(name, all?)` | 全选；`all` 缺省 `true`，传 `false` 取消选择 |
| `win:replace(name, find, text)` | 把文本里的 `find` 全部替换成 `text`（`find` 为空不做事） |
| `win:clear(name)` | 清空某个 `text_edit` / `text_box` |
| `win:show{ x = …, y = … }` | 显示；坐标是内容区左上角的屏幕坐标（点），不写沿用上次位置 / 居中 |
| `win:hide()` | 收起（不销毁） |
| `win:close()` | 销毁；独立窗口连名下资产一起放掉 |
| `win:focus(true / false)` | 独立窗口 / 辅助窗口拿键盘焦点或把逻辑焦点指定给它；`focus(false)` 报错，收起请用 `hide` |
| `win:focus_text(name)` | 把键盘焦点交给某个 `text_edit` / `text_box` 控件 |
| `win:get_selected_index(name)` | 读 `list_box` 选中项（0 起下标，`-1` 表示未选中） |
| `win:set_selected_index(name, index)` | 设置 `list_box` 选中项（0 起下标，`-1` 清空） |
| `win:get_scroll_offset(name)` | 读 `list_box` 最近一次滚动偏移 |
| `win:list_box(name)` | `list_box` 句柄：属性 `selected_index` / `scroll_offset`（可读，`selected_index` 可写）；`scroll_to(index)` 当前报错，请用 `set_scroll` 或数据绑定 |
| `win:basket(name)` | `basket` 句柄：`files()` / `picked()` 与整理、读写、同步方法；见下面“篮子（`basket`）” |

**篮子（`basket`）**：布局里写 `{ "type": "basket", "name": "drop", "max_capacity": 1, "filter": ["txt"] }`。
句柄由 `win:basket(name)` 取得，方法同步转到 CloudUI 宿主线程执行；失败抛 Lua 异常（如文件被删除 / 移动后
`synchronize` 抛“文件未找到”，可用 `pcall` 捕获）：

```lua
local basket = win:basket("drop")
local files = basket:files()          -- { { id = "file-1", path = "C:\\...", name = "a.txt" }, ... }
basket:pick_up("file-1")              -- read_file / save_file 之前要先拿出一个文件
local text = basket:read_file("text") -- "text" / "binary" 返回 Lua 字符串；"stream" 返回数据流对象
basket:save_file("text", "改后的内容") -- 只改内存，不落盘
basket:synchronize("file-1")          -- 核对路径仍是原文件后写回磁盘
basket:discard("file-1", true)        -- 丢弃并释放占用；第二个参数 true = 先保存（缺省 false）
```

| 方法 | 说明 |
|---|---|
| `basket:files()` | 当前文件列表（按拖入顺序）：每项 `{ id, path, name }` |
| `basket:picked()` | 当前拿出的文件标识符；没有时 `nil` |
| `basket:pick_up(id)` | 拿出（选中）文件，供 `read_file` / `save_file` 使用 |
| `basket:read_file(mode)` | 读取当前拿出的文件；`mode` 是 `"stream"` / `"text"` / `"binary"` |
| `basket:save_file(mode, data)` | 写当前拿出的文件（只改内存）；`text` 要字符串、`binary` 要字符串（可含任意字节）、`stream` 要字符串或数据流对象 |
| `basket:synchronize(id)` | 把该文件的内存更改写回文件系统；路径被删除 / 移动 / 替换成别的文件时报“文件未找到” |
| `basket:reload(id)` | 取消内存更改并重新从文件读取 |
| `basket:clone_to_file(id, absolute_path)` | 按当前逻辑内容复制副本到绝对路径（不改变原文件与占用） |
| `basket:discard(id, save?)` | 丢弃文件并释放占用；`save` 缺省 `false`，`true` 时先同步到磁盘 |
| `basket:clear(save?)` | 清空篮子；`save` 缺省 `false`，`true` 时先逐个同步（任一失败则全部保留并抛异常） |

`read_file("stream")` 返回的数据流对象带内存缓冲和游标：`stream:read(count?)`（缺省读完剩余）、
`stream:write(bytes)`、`stream:seek(offset, whence?)`（`whence`：`"set"` 缺省 / `"current"` / `"end"`）、
`stream:position()`、`stream:set_position(pos)`、`stream:bytes()`（取整段缓冲）。`save_file("stream", stream)`
保存的是整段缓冲。

篮子事件走 `window` 事件：

- 拖入并收下文件：`event.action == "files_dropped"`，`event.control` 是篮子名，`event.files` 是本次新收下的
  `{ id, path, name }` 数组；布局节点可写 `"events": { "files_dropped": "on_files_dropped" }`，处理器名在
  `event.handler`。
- 文件被其它程序占用等被忽略：`event.action == "basket_warning"`，`event.control` 是篮子名，`event.path` 与
  `event.message` 给出被忽略的文件和说明；布局节点可写 `"events": { "basket_warning": "on_basket_warning" }`。

**同步对话框**（仍可用）：`message_dialog{…}` / `text_input_dialog{…}` 返回实例，属性（`font`、`text_size`、
`title_size`、`background`、`title_color`、`text_color`、`button_background`、`button_text_color`）与内容字段
在 `:show()` 之前改才有效，`:show()` 同步阻塞且只能调用一次。`message_dialog` 的 `buttons` 必须 1–4 个；
`text_input_dialog` 的 `allow_multiline` 决定多行 / 单行，取消时返回 `default_text`。

**系统“另存为”文件对话框**：`cloudime.window.save_file_dialog{…}` 返回实例，`:show()` 同步弹系统
`IFileSaveDialog`，返回选中的本地文件路径字符串；用户取消返回 `nil`；COM / 目录 / 对话框出错**报错**
（建议 `pcall`）。`owner` 可选（不传时没有宿主窗口也能弹）；其余字段：

| 字段 | 说明 |
|---|---|
| `title` | 对话框标题 |
| `default_name` | 默认文件名（如 `cloudime_261226203500.txt`） |
| `default_dir` | 默认目录（如 `cloudime.saved_path("")`）；目录无效 / `SetFolder` 失败会报错 |
| `default_extension` | 默认扩展名（如 `"txt"`，不带点） |
| `filters` | 过滤器数组：`{ { label = "文本文件 (*.txt)", extensions = { "txt" } }, … }`；`"*"` / 空列表显示 `*.*` |

属性和 `default_name` / `default_dir` / `default_extension` 在 `:show()` 前可改、只能 `show` 一次；
`:show()` 会阻塞脚本线程直到用户保存或取消（受清单 `timeout` 上限约束）。
旧的 `create_dialog` 与 `set_modal` 接口已移除。

**事件与边界**：

- `interactive = true` 的窗口才接鼠标 / 焦点；辅助窗口默认鼠标穿透，要 `aux:focus(true)` 才真正接输入。
- 独立窗口是普通顶层窗口（不置顶，可正常接收系统焦点；`interactive = false` 时不抢焦点且整块鼠标穿透）；
  辅助窗口置顶并随宿主关闭。候选窗口始终在脚本窗口上面，编辑文字时不会被脚本窗口遮住。
- `window` 事件载荷字段保持：`window` / `id` / `script_instance` / `action` / `x` / `y` / `window_x` / `window_y` / `width` / `height` /
  `element` / `region` / `control` / `subpage` / `instance` / `item_index` / `item_key` / `control_path` / `handler` / `text` / `index` /
  `child_action` / `key` / `modifier` / `value` / `date` / `color` / `font` / `files` / `path` / `message` / `delta` / `ctrl` / `alt` / `shift`。
- `moved` / `resized` 在窗口拖动 / 缩放后派发（最大化期间不发），载荷带 `window_x` / `window_y`（内容区左上角屏幕坐标，点）与 `width` / `height`（内容区尺寸，点）；配合 `create{ width, height }` 与 `win:show{ x, y }` 可恢复上次的位置和尺寸（云朵记事本写在脚本 `saved/window.json`）。
- `key` 载荷在脚本窗口拿到焦点时多带 `window` / `window_id`；能收到哪些键仍由清单的组合键配置决定。
- `cloudime.image.load`、`set_content`、`text_list`、`update_content`、`combine_region` / `prune_region`、
  `set_button_background` / `set_selection_background` 等旧元素表接口已移除。

## 7. 标准库与运行环境

- 语言是 **Lua 5.1**（LuaJIT）。`string` / `table` / `math` / `os` / `io` / `package` 都在；
  **没有 `debug` 库**；LuaJIT 的 `bit` 库可用（源码仓库 `Scripts/examples/md5/md5.lua` 就靠它）。
- 脚本的 **JIT 关掉**了（LuaJIT 编成 trace 之后不再检查调试钩子，预算就失效了），`jit.on` 也收掉了。
- 刻意改过的几处（都是“会退进程 / 会卡住”的入口）：

| 原本 | 现在 |
|---|---|
| `os.exit(…)` | 只记一条日志，不退进程（退了所有应用都会断线） |
| `os.execute(命令)` | 转发到 `cloudime.run`：**启动就返回、不等子进程**（`os.execute('notepad.exe')` 照常能开程序） |
| `io.popen(…)` | 直接报错（它是同步的，会把输入法卡住）。发网络请求用 `cloudime.http_get` / `cloudime.http_request` |
| `io.stdin` | 关掉（Server 由控制台启动时 `io.read()` 会一直等输入） |
| `coroutine.create` / `coroutine.wrap` | 直接报错（Lua 的预算钩子每个线程一份，协程里的死循环拦不住） |

**没用 `debug` / 没协程 / 关 JIT** 这三条是同一件事的三个角度：让“指令预算”这道闸真的拦得住。

## 8. 稳定性闸门

脚本卡住堵的是**所有应用**，所以有四道闸：

| 闸 | 做法 | 防住什么 |
|---|---|---|
| 指令预算 + 墙钟 | 每次调用按**该脚本清单**里的 `budget`（缺省一亿条，只能收窄）与 `timeout`（必写）上紧限额；超了从钩子里报错，按运行期异常处理 | 死循环、跑太久的脚本。运行期异常会弹 message dialog 提示异常内容，并把该脚本从脚本池销毁；其他脚本与按键照旧 |
| 脚本的 JIT 关掉 | `jit.off()`，并把 `jit.on` 收掉 | “热循环被 JIT 编走、预算钩子失效” |
| 没有 `debug` 库 | mlua 的 `Lua::new()` 只开安全子集 | 脚本主动 / 无意摘掉预算钩子 |
| 不给协程 | `coroutine.create` / `wrap` 报错 | “把死循环藏在协程里” |

**运行期异常**：处理函数 / 定时器 / 异步回调出错（含超预算 / 超时）时，先调清单里的 `on_error`，
然后用 message dialog 提示异常内容，并把这只脚本从脚本池销毁（关闭它名下的窗口、撤回它的处理函数 / 定时器 / V 模式候选）；
同一进程里的其他脚本继续运行。

**允许的“等”只有 `cloudime.http_get`、`cloudime.http_post`、`cloudime.http_request` 与 `cloudime.mcp.start` / `stop` / `tools` / `call`**
（都在自己的线程或 sidecar 进程里跑、时限必给）。在同步处理函数里自己等 = 卡住所有应用。

已知的残余风险（没法在 Lua 层便宜地堵）：`io.open` 打开**设备 / 管道路径**（`\\.\pipe\…`、`COM1:`）
与**慢速网络盘**上的读写仍可能长时间阻塞。路径是脚本自己写死的 —— 自担。

## 9. 状态与持久化

- **Lua 全局变量**：跨事件保留（`startup` 里初始化、`key` / 回调里用），
  但**跨应用共用**、**Server 重启就没了**（重启输入法服务等于清空）。
- 想真持久化就写文件，**写当前脚本文件夹的 `saved\`**：用 `cloudime.saved_path(...)` 拿路径，
  它会自动建 `saved` 和子目录，也不会跑出这个脚本文件夹。

```lua
local file = cloudime.saved_path("我的脚本/data.txt")

local function load_lines()
    local handle = io.open(file, "r")
    if not handle then return {} end
    local lines = {}
    for line in handle:lines() do
        lines[#lines + 1] = line
    end
    handle:close()
    return lines
end

local function save_lines(lines)
    local handle = io.open(file, "w")
    if not handle then return end
    for _, line in ipairs(lines) do
        handle:write(line, "\n")
    end
    handle:close()
end
```

## 10. 设置页、启用与禁用

设置 → 脚本：

- **脚本列表**：脚本名称（清单里的 `name`，扫文本取出来、不执行脚本；没写就显示文件夹名）/
  介绍（`description`，没写就显示名称）/ 启用开关 + “删除此脚本”（删整个文件夹）+ “编辑此脚本”（用记事本打开入口 `.lua`）。
- **打开脚本目录**：在资源管理器里打开 `Scripts\`；建文件夹、放入口 `.lua` 都自己来，`template.lua` 可作参考。
- 开关写进配置 `[script] disabled = ["niutrans-window"]`（**文件夹名，不带 `.lua`**；`config.toml`），Server 启动时按它跳过，
  运行中修改后约 1 秒内热加载卸载 / 装载；禁用只是不加载，文件还在。
- 列表**不显示 `template.lua`**。
- **卸载会删掉 `{app}` 整棵**，包括 `Scripts\` —— 自己的脚本记得在别处留一份。

## 11. 调试与排错

日志：`%LOCALAPPDATA%\CloudIME\logs\server.<日期>.log`（设置 → 调试页的“打包日志到桌面”
会把日志与配置打成 zip）。`cloudime.log(…)` 就写在这里。几个关键行：

- `脚本已加载 dir=… scripts=N handlers=M`：加载了几个脚本、登记了几个处理函数（`scripts=0` 说明一个都没加载）。
- `脚本执行出错，判无效，跳过` / `脚本读不了，跳过`：哪一条为什么没生效，都带 `script=` 文件名。
- `脚本运行异常，从脚本池销毁`：某次调用出错（先调它的 `on_error`，再弹 message dialog 并把脚本从池里移除）。
- `脚本的 HTTP 结果超过了它给的时限，丢掉`：结果回来太晚。

常见坑：

| 现象 | 原因 |
|---|---|
| 改了脚本没反应 | 等约 1 秒热加载；文件不在 `Scripts\<文件夹>\` 的加载规则里，或配置热加载被关掉 / 输入法服务没在运行 |
| 脚本完全没加载 | 清单没写在最前面 / `api` 不是 `2` / `sync` 与 `handover` 对不上 / 缺必写字段 / 脚本不在 `Scripts\<文件夹>\` 根部（文件夹根部必须正好一个 `.lua`；`shared\` 等子目录里的不加载）/ 在禁用名单里 |
| 运行期登记处理函数报错 | `cloudime.on` 只能在加载期调 |
| `cloudime.http_get` / `cloudime.http_request` 报“时限”错 | `timeout_ms` 给 `0` / 没给，或给了比清单 `timeout` 更大的值（`http_get` 是第二个参数，`http_request` 在 options 里） |
| 返回 `commit = 42` 没上屏 | `commit` 要**字符串**，数字不会被悄悄转成字符串（写错会记日志） |
| 在 `candidates` 里返回 `passthrough` / `commit` | 没有按键的那两拍不认这两项，只记日志 |
| `startup` 里返回动作没生效 | `startup` 的返回值会被丢掉（只用来做准备、发首个请求） |
| 卡了一下、所有应用都打不了字 | 处理函数里做了同步等待 / 死循环（只有异步 HTTP 允许“等”） |
| `cloudime.text.all()` 返回 `nil` | 刚启动 / 换了输入框之后的第一次调用常见（Server 已请 DLL 读一份，下一次就有）；私密输入框或那个控件读不到光标外的文本也一样 |
| `cloudime.context` 一直是空串、自动序号没反应 | 这个宿主不把光标**前**的文字给输入法（Windows 11 记事本实测：TSF 上下文按选区 / 组句圈成局部，读不到前面的字）—— 与“整篇读不到”同源；换 Firefox / 多数编辑器就正常 |
| 候选窗尺寸改了没反应 | 尺寸只在**本次组句**内有效、组句结束就回配置值 |
| 在游戏里按 `Ctrl` 组合没反应 | 清单里没声明这一组（`combination_modifiers` + `keys`，要精确对上）；声明了的话**组句与否都先到脚本**，不吃就返回 `passthrough = true`。输入法自己占用的组合脚本抢不走：`Ctrl+数字` / `Ctrl+Enter` / `Ctrl+反引号` / `Shift+反引号` / `Ctrl+Alt+空格` / `Ctrl+Alt+,` `.`，以及预留给 v/u/i 模式的 `Ctrl+Alt+V` / `U` / `I`（写了这些的脚本判无效） |
| `key` 触发的脚本收不到某个键 | `keys` 里没声明它 / 修饰键对不上（声明的是**精确组合**；单键要 `combination_modifiers = "none"`）；键名拼错时整个脚本判无效，日志里有原因；`system_hotkey = true` 时组合被其它程序占用（日志有“注册系统热键失败”）；或那一键被系统 / 外壳先拿走了（`Alt+Tab` 之类） |
| `highlight.get_text()` 是 `nil` / `set_text()` 没反应 | 当前没有高亮候选（未组句 / 查询无候选 / i 模式刚收起）时 `get_text()` 返回 `nil`、`set_text()` 忽略；`set_text` 是异步落地，同一段处理里紧接着读 `get_text()` 还是旧值 |
| `candidate.cancel(true)` 没上屏已选文本 | 当前态不支持 `Insert`（以词定字 / 多释义选择 / `u` 模式非字母态 / `i` 模式脚本列表）时会回退为取消上屏并关闭候选窗；另外没有候选窗口时 `cancel` 无操作 |

## 12. 示例集

### 12.1 文本扩展 + 提示

```lua
cloudime.on("key", function(event)
    if event.char == ";" then
        return { commit = "云朵输入法", notice = "脚本上屏" }
    end
end)
```

### 12.2 在特定应用里放行按键（游戏 / 终端里的补全不被抢）

```lua
cloudime.on("key", function(event)
    if event.app == "notepad.exe" and event.char == "q" then
        return { passthrough = true }
    end
end)
```

### 12.3 给候选加显示、把某一个提到最前

```lua
cloudime.on("candidates", function(list)
    local display = {}
    local order = {}
    for index, item in ipairs(list) do
        if item.text == "云朵" then
            display[index] = "☁ " .. item.display     -- 只是显示，上屏仍是 text
            table.insert(order, 1, index)             -- 提到第一
            break
        end
    end
    if #order > 0 then
        return { display = display, order = order }
    end
end)
```

### 12.4 加权 / 降权

```lua
-- 每一键都返回一次（`adjust` 是整份替换，内容没变时 Core 那侧什么都不做）：
-- 写在 key 里当场生效，这一键的排序就用上；写在 candidates / 回调里则影响下一次查询
cloudime.on("key", function()
    return { adjust = { ["云朵输入法"] = 50.0, ["输入法"] = 0.2 } }
end)
```

### 12.5 看光标前文

```lua
cloudime.on("key", function(event)
    if event.char == "n" and cloudime.context ~= "" then
        return { commit = "上文是：" .. cloudime.context }
    end
end)
```

### 12.6 在线翻译（异步 + 底部那一行）

清单要配 `sync = false, handover = "callback"`，且 `timeout` ≥ `http_post` 的时限。

```lua
cloudime.on("key", function(event)
    if not (event.ctrl and event.alt and event.vk == 84) then  -- Ctrl + Alt + T
        return
    end
    local text = event.highlight
    if text == "" then
        return                                       -- 这一格没有候选
    end
    cloudime.http_post("https://example.com/translate", "text=" .. text, {
        timeout_ms = 3000,
        headers = { ["Content-Type"] = "application/x-www-form-urlencoded" },
    }, function(result)
        if result.status == 200 then
            -- 只放译文本身：“在线 ”前缀由输入法画，别自己再加
            return { online = { text = result.body, state = "result" } }
        end
        return {
            online = {
                text = tostring(result.error or result.status),
                state = "error",
            },
        }
    end)
    return { online = { text = "在线翻译中…", state = "waiting" } }   -- 先显示等待
end)
```

完整的厂商实现（签名、表单编码、按窗口宽度折行、最多 5 行）见脚本仓库
[“小牛候选翻译”](https://github.com/WhiteCloud-OuO/CloudIME_ScriptWarehouse/tree/main/src/小牛候选翻译)
里的 `example-niutrans.lua`。

### 12.7 按候选窗当前宽度折行（长译文多行显示）

```lua
-- 把译文折到候选窗现在的宽度（最多 5 行），再写进 online 那一行
local function show_translation(text)
    -- 内容区左右各有 8 点内边距、“在线 ”前缀只有第一行有；拿不到窗口宽度就退回一个常量
    local width = cloudime.candidate.width() or 460
    local prefix = cloudime.ui.measure_tip("在线 ").width
    local box = cloudime.ui.truncate(text, math.max(width - 16 - prefix, 32), {
        mode = "wrap", max_lines = 5, font = "translate",
    })
    return { online = { text = box.text, state = "result" } }   -- text 里带换行，窗口自己变高
end

cloudime.on("key", function(event)
    if not (event.ctrl and event.alt and event.vk == 84) then                  -- Ctrl + Alt + T
        return
    end
    local text = event.highlight
    if text == "" then
        return
    end
    cloudime.http_post("https://example.com/translate", "text=" .. text, {
        timeout_ms = 3000,
    }, function(result)
        if result.status == 200 then
            return show_translation(result.body)
        end
        return {
            online = {
                text = tostring(result.error or result.status),
                state = "error",
            },
        }
    end)
    return { online = { text = "在线翻译中…", state = "waiting" } }
end)
```

### 12.8 改候选窗尺寸 / 量文字

```lua
cloudime.on("key", function(event)
    if event.ctrl and event.vk == 90 then             -- Ctrl + Z
        cloudime.candidate.set_page_size(5)           -- 一页 5 个（5–9）
        cloudime.candidate.set_min_width(320)         -- 最小宽度（点；0–2000）
        cloudime.candidate.set_scale(1.2)             -- 整体放大 20%（约 0.58–2.99）
        -- 想单独恢复某一项：不带参数就行，例如 cloudime.candidate.set_scale()
    end
end)

-- 量一段文字要多宽：结果直接喂 set_min_width 就装得下（量尺只在处理函数里能用）
cloudime.on("key", function(event)
    if event.char == "m" then
        local box = cloudime.ui.measure_tip("一段很长的在线译文")
        cloudime.candidate.set_min_width(math.ceil(box.width) + 24)
    end
end)
```

### 12.9 异步回调里改了自己的状态再重画

```lua
local cache = {}

cloudime.on("key", function(event)
    if event.char == "r" then
        cloudime.http_get("https://example.com/list", 1500, function(result)
            if result.status == 200 then
                cache[result.body] = true
                cloudime.candidate.redraw()           -- 请 Server 重算这一屏（会重新派发 candidates）
                return { notice = "缓存更新了" }
            end
        end)
    end
end)
```

### 12.10 只在某几个应用里跑 + 出错记日志

```lua
-- （清单永远要写在文件最前面；这里单独贴出来只为看写法）
cloudime.script{
    name        = "编辑器辅助",
    api         = 2,
    timeout     = 300,
    apps        = { "Code.exe", "notepad.exe" },      -- exe 文件名，大小写不敏感
    sync        = true,
    handover    = "return",
    on_error    = function(event, message)
        cloudime.log(string.format("脚本在 %s 出错：%s", event, message))
    end,
    priority    = 10,                                  -- 大的盖小的
}
```

### 12.11 共享模块（放当前脚本文件夹的 `shared\`）

`shared\` 里的文件不会被加载，用 `dofile` 引：

```lua
local helpers = dofile(cloudime.shared_path("helpers.lua"))
```

### 12.12 复制全文到剪贴板（`cloudime.text.all`）

组句里按 `Ctrl+A`，把输入框**整篇文本**写进剪贴板，候选窗提示复制了多少字：

```lua
cloudime.on("key", function(event)
    if not (event.ctrl and event.vk == 65) then     -- Ctrl+A
        return
    end
    local box = cloudime.text.all()
    if not box then
        return { notice = "整篇还没读到，再按一次 Ctrl+A" }
    end
    -- 剪贴板可能被别的程序占着：接口会报错，用 pcall 接住
    local ok, error = pcall(cloudime.clipboard.settext, box.text)
    if not ok then
        return { notice = "写剪贴板失败：" .. tostring(error) }
    end
    return { notice = "已复制到剪贴板" }
end)
```

两个要点：`Ctrl+A` **只在组句里**到得了脚本（不然应用自己的“全选”就被抢了）；第一次调用可能是 `nil`
（刚启动 / 换了输入框），按提示再按一次即可。

### 12.13 自动序号（`combination_key` 单键 + 光标前文 + `commit`）

在 `1.` / `一、` 后面敲回车，自动接下一条的序号（像 Word）。完整版（含中文数字 `一、`→`二、`）见
[`Scripts/examples/auto-number/auto-number.lua`](Scripts/examples/auto-number/auto-number.lua)。

```lua
cloudime.script{
    name              = "自动序号",
    api               = 2,
    trigger_condition = "combination_key",
    combination_modifiers = "none",   -- 不按修饰键：光按 Enter
    keys              = { "enter" },
    needs_context     = true,         -- 读光标前文（判断上一行的序号）
    timeout           = 200,
    sync              = true,
    handover          = "return",
    on_error          = false,
}

cloudime.on("key", function(event)
    local line = cloudime.context:match("[^\r\n]*$")   -- 光标前那一行
    local digits, tail = line:match("^(%d+)%.(%s*)$")
    if digits then
        -- Enter 由脚本自己吃：换行 + 新序号一起上屏
        return { commit = "\r\n" .. tostring(tonumber(digits) + 1) .. "." .. tail }
    end
end)
```

要点：`Enter` 必须**由脚本吃**（`commit`），不能“放行 `Enter` 再插文本”—— 那样会先换行、序号再插到下一行；
`\r\n` 是 TSF 文档里的换行。只对多行编辑框有意义（单行框里换行会被忽略或变空格）。

### 12.14 给 V 模式加自己的前缀（`cloudime.v_mode.register`）

加载期登记一组静态候选，敲 `vunit` 时排在内置的日期 / 算式候选之后：

```lua
cloudime.script{
    name              = "单位换算",
    api               = 2,
    trigger_condition = "manual",
    description       = "V 模式单位候选",
    timeout           = 200,
    sync              = true,
    handover          = "return",
    on_error          = false,
}

cloudime.v_mode.register("unit", {
    { text = "米",   display = "米 (m)",   priority = 10 },
    { text = "千米", display = "千米 (km)", priority = 5 },
    { text = "厘米", display = "厘米 (cm)" },
})
```

要点：注册必须在加载期；查询不执行 Lua。前缀 1–16 位小写字母，不能占用内置的
`rq` / `sj` / `xq` / `xz`；同一前缀只能注册一次。全键 / 双键 / 形码的 V 模式都生效，
但只认 `body == prefix`，不做前缀联想。

### 12.15 云输入候选（`cloud_input` + `extra` + `commit_with_selected`）

云候选是异步请求、显示在候选窗**额外内容**区、用脚本自己声明的快捷键上屏。完整可运行骨架在
[`Scripts/examples/cloud-input/cloud-input.lua`](Scripts/examples/cloud-input/cloud-input.lua)（把接口地址和响应解析换成你自己的）：

```lua
cloudime.script{
    name                  = "云输入示例",
    api                   = 2,
    trigger_condition     = "cloud_input",
    -- 建议用 Alt+Enter；云输入上屏快捷键完全由脚本清单定义（没有设置页配置项），可按需改。
    combination_modifiers = "alt",
    keys                  = { "enter" },
    timeout               = 3000,
    sync                  = false,      -- HTTP 异步回调
    handover              = "callback", -- 必须与 sync 一致
    on_error              = false,
}

local current_pinyin, cloud_text = nil, nil

cloudime.on("candidates", function(list)
    local pinyin = list.pinyin or ""
    current_pinyin = pinyin
    cloud_text = nil
    if pinyin == "" then return { extra = false } end
    local asked = pinyin
    cloudime.http_get("https://example.com/cloud?q=" .. asked, 1500, function(result, current)
        -- 旧请求回来时用户已经改了拼音：丢掉。
        if current.pinyin ~= asked or current_pinyin ~= asked then return end
        if result.status ~= 200 or not result.body then return { extra = false } end
        cloud_text = result.body
        -- 角标也完全由脚本定义，建议用「云」或「☁️」。
        return { extra = { text = cloud_text, badge = "云" } }
    end)
    return { extra = false }
end)

cloudime.on("key", function(event)
    if event.cloud_commit and cloud_text then
        local text = cloud_text
        cloud_text = nil
        return { commit_with_selected = text }   -- 保留组句里已选的文本
    end
end)
```

要点：

- `cloud_input` 一份清单**同时**收 `candidates`（每次候选更新，不限拼音）和 `key`（清单声明的上屏快捷键）。
  建议用 `combination_modifiers = "alt"` + `keys = { "enter" }`；快捷键完全由脚本定义，设置页没有对应设置项。
- 快捷键只在**组句里、额外内容非空**时派给云脚本（`event.cloud_commit = true`）；和输入法自己或其他脚本的
  快捷键冲突时不响应云输入上屏；写了输入法保留组合（如 `Ctrl+Enter`）的脚本按既有规则判无效。
- 候选内容写 `extra = { text = "…", badge = "云" }`；角标完全由脚本定义，建议用 `"云"` 或 `"☁️"`，不写就没有角标。
- 异步请求的 `timeout_ms` 不能超过清单的 `timeout`；换拼音重算会先清掉额外内容，回调里要核对当前拼音
  （回调第二参数 `current.pinyin`，或用闭包记下 `asked`），避免旧结果覆盖新输入。
- 即使清单因 HTTP 回调写 `sync = false, handover = "callback"`，`candidates` / `key` 处理函数当场返回的动作表
  仍在这一拍立即生效（`extra` / `commit_with_selected` 就是这样落地的）。

## 13. 版本与边界

- **API 版本是 `2`**（清单里的 `api`）。2026-10-17 的触发条件改版（当时的五种触发：组合键 / 时间段 /
  候选窗拼音 / 光标所在程序 / 手动；后来新增 `cloud_input` 见 12.15）把 `api` 升到了 `2`：写 `api = 1` 的旧脚本会被判无效
  （而不是悄悄按别的方式工作）—— 旧的 `key` / `sys_time` 请改成 `combination_key`（单键用
  `combination_modifiers = "none"`）/ `time_range`。将来不兼容的改动还会继续升版本号。
  2026-11-27 新增的 `cloudime.v_mode.register` 是纯增量接口，不改变 `api = 2`。
  新增的 `trigger_condition = "cloud_input"`、动作 `extra` / `commit_with_selected` 也是纯增量，`api = 2` 不变。
- **热加载**：入口 `.lua` / `shared\*.lua` 或 `[script] disabled` 变化后约 1 秒自动重装脚本（整份 Lua 状态重建；
  `saved\` 数据不变）；也可以手动重启输入法服务。
- **还没做的**（设计文档里记着）：
  改写 / 替换组句里“已选文本”的内容（`commit_with_selected` 只保留已选文本再接上脚本给的文本）、
  把翻译 Tip 交给脚本写（现在是内置的本地词典 Tip + 独立的 `online` 行）、
  脚本窗口里的富文本（`text_edit` / `text_box`、IME、选区、剪贴板与多行编辑已支持）。
- **没有脚本时不付代价**：`Scripts\` 不存在或里面没有可加载的脚本文件夹时，不启动主脚本线程也不建 Lua 状态，
  按键路径上一次查表就返回，行为与“没有脚本功能”时逐字节一致。
