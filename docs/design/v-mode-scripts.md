# V 模式脚本扩展设计

状态：D2 已实现（2026-11-27）：所有 V 模式都接脚本候选，统一 `body == prefix` 精确匹配。
父设计：[0.1.4-beta.md](../plan/0.1.4-beta.md)
脚本总设计：[script.md](script.md)
V / U / I 模式：[input-modes.md](input-modes.md)

## 1. 范围

脚本在**加载期**把「前缀 → 候选」注册进输入法。全键拼音直接敲 `v` 加这个前缀；
双键拼音 / 形码用 `Ctrl+Alt+V` 进 V 模式后敲这个前缀。候选和内置的
日期 / 时间 / 算式 / 车牌 / 取名候选一起出现。

beta.1 只做**静态注册**：

- 注册时给一份固定候选表；
- 查询只读注册表，**不执行 Lua**；
- 不开放「每次查询现算候选」的回调；
- 所有 V 模式都接（全键拼音 / 双键拼音 / 形码），统一按 `body == prefix` 精确匹配；
- 形码（五笔、声笔）同样只认完全相等，避免脚本前缀干扰声笔码、五笔码。

## 2. Lua API

```lua
cloudime.v_mode.register(prefix, candidates) -> boolean
```

必须在**加载期**调用（与 `cloudime.on` 相同）。运行期再调返回 `false` 并写一条日志，不抛错。

### 2.1 参数

| 参数 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `prefix` | string | 是 | `v` 之后的触发串，1–16 位小写 ASCII 字母 `a-z` |
| `candidates` | table | 是 | 候选数组，1–128 条，按数组顺序作为同 `priority` 时的顺序 |

`candidates` 每项是一张表：

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `text` | string | 是 | 上屏文本，1–256 个字符，不能含换行 / 制表 / 控制字符 |
| `display` | string | 否 | 候选窗显示内容；缺省显示 `text`。上屏始终用 `text` |
| `priority` | integer | 否 | 只在脚本候选之间排序；越大越靠前，缺省 `0`，夹取到 `-1000..=1000` |

`display` 为空串按「不写」处理。多余字段忽略。

### 2.2 返回值与失败

返回 `true` 表示注册成功，`false` 表示被拒绝。被拒绝的情况：

- 不在加载期；
- `prefix` 为空、超过 16 位、含 `a-z` 以外的字符；
- `prefix` 是保留串：`rq` / `sj` / `xq` / `xz`；
- 同一前缀已经被**任何**脚本注册过（先注册者生效，大小写不敏感）；
- 候选表为空、超过 128 条，或某条候选的 `text` 不合法；
- 整个运行时登记的候选总数超过 8192 条。

拒绝只写 `warn` 日志（带脚本名、前缀、原因），**不影响脚本本身的有效性**；脚本其它 API 照常工作。

### 2.3 示例

```lua
cloudime.script{
    name     = "单位换算",
    api      = 2,
    trigger_condition = "manual",
    timeout  = 200,
    sync     = true,
    handover = "return",
    on_error = false,
}

cloudime.v_mode.register("unit", {
    { text = "米",   display = "米 (m)",   priority = 10 },
    { text = "千米", display = "千米 (km)", priority = 5 },
    { text = "厘米", display = "厘米 (cm)" },
})
```

敲 `vunit`：内置候选之后出现「米 (m) / 千米 (km) / 厘米 (cm)」，选哪条就上屏对应的 `text`。

### 2.4 只注册候选的脚本

beta.1 **不新增触发类型**：注册 V 候选的脚本仍要按现有清单声明 `trigger_condition`。
只注册候选、不想接任何事件的脚本用 `trigger_condition = "manual"`：它会出现在 i 模式，
运行后什么也不做（`manual` 事件没有处理函数），这是已知的轻微副作用；
需要隐藏的脚本可以挂在已有的组合键脚本里，与别的功能共用一次加载。
新增「只加载、不派发」的触发类型留到后续版本，不放进 beta.1。

## 3. 数据流

```text
Lua 加载期
  cloudime.v_mode.register(...)
        │
        ▼
cloudime-script::Runtime
  v_mode_entries: Vec<VModeEntry>        （纯数据，加载完只读）
        │  v_mode_entries()
        ▼
Server（Router::new）
  映射成 cloudime_core::shortcut::ScriptVMode
        │  Engine::set_script_v_mode(...)
        ▼
Core::Engine
  启动时拍一份快照；查询只读这份快照
        │
        ▼
query_expression()
  内置候选在前，脚本候选在后
```

### 3.1 脚本层

- `Runtime` 增加加载期收集用的注册表，字段是纯数据：`prefix`、`candidates`（`text` / `display` / `priority`）、
  登记脚本名、全局序号。
- `cloudime.v_mode.register` 只允许在 `loading` 为真时写；写入前做 §2.2 的全部校验。
- 注册表只在 `Runtime::load` / `Runtime::load_file` 期间累积；运行期不再变化。
- 暴露 `Runtime::v_mode_entries(&self) -> Vec<VModeEntry>`，不做 Lua 调用；每个条目记录所属脚本实例，
  运行期异常销毁脚本时一起撤回。
