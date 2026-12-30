# docs

README.md 只介绍项目，所有技术内容放在这里，分四类：前三类是给开发者看的内部文档，`user/` 是给用户看的、官网渲染的文档。

| 目录 | 放什么 |
|---|---|
| [design/](design/) | 设计：现在是什么样、为什么这么定 |
| [plan/](plan/) | 计划：接下来做什么、按什么顺序 |
| [notes/](notes/) | 工程记录：性能优化史、事故复盘、踩坑，按时间顺序写，以后复习与面试用 |
| [user/](user/) | 用户文档：官网“文档”页的内容源，按目录结构渲染；维护约定见 [user/README.md](user/README.md) |

| 文件 | 内容 |
|---|---|
| [contributing.md](contributing.md) | 开发约定：架构约束短版、代码组织、版本号、提交信息、文档同步、CloudUI 仓库同步、提交前检查、发版与外部 PR 流程（BasicRules.md 直接载入它） |
| [design/architecture.md](design/architecture.md) | Core 与平台层的划分、crate 结构、必须遵守的架构约束、`.qj` 数据容器 |
| [design/candidate-ui.md](design/candidate-ui.md) | 候选窗口与按键约定的设计 |
| [design/landscape.md](design/landscape.md) | 同类项目（水杉、Rime）、可用数据源及其许可 |
| [design/rendering.md](design/rendering.md) | UI 与自绘渲染器（2026-09-13，后续更新：候选窗 / 状态条 / 脚本窗口 / 设置程序均已统一走 Cloud UI 渲染）：调研结论、主题的两条路、tiny-skia + cosmic-text 的 spike 结果与 Windows 接入 |
| [design/theme.md](design/theme.md) | 主题（2026-10-09）：三个窗口的 21 个颜色收进一份 JSON，两个目录的优先级、从改色到热加载这条链、设置页“主题”页，以及还没做的（字体 / 布局 / 注解色） |
| [design/script.md](design/script.md) | 用户脚本（2026-10-07，2026-12 更新）：脚本目录（一个脚本一个文件夹）、清单（manifest）与硬规则、主脚本线程与自动触发脚本池、固定事件点运行、调用链路、能给脚本看到什么 / 改什么，以及云输入候选（`cloud_input` / `extra` / `commit_with_selected`）、出错、单实例、稳定性闸门与风险怎么兜；在线获取用的 `index.json` 格式与安装规则 |
| [design/ui-layout.md](design/ui-layout.md) | 前台 UI 布局文件（2026-10-18 设计，已退役，历史记录）：JSON 控件格式、与 `set_content` 元素表的字段对应、动态控件 / 区域的 `events` 响应、`create{ layout = … }` 与 `load_layout` 接口；现仅支持 Cloud UI AppLayout |
| [design/cloud-ui-app.md](design/cloud-ui-app.md) | cloud-ui 独立应用宿主（2026-10-28 设计，历史记录；现行 Cloud UI 以 CloudUI 主仓库文档为准）：普通窗口 + 消息循环 + Document 渲染，独立 exe 的分层、缺口与阶段 |
| [design/text-box.md](design/text-box.md) | 多行编辑框 `text_box`（2026-10-18 设计，历史记录）：背景 / 文本区 / 内部滚动条、自动换行、行距；当前文本编辑已改为自绘，细节以 crate-notes“文本编辑宿主”为准 |
| [design/edit-todo.md](design/edit-todo.md) | 自绘文本编辑器（已完成 2026-12-08，历史记录）：去 Windowless RichEdit / `EDIT` 的可行性结论、目标架构、TSF composition 风险与分阶段任务 |
| [design/online-translate.md](design/online-translate.md) | 在线翻译（2026-10-07）：输入法里**没有**这个功能 —— 它只给 `http_get` / `http_post` 与候选窗底部那一行（`online` 动作），翻什么、按哪个键、怎么签名全由脚本自己实现；安装包只装 `Scripts\template.lua`，示例在脚本仓库或通过“设置 → 脚本 → 在线脚本”获取 |
| [design/input-modes.md](design/input-modes.md) | v / u / i 模式与以词定字模式（2026-10-19，2026-12-21 补 u@ 拆字 / u# 码点、以词定字模式）：进入方式（全拼裸键 / 非全拼 `Ctrl+Alt`）、u 模式六类符号、符号输入窗口与按键、拆字与 Unicode 码点输入、以词定字模式拆字 / 标点 / 智能符号、日文假名 Tab、中英混输规则，以及脚本注册 V 模式候选的入口 |
| [design/v-mode-scripts.md](design/v-mode-scripts.md) | V 模式脚本扩展（2026-11-27）：`cloudime.v_mode.register` 的字段与校验、注册表从脚本层到 Core 的数据流、内置 / 脚本候选的冲突与排序、只对拼音 V 模式生效的边界 |
| [design/english-correction.md](design/english-correction.md) | 英文拼写纠错（2026-11-27）：只在中英混合输入下生效、`english-typos.tsv` 的生成与分发、三档配置、精确词 → 补全 → 纠错的排序与折扣、技术词底值与评测 |
| [design/input-schemes.md](design/input-schemes.md) | 输入方案（2026-10-10，2026-12-16 更新双键简拼与英文智能空格）：三种方案单选、**永不混输**；双键拼音的方案文件格式（INI/TOML 双格式与“同名认 toml”、目录与 `use_input_scheme.cfg`、Info / Auxiliary / Shengmu / Exchange / Remapping 五节、零声母写死在 `[Shengmu]` 里、按键变换流水线、校验与报错）、双键拼音简拼与整句多读法、英文单词智能空格、内置样例（首道 / 小鹤 / 自然码） |
| [design/windows.md](design/windows.md) | Server 侧自绘窗口的模型（2026-10-14）：两类窗口（独立窗口 / 辅助窗口）、所有者唯一且不转移、桥接（bridging）、焦点（focus，2026-10-17：一组里任何时刻恰好一个 / 默认不具备焦点 / 允许获取焦点 / 指定资产获取焦点 / 同一所有者的两件资产经桥接转移 / 聚焦与失焦 / 归还给所有者 / 克隆窃取来的不抢焦点）、画法：渲染（rendering）与取舍、资产克隆与资产窃取（暂不用，先定规则）、两个模板与实现落点 |
| [design/game-compat-tsf-uielement.md](design/game-compat-tsf-uielement.md) | 游戏兼容（2026-11-10 设计，P1 已实现、P2 安装器与签名接入）：P1 TSF UI-less（`ITfTextInputProcessorEx` / `ITfUIElement` / `ITfCandidateListUIElement` 与 Behavior、复用 DLL 的 Frame 缓存、状态/动作两条新协议、`host_drawn_candidates` per-app opt-in、本地测试宿主）；P2 系统目录部署 + 签名（**仅签名版**提供“推荐安装 / 完整安装”选择，完整安装才写 `System32\IME\CloudIME` / `SysWOW64\` 并注册，Program Files 兜底、`InstallDir`、安装/升级/卸载、杀软误报门槛、CS2 Trusted Mode）；Dota 2 兼容名不做 |
| [design/shape-code.md](design/shape-code.md) | 形码输入（五笔 86 与声笔输入分组）：方案目录、码表格式、输入与查询、V 模式取名 / 车牌 |
| [design/shengbi.md](design/shengbi.md) | 声笔输入（飞单 / 飞天）：目录、方案字段、码表转换、顶功与候选能力 |
| [design/in-process-candidate-window.md](design/in-process-candidate-window.md) | 进程内候选窗（2026-12-12）：在开始菜单 / 搜索 / Shell 浮层这类高 z-band 宿主与名单内全屏游戏里，由 TSF DLL 在宿主进程用 GDI 自绘分层窗，owner 跟宿主 HWND；协议 27 的 `CandidateStyle`、`in_process_candidates` / `in_process_programs`、与 UI-less P1 的优先级、失败回退 |
| [plan/roadmap.md](plan/roadmap.md) | 分阶段路线图、各阶段的依赖关系与已完成项 |
| [plan/todo.md](plan/todo.md) | 待办清单，按“从自用到能给别人用”排 |
| [plan/mcp-server.md](plan/mcp-server.md) | stdio MCP Server（2026-10-28 查询；2026-12-27 增加配置 / 词库 / 短语 / 词典 / 输入方案管理与配置备份）：工具契约、数据边界、发布与验证 |
| [plan/0.1.4-beta.1-acceptance.md](plan/0.1.4-beta.1-acceptance.md) | 0.1.4-beta.1 集成与验收（2026-11-27）：冻结范围、数据与构建前置、自动化 / 人工测试矩阵、评测与性能门禁、文档同步清单、本机打包与回滚 |
| [plan/0.1.4-beta.1-implementation.md](plan/0.1.4-beta.1-implementation.md) | 0.1.4-beta.1 实现计划（2026-11-27）：声笔静态表、V 脚本注册、英文纠错三档的任务拆分、文件清单、测试命令与提交顺序 |
| [plan/0.1.4-beta.2-feasibility.md](plan/0.1.4-beta.2-feasibility.md) | 0.1.4-beta.2 可行性评估（2026-11-27）：飞单顶功 / 大写模式、飞天 extended 数据规模、辅助能力与建议拆分 |
| [plan/0.1.4-beta.2.1.md](plan/0.1.4-beta.2.1.md) | 0.1.4-beta.2.1 飞单顶功与大写词（2026-11-27）：二/三/四码即时顶、`[Top] Immediate`、4 码 extended 前缀表与大写第二/第三码 |
| [plan/0.1.4-beta.2.2.md](plan/0.1.4-beta.2.2.md) | 0.1.4-beta.2.2 飞天静态表与 42 顶（2026-11-28）：`sbft` 基础表、106 万条 4 码 extended、42 延迟顶、`sssS` / `ssSs` 大写过滤；2.2b-a `a` 拼音反查与部首标注；2.2b-b 笔画反查；2.2b-c 形码用户词；2.2b-d 全量提示（缩减码 / 声声词 / 声笔字 / 数选）；2.2b-e 组合变换；2.2b-f V 模式 `v#` / `v@`；2.2b-g 过滤强度 / 动态笔画筛选 |
| [plan/mcp-client.md](plan/mcp-client.md) | MCP Client（2026-10-28）：独立 sidecar + 命名管道 + Lua 异步调用，配置、生命周期与验收 |
| [plan/game-compat-tsf-uielement.md](plan/game-compat-tsf-uielement.md) | 游戏兼容 P1/P2 实施计划（2026-11-10）：协议 v24、DLL 帧缓存、UIElement COM、服务端抑制与动作、本地测试宿主；安装方式选择、系统目录/兜底副本、开发脚本、签名门槛与 CS2 验收 |
| [plan/settings-cloud-ui-migration.md](plan/settings-cloud-ui-migration.md) | 设置程序迁到 cloud-ui（2026-11-29）：宿主与系统对话框决策、8 个分节页的逐页控件缺口、先补的 cloud-ui 能力（尺寸 / 段落 / 表格 / 下拉 / 数字框 / 图片 / 焦点 / 后台投递）、分阶段迁移与验证矩阵 |
| [notes/crate-notes.md](notes/crate-notes.md) | 各 crate / app / tool 的实现要点：入口类型、数据文件、常数、生成命令（含共享配置备份 `cloudime-backup`） |
| [notes/performance.md](notes/performance.md) | 历次性能优化：起因、定位方法、改法、数字前后对比与经验 |
| [notes/release.md](notes/release.md) | 发版流程：CHANGELOG、标签触发的 CI 打包、产品数据包、签名的 Secrets、官网用的 `releases.json` |
| [notes/phrase-layer.md](notes/phrase-layer.md) | 短语层（2026-09-12）：常用词表收不到的 我的 / 不知道 怎么从语料挖、怎么进语言模型而不伤整句、两把尺子的前后数字 |
| [notes/domain-words.md](notes/domain-words.md) | 领域词（2026-09-12）：从输入日志人工挑 48 条进基础词库的挑法、低频词当 token 统计为什么伤整句、两把尺子的前后数字 |
| [notes/constant-sweep.md](notes/constant-sweep.md) | 排序常数扫描（2026-09-12）：插值与敲错代价在冻结日志上扫网格，全在平台区不改；没命中的构成与复现步骤 |
| [notes/windows-win10.md](notes/windows-win10.md) | Windows 10 与设置程序（2026-09-13）：Reactor 早期绑定 Windows 11 才有的 AppModel API 导致加载期失败，改自包含部署 + 延迟加载 |

约定：文档写中文，代码标识符一律英文。实现与文档产生分歧时以代码为准，并同步更新文档。
