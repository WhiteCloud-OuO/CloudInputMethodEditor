# 开发约定

改代码前先看这一页：架构上不能越的线、代码怎么组织、版本号与提交信息怎么写、改了行为要同步哪些文档。
设计的来龙去脉在 [design/architecture.md](design/architecture.md)，各 crate 的实现要点在 [notes/crate-notes.md](notes/crate-notes.md)。

## 架构约束（不要违反）

长版与理由见 [design/architecture.md](design/architecture.md)。

- **Core 与平台层严格解耦。** `cloudime-core` 及其兄弟 crate 必须平台无关：词库、拼音解析、候选生成、排序、学习、翻译、文本变换全部属于 Core。
  平台层（本仓库只有 TSF：DLL + Server 进程）只做两件事：把系统输入事件翻译成 Core 的输入，把 Core 返回的帧画到候选窗口。
  **平台层里不允许出现排序逻辑、词库访问、翻译调用或文本变换。** 判断标准：把 TSF 换成别的平台的接入方式，不应该需要改 Core 的任何一行。
- **一个候选词只显示一种辅助语言。** 用户配置 Primary Language + 单个 Learning Language。不要设计成 `translations: Vec<Translation>` 或
  `HashMap<Lang, String>` 这类多语言并列的数据结构，那会在 API 层面把“一次只学一种语言”这条产品原则给破坏掉。翻译是候选词的 annotation（可选、单条）。
- **输入优先于学习。** 任何为学习功能增加的延迟、弹窗、UI 干扰都是设计错误。翻译查询不能阻塞候选生成，Core 必须能在翻译尚未就绪时先返回候选。
- **界面统一走 Cloud UI 自绘。** 候选窗、拼音行、状态条、设置程序、脚本窗口、IDS 与 SSI 都由 `cloud-ui` / `cloud-ui-render` 出位图或自绘窗口；系统菜单、安装器与系统文件对话框用原生实现（悬浮工具栏“工具”按钮的弹出菜单等指定自绘的弹出菜单走自绘面板）。界面库改动先回 CloudUI 主仓库验证。见 [design/rendering.md](design/rendering.md)。

## 代码组织

- **一个类型一个文件。** 一个 struct / enum / trait 及其 impl 单独一个文件；模块文件只做 `mod` 声明、re-export 与自由函数，不把一个 crate 平铺在 `lib.rs` 里。
- **子模块用目录。** 有子模块的模块用 `foo/mod.rs`，**不用** `foo.rs` + `foo/` 并列。
- **同词干的兄弟文件收进目录，绝不用文件名前缀分组。** `key_event.rs` + `key_outcome.rs` → `key/mod.rs` + `key/{event,outcome}.rs`，哪怕没有 `key.rs` 这个共同父文件；
  `query/` + `querying.rs` 这种也不行。判断：两个及以上文件名共享一段前缀且同属一个概念，就收进以那段前缀命名的目录。
- **一个职责连带它专用的类型收进一个目录。** `engine/commit/mod.rs` 放上屏部分，`chain.rs` / `last.rs` 放只有它用的类型。
- **大类型的 `impl` 按职责拆成子模块。** 每个文件一个 `impl Foo { … }`（`host/settings.rs` 这样），结构体与构造留在 `mod.rs`，跨文件用到的私有方法标 `pub(super)`。
- **文件长度。** 单文件不超过 800 行，目标 500 行以内；测试超过 200 行搬到 `tests.rs`（多时 `tests/` 按主题分文件）。
- **导入写精确路径。** 不用 `use super::*` / `use foo::*`（`#[cfg(test)] mod tests` 里的 `use super::*` 除外）。
  子文件从父模块拿的类型写 `use super::{Engine, Candidate};`，父模块没定义的直接 `use crate::…` 或 `use <crate>::…`，不绕 `super::` 转手。
  存量的 glob 改到那个文件时顺手换掉，不专门清扫。

## 命名与注释

