# TODO

当前版本：`0.2.2`（stable）。已完成阶段与版本摘要见 [roadmap.md](roadmap.md) 与根目录 `CHANGELOG.md`。
勾掉的条目已按主题归入 roadmap；下面只保留仍待处理的事项。

## 〇、上线前必须做

- [ ] ★ 代码签名（**只剩证书与真机验收，等外部条件**）：签名链路 2026-11-11 已就绪——
  `build.ps1 -Sign` 支持正式证书指纹（`-CertThumbprint` / `CLOUDIME_CERT_THUMBPRINT`）与 RFC 3161 时间戳、
  签完逐个校验 `Valid`、安装包 exe 也签；`release.yml` 配好 `CLOUDIME_CERT_PFX` / `CLOUDIME_CERT_PFX_PASSWORD`
  两个 secret 就自动走签名 + `-SystemDeploy`（向导出现“推荐 / 完整安装”），没配就打内测包（不签名、只推荐安装）。
  待外部条件：① **Certum 开源代码签名证书**到手，把 PFX 的 base64 与密码填进那两个 secret（顺带第一次真跑 workflow）；
  ② 首个签名版发出前把安装包提交 **Microsoft Defender / 主流杀软白名单**（新发布者 + 新文件名容易被误报）。
  另见“二、Windows”的游戏验收项与 `docs/notes/release.md`。
- [ ] 发版链路首次真跑 + 官网收尾（外部准备）：第一次真跑 release workflow 验证；官网侧确认下载页读的是
  `releases.json`（sha256 / 提交 / 构建时间等字段）、并配好 `CLOUDIME_WEB_TOKEN`（对官网仓库有 Contents: read and write），
  发版与文档改动才会自动触发官网构建。本仓库侧的 `publish-releases-json.sh` / `bump-website.sh` 已接在 `release.yml` 里。
- [ ] ★ 特殊应用逐个验证：私密输入（已有检测，验证密码框不组句）、VS Code / Electron、浏览器地址栏、沙盒应用
  （UWP 应用、任务栏搜索）、全屏游戏；每个记录 preedit 模式建议（`[apps]` 分节已支持按应用关英文候选，
  preedit 模式按应用定可以接在同一分节）。2026-09-07 已验 Zed 与终端正常；JetBrains 系待装待验。
- [x] 卸载与重置：安装包自带卸载（开始菜单“卸载云朵输入法”，见 `cloudime.iss`）；设置程序“调试”页已有“重置学习数据”按钮（Server 内存与磁盘一起清），配置文件有 `config_version` 逐版迁移。
- [ ] 词库质量：万象拼音 14 本词库与 `Dict.db` format 4 已随包，仍需抽查多音字读音与继续补齐低频领域词；
  网络用语按当前万象词库与 `assets/lexicon/mixed_words.tsv` 维护。
- [ ] 正式版前的发布可信性：产品数据已用不可变 tag + `data.lock` + `data-fetch.sh`（2026-09-16 已做）；
  剩余：安装包内容验证（Setup.exe 里词库、模型、许可齐不齐，`signtool verify`）；`cargo deny`（许可证 + 来源）；
  `.qj` 读取器越界 fuzz、`cloudime-format` 跑 Miri。

## 一、日常输入体验

- [ ] 整句转换收尾：语料再补（目前是维基 + LCCC 微博对话，新闻 / 小说体还缺；bigram 只留次数 ≥ 6 的前 300 万对）；
  个人 n-gram 已做（二元 + 三元），“按应用分别记”看使用效果再定。
- [ ] 全角 / 半角切换的整字部分（标点全 / 半角与数字后标点已做）；`。` 与 `．` 的 `-` `=` 非组句行为按
  `candidate-ui.md` 的标点一节执行。
- [ ] 敲错边收尾：敲错四类代价与整段纠错代价已在冻结日志上扫过并定值（`docs/notes/constant-sweep.md`）；
  个人折扣上限（3）等 `user-typos.tsv` 带进回放（`--user-dict`）后再看；退格重打 `retype` 事件攒够后按
  `docs/plan/model-eval.md` 的尺子算召回与误纠率，再决定喂不喂个人敲错表；整段一处编辑那路仍是逐变体跑整句，
  长句慢（`nihoama` 1 ms、更长的几毫秒）。
- [x] 按输入串记的选择归一化：同时按候选完整全拼（空格分隔音节）记一份，查询取输入串键与完整拼音键的最大值；退格撤销一并退回。
- [ ] 本地整句模型：日语 emoji 要等有日语输入模式（重排改切分时行内拼音已随轮询帧即时同步，不用等下一键）。

## 二、产品特色

