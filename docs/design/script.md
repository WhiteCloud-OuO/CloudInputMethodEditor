# 用户脚本

2026-10-07 定。规则先立在这里，实现要点在 `docs/notes/crate-notes.md`（`crates/cloudime-script` 与
`apps/windows` 的“用户脚本”两节）。

## 目标与边界

- 用户能用 Lua 脚本改输入法的行为：文本扩展、按词加权 / 降权、给候选加显示、贴在线翻译、游戏里放行按键。
- 脚本按“用户自己写的本机程序”对待：给的是 **mlua 的“安全子集”标准库**（`io` / `os` / `package` 都在，
  `debug` 没有）+ 下面几处刻意改动 —— **风险由用户自担**；输入法保证“脚本出错不影响输入”与那几道闸门。
  **刻意的例外**（2026-10-07，稳定性优先）：`os.exit` 换掉、`os.execute` 不等子进程、
  `io.popen` 与 `coroutine.create` / `wrap` 报错、`io.stdin` 关掉。
- 引擎跑在** Server 进程**里（`crates/cloudime-script`，mlua + LuaJIT，源码随包编）。
  **不进 TSF DLL**：DLL 被加载进每个应用、脚本 JIT 在开了 ACG 的宿主里会失败、脚本崩了会连累宿主应用。

## 在线脚本

设置页“脚本”页的“在线脚本”辅助窗口可以从官方脚本仓库取脚本，不用再手动下载、自己摆文件。

- 仓库是 `https://github.com/WhiteCloud-OuO/CloudIME_ScriptWarehouse`，根目录的 `index.json` 是索引；
  设置页点“在线脚本”打开辅助窗口并拉索引，列表里每行一个“获取”，点了才下载那一个脚本的文件。
- 索引（`version = 2`）列出每个脚本的 `id` / `name` / `description` 与要装的文件：

```json
{
  "version": 2,
  "scripts": [
    {
      "id": "niutrans-candidate",
      "name": "小牛候选翻译",
      "description": "……",
      "files": [
        { "path": "src/小牛候选翻译/example-niutrans.lua", "target": "script" },
        { "path": "src/小牛候选翻译/md5.lua", "target": "shared" }
      ]
    }
  ]
}
```

- `target` 四选一，决定文件装到 `Scripts\<脚本 id>\` 的哪里：`script` → 文件夹根部（入口，必须是
  `.lua`）、`shared` → `shared\`、`layout` → `layouts\`、`dll` → `dlls\`。每个脚本的 `files` 里
  **必须正好有一个** `target = script`；`id` 同时是文件夹名，不能带路径分隔符 / `..` / Windows 保留名。
  写盘时**只取文件名**（目录结构只用于仓库里组织源码），同一脚本里两个文件落到同一位置按索引错误处理。
- 下载先全部收进内存再写盘：索引 1 MB、单文件 4 MB、单个脚本合计 16 MB 封顶。
  普通安装写盘前查冲突：**目标已存在且内容相同的跳过，内容不同的整份不装**，提示用户先删掉旧文件；
  获取时发现 `Scripts\<id>\` 已存在（重名脚本）会先弹 `MessageDialog` 询问是否覆盖，用户确认后走
  `Catalog::install_overwriting` 替换索引里列出的同名文件（内容相同的仍跳过，`saved\` 等额外文件保留）；
  写文件先写 `*.part` 再改名，装到一半失败不会留下半个文件。
- 信任边界：索引与文件都从 `raw.githubusercontent.com` 走 HTTPS，**没有单独的签名**，官方仓库就是信任根。
  装脚本等于获得远程 Lua 的执行能力，所以这里只从官方仓库取；页面顶上的风险声明同样适用。
  索引地址可以用环境变量 `CLOUDIME_SCRIPT_INDEX` 覆盖（调试或镜像用，不写进配置）。
- 装完只是把文件放到位：Server 的配置 / 脚本目录热加载发现入口 `.lua` 变化后按正常规则重装（约 1 秒内，旧脚本窗口关掉）；
  默认就是启用的（要停就加进 `[script] disabled`）。也可以点“重启输入法服务”。

## 脚本目录：一个脚本一个文件夹

安装目录的 `Scripts\` 下，**每个脚本单独占一个文件夹**，文件夹名就是脚本 id（设置页的启用 / 禁用、
i 模式与在线安装都用它）：

```text
Scripts\
  template.lua              # 随包的清单骨架参考；不加载
  niutrans-window\          # 一个脚本 = 一个文件夹
    niutrans-window.lua     # 入口：根部必须正好有一个 .lua（名字不必与文件夹同名）
    shared\                 # 这个脚本的共享 Lua（不自动加载）
    layouts\                # 这个脚本的 JSON 布局
    dlls\                   # 这个脚本的动态库
    saved\                  # 这个脚本的数据（cloudime.saved_path 自动创建）
```

- 加载器只扫 `Scripts\` 的**一级子文件夹**；文件夹根部必须是**正好一个** `.lua`（入口）。
  0 个 / 多个 → 这个文件夹不加载并记一条日志；`shared` / `layouts` / `dlls` / `saved` 里的 `.lua`
  不参与启动加载（子页面脚本例外，见“窗口”一节）。
- 旧版直接放在 `Scripts\` 根部的 `.lua` **不再加载**；日志与设置页都会提示把它移进文件夹。
- `[script] disabled` 记的是**文件夹名**（大小写不敏感），不再带 `.lua`；旧配置里写成 `x.lua` 的条目仍按
  文件夹 `x` 理解（只读兼容，设置页开关会写回文件夹名）。
- `cloudime.shared_path` / `layout_path` / `dll_path` / `saved_path` 都相对**当前脚本文件夹**解析；
  `cloudime.install_dir` / `install_path` 仍是整个安装目录。
- 子页面 JSON 的 `script`（如 `"script": "row.lua"`）固定从**当前脚本文件夹的 `shared\`** 解析。
- `Scripts\template.lua` 是唯一留在根部的文件；`Scripts\examples\` 是仓库里的示例，不是脚本文件夹
  （它下面没有直接放 `.lua`，所以不会加载）。

## 脚本清单（manifest）：每个脚本必须声明

文件**最前面**、加载期调用一次 `cloudime.script{…}`。**缺清单、字段缺失 / 类型不对、`api` 不认识、
`sync` 与 `handover` 对不上 —— 这个脚本判无效**（跳过 + 日志写明原因，其余脚本照常）。

```lua
cloudime.script{
    name     = "我的文本扩展",      -- 日志里点名用；缺省用文件夹名
    api      = 2,                   -- 面向哪版脚本 API；不认识的版本判无效
    -- 必写：由什么触发（六选一，见下表）
    trigger_condition = "combination_key",
    combination_modifiers = "ctrl+alt",  -- combination_key / cloud_input 必写：要哪一套修饰键（含 "none" = 不按修饰键）
    keys     = { "j" },             -- combination_key / cloud_input 必写：具体按键（字母 / 数字 / 标点 / enter / f1…）
    system_hotkey = false,          -- 可选：true = 用 Windows RegisterHotKey 注册成系统级热键；必须带修饰键
    -- time_range = { from = "20:00", to = "06:00" },  -- time_range 必写（跨夜也行）
    -- candidate_pinyin = "nihao",  -- candidate_context 必写（比较时忽略 ' 与大小写）
    -- apps = { "Code.exe" },       -- focus_app 必写；其它触发条件下是可选的应用过滤
    budget   = 200000,              -- 单次调用的指令数上限（只能 ≤ 全局 1 亿，不能放宽）
    timeout  = 50,                  -- 单次调用的墙钟上限（毫秒）
    needs_context = false,          -- 可选：每次派发前刷新 cloudime.context（按键前多读一次光标前文）
    show_in_i_mode = false,         -- 可选：手动触发脚本也列进 i 模式；自动触发脚本写了会忽略并警告
    sync     = true,                -- 必写：处理函数当场算完就返回（false = 只用异步回调）
    handover = "return",            -- 必写：必须与 sync 一致（true↔return、false↔callback）
    on_error = function(event, message) end,  -- 必写：运行期出错时先调它；随后弹窗提示异常并销毁该脚本（false = 不调它，仍提示并销毁）
    priority = 10,                  -- 多个脚本都改同一项时大的盖小的；缺省 0、同值按加载顺序（文件夹名）
}
```

| 字段 | 必写 | 语义 |
|---|---|---|
| `trigger_condition` | **是** | 六选一：`"combination_key"` 按下组合键（收 `key`）/ `"time_range"` 某个时间段（收 `time`，每段只触发一次）/ `"candidate_context"` 候选窗口出现且拼音串等于指定内容（收 `candidates`）/ `"cloud_input"` 云输入（**同时**收候选更新的 `candidates` 和脚本清单自己声明的上屏快捷键 `key`；建议用 Alt+Enter，快捷键完全由脚本定义，无设置页配置项）/ `"focus_app"` 编辑光标位于指定程序（收 `focus`）/ `"manual"` 手动触发（i 模式列在候选里运行，收 `manual`）；写别的判无效 |
| `combination_modifiers` | `combination_key` 或 `cloud_input` 时**是** | 要哪一套修饰键：`"none"`（不按修饰键，单键），或 `"ctrl"` / `"alt"` / `"shift"` / `"win"` 的任意非空组合（如 `"ctrl+alt"` / `"win+ctrl"` / `"win+alt"` / `"win+ctrl+alt"` / `"win+ctrl+shift"` / `"win+ctrl+alt+shift"`，`+` 顺序随意、大小写不敏感）；**精确匹配**，多按一个修饰键就不算。`cloud_input` 建议写 `"alt"` |
| `keys` | `combination_key` 或 `cloud_input` 时**是** | 要哪几个键：`"enter"` / `"tab"` / `"space"` / `"backspace"` / `"delete"` / `"esc"` / `"left"` / `"up"` / `"right"` / `"down"` / `"home"` / `"end"` / `"pageup"` / `"pagedown"` / `"f1"`…`"f12"`，或单个字母 / 数字 / 标点（`"a"`–`"z"`、`"0"`–`"9"`、`` "`" `` `"-"` `"="` `"["` `"]"` `"\\"` `";"` `"'"` `","` `"."` `"/"`）。可写多个、自动去重；有一个不认识判无效。`cloud_input` 建议 `{ "enter" }` |
| `system_hotkey` | 否 | 布尔，缺省 `false`。`true` = 这套组合键由 Server 用 Windows `RegisterHotKey` 注册成系统级热键（没有编辑焦点 / TSF 会话也能触发）；必须同时写 `trigger_condition = "combination_key"`、`combination_modifiers`（不能是 `"none"`）与 `keys`，否则判无效 |
| `time_range` | `time_range` 时**是** | `{ from = "20:00", to = "06:00" }`（本地时间，左闭右开；`from > to` 表示跨夜）。**每个时间段窗口只触发一次**（例如 20:00 开的那一晚到次日 06:00 只派一次） |
| `candidate_pinyin` | `candidate_context` 时**是** | 候选窗口出现且拼音串等于它才触发；比较时去掉 `'` 与空白、忽略大小写（`Ni'Hao` 与 `nihao` 相同） |
| `name` | 否 | 日志（以后还有设置页）里点名；缺省 = 文件夹名 |
| `api` | **是** | 脚本面向的 API 版本，现在只有 `2`。不认识 → 无效（`1` 是触发条件改版前的旧版，已不再接受） |
| `budget` | 否 | 单次调用允许的**指令数**上限；缺省 = 全局 1 亿。**只能收窄不能放宽**。超了按运行期异常处理，该脚本从脚本池销毁 |
| `timeout` | **是** | 单次调用允许的**墙钟**上限（毫秒）：同步处理函数与异步回调都按它算，到点按运行期异常处理，该脚本从脚本池销毁 |
| `needs_context` | 否 | `true` = 每次派发前刷新 `cloudime.context`（DLL 会在按键前多读一次光标前文）。读前文的脚本（自动序号之类）要写它 |
| `show_in_i_mode` | 否 | 手动触发脚本要不要同时列进 **i 模式**；缺省 `false`，不写不报错。只对带修饰键的组合键脚本有意义（`manual` 脚本本来就在 i 模式里）；自动触发脚本写了会**忽略并记一条警告** |
| `apps` | 否（`focus_app` 时**是**） | 只在哪些应用里跑（**exe 文件名，大小写不敏感**，与“不显示候选框的程序名单”同一套口径）。空 / 不写 = 所有应用。**`startup` 与异步回调不按它过滤**：前者早于任何应用，后者在请求发出时已经判过 |
| `sync` | **是** | `true` = 同步：处理函数当场算完就返回；`false` = 只用 `cloudime.http_get` / `http_post` / `http_request` 的异步回调 |
| `handover` | **是** | `"return"` = 算完返回就交回控制权；`"callback"` = 回调返回时交回。**必须与 `sync` 一致**，对不上判无效 |
| `on_error` | **是** | 形式为 `function(event, message)` 的函数：这个脚本运行期出错时先调它（`event` 是事件名、`message` 是错误）。之后仍会弹 message dialog 提示异常并把脚本从脚本池销毁；写 `false` = 不调它，同样提示并销毁 |
| `priority` | 否 | 多个脚本都要改同一项时的合并顺序：大的盖小的；同值按加载顺序（文件夹名） |