- 代码标识符一律英文，注释与文档用中文；`thiserror` 的 `#[error]` 文案用英文，日志与 UI 文案用中文。
- 新文件都要有 `//!` 文件头；结构体 / 枚举字段之间空一行，字段名说不清的加 `///`（`r` / `g` / `b`、`width` 这类不用，`a`“255 为不透明”这类要）。
- 注释只写维护时用得上的：文件头一两句说它是什么、怎么用；代码里只解释读代码看不出来的约束与原因（平台怪癖、协议约定、踩过的坑），一两句说完。
  不写复述代码的教学性注释，不写改动经过、调试过程这类日志型注释；较长的设计理由写进 `docs/`，注释里留一句指过去。
- 不写装饰性分隔注释（`// ====`），提交钩子会拦。

## 依赖与配置

- 依赖用 `cargo add` 加，共用包提到根 `[workspace.dependencies]`；错误用 `thiserror` 不用 `anyhow`；日志用 `tracing` 门面。
- 快捷键默认不写死键码、能配置的进对应分节；翻页键（主键盘 `-` / `=`）与表达式前缀（`v`）是产品定死的，直接写常量、不进配置。

## 版本号

- `crates/*` 用 `version.workspace = true`；**`apps/*` 各壳是独立发布的产品，写死自己的 `version`**（Windows 读 `server/Cargo.toml`）。
- 三个壳的版本号只有一处来源：仓库根 `version.txt`；`cargo-build.ps1` 把它写进三个 `Cargo.toml` 的 `[package] version`（值没变就不动文件）。
  改版本号改 `version.txt` 再跑一次脚本，两者一起提交。
- 发版之间带 `-dev`（`version.txt` 写 `x.y.z-dev`，三个壳也写同一个值），打包脚本再接 git 短哈希成 `x.y.z-dev-1a2b3c4`（脏加 `+`，`version.txt` 里只写 `-dev`）。
- 发版提交去掉 `-dev` 打标签 `v<版本>`；单版补丁用 `windows-v<版本>`，标签后再改成下一个 `-dev`；带 `-dev` 的标签 CI 拒绝；Inno 只认数字点号。

## 提交信息

