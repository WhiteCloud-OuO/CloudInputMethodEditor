---
title: MCP：查词库、管理输入法与调用外部工具
order: 4
description: 用 MCP Server 让外部 AI 客户端查询云朵输入法的词库、管理配置 / 词库 / 短语 / 词典 / 输入方案与配置备份，也支持脚本通过 MCP Client 调用外部工具。
---

## 用途

安装目录里的 `cloudime-mcp-server.exe` 是一个 Model Context Protocol Server。
AI 客户端可以通过它查询：

- 拼音切分和首选切分；
- 按拼音排序的候选词；
- 当前加载的主词库和导入词库的名称、条数与许可证。

它也可以在本机管理输入法数据：

- 读取与修改 `config.toml`（保留注释，写入前校验节、键与取值）；
- 导入 / 移除第三方词库，查看 / 新增修改 / 删除用户自造词；
- 查看 / 新增修改 / 删除用户短语，导入与导出短语库；
- 查看 / 选择 / 导入 / 新建 / 删除本地翻译词典，增删改 `.db` 词典里的词条（`.qj` 词典只读）；
- 查看 / 切换形码方案，导入 / 移除当前方案的形码词库，增删改码表条目；
- 查看 / 编辑 / 删除 / 切换双键拼音方案与辅助码表，增删改辅助码条目，调整辅助码匹配方式等方案设置；
- 导出与设置页相同格式的配置备份 zip，以及导入并应用配置备份。

它不会读取当前输入内容、学习记录或输入日志，也不发起网络请求。写操作修改的是本机文件；
正在运行的输入法服务会按自己的热加载规则读取配置与数据，需要时 MCP 会请求它重启（例如导入配置备份）。
如果输入法服务没有运行，文件修改仍会保存，并由下次启动的输入法读取。

## 配置

在支持 MCP 的 AI 客户端里添加一个 stdio Server，命令填写安装目录中的程序：

```json
{
  "mcpServers": {
    "cloudime": {
      "command": "C:\\Program Files\\CloudIME\\cloudime-mcp-server.exe"
    }
  }
}
```

不同客户端的配置文件位置不同，具体入口以客户端说明为准。
程序启动后会在对话中提供这些工具：

| 工具 | 作用 |
|---|---|
| `cloudime_segment_pinyin` | 切分拼音 |
| `cloudime_lookup_pinyin` | 查询候选 |
| `cloudime_dictionary_info` | 查看已加载词库 |
| `cloudime_config_get` / `cloudime_config_set` | 读取 / 修改配置项 |
| `cloudime_word_bank` | 第三方词库导入移除、用户自造词增删改查 |
| `cloudime_phrase` | 用户短语增删改查、导入与导出 |
| `cloudime_translate_dictionary` | 本地翻译词典管理与 `.db` 词条增删改 |
| `cloudime_shape_code` | 形码方案、导入词库与码表条目管理 |
| `cloudime_double_pinyin` | 双键拼音方案、辅助码表与辅助码条目管理 |
| `cloudime_backup_export` / `cloudime_backup_import` | 导出 / 导入并应用配置备份 zip |

带操作参数的工具通过 `action` 选择动作（例如 `cloudime_phrase` 的 `action` 可取 `list` / `save` /
`remove` / `import` / `export`）；各动作的具体字段由 AI 客户端从工具说明与参数定义里读取。
配置备份 zip 与设置页「导出配置 / 导入配置」使用同一份格式，包含用户自造词、短语、脚本及数据、
第三方词库、设置、主题与本地词典；导入会覆盖本机对应数据，请先确认已备份。

## 词库范围

默认查询加载：

- 随包 `WordBank\Dict.db` 的普通中文和英文；
- `WordBank\` 下用户导入的第三方词库；
- 不加载生僻字 / 生僻词组，除非启动时加 `--include-rare`；
- 不把 `UserWordBank.db` 与短语库混进拼音查询候选（它们由对应的管理工具单独维护）。

调试或使用指定目录时，可以给程序加参数：

```text
--dict <词库路径>              覆盖主词库
--word-bank <目录>             指定第三方词库目录
--root <目录>                  覆盖安装目录（WordBank / InputSchemes / Phrases 等所在根）
--user-dir <目录>              覆盖用户数据目录（缺省 %APPDATA%\CloudIME）
--local-dictionary-dir <目录>  覆盖用户本地词典目录（缺省 %LOCALAPPDATA%\CloudIME\LocalDictionary）
--pipe-name <管道名>           与输入法服务交互的管道（高级调试用）
--include-rare                 加载主词库的生僻组
--no-extras                    只查主词库
```

MCP Server 只使用本机词库与文件，不发起网络请求。

## 让脚本调用外部 MCP Server（反向）

安装目录里的 `cloudime-mcp-client.exe` 是 MCP Client sidecar。它**不随输入法启动**：
脚本必须先调 `cloudime.mcp.start`，或者由用户手动运行
`cloudime-mcp-client.exe --config %APPDATA%\CloudIME\mcp.toml`（默认管道名可省略）。
Lua 脚本可以用 `cloudime.mcp.*` 调用外部 MCP Server 提供的工具。

先在 `%APPDATA%\CloudIME\mcp.toml` 里配置（没有这个文件时客户端不启用）：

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
cloudime.mcp.servers()
cloudime.mcp.start("search", 5000, function(result) … end)
cloudime.mcp.tools("search", 5000, function(result) … end)
cloudime.mcp.call("search", "search", { query = "云朵" }, 5000, function(result) … end)
cloudime.mcp.stop("search", 5000, function(result) … end)
```

- 只允许调用 `mcp.toml` 里的 Server 和 `allowed_tools` 中的工具；
- **必须显式 `start`**：不 `start` 时 sidecar 和外部 MCP Server 都不会启动，`tools` / `call` 会报错；
- **脚本拉起的进程在任务链结束时自动关闭**：从 `start` 到最后一条 MCP 回调结束，
  运行时会停掉该脚本启动的 Server，并关掉它拉起的 sidecar；
- 用户自己手动启动的 sidecar 不会被脚本关闭；
- 调用是异步的，有超时和结果大小限制，失败只让当前回调拿到 `error`；
- 正常打字不经过它，外部 Server 崩溃或卡住不会影响输入；
- 第一版只支持工具调用，不支持 resources / prompts / sampling，也不支持 HTTP 传输；
- 修改 `mcp.toml` 后重启 Server 生效。

完整 API 见安装目录 `lua.md` 的「MCP」一节。