- i 模式运行脚本复用主运行时里的同一实例（每个脚本最多 1 个实例），不再另起后台运行时；`Runtime::load_file`
  仍保留给后台 worker 兜底路径，其注册表不注入主引擎。

### 3.2 Core 层

- `cloudime_core::shortcut` 增加两个纯数据类型：

```rust
pub struct ScriptVMode {
    pub prefix: String,
    pub candidates: Vec<ScriptVModeCandidate>,
}

pub struct ScriptVModeCandidate {
    pub text: String,
    pub display: Option<String>,
    pub priority: i64,
}
```

- `Engine` 保存 `Vec<ScriptVMode>`，按 `prefix` 建一张只读索引（`BTreeMap<String, Arc<[..]>>` 或排序 `Vec`）。
- `Engine::set_script_v_mode(Vec<ScriptVMode>)` 在装配 / 重挂时整体替换；传空表等于关闭。
- Core 不依赖 `cloudime-script`；Server 负责两边字段映射。

### 3.3 刷新时机

- 服务启动：`Router::new` 先建脚本运行时、再装引擎，注册表在第一次查询前就位；
- 脚本配置变化（启用 / 禁用 / 删除）：beta.1 与现状一致，**重启输入法服务**后重新加载；
- 不做运行期热重载，因此不需要在每次按键时检查注册表版本。

## 4. 查询与排序

`query_expression()` 现在的顺序不变，脚本候选追加在最后：

1. 内置时间 / 日期 / 星期 / 现在候选（`vrq` / `vsj` / `vxq` / `vxz`）；
2. 内置算式 / 中文数字（`v1+2`、`v123`）；
3. `v#` 取名、`v@` 车牌（有对应表时）；
4. 中英混输的英文词（整段命中时）；
5. **脚本候选**。

### 4.1 匹配规则

- 取 `scope`（含前导 `v`）去掉 `v` 后的 `body`；
- 只有 `body == prefix`（**完全相等**）时才出这组候选；
- 不做前缀联想：`vunitabc` 不出 `vunit` 的候选；
- 匹配大小写不敏感（输入层已把字母转小写，注册串只允许小写）。

### 4.2 排序

同一前缀只有一组候选（重复注册已拒绝），组内：

1. `priority` 降序；
2. `priority` 相同按 `candidates` 数组顺序。

脚本候选整体排在所有内置候选之后；不参与内置候选的权重计算。

### 4.3 去重与上限

- 同一组里 `text` 完全相同的只留第一条；
- 与内置候选 `text` 相同的脚本候选跳过（内置优先）；
- 一次查询最多追加 128 条脚本候选（注册时已限）。

### 4.4 上屏

- 候选类型固定 `CandidateKind::Shortcut`；
- 选中后按现有 V 模式规则**吃掉整个 `v` 段**（与日期 / 算式候选一致），不留下 `v` 或前缀；
- 不记学习、不写用户词、不改候选顺序；
- 候选没有拼音行、没有辅助码；`display` 只影响显示。

## 5. 与其它模式的边界

| 模式 | 脚本 V 候选 |
|---|---|
| 全键拼音 V 模式（裸 `v` / `Ctrl+Alt+V`） | 生效 |
| 双键拼音 V 模式（`Ctrl+Alt+V`） | 生效 |
| 形码 V 模式（五笔、声笔，`Ctrl+Alt+V`） | 生效，同样 `body == prefix` |
| 英文模式 / 中英混输的普通查询 | 不生效 |
| 拼音的普通组句（含 `v` 开头的有效拼音） | 不生效，`v` 仍按 V 模式入口处理 |

形码 V 模式的内置部分保持现状：表达式与内置日期 / 数字候选不变，脚本候选只追加在最后；
精确匹配保证声笔码 / 五笔码里出现注册串时不会被误判成脚本前缀（`vb` 不会触发 `v` + `b` 之外的任何联想）。
声笔 beta.1 的 `v#` / `v@` 边界见 [shengbi.md](shengbi.md)。

## 6. 性能与稳定性

- 注册表是纯数据，查询只做一次字符串比较，**不进入 Lua**；
- 候选构造与内置快捷候选同一套，上限 128 条；
- 注册在加载期完成，失败不影响脚本其它功能；
- 没有脚本注册时 `Vec` 为空，查询路径与现在一致，不额外分配。

## 7. 验收

- 注册成功：`vunit` 出脚本候选，顺序符合 `priority` 与数组顺序；
- 非法前缀（空 / 大写 / 数字 / 超长）、保留前缀、重复前缀全部返回 `false` 并记日志；
- 同一脚本重复注册同一前缀：第一次成功、第二次失败且保留第一次的表；
- 两个脚本抢同一前缀：先加载的生效，后加载的失败；
- 禁用 / 删除脚本后重启服务，前缀与候选消失；
- 脚本运行期报错不影响 V 模式查询；
- `vunitabc`、`vUnit`（大写）、形码 V 模式里 `body` 与注册串不完全相等时都不出脚本候选；
- 声笔 / 五笔 V 模式：注册串 `unit` 只在输入正好 `vunit` 时出现，`vunitx` 不出现；
- 选中候选只上屏 `text`，整段 `v...` 被吃掉；
- 每键延迟对比 alpha 不退化（`cloudime-cli --typing`）。
