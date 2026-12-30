# BasicRules.md

本文件是云朵输入法的基本规则：仓库现状、目录地图、常用命令和不能踩的坑。给 AI 编码助手的补充速查见 `AGENTS.md`。

## Cloud UI 与输入法 UI 的分工

- 输入法 UI 的改动，先在 `D:\Programming\RUST\CloudUI` 做原型和验证；确认可行后，再更新/同步到本仓库的输入法集成。
- `cloud-ui-demo.exe` 的构建、编译、控件原型和 Cloud UI 文档统一在 `D:\Programming\RUST\CloudUI`；本仓库不再构建 Cloud UI Demo。
- `D:\Programming\RUST\CloudUI` 是 Cloud UI 的主仓库：新控件、主题、渲染层、示例和文档都提交在那边。本仓库只保留输入法运行所需的 Cloud UI 代码副本/集成，Cloud UI 的更新以 CloudUI 为准。

## 仓库现状

Windows 输入法（只做 Windows，上游的 macOS / Linux 壳已删除）。Core 平台无关，壳只做接入：`apps/windows/{server,tsf,settings,installer}`；另有 MCP 的 `apps/mcp`（查询与管理 Server）与 `apps/mcp-client`（Client sidecar）。
本仓库从青简 fork、版本号独立，从 `0.0.1` 起，唯一来源是根目录 `version.txt`（发版时与 `CHANGELOG.md` 顶上那一节一致，发版后进入下一个 `-dev` 开发版时 `CHANGELOG` 顶部仍是最新已发版）。
阶段与已完成项见 `docs/plan/roadmap.md`，待办见 `docs/plan/todo.md`。

## 目录地图

一行一个，只说它是什么、入口在哪；实现要点（数据文件、常数、生成命令）在 `docs/notes/crate-notes.md`，改了实现要同步那里。

