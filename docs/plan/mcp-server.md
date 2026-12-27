# cloudime-mcp-server：stdio MCP Server（查询与管理）

2026-10-28 初版定：把云朵输入法的**静态词库查询**能力暴露给外部 AI 客户端，不进入 TSF DLL，
不接触当前输入会话和用户学习数据。2026-12-27 升级：在查询之外增加**配置与数据管理**能力，
并支持导入 / 导出设置页同款配置备份 zip。

> 2026-10-28：已实现 `apps/mcp` 并通过 stdio 集成测试；安装包构建脚本已加入 `cloudime-mcp-server.exe`。
> 2026-12-27：增加配置读写、词库 / 短语 / 翻译词典 / 形码码表 / 双键拼音方案与辅助码表管理、
> 配置备份导出与导入应用；配置备份逻辑抽到共享 crate `crates/cloudime-backup`。

## 目标与非目标

目标：

- 提供独立控制台程序 `cloudime-mcp-server.exe`，通过 stdio 提供 MCP `tools`；
- 查询随包主词库和 `WordBank\` 下用户导入的第三方词库；
- 管理本机输入法数据：配置、第三方词库 / 用户自造词、短语、本地翻译词典、形码方案与码表、
  双键拼音方案与辅助码表；
- 导出设置页同款配置备份，导入配置备份并应用（覆盖数据、刷新本进程词库、按需重启输入法服务）；
- 服务器日志全部写 stderr，stdout 只承载 MCP JSON-RPC。

非目标：

- 不提供按键、上屏、候选切换、脚本执行、网络请求；
- 不读取当前输入内容、输入日志或当前输入框；`cloudime_lookup_pinyin` 不加载 `UserWordBank.db` 与短语库
  （它们由管理工具单独维护）；
- 不做 Streamable HTTP；需要时另开设计。

## 数据与进程边界

```text
安装目录\WordBank\Dict.db                主词库（普通中文 + 英文，稀有组默认不读）
安装目录\WordBank\<第三方>.db/.tsv       通过 WordBank::load_except 加载
安装目录\WordBank\UserWordBank.db        查询明确跳过；管理工具可增删改并通知 Server
安装目录\InputSchemes\DoubleKeysPinyin\  双键拼音方案、AuxiliaryCodes\、use_input_scheme.cfg
安装目录\InputSchemes\ShapeCode\         形码方案、码表与 banks\ 导入词库
安装目录\Phrases\Phrase.db               用户短语库（user 表）
安装目录\LocalDictionary\                随包本地词典与 dictionaries.list
%APPDATA%\CloudIME\config.toml           用户配置
%LOCALAPPDATA%\CloudIME\LocalDictionary\ 用户本地词典（下载 / 导入 / 新建）
```

- 主词库：`DictDb::from_path_without_rare`；`--include-rare` 时才用 `from_path`；
- 第三方词库：`WordBank::load_except(Some(&main))`，坏文件只告警跳过；
- `--no-extras` 只读主词库；
- 目录定位命令行参数：`--root` 覆盖安装根（默认 `bundled_root()`）、`--user-dir` 覆盖用户数据目录
  （默认 `%APPDATA%\CloudIME`）、`--local-dictionary-dir` 覆盖用户词典目录（默认
  `%LOCALAPPDATA%\CloudIME\LocalDictionary`）、`--word-bank` 覆盖第三方词库目录、`--dict` 覆盖主词库；
- 与运行中的 `cloudime-server` 交互（改 / 删用户自造词、flush 学习数据、重启）走
  `cloudime_platform::protocol` 的命名管道，默认 `\\.\pipe\cloudime`，`--pipe-name` 可覆盖（测试 / 调试）；
  管道不存在时按「服务没在跑」处理，只改文件；
- 查询使用 `Engine::new` + `with_english` + `set_extra_dictionaries`，不注入 Learner、LM 或神经模型；
  词库导入 / 移除与导入配置备份后重载查询引擎；MCP 查询和 `cloudime-server` 完全分离，进程退出不影响输入法。

## MCP 契约

查询工具（原有三个不变）：

| 工具 | 参数 | 结果 |
|---|---|---|
| `cloudime_segment_pinyin` | `pinyin`, `use_jian_pin` | 切分列表、首选切分、`tail` |
| `cloudime_lookup_pinyin` | `pinyin`, `limit`, `use_jian_pin` | 切分列表、候选、候选权重 |
| `cloudime_dictionary_info` | 无 | 主词库与第三方词库的名称、条数、许可证、是否包含稀有组 |

管理工具（带 `action` 参数）：

| 工具 | 主要动作 |
|---|---|
| `cloudime_config_get` | 读整份配置、某一节（`section`）或某一项（`section` + `key`） |
| `cloudime_config_set` | `section`, `key`, `value`：校验节 / 键存在与类型、模临时文件解析通过后写回，保留注释 |
| `cloudime_word_bank` | `list` / `import` / `remove`；`list_user_words` / `save_user_word` / `remove_user_word` |
| `cloudime_phrase` | `list` / `save`（按 `old_code`+`old_text` 编辑）/ `remove` / `import` / `export` |
| `cloudime_translate_dictionary` | `list` / `select` / `import` / `create` / `remove`；`list_entries` / `save_entry` / `remove_entry`（`.db` 词条） |
| `cloudime_shape_code` | `list_schemes` / `select_scheme`；`list_banks` / `import_bank` / `remove_bank`；`list_entries` / `save_entry` / `remove_entry` |
| `cloudime_double_pinyin` | `list_schemes` / `get_scheme` / `save_scheme` / `delete_scheme` / `select_scheme`；`set_auxiliary_using` / `set_auxiliary_mode` / `set_mixture_input` / `set_candidate_auxiliary` / `set_key_map_reference` / `set_key_map_hotkey` / `apply`；`list_auxiliary` / `import_auxiliary` / `delete_auxiliary` / `select_auxiliary`；`list_auxiliary_entries` / `save_auxiliary_entry` / `remove_auxiliary_entry` |
| `cloudime_backup_export` | `destination`：导出设置页同款配置备份 zip |
| `cloudime_backup_import` | `source`, `restart?`：导入配置备份并刷新词库，默认重启输入法服务 |

候选结果包含 `text`、`display`、`kind`、`syllables`、`weight`。
输入长度上限 200 字符，候选上限 100，切分列表最多返回 16 个。

写入与生效语义：

- 配置：`Config::set_value` 原样保留注释与其它键；先按 `Config` 缺省结构校验键路径与类型，再写同目录临时文件
  用 `Config::load` 解析一遍，失败不改原文件；
- 词库：第三方词库 `.db` 直接校验复制，`.qj` / `.tsv` / `.txt` / Rime `.yaml` / `.scel` / `.bcd` 调随包
  `cloudime-dict-convert.exe` 转换；移除挪进 `WordBank\removed\`；内置词库不可移除；
- 用户自造词：已有词改权重 / 删除优先走 Server IPC（与设置页一致），连不上才改文件；新增 / 改拼音或语言时
  先 flush Server 学习数据、写文件、再请求重启，避免 Server 内存里的旧库盖回去；
- 短语：写 `Phrases\Phrase.db` 的 `user` 表，Server 按 mtime 热加载；导入按 `(code, text)` 去重合并；
- 翻译词典：`LocalDictionary\dictionaries.list` 分层清单（用户目录优先）；改词条只支持 `.db`，保留老结构
  没有 `reading` 列的兼容；换词典写 `[translate] dictionary`；
- 形码 / 双键：写方案文件前用 `double_keys::load` 校验，改完把 `[input] input_schemes` 原样再写一次触发
  Server 热加载；双键方案选择 / 保存 / 删除按需重启 Server（方案 `WordBank` 需重新装配）；
- 配置备份：导出与导入复用 `cloudime_backup::{export_to, import_from}`；导入前发一条 flush 学习数据，
  导入后刷新本进程查询引擎并请求 Server 重启；服务没在跑时返回 `restarted=false` 与原因，数据仍已写入。

错误处理：

- 空拼音、非法拼音、非法配置 / 文件内容：MCP tool error，不崩溃；
- 词库缺失：stderr 写路径原因并以非零状态退出；
- 第三方词库损坏：启动时告警跳过，其他词库照常工作；
- 查询 / 文件操作走 blocking 线程，MCP 运行时不被阻塞；单次查询超时返回 error；
- 配置备份仍校验 `manifest.json`、格式版本、zip 路径与大小上限，非法包不动本机文件。

## 技术路线

- crate：`apps/mcp`（二进制 `cloudime-mcp-server`）与 `crates/cloudime-backup`（配置备份共享实现）；
- `rmcp`（官方 Rust SDK）：`server` + `macros` + `transport-io`；
- `schemars` 生成工具参数 / 结果 schema；
- `tokio` 作为 MCP 运行时，`Engine` 放在 `Arc<Mutex<_>>` 中，查询与管理操作走 `spawn_blocking`；
- `tracing` 初始化到 stderr，禁止 `println!`。

## 文件

```text
apps/mcp/Cargo.toml
apps/mcp/src/main.rs             # 参数、目录定位、装载、stdio 服务
apps/mcp/src/workspace/          # 安装 / 用户目录、管道 IPC（改自造词、flush、重启）
apps/mcp/src/data/               # 主词库 / 第三方词库装载与 info
apps/mcp/src/tools/              # 查询 DTO 与管理请求 DTO
apps/mcp/src/admin/              # 配置 / 词库 / 短语 / 词典 / 形码 / 双键 / 备份实现与测试
apps/mcp/src/server.rs           # rmcp ServerHandler / tool router 与查询引擎重载
apps/mcp/tests/stdio.rs          # 真实 stdio 集成测试
crates/cloudime-backup/          # 配置备份 zip 导出 / 导入（设置页与 MCP 共用）
```

## 兼容与发布边界

- 不修改 `PROTOCOL_VERSION` 或 TSF DLL；MCP 只复用已有 `UserWord` / `Indicator` IPC 消息；
- `cargo-build.ps1` 增加 `cloudime-mcp-server` 构建与产物检查；
- installer 把 `cloudime-mcp-server.exe` 放到 `{app}`，不注册服务、不开机启动；
- 文档给出 Claude Desktop / Cursor 的 stdio 配置示例；
- 不修改用户配置文件以外的系统设置；MCP 的路径选项全部是命令行参数。

## TDD Route

- Mode: auto
- Decision: strict
- Authority: MCP tool 契约 + 配置备份共享 API + 新发布二进制行为
- Test posture: 先写工具结果 / 数据边界测试，再写 stdio 集成测试；实现后跑全 workspace
- Verification: `cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、
  `cargo test --workspace --locked`，以及 `cloudime-mcp-server --dict assets/sample/dict.tsv` 的 stdio 测试