**铁律**：Server **从不等待脚本** —— 处理函数返回（或被中止）的那一刻，控制权就回到 Server。

### 自动触发脚本 / 手动触发脚本

| 类别 | 怎么判定 | i 模式 |
|---|---|---|
| **自动触发** | `time_range` / `candidate_context` / `cloud_input` / `focus_app`；或 `combination_key` 且 `combination_modifiers = "none"`（单键，如自动序号的 `Enter`） | **绝不出现**；写了 `show_in_i_mode` 也只是记一条警告 |
| **手动触发** | `trigger_condition = "manual"`；或 `combination_key` 且带修饰键（`ctrl` / `alt` / `shift` / `win` 的任一组合） | `manual` 恒出现；组合键脚本看 `show_in_i_mode`（缺省 `false`） |

i 模式运行带修饰键的组合键脚本时，会按清单里**第一个** `keys` 与那套修饰键合成一次 `key` 事件，
脚本原来的 `cloudime.on("key", …)` 照常跑；`event.highlight` 此时是空串（i 模式没有候选高亮）。

### 其余硬规则

- **一个文件夹一个脚本、UTF-8 编码**，清单必须在最前面（在清单之前调 `cloudime.on` 也算无效）。
- **不许改 `cloudime` 表**（及其上的宿主函数）：运行时把它锁成**只读代理**（`__index` 指向本体、`__newindex` 报错）。
  `rawset` 能绕过这道锁，但那只**改到脚本自己看到的那一份** —— 运行时手里握着函数本体，脚本怎么改都影响不到它。
