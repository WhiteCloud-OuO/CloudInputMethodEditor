# 声笔飞单静态接入设计（beta.1）

状态：D1 已实现（2026-11-27）：接受数字作为编码键、声笔不启用 z 模式 / z 通配；`Shift+数字` 等替代选词键在 beta.2 做顶功时再评估。
父设计：[0.1.4-beta.md](../plan/0.1.4-beta.md)
数据与许可：[assets/lexicon/SHENGBI.md](../../assets/lexicon/SHENGBI.md)

## 1. 范围

beta.1 只把**声笔飞单**做成普通静态形码方案：

- `sbfd` 单字 + `sbf` 基础词组；
- 前缀查询、手动选词、翻页、上屏；
- 不接二码顶、大写第二 / 第三码、反查、部首提示、简繁、用户词、emoji / 日期 / 数字扩展。

飞天的 extended 表与辅助能力在 beta.2。

## 2. 方案目录

```text
InputSchemes/ShapeCode/shengbi/
  config.toml              name = "声笔输入" / scheme = "shengbi-feidan"
  shengbi-feidan/
    scheme.toml
    table.tsv
    NOTICE.md
```

不提供 `level1.tsv` / `roots.tsv` / 字根字体；一级简码、字根与键位映射参考都是五笔方案的功能，
声笔 beta.1 不提供。

## 3. `scheme.toml`

```toml
[Info]
Name = "声笔飞单"
Version = "11.0"
Author = "戴石麟 / 云朵输入法"

[Shape]
Table = "table.tsv"
MaxCodeLength = 4
CodeAlphabet = "abcdefghijklmnopqrstuvwxyz';,./0123456789"
ZModes = false
Wildcard = false
DigitsAsCode = true
NamePlate = true
PinyinVModeShortcuts = true

[Top]
Immediate = [2, 3, 4]
Extended = "extended.tsv"
```

新增字段的语义：

| 字段 | 说明 |
|---|---|
| `CodeAlphabet` | 合法编码字符集；不写按五笔的 `a-z`。码表校验与输入层都用它 |
| `ZModes` | 是否启用 `z` 开头 z 模式 / z 通配；声笔为 `false`，`z` 当普通编码 |
| `Wildcard` | 是否把 `z` 当通配一位；声笔为 `false` |
| `DigitsAsCode` | 组句时数字键优先作为编码，而不是选候选；声笔为 `true` |
| `NamePlate` | 形码 V 模式是否接 `v#` / `v@`；声笔为 `true`（每段一个字的声笔编码，`'` 隔开） |
| `PinyinVModeShortcuts` | 形码 V 模式的日期 / 时间用拼音 `rq` / `sj` / `xq` / `xz`；声笔为 `true`，五笔用五笔全码、不写（缺省 `false`） |
| `[Top] Immediate` | 即时顶功的码长列表；飞单为 `[2, 3, 4]`，达到码长后下一小写声母把首选顶上屏 |
| `[Top] Extended` | 飞单 / 飞天大写词用的 4 码前缀表文件名；声笔为 `extended.tsv`，由 `dict-convert shengbi-extended` 生成 |
| `[Top] Delayed` | 飞天 `42`：第 4 码顶前 2 码；不写 = 不启用延迟顶 |
| `[Top] ExtendedAlways` | `true` 时 4 码总是查 extended（飞天）；飞单不写，只在大写时查 |

`[Options]` 不声明 `UniqueCommit` / `FifthKeyCommit` / `MixtureInput` / `KeyMap` / `PhraseAbbreviation`：
这些是五笔方案的功能，声笔方案不声明、设置页不显示，服务端也不会因为 `.cfg` 缺省值去执行四码唯一、
第五码顶字或英文混输。

## 4. 码表

`table.tsv` 沿用「编码 + 制表符 + 文字 + 制表符 + 权重」：

```text
d	的	1
y	一	1
b'	巴	1
b'a	边缘	1
b,	百	1
b,a	报纸	1
```

转换规则：

1. 读 `sbfd.dict.yaml` + `sbf.dict.yaml` 的 `text / code / weight`；
2. 权重 `0` 写成 `1`；
3. 同一 `(文字, 编码)` 取最大权重去重；
4. 编码只允许 `CodeAlphabet` 内的字符，长度 1–4；
5. 保留源文件顺序作为同权重的排序依据；
6. 不套用 Rime encoder；词组只用源文件已有编码。

转换工具放在 `tools/dict-convert`，建议子命令 `shengbi-feidan`（最终名在实现计划里定）。

## 5. 输入与查询

### 5.1 编码键

声笔方案下，`CodeAlphabet` 内的字符在组句时都作为编码键：

- 字母 `a-z`，包括 `z`；
- `'`、`;`、`,`、`.`、`/`、`0-9`。

因此：