- `crates/cloudime-core`：引擎。`Engine` 是对外唯一门面，`Learner` 等 trait 在 `engine` 模块；拼音解析、纠错、候选、排序、整句、英文模式都在这里。
- `crates/cloudime-dictionary`：词库（SQLite 存档 `.db`；TSV 与老 `.qj` 也认），按音节位置二分查询。
- `crates/cloudime-learning`：用户侧落盘：词频 / 用户词 / 个人 n-gram / 敲错表（`FrequencyLearner`）、输入日志（`InputLog`）、输入统计（`UsageStats`）、词汇记录（`VocabularyBook`）。
- `crates/cloudime-lm`：整句转换的 bigram 语言模型 `BigramModel`。
- `crates/cloudime-neural`：字级 Transformer 本地推理 `CharScorer`（candle），给整句前几条路径重打分。
- `crates/cloudime-format`：`.qj` 数据容器（mmap 读、零拷贝视图、写入器、哈希索引）。
- `crates/cloudime-platform`：平台层共用：`Config`（TOML 配置）、`extra_dictionaries`、Windows Server ↔ DLL 的 `protocol` 类型。
- `crates/cloudime-translate`：本地词典（安装目录与用户目录 `%LOCALAPPDATA%\CloudIME\LocalDictionary` 下的 `.qj` / `.db`，按清单加载）的释义查询与“学没学会”，翻译 Tip 用它。
- `crates/cloudime-glossary-store`：可下载释义表的索引、下载、校验与安装；索引在 `assets/glossary/index.json`，数据文件来自青简 Release。
- `crates/cloudime-script`：用户脚本的运行时（mlua + LuaJIT，LuaJIT 源码随包编）。改哪些输入法行为、脚本在哪几处跑，见 `docs/design/script.md`。
- `crates/cloudime-script-store`：在线脚本仓库：读 `index.json` 索引、下载脚本文件并装进安装目录 `Scripts\<脚本文件夹>\`；设置页“在线脚本”辅助窗口用它。索引格式与冲突规则见 `docs/design/script.md`。
- `crates/cloudime-mcp-client`：MCP Client 的 `mcp.toml`、命名管道帧与 sidecar IPC 消息；不含 rmcp，脚本运行时只依赖这层协议。
- `crates/cloud-ui-core`：页面树、布局约束与尺寸核心，不依赖 Windows / 脚本运行时（从 CloudUI 同步）。
- `crates/cloud-ui-types`：`cloud-ui` 与平台共用的轻量 UI 类型（排布、序号样式、主题），不依赖 Windows / 词库（从 CloudUI 同步）。
- `crates/cloud-ui`：CloudUI 应用库（从 CloudUI 同步）：`AppLayout` JSON 页面、新控件、自绘文本编辑、对话框、独立窗口宿主与辅助窗口模板；设置程序、Server、IDS、SSI 都用它。旧 IME 专用栈 `crates/cloudime-ui` 已于 2026-12-14 全部迁完并删除。
- `crates/cloud-ui-render`：渲染器（从 CloudUI 同步）；老的 `Element::TextEdit` / `TextBox` 布局标记已随脚本窗口 AppLayout 收口删除（2026-12-14）。
- `crates/cloud-ui-text`：CloudUI 自绘文本编辑核心（从 CloudUI 同步）。
- `crates/cloudime-update`：检查更新：读官网的 `releases.json`、验 ed25519 签名、按平台与渠道挑新版本，只提示不安装；发版侧的签名工具是 `tools/release-sign`。见 `docs/design/update.md`。
- `apps/cli`：Core 的验证工具：查询、逐键计时、输入日志回放、整句评测、常数扫描。排序 / 整句 / 纠错的改动先跑它再合。
- `crates/cloudime-backup`：配置备份 zip 的导出 / 导入实现（设置页与 MCP Server 共用，格式见 crate-notes）。
- `crates/cloudime-webdav`：设置页“管理在线配置”用的同步 WebDAV 客户端（PROPFIND / GET / PUT / MKCOL，Basic / Bearer / Digest / NTLM）。
- `apps/mcp`：stdio MCP Server `cloudime-mcp-server`，给外部 AI 客户端查询拼音 / 词库，并管理配置、词库、短语、翻译词典、形码 / 双键方案与配置备份；不依赖 TSF DLL，不接触当前输入会话。见 `docs/plan/mcp-server.md`。
- `apps/mcp-client`：MCP Client sidecar `cloudime-mcp-client`，由 Server 在脚本显式 `cloudime.mcp.start` 时启动，经命名管道把 Lua 的 `cloudime.mcp.*` 转给外部 MCP Server。见 `docs/plan/mcp-client.md`。
- `apps/cloud-ui-demo`：已迁到 `D:\Programming\RUST\CloudUI\apps\cloud-ui-demo`；本仓库不再保留该示例与安装包。
- `apps/windows`：`server`（Server 进程：Engine + IPC + 自绘候选窗、状态条与脚本窗口宿主）+ `tsf`（TSF DLL）+ `settings`（Cloud UI 自绘设置程序）+ `ids`（组字查字）+ `ssi`（特殊字符输入器）+ `installer`（Inno）+ `tools`（开发辅助工具）。DLL 不能带 Engine 的依赖树，所以是两个 package。
- `tools/dict-convert`、`tools/corpus`：产品数据生成（词库 / 语言模型 / 英文词表），词库合并输出到 `WordBank/Dict.db`、语言模型与英文 TSV 中间产物输出到 `data/generated/`（都 gitignore）。
- `assets/`：随包数据源与样例，各目录有 README 写来源与许可。雾凇拼音（GPL）已彻底移除，不要再引入。

`docs/` 分四类（索引在 `docs/README.md`）：`design/` 设计与决定、`plan/` 路线与待办、`notes/` 工程记录（性能、复盘、踩坑、crate 实现要点）、
`user/` 用户文档（官网构建时拉取渲染，约定见 `docs/user/README.md`，措辞面向用户、不出现实现词）。
`assets/documents/tutorial.md` 是**随安装包发布的单文件使用手册**（打包时装到 `{app}\assets\documents\tutorial.md`），用户可见的行为改了要同步它，见 `docs/contributing.md`“文档同步”。
根目录 `lua.md` 是**脚本作者的技术文档**（清单、事件与载荷、动作表、`cloudime` 表、闸门、示例）——
单文件，随安装包装在安装目录根部（`{app}\lua.md`）；脚本接口改了要与它、`docs/design/script.md`、`Scripts\template.lua` 一起改。

## 常用命令

```bash
cargo build                                   # 整个 workspace
cargo test                                    # 全部测试；-p <crate> 单个，加测试名过滤
cargo clippy --all-targets -- -D warnings
cargo fmt --all
cargo run -p cloudime-cli -- <拼音>...          # Core 的主要验证方式；--replay / --eval-text 见 crate-notes
```

开发机就是 Windows，直接 `cargo build` / `cargo test`；跑测试二进制前要 `CLOUDIME_UIACCESS=0`（原因见 `AGENTS.md`）。
装到本机验证走 `apps/windows/scripts/test-local.ps1`；`apps\windows\scripts\reconfigure.ps1` 现在会把 `target\release` 与 `target\i686-pc-windows-msvc\release` 里的 Server / 两份 TSF DLL / 设置程序 / 状态栏图标写进安装目录（先停掉在跑的 Server / 设置程序，被占用的文件先改名让开），再重注册并刷新 ctfmon / Explorer / Server，免得为生效去注销或重启电脑。
只改了代码、已经编好 release 时直接跑 `reconfigure.ps1`；没编就用 `apps\windows\scripts\push-local.ps1`（先带 `CLOUDIME_UIACCESS=0` 编译再调它）。
**刚装完正式安装包时请加 `-SkipCopy`**：否则会把包里的 (签过名 / 带 uiAccess 的) 产物覆盖成本地编的；改动随包数据或版本号也仍请走安装包。
打包与安装流程见 `apps/windows/README.md`、`apps/windows/installer/README.md`；
产物已编好、只想打一次包时用仓库根的 `build-installer.ps1`（只从 `target\release` 提取文件并调 Inno Setup，不编译）；
三个 Windows 壳的版本号来自根目录 `version.txt`，`.\cargo-build.ps1` 负责同步它（`-OnlyVersion` 只同步、不编译）并编出 release 产物（含 32 位 TSF DLL）。

## 约定

架构约束、代码组织、版本号、提交信息、文档同步、CloudUI 同步、提交前检查与发版都在 `docs/contributing.md`，随本文件一起载入：

- **功能与使用体验优先于安装包体积**：不要为了省几 MB 去砍词库、语言模型、候选数量或交互能力；数据变大不是阻塞发版的理由。
  只有用户能感知的启动、内存、输入延迟才需要取舍，并且要用实测或评测数字说明。
- **Cloud UI 的主仓库是 CloudUI，本仓库只留输入法集成**：控件、主题、渲染层、`apps/cloud-ui-demo` 与 Cloud UI 文档先在
  `D:\Programming\RUST\CloudUI` 做原型、验证、提交；本仓库的 `crates/cloud-ui-core`、`cloud-ui-types`、
  `cloud-ui`、`cloud-ui-render`、`cloud-ui-text` 是从 CloudUI 同步的上游副本。
  旧 IME 专用栈 `crates/cloudime-ui` 已于 2026-12-14 全部迁完并删除；所有窗口统一走 `cloud-ui`。
  渲染器已统一为 `cloud-ui-render`；旧 `TextBox` / `TextEdit` 布局标记已删除，自绘文本由 `cloud-ui-text` / `TextEditField` 承载。
  通用改动先回同步到 CloudUI；详见 `docs/contributing.md`“CloudUI 同步”。

@docs/contributing.md

交流用中文。