- **持久状态写当前脚本文件夹的 `saved\`**（用 `cloudime.saved_path` 拿路径，自动建子目录）；
  **别写安装目录其它位置**：卸载会删整棵目录。
- **单实例**：每个脚本文件夹在运行时最多只有 1 个存活实例（例如只会存在一个云朵记事本窗口）；i 模式运行（含 `Shift+数字`）
  复用主运行时里的同一个实例，不再多开；自动触发脚本各自是后台脚本池里的一份常驻实例。
- **运行期异常 = 提示 + 销毁该脚本**：处理函数 / 定时器 / 异步回调出错（含超预算 / 超时）时，先调 `on_error`，
  再用 `MessageDialog` 提示异常内容（脚本名、文件夹、事件与错误），并把该脚本从脚本池销毁：撤回处理函数 / 定时器 /
  挂起请求 / V 模式候选、关闭它名下窗口、移出实例表；同一进程里的其他脚本继续运行。
- **不许长时间占住工人线程**：允许的“等”只有异步 API —— `cloudime.http_get`、`cloudime.http_post`、`cloudime.http_request`
  与 `cloudime.mcp.tools` / `cloudime.mcp.call`（HTTP 在自己的线程上跑，MCP 走独立 sidecar；时限必给）；
  同步处理函数里自己等 = 卡住所有应用。
- 加载期违规只进日志（“哪个脚本无效、为什么”）—— 以后设置页的“脚本”页要把它显示出来。

## 稳定性闸门（脚本卡住堵的是“所有应用”）

Server 是一个进程、一条工人线程服务所有应用，所以脚本卡住不是“某一个应用卡”，而是**全都不打字**。
四道闸：

| 闸 | 做法 | 防住什么 |
|---|---|---|
| **指令预算 + 墙钟** | 每次调用前按**该脚本清单**里的 `budget`（缺省 = 全局 1 亿条，只能收窄）与 `timeout`（必写，毫秒）上紧限额（加载期用全局上限与 5 秒）；mlua 的钩子每 1 万条指令醒一次，超了就从钩子里报错 | 写错的死循环（`while true do end`）与跑太久的脚本。按运行期异常处理：提示异常并销毁该脚本；同进程其他脚本与按键照旧 |
| **脚本的 JIT 关掉** | LuaJIT 编成 trace 之后就**不再检查调试钩子**（实测 `while true do end` 会真的跑飞），所以 `jit.off()`、并把 `jit.on` 收掉 | “热循环被 JIT 编走、预算钩子失效” |
| **没有 `debug` 库** | mlua 的 `Lua::new()` 只开**安全子集**：脚本连 `debug.sethook` 都没有 | 脚本主动 / 无意摘掉预算钩子 |
| **不给协程** | `coroutine.create` / `coroutine.wrap` 直接报错（Lua 的钩子每个线程一份，协程里的循环预算拦不住） | “把死循环藏在协程里绕过预算” |
| **关掉标准输入** | `io.stdin = nil` | `io.read()` 在 Server 由控制台启动时一直等输入，把工人线程堵死 |
| **换掉会退进程 / 会卡住的入口** | `os.exit` → 只记日志；`os.execute` → 走 `cloudime.run`（**启动就返回、不等子进程**）；`io.popen` → 报错并指向 `cloudime.http_get` / `cloudime.http_request` | 脚本退掉整个 Server（所有应用断线几秒）；同步等子进程把工人线程堵死 |

`cloudime.run` 与 `os.execute` 保留“启动可执行文件”的能力（例：`os.execute('notepad.exe')`），只是**不等它**。

**不再做的：看门狗**（单独线程盯工人线程、超时重启进程）。它确实能兜住“任何卡住”，但代价是**用户会看到
输入法闪一下、正在打的句子还丢**；相比之下“按上面的清单把能卡住的入口逐个堵掉”更干净。于是做过的取舍是：
**宁可少一样能力（协程 / 管道读）也不让进程重启**。

**残余（明知没堵的那两条）**：`io.open` 打开**设备 / 管道路径**（`\\.\pipe\…`、`COM1:`）与**慢速网络盘**上的
读写仍可能长时间阻塞 —— 这两条没法在 Lua 层便宜地堵，而且路径是脚本自己写死的（“风险自担”那一档）。
**“预算拦不住的洞”已经没有了**：脚本能跑的代码全在装了钩子的主状态上。

## 规则一：没有任何脚本 → 走老路

“没有任何脚本”= 安装目录的 `Scripts\` 不存在，或里面一个**含入口 `.lua` 的脚本文件夹**都没有（根部的 `template.lua` 不算 —— 它只是清单骨架参考，加载器按文件名跳过；根部的其它旧版平铺 `.lua` 也不再加载）。
这时**按键路径上一点额外工作都没有**：

| 位置 | 没脚本时 |
|---|---|
| 每次按键 | `has_handlers("key")` 一次查表就返回，**不拼载荷、不调 Lua** |
| 候选排完 | `has_handlers("candidates")` 为假，**不拼载荷、不留权重** |
| 每一拍 tick | 没有挂着的 HTTP 请求 / 周期回调就直接返回（一次布尔判断） |
| 启动 | 没人关心 `startup` 就不派发 |

行为与脚本功能存在之前**逐字节一致**：同一份源码、同一套排序、同一个帧、同一个上屏。

这时 Server 连主脚本线程（`cloudime-script-main`）与 Lua 状态都不建：启动时只按与加载相同的规则扫描 `Scripts\`，
扫不到可加载的入口文件夹就直接返回空元数据（`cloudime_script::has_scripts`），进程里零脚本残留。

## 规则二：有脚本 → 在固定事件点运行

脚本在**加载时**执行一遍（按脚本文件夹名排序），用 `cloudime.on(事件名, 处理函数)` 登记；之后由 Server 在
下面几处派发。每个位置为什么在那儿，与它能改什么：

| 时机 | 位置 | 脚本能做什么 |
|---|---|---|
| `startup` | 全部脚本加载完 | 只做自己的准备（开文件、发首个请求）；**返回值会被丢掉**（窗口请求照常回传） |
| `key` | 一次按键、**引擎处理之前** | `combination_key` 只有**组合键对得上清单**（`combination_modifiers` + `keys`）的脚本才收 —— 组句与否都一样；`cloud_input` 只在组句里、候选窗额外内容非空、按中清单声明的上屏快捷键且没有快捷键冲突时收（载荷 `cloud_commit = true`）。看这一键与当时状态（载荷里有 `vk` / `ctrl` / `window` 与高亮候选文本 `highlight`）；`passthrough`（不吃、交给应用）、`commit`（吃掉并上屏，当前组句作废）、`commit_with_selected`（吃掉并上屏：组句已选文本 + 脚本给的文本）、`notice`、`extra`（候选窗「额外内容」区；每行可带脚本定义的角标 `badge`）、`adjust`、`order` / `display`（这一键重算后立刻生效）、`online`（候选窗底部那一行；`Ctrl + 反引号` 会把它当一条译文上屏，见 `docs/design/online-translate.md`）、`theme`（换主题：写进配置 `[theme] curr_theme` 并重启输入法服务，`false` 回本进程启动时那份） |
| `candidates` | **引擎排完之后**（`recompose`） | `candidate_context` 只有**拼音串等于清单 `candidate_pinyin`** 的脚本才收；`cloud_input` 每次候选更新都收（不限拼音）。看这一屏候选（含 `pinyin` 与 Core 的 `weight`）；`order`（临时接管顺序）、`display`（改显示）、`notice`、`extra`、`adjust`、`online`、`theme`；`passthrough` / `commit` / `commit_with_selected` 不认 |
| `focus` | 焦点**切进**清单 `apps` 里的某个程序（前台 DLL 的 `SyncMode` 与首次按键都会更新焦点） | 同“没有按键的那一拍”：`order` / `display` / `notice` / `extra` / `adjust` / `online` / `theme`；载荷 `{ app }`。同一程序里换输入框不重复派 |
| `caret` | 脚本调过 `cloudime.caret()`，DLL 量到插入点之后（`ClientMessage::Caret`） | 同“没有按键的那一拍”：`order` / `display` / `notice` / `extra` / `adjust` / `online` / `theme`；载荷是插入点矩形 + 所在显示器工作区（屏幕坐标 / **点**）。不受 `trigger_condition` 限制 |
| 异步回调 | 结果回来那一拍 `tick`（`http_get` / `http_post` / `http_request`） | 同 `candidates`：`order` / `display` / `notice` / `extra` / `adjust` / `online` / `theme`；`passthrough` / `commit` / `commit_with_selected` 不认 |
| `time` | 本地时间**第一次**落进清单 `time_range` 那个时间段（跨夜按“昨晚开的窗口”算） | 同“没有按键的那一拍”：`order` / `display` / `notice` / `extra` / `adjust` / `online` / `theme`；载荷同 `cloudime.get_time()` 另加 `app`。**每个时间段窗口只派一次** |
| `manual` | i 模式在候选里选中脚本后 | 只派给选中的那一个脚本；载荷 `{ app, file = 脚本文件夹名, entry = 入口文件名, source = "i_mode" }`；`commit` 直接上屏并结束 i 模式，`notice` / `extra` / `online` / `theme` / 窗口请求照常生效 |

- 多个脚本按登记顺序合并，**后面的盖前面的**；返回值类型严格匹配（写错记一条日志当没写）。
- **只有触发条件对上的事件才派**：清单的 `trigger_condition` 决定收哪种（`combination_key` → `key`、
  `candidate_context` → `candidates`、`cloud_input` → `candidates` + 清单声明的上屏快捷键 `key`、
  `focus_app` → `focus`、`time_range` → `time`、`manual` → `manual`），
  `startup` / `window` / HTTP 回调不受它限制。
- **云输入（`cloud_input`）**：上屏快捷键完全由脚本清单的 `combination_modifiers` + `keys` 定义（文档与示例建议
  用 `alt` + `enter`，设置页没有对应设置项）；角标也完全由脚本动作 `extra.badge` 定义（示例建议 `"云"` / `"☁️"`）。
  这些快捷键带修饰键时折进 `InputSettings.cloud_hotkeys`，DLL 只在**组句里**精确匹配着送来；Server 只在这一键
  对上某个云脚本、额外内容非空、且不与输入法保留键 / 键位映射参考组合键 / 其他脚本的 `combination_key`
  或另一个云输入脚本的同名快捷键冲突时派 `key`（载荷 `cloud_commit = true`）；冲突时不响应云输入上屏，
  别的快捷键照常。`cloud_input` 是自动触发脚本
  （进后台脚本池），同时收每次候选更新（不限拼音）。
- **额外内容与带上已选文本提交**：动作 `extra` 写候选窗「额外内容」区（字符串 / `{ text, badge }` / 多行数组 / `false`），
  每次 `recompose` 先清掉、脚本在 `candidates` 或异步回调里重写，组句结束也清；每行可带一个脚本定义的角标。
  `commit_with_selected` 与 `commit` 同属按键接管，区别是上屏文本 = 当前组句已选文本 + 脚本给的后缀，
  已选文本保留、未选拼音丢掉；没有已选文本时等同 `commit`。
- **组合键不受候选窗口开没开影响**：清单的键折进下发给 DLL 的 `InputSettings` —— 没组句时 DLL 也在
  TSF 的按键路径上先问一趟 Server（`script_keys` 位图 + `script_key_modifiers` 修饰键集合），脚本不吃就
  由 DLL 重放回应用。这就是“像输入法自己的简繁切换那样”的那条路，不用注册系统级全局热键。
- **需要没有编辑焦点也触发**时，清单写 `system_hotkey = true`：这类脚本**不进**上面那份 TSF 按键集合
  （`wanted_keys` / `combination_hotkeys` / `combination_key_masks` 都排除它），改由 Server 的 UI 线程
  用 Windows `RegisterHotKey` 注册；命中后合成 `key` 事件（`app` 取前台窗口进程名，取不到再退回聚焦会话；
  `composing` / `highlight` 按当前状态填），脚本没返回 `commit` 就临时注销并 `SendInput` 重放回前台。
- **时间段只触发一次**：一个 `time_range` 窗口（例如 20:00 到次日 06:00）里每个脚本只派一次 `time`；
  服务重启后重新算一次（状态不落盘）。
- **清单说了算**：`apps` 不符的脚本在这一拍不调（`startup` / HTTP 回调不按它过滤）、`priority` 大的排在后面
  （于是盖住前面的）、`budget` / `timeout` 按各自清单收窄（见“脚本清单”）。
- **载荷里带 `app`**（宿主 exe 名）：`key`、`candidates` 都有，脚本据此按应用分支（“在游戏里放行按键、
  在编辑器里照旧”）。HTTP 回调拿到的第一个参数是“发请求时那个应用”拿不到 —— 它在请求时由脚本自己记着
  （闭包捕获 `event.app`），回调的第二个参数带的是**那一刻**的候选表与当时的 `app`。
- **`cloudime.candidate.redraw()`**：请 Server 把当前这一屏**重算一遍再重画**（会重新派发 `candidates`
  事件）—— 异步回调里改了自己的状态之后用它；在 `candidates` 事件里调没意义（那一拍本来就在重算），
  Server 会忽略掉。
- **候选窗尺寸**（`cloudime.candidate.*`）：`set_min_width(点)`（窗口的宽度下限，竖排、横排都生效；**100% 缩放下 1 点 = 1 像素**，
  渲染时会随 DPI 与缩放一起放大）、`set_page_size(5–9)`（一页几个，直接改窗口高度）、`set_scale(倍数)`
  （整个窗口按倍数缩放，等同 `Ctrl + 滚轮`）。**只在本次组句内有效**：组句结束回配置 / 滚轮的值，
  与 `Ctrl + 滚轮` 同级；三项都可以不带参数（`nil`）单独恢复默认。越界会被夹取（宽度 0–2000、
  一页 5–9、缩放 0.58–2.99）；用户一滚滚轮就由滚轮接管缩放（脚本那边再设一次又会盖回来）。
  读尺寸用 `width()` / `height()`，单位点；候选窗没显示 / 没画过时给 `nil`。
- **量文字**：`cloudime.ui.measure(文本, 字体名?)` → `{ width = 点, height = 点 }`；字体名可选
  `pinyin` / `candidate`（缺省）/ `item_number` / `translate`。`cloudime.ui.measure_tip(文本)` 是
  “底部那一行（翻译 Tip / 在线译文）”那个字体的捷径。量出来的**点**可以直接喂 `set_min_width`
  （同一个口径，装得下）。它走 Server 自己那份渲染器（懒加载、与候选窗同源的字族 / 字号），
  所以和画出来的一致；量的是“点”——不随滚轮缩放变，这正是“要多宽才装得下”要的那个数。
- **截断 / 折行**：`cloudime.ui.truncate(文本, 行宽 [, 选项])` → `{ text, lines, truncated, width }`；
  行宽与上面同一个口径（点）。选项表 `{ mode = "ellipsis"（缺省）| "wrap", max_lines = 5, font = … }`：
  `"ellipsis"` 单行放不下就从尾部去字补“…”；`"wrap"` 按行宽贪心折行（优先在空白处断，中文这类没有
  空白的就从任意处断），最多 `max_lines` 行，剩下的在末行补“…”。`text` 是最终文本（折行时里面带换行），
  `width` 是最宽一行的宽度、`truncated` 说明有没有截断过。**`online` 那一行支持多行**：把带换行的 `text`
  写进去就按多行显示（渲染器按 `\n` 分行、窗口随之变高）。
- **问候选窗有多大**：`cloudime.candidate.width()` → 候选窗**内容区宽度**（点）；不在组句 / 还没画过时是 `nil`。
  折行就可以按它来（`online` 那一行左右各有 8 点内边距，再扣掉前缀宽度）。它是 UI 线程最近一次画出来的尺寸，
  由 Server 在每次派发前刷给脚本 —— 和 `cloudime.context` 同一个时机，看到的是“这一刻窗口多大”。
- **候选窗是否可见**：`cloudime.candidate.is_showing()` → `bool`。UI 线程在候选窗 `show` / `redraw` / `keep_top_most`
  显示后与 `hide` / `suppress` / 渲染失败收起时更新 `ui/viewport.rs::Viewport` 的可见原子量，
  `CandidateSink::is_showing` 报给 Router；Router 在 `sync_script_snapshot` 写进脚本共享的 `AtomicBool`，
  主运行时 / 后台 worker 都能读。它表示 Server 候选窗**实际可见**（不是逻辑 `composing`），
  UI 线程异步处理命令，刚弹出 / 刚收起可能差一帧。
- **当前高亮候选的显示文本**：`cloudime.candidate.highlight.get_text()` → 字符串 / `nil`；
  `cloudime.candidate.highlight.set_text(文本 | nil)` 改当前高亮候选的**显示文本**（`display`，只改显示，
  上屏仍是 `text`，排序 / 学习不变；`nil` 恢复默认显示）。`ScriptCandidatesSnapshot.highlight` 存当前高亮
  候选的 `display_text()`，每次 `sync_script_snapshot` 都刷新（高亮随方向键 / 翻页 / 鼠标悬停变化，
  不能只在候选列表脏时才更新）；没有候选时为 `None`。`set_text` 在 Runtime 里记一个
  `Option<Option<String>>` 请求（`take_highlight_text_request`），随脚本动作 / 回调回传进
  `ScriptActions.highlight_text`，由 `apply_candidate_actions` 在按原顺序改 `display` 后、重排前落到
  当前高亮那一格；`apply_candidate_layout_actions`（按键 / 无按键回调 / 后台 worker / 系统热键）统一落实并刷新快照。
  它是异步落地：同一段处理里 `get_text()` 仍读到旧值；没有高亮候选时忽略，非字符串且非 `nil` 当场报错。
- **取消 / 打断候选窗**：`cloudime.candidate.cancel(keep_input)` 在 Runtime 里记一个布尔请求
  （`take_cancel_request` → `ScriptActions.cancel`）。Server 的 `cancel_composition(keep_input)`：
  先检查是否在组句，`keep_input = true` 且当前态支持 Insert（排除以词定字、多释义选择、`u` 模式非字母态、
  `i` 模式脚本列表）时用 `engine.take_selected()` 取已选文本，其余情况（包括不支持 Insert）一律走
  `reset_composition()` 取消并关窗；返回的已选文本由调用方上屏。按键路径放进 `KeyResult.commit`，
  无按键回调 / 后台 worker 放 `pending_commit`（下一次 `Poll` 带回应用），系统热键正在组句时同样走
  `pending_commit`、无会话时 `type_text`，同一拍里的 `caret` 等其余动作仍照常落地（缓存的光标矩形
  `last_caret` 不会被关窗清掉）；`candidates` 事件里调用则清组句并关窗后返回。
- **读输入框文本**：`cloudime.text.all(上限?)` / `before(上限?)` / `after(上限?)` → `{ text, truncated }`；
  拿不到（刚启动 / 换输入框后的第一次调用 / 私密框 / 那个控件不支持）给 `nil`。上限按**显示宽度**
  （中文 / 全角 2、西文 1），缺省 2^64-1；超上限时留**光标附近**（`before` 丢头、`after` 丢尾、
  `all` 前一半 + 后一半）。整篇由 DLL 在**每段组句起始**读一次（Server 用 `ModeSync` 的 `want_document`
  一直请 —— 有脚本就请，没脚本永远不读）；快照**组句结束不清**，只在换焦点 / 会话或转私密时清，
  下一段组句起始会把新的一份送上来。**有的宿主只给“局部上下文”**（Windows 11 记事本实测：TSF 上下文
  按选区 / 组句圈成局部），这类宿主里读不到整篇、一律 `nil`；“绕开 TSF 从窗口层读”那条路暂时打住，
  见 `docs/notes/crate-notes.md` 的“读输入框文本”。
  **组合键脚本**一般不在组句里，整篇那条路走不到它们 —— 清单写了 `needs_context = true` 时，
  DLL 在**没组句时的每个按键之前**开一个**异步只读编辑会话**现读一份**光标前文**送上来
  （`InputSettings.script_wants_text` 为真才做）：读到的是**上一次按键之后**的文档，正好是这次按键需要的。
  这份前文进 `set_surrounding`、也就是脚本看到的 **`cloudime.context`**（不是 `cloudime.text.*`
  那份整篇快照），自动序号就靠它。
- **剪贴板**：`cloudime.clipboard.settext(文本)` 写、`cloudime.clipboard.gettext()` 读（→ 字符串 / `nil`）、
  `cloudime.clipboard.clear()` 清空所有格式。实现在 Server 侧（Windows 剪贴板 API，被别的程序占着时
  短等重试、仍不行报错），不经 DLL。`gettext` 读得到任何程序放进剪贴板的文本（含密码管理器）——
  用户自担，文档里写明。
- **模拟按键**：`cloudime.keyboard.press("ctrl+c")` 用 Windows `SendInput` 向前台窗口注入一次
  组合键；支持 `ctrl` / `alt` / `shift` / `win` + 一个普通键。发送前短暂等待所有物理修饰键
  （Ctrl / Alt / Shift / Win）松开，避免快捷键本身的 Win / Alt 混入；发送后等约 400 ms 再返回，
  方便脚本紧接着读剪贴板。它不是自动化测试接口，也不保证所有管理员窗口接收注入。
- **另存为对话框**：`cloudime.window.save_file_dialog{…}:show()` 走脚本窗口宿主线程的系统
  `IFileSaveDialog`（`ui/script_host/file_dialog.rs`），支持 `title` / `default_name` / `default_dir`
  （`SetFolder`）/ `default_extension` / `filters`，可选 `owner`；返回选中路径、取消给 `nil`、
  失败报错。同步阻塞脚本线程（受 `timeout` 约束），不依赖脚本独立窗口。
- **周期回调**：`cloudime.every(间隔毫秒, 回调)` 在加载期登记（与 `cloudime.on` 同一时机，运行期再调报错）。
  主脚本线程 / 后台 worker 循环按最近定时器期限唤醒，调用 `Runtime::timers_due()` / `Runtime::run_due_timers()`，
  按登记它的清单上紧 `budget` / `timeout` 并执行回调；回调返回的动作表按“没有按键的那一拍”处理（`notice` / `adjust` /
  `online` / `theme` / `order` / `display`，需要重算 / 改尺寸时调 `cloudime.candidate.redraw()` / `set_*`）。
  间隔 1–60000 ms，实际触发通常接近设定间隔；线程正在处理其他同步事件时顺延。用于自动保存、定时刷新这类轻量工作。
- **光标位置**：`cloudime.caret()` 是**请求**（没有返回值）：Server 在下一拍的 `KeyResult.want_caret`
  里请 DLL 量一次插入点（异步只读编辑会话，`com/edit/caret.rs`；拿不到退到鼠标位置），DLL 用
  `ClientMessage::Caret` 送回来，Server 派 `caret` 事件。载荷是插入点矩形与所在显示器工作区
  （屏幕坐标 / **点**）：`{ left, top, right, bottom, work_left, work_top, work_right,
  work_bottom, scale }`。在 `key` 处理函数里调用时量的是这一键处理完之后的位置。
- **安装目录**：`cloudime.install_dir()` → 安装目录绝对路径；`cloudime.install_path("Images/SVG/…")`
  → 目录里文件的绝对路径（`canonicalize` 后必须仍在安装目录内，越界报错、不存在给 `nil`）。
  `cloudime.shared_path` / `layout_path` / `dll_path` 分别只解析**当前脚本文件夹**的
  `shared` / `layouts` / `dlls` 子目录；`cloudime.saved_path` 在该脚本的 `saved\` 下建可写子目录，
  供脚本持久化。`svg` 元素因此可以写 `path` 直接读文件（见元素表），不必让脚本把 SVG 文本抄进 Lua。
  `Runtime::load` 从脚本目录的上一级取安装目录，加载期就能用；Server 建 Router 时再用
  `bundled_root()` 校正一次。
- **主题颜色**：`cloudime.get_theme()` 每次现读当前生效的主题（`script_theme` 优先，否则 `curr_theme`；
  换主题后跟着变），返回 `{ candidate = { … }, bar = { … }, tip = { … } }`，颜色是 `#AARRGGBB`。
  字段与主题文件一一对应（`candidate` 15 项 / `bar` 3 项 / `tip` 3 项），可以直接喂给元素的
  `color` / `tint`。加载期钩子还没接上时是 `nil`，事件派发时一定有。