- `z` **不再**进入 z 模式，也不当通配；
- `;`、`,`、`.`、`/` **不再**提交候选或转标点；
- 数字键优先进入编码，**不再用数字选候选**；选候选用 `Space`、`↑` / `↓`、翻页键；
- `'` 本来就会进缓冲区，但码表校验要接受它；
- 空格、回车、退格、方向键、翻页键仍按原输入法功能处理。

候选选择与编码输入的冲突是 beta.1 的明确取舍：先保证 2.4 万条标点 / 数字码可用，数字选候选暂时让位。beta.2 做顶功时再评估是否需要 `Shift+数字` 等替代选词键。

### 5.2 查询

沿用形码前缀查询：

1. 1–4 键都按已敲整串查前缀；
2. 同文字多编码去重，权重高者优先，权重相同取源文件靠前；
3. 单字排在多字词前，组内按权重降序、编码短者优先；
4. 最多 500 条。

四码唯一自动上屏、第五码顶字、一级简码、长码缩写、英文混输都是五笔方案的功能，声笔方案不提供。

### 5.3 z 模式 / V 模式

- beta.1 声笔不提供 z 模式（`z` 是编码键）；
- V 模式仍用 `Ctrl+Alt+V` 进入，内置部分只保留表达式与通用日期 / 数字候选；
  日期 / 时间用拼音 `vrq` / `vsj` / `vxq` / `vxz`，不用声笔码；
- 用户在脚本里注册的 V 模式候选也会出现，但只按 `body == prefix` 精确匹配，不做前缀联想；
- `NamePlate = true` 时 V 模式处理 `v#` / `v@`：每段一个字的声笔编码、`'` 隔开；
- 不改变 Wubi 与双拼的 z / V 行为。

### 5.4 顶功（beta.2.1a）

- `[Top] Immediate = [2, 3, 4]`；
- 码长达到 2 / 3 / 4 后，下一小写声母把首选顶上屏，并把这一键当作新一段编码；
- 二码：首码声母、第二码任意；三码及以上：首码声母、第二码任意、其余是笔画元音 `aeuio`；
- 大写键不顶（大写第二 / 第三码是词组入口），当前编码含大写也不顶；
- 大写第二码：按 `sbfm.extended` 的前 4 码查词，保留 4 字及以上；
- 大写第三码：同样查 4 码前缀，保留 2–3 字；
- 没有候选时不顶，按键照常进编码；
- 延迟顶、标点 / 数字顶在后续阶段。

### 5.5 飞天（beta.2.2a）

- 方案目录 `InputSchemes/ShapeCode/shengbi/shengbi-feitian/`；
- 基础表 `sbft.dict.yaml`：44,922 条、1–10 码；编码字符集 `a-z`、数字、`;`、`'`；
- extended：`sbft.extended.dict.yaml` 的 4 码前缀，1,066,637 条；
- 42 延迟顶：3 码 `s x s` + 第 4 码时，顶前 2 码，留下第 3、4 码；
- `sssS` 第四码大写保留 4 字词；`ssSs` 第三码大写保留 5 字及以上；
- 4 码时 extended 候选排在前缀候选之前；
- 过滤强度、动态笔画筛选、反查、部首、候选提示、组合变换、用户词已做。

## 6. 排序与数据取舍

- 声笔源表大量权重为 0；统一按 1 处理会让同码候选顺序主要取决于源文件；
- 单字与词组同码时沿用「单字优先」，避免候选被长词挤满；
- 不引入用户学习改变码表顺序；用户词 / 学习留到 beta.2。

## 7. 验收

- 码表转换：48,161 条、43,283 个文字、最大码长 4，与源文件对账；
- 编码字符集：`z`、`'`、`;`、`,`、`.`、`/`、数字都能进组句并命中；
- 样例：
  - `d` → 的
  - `y` → 一
  - `b'` → 巴
  - `b'a` → 边缘
  - `b,` → 百
  - `b,a` → 报纸
  - `b,aa` → 班级
- 数字键不再选候选；Space / 方向键可选；
- 四码唯一 / 第五码顶字 / 一级简码 / 长码缩写 / 英文混输属于五笔方案，声笔不涉及；
- V 模式 `v#` / `v@` 用声笔编码取名 / 车牌（`v#zg'wre` → 张伟、`v@hdoa'c` → 沪C）；
- V 模式 `vrq` / `vsj` / `vxq` / `vxz` 出日期 / 时间，`v1+2` 出算式结果；
- V 模式脚本候选只在输入完全等于注册前缀时出现，`vunitx` 不出现；
- 与 Wubi / 双拼 / 拼音模式互不影响。

## 8. 待 beta.2

- 二码顶、延迟顶、大写第二 / 第三码、popping；
- 飞单 / 飞天 extended 表；
- 反查、部首提示、简繁、用户词、候选提示（缩减码 / 声声词 / 声笔字 / 数选）；
- 声笔 V 模式的 `v#` / `v@` 映射（已接，见 §5.3）；
- 数字选候选与编码数字的替代方案。