## 任务

1. **crate 与依赖**：加入 workspace 成员、`rmcp`/`schemars`/`tokio`/`tracing` 依赖，建立二进制骨架。
2. **数据层**：实现主词库、第三方词库、稀有组开关、`--dict`/`--word-bank`/`--no-extras`，并测试
   `UserWordBank.db` 不会被加载。
3. **工具层**：实现拼音切分、候选查询、词库信息 DTO；测试 `kaifa`、第三方词库命中、非法输入。
4. **MCP 服务**：接入 rmcp stdio、初始化、`tools/list`、`tools/call`、stderr 日志和错误返回。
5. **发布与文档**：构建脚本、installer、用户文档、crate notes。
6. **验证**：stdio 集成测试、完整 workspace 测试、CI 等价的 clippy/fmt。
7. **读写升级（2026-12-27）**：抽 `cloudime-backup`；实现配置校验写入、词库 / 自造词 / 短语 / 翻译词典 /
   形码 / 双键方案管理；补齐 admin 单元测试与 stdio 读写集成测试；同步用户文档、tutorial 与 crate notes。

## 验收

- AI 客户端能启动 `cloudime-mcp-server` 并列出全部查询与管理工具；
- `lookup_pinyin("kaifa")` 返回“开发”；
- 第三方 `.tsv`/`.db` 中的词能查到，`UserWordBank.db` 中的词不被查询加载；
- 能读取 / 修改配置且保留注释，非法键 / 取值被拒绝且不写坏文件；
- 能增删改短语、用户自造词、翻译词典 `.db` 词条、形码码表条目、双键辅助码条目与双键方案；
- 能导出配置备份 zip 并导入恢复到相同目录约定，导入后查询引擎刷新、服务按需重启；
- stdout 没有日志污染；
- 缺词库时 stderr 有明确原因且退出非零；
- 不启动 Server 也能独立工作（服务没在跑时写操作只改文件并返回提示）。