- **阴影**：`create{ shadow = true }`（缺省）与候选窗同一套阴影；面板底色 / 圆角由 AppLayout `window` 与 CloudUI 主题决定。
- **输入法自己的组合键优先**：`Ctrl + 数字`（主键盘 / 小键盘）、`Ctrl + Enter`、`Ctrl + 反引号`、
  `Ctrl + 主键盘 /`（以词定字模式）、`Shift + 反引号`、`Ctrl + Alt + 空格`（中英切换的可选组合）、`Ctrl + Alt + ,` `.`（TSF 保留键），
  候选窗口显示时只按 `Menu` 的组合键（快速定位 / 快速以词定字；脚本 `combination_modifiers` 不接受 `menu`），
  以及**预留给非全拼 v/u/i 模式**的 `Ctrl + Alt + V` / `U` / `I`（2026-10-17 起，带不带 Shift 都保留）——
  **这些组合不派发给脚本**（谁先定义谁优先，脚本抢不走），清单里声明它们的脚本直接**判无效**
  （规则在 `cloudime_script::is_reserved_combination`，Server 的 `reserved_combo` 与清单解析共用同一份）。
  它们是杀词 / 原样上屏 / 翻译 Tip / 发音 / 模式切换，被脚本抢了用户就没法用；“键位映射参考”那套
  组合键（设置页选的那一个）在启用时由 `is_key_map_hotkey` 在派发脚本之前挡掉。
  别的 `Ctrl` 组合（含 `Ctrl+Shift+…`）与所有不带修饰键的键
  都归脚本随便绑（**组句里**一律送；**没组句**时只有存在 `trigger_condition = "combination_key"` 的脚本才送 ——
  Server 把它折进下发给 DLL 的 `InputSettings.script_key_modifiers`（修饰键位图的并集），见 `eats_key` / `wants_script_key`（**精确匹配**：
