# Lua 脚本原生 WebDAV 支持实施计划（2026-12-26）

状态：**任务 1–6 已实现（2026-12-26）**。目标脚本：云朵记事本。

Aegis Visibility：本计划涉及公共 Lua 契约（`cloudime.http_request`）、二进制传输、四种认证方式以及脚本仓库私有 WebDAV 模块；先把实现边界、兼容面、测试和交付顺序固定下来，避免把认证/WebDAV 逻辑散进输入法和各脚本。

## 1. 目标与已确认决策

1. **同步内容**：主要同步文本文件，同时支持二进制文件（后续用于同步云朵输入法配置等）。
   - HTTP 请求体/响应体全程按原始字节透传，不能按 UTF-8 文本转换。
2. **认证**：必须支持 `Basic` / `Bearer` / `Digest` / `NTLM` 四种。
   - Basic / Bearer / Digest / NTLM 的认证逻辑放在运行时 HTTP 层，不要求每个 Lua 脚本各写一套加密/握手代码。
3. **WebDAV 模块归属**：私有模块，放在每个需要 WebDAV 能力的脚本自己的 `shared\` 目录，例如
   `Scripts\<脚本目录>\shared\webdav.lua`。
   - 不做全局公共模块，不给所有脚本复制；每个脚本的 `webdav.lua` 独立维护、独立演进。
   - 脚本仓库 `index.json` 只给声明了该 `shared` 文件的脚本分发它。
4. **通用 HTTP 接口**：新增 `cloudime.http_request(url, options, callback)`，同步补齐：
   - 任意合法 HTTP method；
   - 请求头、响应头；
   - 原始字节请求体和响应体；
   - 可配置重定向策略（`follow` / `manual`）；
   - 必填 `timeout_ms`，异步执行、不阻塞输入。
   - 现有 `cloudime.http_get` / `cloudime.http_post` 保持行为兼容。
5. **冲突策略**：只报告，不覆盖。
   - 新建上传默认 `If-None-Match: *`；
   - 更新上传默认 `If-Match: <上次 ETag>`；
   - `412 Precondition Failed` 返回冲突结果，不自动重试覆盖、不推进本地已同步状态。

## 2. 基线、权威与文件归属

- 权威文档：`lua.md`、`docs/design/script.md`、`docs/notes/crate-notes.md`；脚本仓库 `README.md` / `index.json`。
- 当前 HTTP 实现：`crates/cloudime-script/src/http.rs`（reqwest + 单线程 tokio，每次请求独立线程，结果 `{ url, status, body, error }`）。
- 当前 Lua 注册与回调管线：`crates/cloudime-script/src/runtime.rs` 的 `install_host_api`、`Requests` / `Pending` / `poll_requests`、`http_get` / `http_post`、`http_payload`。
- 当前脚本路径与仓库规则：`crates/cloudime-script/src/install.rs`、`crates/cloudime-script/src/window.rs`（`shared_path` 等）；脚本仓库每个脚本的 `shared\` 由 `index.json` 的 `target = "shared"` 分发。
- 依赖声明只在根 `Cargo.toml` 的 `[workspace.dependencies]`；错误用 `thiserror`，日志用 `tracing`。
- 当前工作区已有未提交的 `apps/windows/settings/src/pages/input.json`，不能带入本工作提交。

预计改动文件：

- `crates/cloudime-script/Cargo.toml` / 根 `Cargo.toml`
- `crates/cloudime-script/src/http.rs`（若拆子模块则迁为 `http/mod.rs`）
- `crates/cloudime-script/src/http/auth.rs` 或 `http/auth/`（Digest / NTLM 握手与缓存）
- `crates/cloudime-script/src/runtime.rs`
- `crates/cloudime-script/tests/`（如需要独立 HTTP 测试夹具）
- `lua.md`、`docs/design/script.md`、`docs/notes/crate-notes.md`
- `D:\Programming\RUST\CloudIME_ScriptWarehouse\src\<目标脚本>\shared\webdav.lua`（目标脚本在任务 4 开始前确认；
  任务 1–3 不依赖具体脚本）
- `D:\Programming\RUST\CloudIME_ScriptWarehouse\index.json`（只给需要它的目标脚本加 `shared` 文件）
- 需要时同步脚本仓库 `README.md`

## 3. Change Necessity / 兼容边界 / 风险归属

- **为什么必须改代码**：现有 HTTP API 只有 `GET` / `POST`，且结果无响应头、`GET` 无请求头、body 只走文本；不补运行时就无法实现 WebDAV 的任何写操作、属性查询、锁和条件冲突。
- **最小代码边界**：只扩展 `cloudime-script` 的 HTTP 传输与 Lua 桥；WebDAV 协议、XML、路径、状态和冲突策略放脚本私有 `shared\webdav.lua`。不改 Server/TSF wire protocol；不改 `cloudime.http_get` / `http_post` 的旧语义。
- **兼容边界**：
  - 旧 `http_get` / `http_post` 签名、回调形态、超时规则、错误字段保持兼容；
  - 旧结果可新增 `headers` 字段，旧脚本忽略即可；
  - 新 `http_request` 的 `redirect` 缺省 `follow`；WebDAV 模块显式传 `manual`；
  - 认证信息只进请求头，不写日志、不拼进 Lua 错误文本；
  - 认证凭据只在请求栈内存中处理；如后续加缓存，不跨脚本共享。
- **Ripple Signal**：`http::Outcome` / 请求构造影响 `http.rs`、`runtime.rs`、HTTP 测试和文档；不新增 Server 协议字段，不改 TSF。脚本侧只新增私有 `shared/webdav.lua`，无旧 WebDAV 路径需要退役。
- **认证实现风险**：`reqwest` 原生支持 Basic/Bearer 请求头，但不提供 Digest/NTLM 的 HTTP 认证协商；Digest 需要处理 401 challenge / nonce / qop，NTLM 需要 Type1/Type2/Type3 且要求同一连接复用。实现前先做一个小型技术验证（见任务 2），不可手写未经验证的 NTLM 加密协议。
- **重定向安全**：`follow` 模式下禁止把 `Authorization` 带到不同源；`manual` 模式下把 3xx 原样返回给 WebDAV 模块。
- **Plan Pressure Test**：owner 清晰（运行时传输层 + 每脚本私有协议层），契约增量兼容，验证可本地 mock；结论：`proceed`。
- **目标脚本**：已定为云朵记事本；任务 4 的 `shared\webdav.lua` 与任务 5 的状态文件放到云朵记事本脚本目录。

## 4. TDD Route 与执行方式

`TDD Route: auto — strict`

- 权威：新增公共 Lua API、二进制契约、认证安全、兼容旧 HTTP 和冲突条件写入，属于行为 / 契约 / 安全变更；测试先行，禁止只靠手测。
- 测试姿态：
  - Rust 侧用本地 `TcpListener` HTTP 测试服务或等价夹具，覆盖任意 method、请求/响应头、二进制体、超时、重定向、401 challenge、连接复用与错误路径；
  - Lua 运行时测试覆盖参数校验、回调结果形状、超时丢弃与旧 API 回归；
  - WebDAV 模块用本地 mock WebDAV 服务做协议级测试（XML 207、MKCOL、PUT/412、MOVE/COPY 等）。
- 每步验证命令：对应 crate 的 `cargo test` 先行，最后统一执行
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `$env:CLOUDIME_UIACCESS='0'; cargo test --workspace --locked`
  - `cargo check -p cloudime-windows-tsf --target i686-pc-windows-msvc --locked`
- 执行方式：**inline**（HTTP 层、认证层、Lua 模块强顺序依赖且共享核心文件，拆并行收益低）。`User confirmation required: no`。

## 5. 实施步骤

### 任务 1：HTTP 传输层通用化（method / headers / bytes / redirect / response headers）

目标：让底层请求能承载 WebDAV 与二进制数据，同时不改变旧 API 行为。

- 文件：`crates/cloudime-script/src/http.rs`（或迁为 `http/mod.rs`）、`crates/cloudime-script/Cargo.toml`。
- 具体改动：
  - 请求方法从 `Get | Post` 扩展为合法 HTTP method token（内部 `reqwest::Method::from_bytes`）；
  - 请求参数结构统一为 `{ method, url, headers, body: Vec<u8>, timeout, redirect }`；
  - `Outcome` 增加 `headers: Vec<(String, String)>` / 映射，响应体改为 `Vec<u8>`（或保留字节表达），不再用 lossy UTF-8 转文本；
  - 小写化响应头名字；同名多值按约定合并（例如 `", "`）并在文档说明；
  - 重定向策略：`follow` / `manual`；`follow` 时不得跨源携带认证头；
  - 校验 method token、header 名字/值；
  - 保持每请求线程、超时丢弃、错误结构兼容。
- 测试（先写失败用例）：
  - 自定义 method（`PROPFIND` / `PUT` / `DELETE`）到达本地测试服务；
  - 请求头到达、响应头（ETag / DAV / Content-Type）回传；
  - 请求/响应体包含 NUL、非 UTF-8 字节、emoji 不损坏；
  - `redirect = manual` 返回 3xx 响应而不是跟随；
  - `redirect = follow` 不泄漏跨源 `Authorization`；
  - `http_get` / `http_post` 旧行为回归。
- 完成标准：底层测试全过，旧 `http_get/http_post` 测试不受影响。

### 任务 2：认证层（Basic / Bearer / Digest / NTLM）

目标：提供统一认证配置，WebDAV 模块无需自己实现 Digest / NTLM。

- 前置技术验证（半小时内）：确认 Digest / NTLM 的实现路径。
  - 建议：Digest 用成熟 crate 或标准库实现 RFC 7616/2617；NTLM 优先评估 Windows SSPI（`windows` 已有依赖）或成熟 Rust NTLM crate；
  - 如果选外部 crate，版本只写根 `[workspace.dependencies]`；不手写未经互操作测试的 NTLM 协议。
- 文件：`crates/cloudime-script/src/http/auth.rs` 或 `http/auth/`、`crates/cloudime-script/Cargo.toml`、根 `Cargo.toml`。
- 认证接口建议：
  - 请求 options 增加 `auth = { scheme = "basic"|"bearer"|"digest"|"ntlm", username, password, token, domain, workstation }`；
  - Basic / Bearer 直接构造 `Authorization`；
  - Digest：首次请求收到 401 `WWW-Authenticate: Digest ...` 后解析 realm/nonce/qop/algorithm，计算摘要并重发一次；
  - NTLM：在同一请求操作/同一 `reqwest::Client`（连接池）内完成 Type1→Type2→Type3 握手，确保连接复用；请求体可重放；
  - 认证失败不无限重试；401/407 最终错误带上可读原因但不带密码/令牌；
  - 日志只记录 scheme 和是否成功，不记录凭据与完整 Authorization。
- 测试：
  - Basic / Bearer 请求头正确；
  - Digest mock 返回 401 challenge，客户端重算后成功；错误密码只重试一次并失败；
  - NTLM mock 验证 Type1/Type2/Type3 顺序、连接复用和带 body 的请求可重放；
  - 重定向跨源不带认证头；
  - 认证错误日志不出现明文密码。
- 风险与回退：若 NTLM 依赖实现成本过高，任务 2 仍先完成 Basic/Bearer/Digest，NTLM 作为阻塞项停在任务 2，不允许 WebDAV 模块用不完整认证假称支持。

### 任务 3：Lua 侧 `cloudime.http_request` 与二进制/响应头/重定向选项

目标：把任务 1/2 能力暴露给 Lua，并保持旧 API。

- 文件：`crates/cloudime-script/src/runtime.rs`、相关测试。
- 具体改动：
  - 注册 `cloudime.http_request(url, options, callback)`；
  - options 支持 `method`（必给）、`timeout_ms`（必给，校验 ≤ 清单 timeout）、`headers`、`body`（Lua 字符串按字节）、`redirect`（`"follow"` / `"manual"`，缺省 `"follow"`）、`auth`；
  - 回调结果：`{ url, status, headers, body, error }`；
    - `headers` 统一小写键；
    - `body` 保持原始字节 Lua 字符串；
  - `http_get` / `http_post` 改为内部复用通用请求管线，旧调用签名不变；旧结果可按需补 `headers`；
  - 错误信息清理，不泄露认证内容；
  - 更新 `lua.md`、`docs/design/script.md`、`docs/notes/crate-notes.md`。
- 测试：
  - Lua 调用任意 method + 自定义头 + 二进制 body；
  - 响应头与二进制 body 在回调里可读；
  - 参数错误（空 URL、未知 method、非法 header、缺 timeout_ms、超过 manifest timeout）当场报 Lua 错；
  - 超时结果丢弃、不再回调；
  - 旧 `http_get` / `http_post` 兼容。

### 任务 4：脚本私有 WebDAV 模块核心（协议 + XML + 错误模型）

目标：在脚本自己的 `shared\webdav.lua` 实现独立、可复用的 WebDAV 客户端。

- 文件：目标脚本的 `shared\webdav.lua`（可含私有 `xml.lua` / `url.lua`，均放该脚本 `shared\`）；目标脚本未确认前，开发期测试脚本只放临时脚本目录，不部署到公共位置。
- 模块 API 建议（回调式，不能同步等待）：
  - `webdav.new(options)`：`base_url`、`auth`（透传任务 2）、公共 `headers`、默认 `timeout_ms`；
  - `client:options(cb)`；
  - `client:propfind(path, depth, cb)` / `client:list(path, cb)` / `client:stat(path, cb)`；
  - `client:mkdir(path, cb)` / `client:mkdir_p(path, cb)`；
  - `client:get(path, cb)`；
  - `client:put(path, body, { if_match, if_none_match, content_type }, cb)`；
  - `client:delete(path, cb)`；
  - `client:move(src, dst, { overwrite }, cb)` / `client:copy(...)`；
  - 可后续增量加 `lock` / `unlock`。
- 协议实现点：
  - 路径分段 URL 编码与 `href` 解码；
  - WebDAV XML 解析：`multistatus` / `response` / `propstat` / `status` / `href` / `getetag` / `getlastmodified` / `getcontentlength` / `resourcetype` / `displayname`；兼容默认命名空间和 `D:` / `d:` 前缀、XML 实体；
  - 请求头：`Depth`、`Content-Type`、`If-Match`、`If-None-Match`、`Destination`、`Overwrite`；
  - 重定向默认 `manual`，3xx 按 WebDAV 语义处理或返回错误，绝不自动丢认证头；
  - 错误分类：network / timeout / auth / not_found / conflict / server / xml_parse / invalid；
  - 所有请求通过 `cloudime.http_request` 异步串联；不在模块里同步等待。
- 测试：
  - mock WebDAV：207 multistatus（命名空间、多个 response、目录/文件、ETag、中文路径）；
  - PROPFIND depth 0/1；MKCOL 新建与 405 已存在；mkdir_p；
  - PUT 新建（`If-None-Match: *`）、PUT 条件更新（`If-Match`）、412 冲突；
  - GET 文本 + 二进制（NUL/emoji）一致；
  - DELETE / MOVE / COPY 的 `Destination` 与 `Overwrite`；
  - 401 让认证层处理，403/404/409/507、超时、坏 XML 返回正确错误；
  - 请求发送顺序和回调链正确，脚本超时不挂死。

### 任务 5：冲突状态与手动同步封装（只报告不覆盖）

目标：把“只报告，不覆盖”固化到可复用辅助能力和试点脚本中。

- 文件：目标脚本的 `shared\webdav.lua`（可加 `shared\webdav_state.lua` 或内聚在模块）与目标脚本入口。
- 具体改动：
  - 状态文件放试点脚本自己的 `cloudime.saved_path("webdav-state.json")`：
    - 记录远端 path → `{ etag, last_modified, content_length, local_hash, synced_at }`；
  - 上传前按状态决定 `If-None-Match` / `If-Match`；
  - `412` 返回 `{ error = { kind = "conflict", status = 412, path, expected_etag, ... } }`，**不写入、不覆盖、不更新状态**；
  - 提供手动操作：`pull` / `push` / `sync` / `list` 作为试点脚本命令或热键入口，不默认开启后台自动覆盖；
  - 文本和二进制都使用 `io.open(path, "rb"/"wb")` 按字节读写。
- 验收：
  - 正常新建/更新同步；
  - 远端 ETag 变化时返回冲突报告，远端文件与本地状态保持不变；
  - 二进制文件逐字节一致；
  - 无凭据日志泄露。

### 任务 6：文档、仓库索引与最终验证

- 更新 `lua.md`（`cloudime.http_request`、响应头、二进制 body、redirect、auth 示例与限制）；
- 更新 `docs/design/script.md`（HTTP 层与 WebDAV 私有模块边界）；
- 更新 `docs/notes/crate-notes.md`（HTTP 改动、认证实现选型、WebDAV 模块约定）；
- 更新脚本仓库 `index.json`（仅给需要的脚本加 `shared` 文件）和需要时的 `README.md`；
- 运行最终验证：
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `C:\Program Files\CloudIME` 本机部署前跑 `$env:CLOUDIME_UIACCESS='0'; cargo test --workspace --locked`
  - `cargo check -p cloudime-windows-tsf --target i686-pc-windows-msvc --locked`
  - 用本地 mock WebDAV 服务做端到端手测 + 二进制/冲突/认证用例
- 交付证据：列出通过的测试、mock WebDAV 场景结果、本机 Server 部署后日志中脚本加载与无凭据泄露。

## 6. 验证矩阵（最终验收）

| 维度 | 必测 |
|---|---|
| 通用 HTTP | 任意 method、请求头、响应头、二进制请求/响应、超时丢弃、手动/跟随重定向 |
| 兼容性 | 旧 `http_get` / `http_post` 签名与结果兼容 |
| 认证 | Basic / Bearer / Digest / NTLM；401 重试一次；错误密码不循环；日志无凭据 |
| WebDAV 读写 | PROPFIND、MKCOL/mkdir_p、GET、PUT、DELETE、MOVE、COPY |
| 二进制 | NUL、非 UTF-8 字节、emoji 往返一致 |
| 冲突 | If-Match / If-None-Match、412 只报告不覆盖、状态不前进 |
| 稳定性 | 所有请求异步、回调正确、超时不悬挂、坏 XML / 超时 / 5xx 可区分 |
| 部署 | Server 重建部署；脚本私有 `shared\webdav.lua` 由 `index.json` 分发；不影响其他脚本 |

## 7. 明确不做 / 后续增量

- 本阶段不做全局公共 WebDAV 模块、不做 `cloudime.webdav.*` Rust 内建 API；
- 本阶段不默认开启后台自动同步 / 自动冲突合并；
- `LOCK` / `UNLOCK`、跨设备状态合并、定时同步作为模块稳定后的增量；
- 不新增 Server/TSF wire protocol 字段，不改 TSF 组句路径。