- [Conventional Commits](https://www.conventionalcommits.org/zh-hans/)：第一行 `<类型>(<范围>): <说明>`，类型与范围英文小写，说明用中文，例如
  `fix(core): 修自绘输入框吞数字`、`feat(windows): 三进程日志统一到 %LOCALAPPDATA%\CloudIME\logs`、`docs(changelog): 补 0.0.1 条目`。
  - 类型：`feat` 新功能 / `fix` 修 bug / `docs` 只改文档 / `refactor` 不改行为的整理 / `perf` 性能 / `test` 只改测试 /
    `build` 打包与构建脚本 / `ci` 工作流 / `chore` 版本号、依赖、仓库杂务 / `style` 只改格式 / `revert` 还原。
  - 范围：crate 或壳的名字——`core` `platform` `render` `dictionary` `translate` `learning` `predict` `lm` `neural` `format` `cli`
    `windows`（Server / DLL / 设置程序细分时用 `server` `tsf` `settings`）`installer` `tools` `docs` `ci` `deps` `release`；
    跨好几处的可以省略。不兼容的改动在范围后加 `!`。
  - 正文写“为什么”与取舍，一行一条；不加 AI 署名。`.githooks/commit-msg` 会拦第一行不合格式的提交。
  - 2026-09-16 之前的历史是“`macOS：……` / `Core：……`”的中文冒号格式，不重写。

## 文档同步

- 实现与规划分歧时以代码为准并改文档。技术方向写 `docs/design/`，计划写 `docs/plan/`，工程记录写 `docs/notes/`；不往 README 里加技术内容。
- **用户能感知的行为改了（按键、菜单、设置、配置文件、数据文件），同一个提交里改 `docs/user/` 对应的页**，按键改动同时改 `keys.md`。
- **用户能感知的行为改了，同一个提交里也要改 `assets/documents/tutorial.md`（随安装包装进 `{app}\assets\documents\tutorial.md` 的使用手册）**：它是给装机用户看的完整用法（按键、鼠标、候选窗），发版前维护者再核对一遍（`docs/notes/release.md`）。
- 改了某个 crate 的实现要点（数据文件、常数、生成命令），同步 `docs/notes/crate-notes.md`。
- **改了脚本对外的东西**（`cloudime` 表上的方法、事件载荷、动作表、清单字段、闸门、`Scripts\` 的约定），
  同一个提交里同步根目录的 `lua.md`（脚本作者的技术文档）与 `Scripts\template.lua`。

## CloudUI 同步

- **Cloud UI 的主仓库是 `D:\Programming\RUST\CloudUI`**：`crates/cloud-ui`、`cloud-ui-core`、`cloud-ui-types`、`cloud-ui-render`、`cloud-ui-text`、`apps/cloud-ui-demo` 与 Cloud UI 设计文档都在那边开发、构建和提交。
- **输入法 UI 的改动先去 CloudUI 做原型验证**，确认可行后再同步回本仓库的输入法集成；不要在本仓库直接开新控件 / 改主题 / 改渲染行为。`cloud-ui-demo.exe` 只在 CloudUI 构建，本仓库不再保留该示例。
- 本仓库的 `crates/cloud-ui`、`crates/cloud-ui-core`、`crates/cloud-ui-types`、`crates/cloud-ui-render`、`crates/cloud-ui-text` 是从 CloudUI 同步的上游副本。
- 旧 IME 专用栈 `crates/cloudime-ui` 已于 2026-12-14 全部迁完并删除：Server、IDS、SSI、设置程序与脚本窗口都直接用 `cloud-ui`。
- 渲染器已统一为 `cloud-ui-render`；旧的 `Element::TextEdit` / `TextBox` 布局标记已删除，自绘文本编辑走 `cloud-ui-text` 与 `cloud-ui::TextEditField`。
- **改了上游 UI 库 crate 的公共接口、行为或修复，回同步到 CloudUI 的对应 crate / 文档**；本仓库独有的 IME 集成差异不回同步。
- 两边分别跑 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --locked`。
- 不要整目录复制：两边顶部的模块说明、特性开关与依赖名可能不同（例如本仓库的 IME 集成适配）；只改等价部分，并保持 CloudUI 仓库自己的写法。
- CloudUI 是独立 Git 仓库，提交信息同样按 Conventional Commits 写，不要混进本仓库的提交。

## 提交前检查

- 钩子：`.githooks/pre-commit`（禁装饰性分隔注释 + fmt + clippy）、`.githooks/commit-msg`（提交信息格式）、`.githooks/pre-push`（全 workspace 测试）；`git config core.hooksPath .githooks` 启用一次。
  Windows 上跑测试二进制要设 `CLOUDIME_UIACCESS=0`（Server 的 build.rs 嵌 uiAccess manifest，没签名的测试二进制起不来，os error 740），
  pre-push 与 [ci.yml](../.github/workflows/ci.yml) 都已带上。
- 排序 / 整句 / 纠错的改动先跑 `apps/cli` 再合。

## CI 与发版

- CI 只有一个 Windows job（fmt / clippy / 全 workspace 测试，另加 TSF DLL 的 32 位 `cargo check`），`--locked`；Dependabot 升 actions；每周 `cargo audit`。
- 发版：推 `v<版本>` 或 `windows-v<版本>` 标签触发 `release.yml`，门禁是版本号 = 标签且不带 -dev、标签在 main 上、产品数据按 SHA256SUMS 校验。
- CHANGELOG 手写、发版时由维护者统一改（PR 不动它）。流程与 Secrets 见 [notes/release.md](notes/release.md)。

## 外部 PR

- 从 main 开分支，一个 PR 只做一件事（Core 改动单独一个）。
- 维护者对着 main 审，squash 合并保留作者署名。PR 模板里的合并前清单就是审核标准。
- **修 bug、改壳里行为（按键、上屏、候选窗位置）的 PR 必须真机验过**：先在自己机器上复现问题，改完在同一个应用里确认修好，
  PR 的“怎么验证的”写明系统版本、应用与操作步骤。编译与 CI 通过不算验证。没验过的修复发出去，报 issue 的人升级后还得再报一次。
  复现不了的（没有那个应用或系统）不提修复：把分析写在 issue 里，或者提只加日志、不改行为的 PR。
  不改行为的改动（日志、注释、文档）与有测试 / 回放兜底的 Core 逻辑不受此限。
- 主题与自绘渲染器（`crates/cloud-ui-render`、各壳的贴图路径、主题文件）还在测试，这部分暂不接受 PR；稳定一版后再开。