声明哪一套就只送哪一套）；**脚本不吃的按键由 DLL 用 `SendInput` 重放回应用**（`replay_to_app`，配 `is_replay` 那个“刚重放、别再吃”的标记）—— `OnTestKeyDown` 一旦答“吃”，光在 `OnKeyDown` 里返回 false 应用是拿不到的；另外**修饰键本身**（Ctrl / Alt / Shift / Win）一律不吃
（`is_modifier_key`）—— 吃了 `Ctrl` 的 key-down，后面的 `Ctrl+A` 就会被当成普通 `a`；一个这类脚本
  都没有时这些键原样交给应用，与以前逐字节一致）。
- **`key` 触发脚本声明具体的键**（`keys`）：Server 把它折进下发给 DLL 的 `InputSettings.script_keys`
  （虚拟键码的 256 位位图 `[u64; 4]`），DLL 在**没组句**时也把命中的键送来问一趟（组句里引擎本来就要所有键，
  但运行时只把“修饰键 + 键”都对得上的那些转给脚本）—— 脚本不吃就**重放回应用**（同组合键那条；**带修饰键的组合立刻注入**，
  **不带修饰键的功能键延后 ~150ms** 再注入：正按着的那一刻注入会被 Chromium 当自动重复丢掉，而组合键延后
  会因用户松开修饰键而失效）。⚠️ 脚本自己上屏的文本带 `\r\n` 时，紧接着读回的前文
  可能少最后一个字符（宿主把光标停在最后一个字符之前），脚本自己上屏后要能容错。
  **修饰键是精确匹配的**：`combination_modifiers = "none"` + `keys = { "enter" }` 只收光按回车；
  `Shift+Enter` / `Ctrl+Enter` 是另外两套组合，没声明就归应用。这给“按键后要看一眼
  光标前文再决定”的脚本（自动序号）开了路：配合 `needs_context = true` 每键前现读前文，
  `Enter` 那一拍就能读到刚敲完的那一行。
  只声明了键、**没吃**就等于没做事（按键本来也会到应用），所以这类脚本的意义在 `commit`。
- “不认”的几项（`passthrough` / `commit` / `commit_with_selected`）要**有按键**才谈得上：没有按键的那两拍给了只记一条日志。
- 脚本能看到 `cloudime.context`（光标前文 —— 应用里已经输入、不在候选窗口里的那段文本）。
- `key` 的载荷里另有 **`highlight`**：这一刻高亮候选的文本（没有候选时是空串）—— 想自己翻它就用它
  （`cloudime.http_post(event.highlight, "……", { timeout_ms = 6000 }, …)`，见 `docs/design/online-translate.md`）。
- 脚本能看到的 `cloudime.http_get` / `cloudime.http_post` / `cloudime.http_request` 都是异步、时限必给（见“其余硬规则”）。
- HTTP 传输层支持任意合法方法、请求头 / 响应头、原始字节请求 / 响应体、`follow` / `manual` 重定向与
  Basic / Bearer / Digest / NTLMv2 认证；Digest / NTLM 握手与凭据处理留在运行时，不要求脚本各写一套。
- **WebDAV 协议层不做成 Rust 内建 API**：需要 WebDAV 的脚本在自己的 `shared\webdav.lua` 里基于
  `cloudime.http_request` 实现 XML、路径编码、`PROPFIND` / `MKCOL` / `PUT` 等；模块按脚本私有分发与演进，
  仓库 `index.json` 只给需要的脚本登记 `shared` 文件。云朵记事本（`notepad`）是首个私有模块试点：
  `shared\xml.lua`（轻量 XML）、`shared\webdav.lua`（异步客户端，固定 `redirect = "manual"`）、
  `shared\webdav_state.lua`（`saved\webdav-state.json` 状态与冲突策略）；窗口按钮提供手动拉取 / 推送 / 同步 / 列表，
  不默认后台覆盖。冲突策略由脚本层用 `If-None-Match` / `If-Match` 与 `412` 检查实现，默认只报告不覆盖。
- 脚本能看到的 `cloudime.mcp.*` 也是异步（`servers()` 除外），经独立 sidecar 调外部 MCP Server。
- **脚本热加载**：Server 的配置热加载每秒检查 `[script] disabled` 与脚本目录快照（各脚本根部的入口 `.lua` + `shared\*.lua`
  的路径 / mtime / 长度，`saved\` 不算）；变化后走同一条 `Router::install_scripts` 重装路径：停掉旧主脚本线程与自动触发
  实例、关掉它们名下的旧脚本窗口（发 `WindowRequest::Close`），在新主脚本线程里重新探针 / 加载并刷新 V 模式、热键与前文需求，重置
  `focus` 分发并重新派 `startup`。`RouterConfig::from` 不解析 `scripts_dir`，
  配置热加载会保留启动时那份目录。

## MCP Client（2026-10-28）

脚本要调用外部工具时，不把 MCP 客户端塞进输入工人线程，也不让脚本直接管子进程：

```text
Lua（cloudime.mcp.*）
  → cloudime-server（只把请求塞进 mpsc，立刻返回）
  → 命名管道 \\.\pipe\cloudime-mcp-client
  → cloudime-mcp-client.exe（独立 sidecar）
  → 外部 MCP Server（stdio 子进程）
