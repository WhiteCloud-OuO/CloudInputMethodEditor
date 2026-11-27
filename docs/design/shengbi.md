# 声笔飞单静态接入设计（beta.1）

状态：D1 已确认（2026-11-27）：接受数字作为编码键、声笔不启用 z 模式 / z 通配；`Shift+数字` 等替代选词键在 beta.2 做顶功时再评估。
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
InputSchemes/ShapeCode/shengbi-feidan/
  scheme.toml
  table.tsv
  NOTICE.md
```

不提供 `level1.tsv` / `roots.tsv` / 字根字体；beta.1 不做一级简码与键位映射参考。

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
NamePlate = false
PinyinVModeShortcuts = true
```

新增字段的语义：

| 字段 | 说明 |
|---|---|
| `CodeAlphabet` | 合法编码字符集；不写按五笔的 `a-z`。码表校验与输入层都用它 |
| `ZModes` | 是否启用 `z` 开头 z 模式 / z 通配；声笔为 `false`，`z` 当普通编码 |
| `Wildcard` | 是否把 `z` 当通配一位；声笔为 `false` |
| `DigitsAsCode` | 组句时数字键优先作为编码，而不是选候选；声笔为 `true` |
| `NamePlate` | 形码 V 模式是否接 `v#` / `v@`；声笔为 `false` |
| `PinyinVModeShortcuts` | 形码 V 模式的日期 / 时间用拼音 `rq` / `sj` / `xq` / `xz`；声笔为 `true`，五笔用五笔全码、不写（缺省 `false`） |

`[Options]` 不声明 `UniqueCommit` / `FifthKeyCommit` / `MixtureInput` / `KeyMap`：声笔 beta.1 不显示这些开关，服务端也不得因为 `.cfg` 缺省值而执行四码唯一自动上屏或第五码顶字。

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

不做四码唯一自动上屏、第五码顶字、一级简码、英文混输。

### 5.3 z 模式 / V 模式

- beta.1 声笔不提供 z 模式（`z` 是编码键）；
- V 模式仍用 `Ctrl+Alt+V` 进入，内置部分只保留表达式与通用日期 / 数字候选；
  日期 / 时间用拼音 `vrq` / `vsj` / `vxq` / `vxz`，不用声笔码；
- 用户在脚本里注册的 V 模式候选也会出现，但只按 `body == prefix` 精确匹配，不做前缀联想；
- `NamePlate = false` 时 V 模式不处理 `v#` / `v@`；
- 不改变 Wubi 与双拼的 z / V 行为。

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
- 不触发四码唯一 / 第五码顶字；
- V 模式 `v#` / `v@` 不出声笔取名 / 车牌候选；
- V 模式 `vrq` / `vsj` / `vxq` / `vxz` 出日期 / 时间，`v1+2` 出算式结果；
- V 模式脚本候选只在输入完全等于注册前缀时出现，`vunitx` 不出现；
- 与 Wubi / 双拼 / 拼音模式互不影响。

## 8. 待 beta.2

- 二码顶、延迟顶、大写第二 / 第三码、popping；
- 飞单 / 飞天 extended 表；
- 反查、部首提示、简繁、用户词；
- 声笔 V 模式的 `v#` / `v@` 映射；
- 数字选候选与编码数字的替代方案。