- [ ] 可选复习（Phase 4）：输入统计与词汇记录已做（2026-09-06）；复习容易变成打扰，先不急。
- [ ] 个人微调（LoRA 挂在冻结基模上，基模更新后拿本地日志重训）：先在 train 仓库验证收益，再验 candle CPU 训练能不能跑通，
  都过了才进壳（闲时门禁、加载时合并权重、开关与一键清除）；每个模型假设先按 `docs/plan/model-eval.md` 写尺子与基线。
- [ ] 闲时训练：门禁包括接电源、温度、空闲时长；训练数据来自本地输入历史；模型与数据都可一键清除。
- [ ] 本地模型评测门槛：留出用户文本上比 n-gram 的困惑度与 top-1 命中率，赢了才默认启用；每次按键推理延迟有上限；
  模型文件的版本与迁移。
- [ ] 青简官方词库在线下载（**待定，暂不实现**）：2026-12-31 已调研青简 `qingjian-download` 的方案，之后再决定要不要做。
  若实现：拉 `qingjian-dicts` 的 `main/index.json`（Gitee / GitHub raw 并发，缓存兜底），筛 `kind = "extra" && official`
  （当前 10 本领域词库：动物 / 汽车 / 财经 / 饮食 / 历史人物 / IT 与计算机 / 法律 / 医学 / 地名 / 诗词名句，许可
  `MIT AND CC-BY-SA-4.0`），按 Release 的 `manifest.json` 分块下载 `.qjz` 并逐块 + 整包核对 SHA-256，
  解压校验后原子安装（临时目录 / `.qj.part` 改名、目录穿越与解压上限防护、可取消排队）；设置页词库页增“获取更多词库”入口。
  云朵现状：只有 `cloudime-glossary-store` 下载释义表；`WordBank` 只扫 `.db` / `.tsv`，导入 `.qj` 走
  `cloudime-dict-convert import` 转 `.db`。`cloudime-format` 已兼容 `QINGJIAN` 魔数，`Dictionary` 能直接读 `.qj`；
  落地前需决定下载的 `.qj` 是直接纳入 `WordBank` 扫描，还是转成 `.db` 放进 `WordBank/`。方案记录见上轮调研（未落文档）。

## 三、Windows

- [~] Windows TSF（Phase 5）：真机自用中，候选窗已覆盖商店 / 任务栏搜索（`uiAccess` + 自签）；Server、IDS、SSI、
  设置程序与脚本窗口已统一使用 Cloud UI。
  - [ ] 发版：换 **Certum 开源代码签名证书**重签（开发全程自签 + 本机受信任根，见 `installer/sign-local.ps1`）。
    **签名链路 2026-11-11 已就绪**：`build.ps1 -Sign` 支持正式证书指纹与时间戳、签完校验、安装包 exe 一起签；
    `release.yml` 配好 `CLOUDIME_CERT_PFX` / `CLOUDIME_CERT_PFX_PASSWORD` 两个 secret 就自动走签名 + 完整安装。
  - [ ] **游戏兼容验收（P2-B，等证书，暂不做）**：P0 全屏压制、P1 UI-less（声明 UI-less 的宿主自绘 /
    `host_drawn_candidates` 名单 / 抑制态强制行内）、P2-A 推荐·完整安装都已实现并本机验过
    （`docs/plan/game-compat-tsf-uielement.md`）。还差真机：
    ① **CS2**：签名版 + 完整安装（DLL 在 `System32\IME\CloudIME`、`InprocServer32` 指系统副本）下 Trusted Mode
    不拒绝、游戏内聊天能出候选；② **Valorant**：Vanguard 内核反作弊可能直接禁第三方 IME，先验能不能加载，
    结论写进 CHANGELOG；③ 真实 UE 游戏（黑神话 / 逸剑风云决）没有文本输入，测不了，不做。
- [ ] 弹出菜单迁到 Cloud UI JSON + rs 前后端分离（暂缓，等后续有需要再设计；当前保持现状）：
  悬浮工具栏「工具」弹出菜单目前由 Server 手写 `Document` + `SelfDrawingPanel` 渲染，托盘“中 / 英”右键菜单由 TSF DLL 用 GDI 自绘。
  若后续统一：先在 CloudUI 主仓库补可复用的弹出菜单控件（`items` 动态绑定、竖排候选样式、150ms ease-out 悬停高亮滑动、
  键盘选择、`LayoutEvent`）并同步本仓库，再把 Server 工具菜单改为 JSON + Rust 后端；托盘菜单不能把 `cloud-ui` 链进
  每个进程的 TSF DLL，要么保留 DLL 内 GDI 例外，要么改为 TSF 发协议请求由 Server 用同一 JSON 菜单弹出（需提升
  `PROTOCOL_VERSION`、重装 DLL，Server 不在线时菜单不可用，并验证任务栏 z-band / uiAccess）。
- [ ] 配置同步（跨设备 / 云同步，属于 Phase 5 延伸项）。