```

- 配置是 `%APPDATA%\CloudIME\mcp.toml`：`name` / `command` / `args` / `env` / `timeout_ms` /
  `allowed_tools`；没有这个文件时 `cloudime.mcp` 存在但不可用。
- 代理是进程级共享的：主运行时与后台 worker 运行时共用一份 sidecar 连接和 `cloudime-mcp-proxy` 线程，
  每个运行时只多一条轻量桥接线程把请求与结果通道接进共享服务。
- 脚本只能调用配置里的 Server 和白名单里的工具，不能动态新增 Server。
- **不随输入法启动**：sidecar 和外部 MCP Server 都只能由用户手动启动，或由脚本
  `cloudime.mcp.start(server, …)` 显式启动；`tools` / `call` 不会隐式拉起。
- **脚本拉起的进程在链尾关闭**：从 `start` 到最后一条 `call` 回调结束（没有挂起的 MCP 请求）时，
  运行时自动 `stop` 该脚本启动的 Server；sidecar 若是 Lua 拉起的，也一并 `Shutdown`。
  用户自己启动的 sidecar 不会被关。链是**按脚本**算的，不要跨脚本共享同一个 Server。
- 每个外部 Server 一个 session，同一个 Server 的调用串行，不同 Server 可并行；
  调用有硬超时、结果上限 256 KB，失败只回当前回调的 `error`。
- 第一版只做 `tools`：不做 resources / prompts / sampling / roots / elicitation，不做 Streamable HTTP。
- 正常输入路径不经过 sidecar；外部 Server 崩溃或卡住不影响按键。
- 外部返回内容按不可信文本处理：只交给 Lua 回调，不自动上屏、不当代码执行。

## 脚本窗口：`cloudime.window`（2026-10-17，2026-12-14 收口到 AppLayout）

脚本可以自己建**独立窗口**（有自己那块窗与生命周期）与**辅助窗口**（挂在某块脚本独立窗口名下的资产），
用来做面板、悬浮提示、小工具——两类窗口的定义与规矩见 `docs/design/windows.md` §1–§4，这里只记
“脚本能看见什么”。

**布局规则（2026-12-14 起）**：窗口内容只支持 **Cloud UI AppLayout** 文件（顶层 `version: 2` + `window` +
`page`，`{{...}}` 绑定数据），通过 `cloudime.window.create{ layout = … }` 或 `win:load_layout(…)` 加载。
布局在 Server 的 CloudUI 脚本宿主线程上解析，标题栏 / 拖动 / 缩放 / 文本编辑都由 CloudUI 接管；
Lua 只负责交互、数据、位置和少量属性更新。旧 v2 页面树、旧 v1 元素表（`set_content` / `Document` 解析 /
`cloudime.image.load`）以及旧控件渲染路径已删除。迁移记录见 `docs/plan/script-window-applayout-migration.md`。

**线程与数据流**：候选窗 / 状态条渲染在 UI 线程，输入 / 引擎 / 候选状态在 Server 工人线程（Router），
主运行时 Lua `Runtime` 在独立的 `cloudime-script-main` 脚本线程（`dispatch/script_host.rs`），脚本窗口在 CloudUI
宿主线程。Router 不再直接持有或调用 Lua：同步的 `key` / `candidates` / i 模式 `manual` / `startup` 通过命令-回信等待
（超时丢弃这一拍结果），`focus` / `caret` / `window` / 定时器 / HTTP / MCP 回调异步投递，结果由 `Router::tick`
里的 `poll_main_script_outputs` 落地。脚本线程只产出 `WindowRequest`，由宿主线程的 `ScriptWindowApp` 消费；
窗口事件反向经 `ScriptWindowEvents` 回到 Router 再投给脚本线程派发 `window` 事件。

**运行实例与单实例规则**：每份脚本实例分配一个进程内唯一、单调递增不复用的 `ScriptInstanceId`（文件夹名仍是脚本身份）。
**每个脚本文件夹在运行时最多只有一个存活实例**：手动 / 组合键脚本加载进主运行时，各有一份实例；i 模式运行（含
`Shift+数字`）复用主运行时的同一实例（`Router::spawn_manual_script` 检测到已有实例时直接调 `run_manual_script`），
不再新起 Lua 状态或第二个窗口。自动触发脚本（`time_range` / `candidate_context` / `focus_app` / 不带修饰键的单键）
不进主运行时：启动扫描清单后每个脚本在后台脚本池里各占一个**常驻 worker**（独立 Lua 状态、自己的全局变量；
列表 / 特例由 `dispatch/script_auto.rs` 的 `AutoScriptManager` 管理），worker 自己轮询 `time` / `cloudime.every` /
HTTP / MCP 回调；`key` / `candidates` 由 Router 同步发命令等回信（同拍生效，超时丢弃这一拍结果），`focus` 异步投递。
多个自动触发实例的回信按 `(priority, 加载顺序)` 合并，和主运行时一致。worker 通过线程安全快照 / 共享服务拿到量尺、
配置、主题、前台应用、整篇文本、当前一屏候选、剪贴板、键盘、同步对话框与 MCP；每个后台实例加载后先派一次 `startup`。
`cloudime.caret()` 的请求回传工人线程，DLL 回来的 `caret` 事件只派给请求过它的实例。窗口请求带建窗实例归属，
`window` 事件载荷带 `script_instance`，工人线程维护实例登记表与 `window -> 实例` 归属，并只把事件回派给拥有该窗口的实例。
主运行时里的脚本在独立主脚本线程上共用同一个 Lua 状态串行执行；实例退出后 worker 线程复用，但不迁移 / 共享 Lua 状态。
**运行期异常**：脚本出错（含超预算 / 超时）时先调 `on_error`，再通过 `ScriptWindowSink::script_failed` 异步弹
message dialog（有脚本窗口时用 CloudUI `MessageDialog`，否则退回系统 `MessageBoxW`；不阻塞脚本线程）提示异常内容；
该实例被从 `ScriptPool` / 对应运行时里移除并关闭名下窗口，主运行时同一 Lua 状态里的其他脚本继续执行，自动触发脚本里
其余 worker 继续运行。后台 worker 线程池的兜底路径保留，但单实例规则下 i 模式不再派生新实例。

### 建窗口

```lua
local win = cloudime.window.create{
    name = "统计",        -- 日志与 window 事件里点名；缺省“脚本窗口”
    width = 240,          -- 显式写了就覆盖布局默认内容区宽（点，8..2048）；不写才用 window.size
    height = 120,         -- 显式写了就覆盖布局默认内容区高（点）；不写才用 window.size
    interactive = true,   -- 接不接鼠标（缺省 false = 鼠标穿透，纯展示）
    layout = cloudime.layout_path("main.json"), -- AppLayout 文件；不写时先建空窗，之后再 load_layout
    data = { total = 12 }, -- AppLayout 的 {{...}} 绑定数据
    shadow = true,        -- 要不要与候选窗同源的那层阴影（缺省 true）
}

local aux = cloudime.window.create_auxiliary{
    owner = win,          -- 必给：脚本建过的独立窗口（句柄上的 id）
    width = 160,          -- 可选：布局缺省尺寸
    height = 200,
    gap = 16,             -- 与宿主之间的间隙（点；缺省 16）
    modal = false,        -- 可选：true = 显示期间禁用宿主输入（关闭 / 隐藏后恢复）
    center = false,       -- 可选：true = 每次显示都居中盖在宿主内容区正中间
    layout = cloudime.layout_path("aux.json"),
    data = { note = "附注" },
    interactive = false,
    shadow = true,
}

-- 对话框架：建实例 → 改属性 → :show() 同步阻塞
local dialog = cloudime.window.message_dialog{
    owner = win,
    title = "删除确认",
    text = "要删除这条记录吗？\n删除后无法恢复。",
    icon = "warning",     -- "" / failure / success / query / warning；空串不画图
    buttons = { "删除", "取消" },
}
dialog.text_size = 15            -- 属性只在 show 之前有效
dialog.button_background = "#C42B1C"
local choice = dialog:show()     -- 返回下标（0..=3）

local input = cloudime.window.text_input_dialog{
    owner = win,
    title = "重命名",
    text = "输入新名字：",
    allow_multiline = false, -- true 用多行编辑框，false 用单行编辑框
    default_text = "旧名字",  -- 打开时显示在编辑框里；取消时原样返回
}
input.title_color = "#6E6E76"
local name = input:show()        -- 返回字符串
```

句柄上的方法（两类窗口一套；所有窗口都是 AppLayout）：

| 方法 | 意义 |
|---|---|
| `win:load_layout(path, data?)` | 换 AppLayout 布局；`data` 是 `{{...}}` 绑定数据；旧 v1 / v2 布局报错 |
| `win:set_data(data)` | 只换 AppLayout 数据（不重读文件） |
| `win:set_visible(path, visible)` | 已退役，调用报错；AppLayout 用 `visible` 绑定 + `set_data` |
| `win:set_scroll(name, offset)` | 设置名为 `name` 的 `scrollable_page` 垂直偏移（点） |
| `win:get_text(name)` | 读某个 `text_edit` / `text_box` 的最近文本；没有 / 还没收到给 `nil` |
| `win:set_text(name, text)` | 设置某个 `text_edit` / `text_box` 的文本（按控件名找） |
| `win:set_list_items(name, items)` | 运行时替换一个 AppLayout `list_box` 的行（字符串数组，只保留标题） |
| `win:select_all(name[, all])` | 全选；`all = false` 取消选择（光标收到选区末端） |
| `win:replace(name, find, text)` | 把 `find` 的全部出现替换为 `text` |
| `win:clear(name)` | 清空某个 `text_edit` / `text_box` |
| `win:show{ x = …, y = … }` | 显示；`x` / `y` 是内容区左上角的屏幕坐标（点），不写 = 上次位置 / 居中 |
| `win:hide()` | 收起（不销毁；内容留着，再 `show` 原样回来） |
| `win:close()` | 销毁；独立窗口连名下资产一起放掉 |
| `win:focus(true / false)` | 拿键盘焦点或把逻辑焦点指定给辅助窗口；`focus(false)` 报错，收起请用 `hide` |
| `win:focus_text(name)` | 把键盘焦点交给某个 `text_edit` / `text_box` |
| `win:get_selected_index(name)` | `list_box` 选中项（0 起下标，`-1` 未选中） |
| `win:set_selected_index(name, index)` | 设置 `list_box` 选中项（0 起下标，`-1` 清空） |
| `win:get_scroll_offset(name)` | `list_box` 最近一次滚动偏移 |
| `win:list_box(name)` | `list_box` 句柄：属性 `selected_index` / `scroll_offset`；`scroll_to(index)` 当前报错 |
| `win:basket(name)` | `basket` 句柄：`files` / `picked` / `pick_up` / `read_file` / `save_file` / `synchronize` / `reload` / `clone_to_file` / `discard` / `clear`，同步经钩子转到 CloudUI 宿主线程执行 |

- `set_text` / `set_list_items` 是一次性写入；如果节点里有 `{{...}}` 绑定，下一次 `set_data` 会覆盖它。
- 篮子（`win:basket(name)`）的读写形式是 `"stream"` / `"text"` / `"binary"`；`read_file("stream")` 返回带
  `read` / `write` / `seek` / `position` / `set_position` / `bytes` 的数据流对象；`save_file` 只改内存，
  `synchronize` / `discard(id, true)` / `clear(true)` 才写盘。方法失败（例如同步前文件被删除 / 移动，
  抛“文件未找到”）以 Lua 异常抛出，可用 `pcall` 捕获；完整说明见根目录 `lua.md`。
- `message_dialog` / `text_input_dialog` 的属性只在 `show` 之前有效，之后赋值报 Lua 错误，`show` 也只能调一次；
  `message_dialog.buttons` 必须 1–4 个；`text_input_dialog` 取消返回 `default_text`。
- 旧的 `set_content` / `update_content` / `text_list` 增删查改 / `add_item` 等 / `combine_region` / `prune_region` /
  `region_contains` / `region_relation` / `set_button_background` / `set_selection_background` / `set_modal` /
  `create_dialog` / `cloudime.image.load` 均已随旧元素表窗口删除。
- 辅助窗口默认鼠标穿透：`interactive = true` 只是“能”拿焦点，要接输入仍需 `aux:focus(true)`；宿主收起时
  名下资产跟着收起，`win:show()` 时自己回来。辅助窗口忽略布局里的标题栏字段，贴宿主右侧（放不下改左侧），
  置顶并随宿主关闭。

### AppLayout 事件与载荷

AppLayout 控件可以写 `"events": { "action": "handler" }`，CloudUI 把处理器名送进 `event.handler`：

- 按钮：`clicked`（也接受 `click` / `double_click` 等别名）；
- 文本：`text_changed` / `key_pressed` / `focused` / `unfocused`；
- 列表：`selected_index_changed`；
- 开关 / 复选 / 滑轨 / 下拉 / 日历 / 颜色 / 字体：`value_changed`；日历 / 颜色 / 字体额外带
  `event.date`（`YYYY-MM-DD`）、`event.color`（`#AARRGGBB`）、`event.font`（`字体名, 字号,代码`）；
- 篮子：`files_dropped`（`event.files` 是 `{ id, path, name }` 数组）、`basket_warning`（`event.path` /
  `event.message` 是忽略文件与警告说明）。

`TextPreedit`、`ActivePanelChanged` / `ActivePanelLayerChanged`、`ControlActivated` 目前只记宿主 debug 日志，
不生成 Lua 事件。

```lua
cloudime.on("window", function(event)
    -- event.window / event.id / event.script_instance  哪块窗口（名字 / 编号 / 所属运行实例）
    -- event.action                 clicked / text_changed / key_pressed / focused / unfocused /
    --                              selected_index_changed / value_changed / focus / blur / closed /
    --                              moved / resized
    -- event.x / event.y            内容区坐标（点）
    -- event.window_x / window_y    moved / resized：内容区左上角屏幕坐标（点）
    -- event.width / height         moved / resized：内容区尺寸（点）
    -- event.control               命中的控件名（布局里的 name）
    -- event.handler               布局 events 里声明的处理器名（没声明是 nil）
    -- event.text                  text_changed 时的完整文本
    -- event.key / event.modifier  key_pressed 的虚拟键码与修饰键位（1/2/4/8）
    -- event.value / date / color / font  value_changed 的附加载荷
    -- event.files                  files_dropped 收下的文件（{ id, path, name } 数组）
    -- event.path / message         basket_warning 的文件与警告说明
    if event.handler == "on_save" then
        win:set_data{ total = 13, rows = { "甲", "乙", "丙" } }
    end
end)
```

- 独立窗口是普通顶层窗口（不置顶，可正常接收系统焦点；`interactive = false` 时不抢焦点且整块鼠标穿透）；
  窗口图标取 Server exe 内嵌的图标资源（资源 ID 1），与设置窗口一致，任务栏缩略图左上角也显示 16px 小图标。
  辅助窗口置顶并随宿主关闭。候选窗口始终在脚本窗口上面，编辑文字时不会被脚本窗口遮住。
- `moved` / `resized` 在窗口拖动 / 缩放后派发（最大化期间不发），载荷多 `window_x` / `window_y`（内容区左上角屏幕坐标，点）与 `width` / `height`（内容区尺寸，点）；脚本可把它们写进自己的 `saved/`，下次 `create{ width, height }` + `win:show{ x, y }` 恢复（云朵记事本写 `saved/window.json`）。
- 建窗 / 换布局 / 换数据 / 更新文本列表都只是记一个请求：脚本不等待 CloudUI 宿主线程，宿主按顺序执行。
- `key` 事件在脚本窗口拿到焦点时多带 `window` / `window_id`；能收到哪些键由清单的组合键配置决定。
- `window` 事件不看清单的 `trigger_condition`。

## 调用链路：一次按键走一遍

```text
DLL（应用进程）                     Server 工人线程（Router + Engine）       主脚本线程 / 后台 worker（Lua 状态）
   │  Key{event}                        │                                        │
   └───────────────────────────────────►│ handle_key(session, event)             │
                                        │  1 ensure_focus（焦点换了就先清组句）    │
                                        │  2 script_actions(event) ─────────────►│ 调 key 处理函数
                                        │       ◄────────────────────────────────│ 返回的表合并 → ScriptActions
                                        │  3 应用动作：adjust / passthrough / commit / notice / online
                                        │  4（没被接管时）apply_key → 引擎       │
                                        │  5 recompose() → 引擎查词与排序         │
                                        │  6 candidates 钩子 ────────────────────►│ 排完再调
                                        │  7 self_drawn_frame → reconcile_candidates
   ◄────────────────────────────────────┘  KeyResult{outcome, commit, frame}
```

两个钩子**夹住引擎**：`key` 在引擎处理之前、`candidates` 在引擎排序之后。

**启动**（`Router::new` 等主脚本线程与自动触发后台实例都加载完才返回）：`MainScriptHost::spawn` 在独立
`cloudime-script-main` 线程上完成清单探针（`cloudime_script::probe_scripts`，只执行到 `cloudime.script{…}` 为止）与
实际加载，Router / 输入线程只等回信、不执行 Lua。探针把脚本分成自动触发 / 手动触发两组：只有自动触发脚本时脚本线程
探完即退出，不保留主运行时线程或空 Lua 状态；有手动触发脚本时在同一线程里用 `Runtime::load_excluding` 只加载它们。
没有可加载脚本时直接按无脚本返回（主脚本线程、后台实例与 Lua 状态都不建）。自动触发脚本各自在后台脚本池起常驻
worker（加载后同步跑一次 `startup`，把元数据 / 窗口 / 光标请求握手回来）；主运行时在 `cloudime-script-main` 线程里建
Lua 状态 → 装 `cloudime` 表与几处补丁 / 共享能力钩子 → 装预算钩子 → 按文件夹名排序执行入口 `.lua` → 返回静态元数据
（脚本清单、热键、V 模式）→ Router 派一次 `startup`（同步等窗口请求）。两边的清单元数据在 Router 合并（V 模式 / 热键 /
`wants_context` 等），全局变量按 Lua 状态各自独立。目录不存在或没有有效脚本时不会注册处理函数，之后所有钩子点直接返回；
无效脚本会被跳过并记日志。

**每次按键**：`key` 是“引擎处理之前”那一拍，所以载荷里的 `composing` 反映的是**上一拍**的状态。返回的动作
按固定顺序落地 —— `adjust` 先递给引擎（因此这一键的排序就用上），`passthrough` / `commit` / `commit_with_selected`
直接接管这一键（引擎完全看不到它；后者把组句里已选文本接在脚本给的文本前面），`notice` 随本帧下发，
`extra` 落在候选窗额外内容区（可带脚本定义的角标），`online` 落在候选窗底部那一行
（脚本给的文本，Server 只负责画），`theme` 写配置 + 重启输入法服务（`cloudime.apply_theme` 那条路）；
**候选窗开着时先挂起、等它关掉那一拍才换/重启**，
`order` / `display` 在 `apply_key`（含需要时的 `recompose`）之后立刻用。没被接管就走引擎
（能改什么见规则二那张表）。

**候选排完**：`recompose()` 末尾、引擎排好序且高亮已定之后调 `candidates`。载荷里的 `weight` 就是 Core 这一拍
刚算出来的分（Server 在 `recompose` 里顺手按文本留了一份）。`order` / `display` 改的是 `Composed` 里那份
`CandidateLayout` 本身 —— 之后的导航、数字键、空格、鼠标点选都按新顺序走，上屏仍由 `Engine::commit` 决定；
高亮按“原下标 → 新下标”跟着原来那个候选。**这一步与按键在同一拍里做完**，所以 DLL 拿到的帧已经带上脚本的
顺序与显示。

**以后某一拍**：`Router::tick()` 里 `poll_main_script_outputs()`（工人循环超时与 DLL 的
`Poll` 都会调它：组句时约 80 ms、闲置约 1 秒），收主脚本线程异步回传的定时器 / HTTP / MCP / focus / caret / window 结果。
到点的请求调它的回调 `(结果表, 那一刻的候选表)`，
返回的动作按同一套语义落地并立刻重画候选窗。回调第二参数与 `cloudime.candidate.width()` 读的是共享候选 / 尺寸快照；
候选快照带脏标记（重算候选、重排 / 改显示、校正重排、清组句时置脏），只在脏时由 `sync_script_snapshot` 复制重新发布。

**线程与共用**：输入消息、引擎与候选状态在 **Server 工人线程（Router）** 上（DLL 每条连接只把消息投进通道，UI 线程的
鼠标 / 点击也投回同一条通道）；主运行时 Lua 在独立的 `cloudime-script-main` 脚本线程（启动 / 热重载时的清单探针与
`Runtime::load` 也都在该线程上，Router / 输入线程不执行 Lua），自动触发脚本在后台脚本池 worker 线程上各有独立 Lua 状态
—— 每个 Lua 状态仍只在创建它的那条线程上执行，没有并发竞态。HTTP 请求在
一次性线程里跑，只把结果字节经通道递回，**回调仍在各自的脚本线程**上执行。`adjust`、`notice` 等动作落在 Router 的
当前状态里、跨应用共用；`cloudime.context` 是当前聚焦应用的前文；`key` / `candidates` 载荷都带 `app`，脚本据此分支。

## 设置页“脚本”（已实现）

页面在设置程序顶部横向导航的“脚本”页（`apps/windows/settings/src/pages/scripts.json` + `src/scripts.rs`），内容有三块：

**① 注意事项**：页面顶部一段**加粗 + 红色**文字，原文照抄

> 声明：云朵输入法提供lua脚本的执行，但不对lua脚本安全性负责。一切由lua运行导致的负面后果由用户个人自行承担。

**② 脚本列表**：Cloud UI `table`，三列

| 列 | 内容 |
|---|---|
| 一 | 脚本名称：入口文件里清单的 `name`（从文件里文本扫出来，不执行脚本）；没写就是文件夹名 |
| 二 | 脚本介绍：清单的 `description`；没写就显示名称 |
| 三 | 启用开关 + “删除”按钮 + “编辑”按钮 |

- 列表每页 10 条，下方用滑轨和两个图标按钮翻页，并显示页码与总数。
- “编辑”：用**记事本**打开文件夹根部的入口 `.lua`（`notepad.exe <文件>`）；根部没有 / 多于一个 `.lua` 时只提示，不打开。
- “删除”：先用 Cloud UI `MessageDialog` 确认，再删整个脚本文件夹（脚本、布局、`saved\` 数据一起），并把它从 `[script] disabled` 里去掉。
- 列表**不显示根部的 `template.lua`**；根部如果还有旧版平铺 `.lua` 则不显示也不加载，Server 启动日志里会警告。
- 开关写 `[script] disabled`（`Config::set_array`，配置里缺 `[script]` 分节会补出来）；修改后约 1 秒内热加载卸载 / 装载。

**③ 打开脚本目录与在线脚本**：“打开脚本目录”用资源管理器打开安装目录的 `Scripts\`（目录不存在就先建出来）；
“在线脚本”打开独立辅助窗口（`src/scripts_online.rs` + `pages/scripts-online.json`），窗口标题栏只留关闭按钮、设置窗口加遮罩，
打开后自动拉取脚本仓库索引，每行“获取”安装到 `Scripts\<id>\`；遇到同名脚本先弹 `MessageDialog` 询问是否覆盖，
确认后覆盖脚本文件并保留 `saved\` 数据，取消不改动；装过脚本后刷新本地列表。
`Scripts\template.lua` 仍然随包安装，可以拷一份当清单骨架。

**云输入快捷键 / 角标不在设置页配置**：二者完全由脚本清单与 `extra.badge` 定义；文档和示例脚本里把
Alt+Enter / 角标「云」或「☁️」作为建议写法，不新增设置项。

**全局热键**（`[script] global_hotkeys`）：打开后 Server 把组合键脚本的“修饰键 + 键”列表随 `InputSettings` 下发，
TSF 用 `ITfKeystrokeMgr::PreserveKey` 逐个注册（每个槽位一个 GUID）。`OnPreservedKey` 只在中文状态把键送回 Server；
英文 / 禁用 / 键盘禁用时返回 `FALSE` 放行。只注册带修饰键的组合，`combination_modifiers = "none"` 的单键不注册；
开关改动随配置热加载下发，下一次 `SyncMode` 生效。`system_hotkey = true` 的脚本不走这套 TSF 保留键
（Server 已把它们的“修饰键 + 键”从 `InputSettings::script_hotkeys` / `script_key_modifiers` / `script_keys` 排除）。

**系统级热键**（清单 `system_hotkey = true`）：`Runtime::system_hotkeys()` 汇总（修饰键位图, 虚拟键码），
Server 在建好 UI 线程后 `set_system_hotkey_sink`，脚本加载 / 热重载 / 失败移除时 `sync_system_hotkeys()`
只在列表变化时发 `UiCommand::SyncSystemHotkeys` 给 UI 线程。UI 线程（`ui/system_hotkey.rs`）用
`RegisterHotKey(None, id, MOD_NOREPEAT | 对应修饰键, vk)` 挂在 UI 线程消息队列上（id 1–0xBFFF 自增），
每次替换先 `UnregisterHotKey` 旧列表；冲突失败只记警告、不影响其它组合。`WM_HOTKEY` 的 wParam 是热键 id，
UI 线程按 id 找回（修饰键, 键），经回调 `Work::SystemHotkey` 送回工人线程：`Router::handle_system_hotkey`
按 `script_actions_for` 合成 `KeyEvent` 派发 `key` 事件（`app` 用聚焦会话否则 `foreground::foreground_app`；
`composing` / `highlight` 按当前状态）。脚本调 `cloudime.caret()` 时系统热键没有 DLL 的 `KeyResult` 可捎
`want_caret`：有缓存的光标矩形（`last_rect` / `last_caret`，组句时就是候选窗口锚点）就直接回派 `caret` 事件，
不依赖下一次按键；没有缓存才等下一次按键量。脚本返回 `commit` 时：正在组句就走 `reset_composition` +
`pending_commit`（组句期间 DLL 每 80ms `Poll` 一次会上屏），否则 `SystemHotkeySink::type_text`
（默认 `keyboard::type_unicode`）用 `SendInput` Unicode 直接写前台窗口；没 `commit` 时经
`SystemHotkeySink::replay_system_hotkey` 回到 UI 线程：
先临时 `UnregisterHotKey` 该组合，再 `keyboard::replay_hotkey`（用户已松开的修饰键补按再按逆序抬起），
120ms 定时器到点后补登记。没有 UI 线程（测试）时用 `NoopSystemHotkeySink`；协议不新增字段 / 枚举，版本不变。

- 两个固定快捷键 `Ctrl + Alt + .`（简 / 繁）和 `Ctrl + Alt + ,`（中文 / 西文标点）在 `Activate` 时明确登记为 TSF 保留键，
  不再依赖设置是否已下发；停用时一起撤销。
- 列表名称与介绍都是**文本扫**出来的（`field_in`）：认 `name = "…"` / `description = '…'`、跳过 `--` 注释行 ——
  设置程序里**不执行脚本**（Lua 运行时只在 Server）。页面用 Cloud UI `table` / `label` / `check_box` 控件实现。

**目录与 `template.lua`**

- 脚本放**安装目录的 `Scripts\`**（与 `Phrases\`、`WordBank\` 同级），每个脚本一个文件夹；安装包要把这个目录设成**普通用户可写**，否则设置页建不了新文件、用户也存不了盘。
- `template.lua` 是清单骨架参考：**不进列表、也不执行**（加载器按文件名跳过它）。
- 加载器只认 `Scripts\` 一级子文件夹里**正好一个**根部 `.lua`；判无效的脚本不加载（见“脚本清单”）；**禁用**的脚本文件夹也不加载（见“决定”第 2 条）。
- 卸载会删掉 `{app}` 整棵 —— 用户的脚本会跟着没（与 `Phrases\Phrase.db`、`WordBank\` 里导入的词库同一个路子，安装器 README 里已经写明）。

### 决定（2026-10-07，2026-11-05 改为文件夹结构）

1. **脚本名称 / 介绍**：清单里的可选字段 `name = '显示名'` 与 `description = '一句话介绍'`（写法见 `Scripts\template.lua`）；没写就显示文件夹名。设置列表显示 `name`，不显示文件夹名。
2. **启用 / 禁用**：配置文件 `[script] disabled = ["niutrans-window"]`（文件夹名，**不带 `.lua`**；`config.toml` 里，与别的开关同一份）；Server **启动时**按它跳过。
3. **脚本目录**：安装目录的 `Scripts\`（不是数据目录），一个脚本一个文件夹；安装包给这个目录授权，卸载会连它一起删（与 `Phrases\`、`WordBank\` 同一个路子）。

### 状态

全部实现：`[script] disabled` 分节（按文件夹名）、运行时 `Runtime::load(dir, disabled)`（只扫一级脚本文件夹，
根部必须正好一个入口 `.lua`；跳过 `template.lua` 与禁用文件夹，大小写不敏感）、清单的 `description`、
Server 从**安装目录**取 `Scripts\`、安装包装 `Scripts\template.lua` 并给目录授权；设置页的三块
（声明 / 列表 / 打开脚本目录）。

## 出错与风险怎么兜

- **加载期出错**：那一个脚本跳过（记日志），其余照常加载。
- **处理函数出错**：那一次跳过（记日志），按键照旧走引擎 —— 输入法不会因为脚本写错而失灵。
- **HTTP**：请求在一次性线程里跑，不阻塞输入；**响应时间限制必给**，超过时限才回来的结果一律丢掉。
  `http_get` / `http_post` / `http_request` 共用同一条管线；请求 / 响应体按原始字节透传，响应头名字统一小写、
  同名多值用 `, ` 连接。`follow` 重定向跨源时丢掉敏感头；Digest / NTLM 只对同源 challenge 回发凭据，
  认证失败最多重试一次；凭据不写日志、不进入 Lua 错误文本。WebDAV 协议、XML 解析、路径编码和冲突状态都在
  各脚本私有的 `shared\webdav.lua`（脚本仓库按需分发），不改 Server / TSF 协议。
- **风险边界**：脚本拿到的是“安全子集 + 刻意例外”的那套标准库（见“目标与边界”），能读写文件、起进程。
  它跑在 Server 进程里，所以最坏情况是 Server 崩掉（宿主应用不受影响；DLL 发现连不上会重新拉起 Server）。
  “崩”由用户自担，输入法不替脚本兜底。

## 还没做

- **组句内部“已选文本”的改写 / 替换**：Engine 没有“改组句内容”的入口，暂时不做（`commit_with_selected`
  只是保留已选文本再接上脚本给的文本，不修改已选段本身）。
