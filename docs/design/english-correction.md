# 英文拼写纠错设计

状态：D3 已确认（2026-11-27）：缺省关闭；基本纠错只在拼音不像话时生效，强化纠错只要没有精确英文词就生效。
父设计：[0.1.4-beta.md](../plan/0.1.4-beta.md)
英文词库：[assets/lexicon/05_english/README.md](../../assets/lexicon/05_english/README.md)
现有英文候选实现：`crates/cloudime-core/src/english/mod.rs`、`crates/cloudime-core/src/engine/query/mod.rs`（`push_english`）

## 1. 范围

只在**中文输入、且中英文混合输入开启**时，为英文候选追加拼写纠错：

- 全键拼音：`[input] mixture_input = true`；
- 双键拼音：方案 `use_input_scheme.cfg` 的 `mixture_input` 开启；
- 英文模式（Caps Lock / 英文直通）：**永不纠错**；
- 混合输入关闭：英文候选本身不出现，纠错也不参与；
- 形码方案：beta.1 不接英文纠错（声笔不带英文混输，五笔的混输保持现状）。

纠错只影响**词级候选**，不改变整句词图里英文尾段的识别与路径。

## 2. 配置

`[input]` 增加：

```toml
# 中文输入 + 中英混合输入时，英文词的拼写纠错。
# off / basic / strong；缺省 off。
english_correction = "off"
```

| 值 | 设置页名称 | 行为 |
|---|---|---|
| `off`（缺省） | 关闭纠错 | 不纠错，只保留精确词与前缀补全 |
| `basic` | 基本纠错 | 只在**拼音不像话**时纠错：`unlikely_pinyin` 为真、长度 ≥ 3，只认 `english-typos.tsv` 的确定误拼映射 |
| `strong` | 强化纠错 | 只要**没有精确英文词**就纠错，不要求拼音不像话；先查误拼表，没有时再试一处编辑（长度 5–20） |

设置页位置：**输入 → 全键拼音 → 中英文混合输入下方**，控件是单选按钮组：

- 关闭纠错（缺省）
- 基本纠错
- 强化纠错

配置项是全局的：双键拼音开着 `use_input_scheme.cfg` 的 `mixture_input` 时，也按这一档执行。

配置热加载只替换 `Engine` 里的档位，不重读纠错表。

## 3. 数据

### 3.1 生成

由 `assets/lexicon/05_english/06_misspellings.tsv` 生成 `data/generated/english-typos.tsv`：

```text
# 由 cloudime-dict-convert english-typos 生成。误拼<TAB>建议词（都小写）
helo	hello
recieve	receive
teh	the
```

生成规则：

1. 只保留 `misspelling` 与 `suggestion` 都是纯 ASCII 字母的行；
2. `misspelling` 不能等于 `suggestion`；
3. `suggestion` 必须存在于 `data/generated/english.tsv`；不存在的丢掉；
4. 同一 `(misspelling, suggestion)` 去重；一个误拼最多保留 5 条建议；
5. 全小写输出，按误拼、建议词排序，保证生成结果可重复。

`typos` 上游 MIT 许可随包保留（`typos_LICENSE-MIT.txt`，已在 `05_english/sources/`）。

### 3.2 分发

- 安装包：`{app}\data\generated\english-typos.tsv`；
- 数据包：与 `lm.qj` / `ids.qj` 同级；
- 缺失时退化为 `off`：日志提示一次，不影响启动与其它词表功能。

### 3.3 运行期结构

`cloudime_core::english::Typos`：

```rust
pub struct Typos {
    /// 小写误拼 → 小写建议词（已按词频 / 文件顺序排好）
    by_typo: HashMap<Box<str>, Vec<Box<str>>>,
}
```

- `Typos::parse(source)` 解析上面的 TSV；
- `Typos::suggestions(typed) -> &[Box<str>]` 只做一次哈希查找；
- 加载在 `AssemblySpec` / `assembly` 里完成，失败只让纠错不可用；
- `Engine::with_typos(Typos)` / `set_english_correction(EnglishCorrection)`。

## 4. 生效条件

`push_english` 已经是「中文模式 + 混合输入开启」才走到；纠错在这里再加两道闸：

1. `english_correction != off`；
2. **没有精确英文词命中**（`typed` 本身就是词表里的词，不纠错）。

再按档位：

| 档位 | 触发条件 | 候选来源 |
|---|---|---|
| `basic` | `unlikely_pinyin` 为真，输入长度 ≥ 3 | 只查 `Typos` 误拼映射 |
| `strong` | 没有精确英文词（**不要求** `unlikely_pinyin`） | 先查 `Typos`（长度 ≥ 3）；没有再试一处编辑，长度 5–20 |

`basic` 的 `unlikely_pinyin` 与英文前缀补全用的是同一个判断（`correction::unlikely_pinyin`）：
一段完全能读成通顺拼音的输入不会被英文纠错抢走。`helo`（he + lo）、`recieve`、`teh` 这类
在解析器里能读通的误拼只在 `strong` 档出现；`basic` 档要求拼音本身不像话（`adress`、`seperate`）。

`strong` 是显式的「更积极」档，缺省关闭：拼音能读通的串也可能出现英文纠错候选，
因此它只排在补全之后，且最多 3 条。

英文模式（`query_english`）**不调用**这份逻辑；`split_english_tail` 也不用纠错表，尾段只认精确词。

## 5. 排序与权重

### 5.1 候选顺序

**精确词 → 前缀补全 → 纠错候选**：

1. 精确词（如果有）照旧排在最前，且此时不出纠错；
2. 补全沿用现有 `ENGLISH_COMPLETIONS = 3`；
3. 纠错候选最多 `ENGLISH_CORRECTIONS = 3` 条。

在候选池里，纠错候选的 `PoolRank`：

```text
(full, abbreviated, full_last, exact = false, tier = 2, weight × factor, 0)
```

- `tier = 2` 与拼音的一处编辑纠错读法同层：低于原样拼音候选与英文补全；
- `exact = false`，不会因为「整段命中」被抬高；
- 同一段输入里拼音纠错、英文纠错同时存在时，由权重决定，不互相覆盖。

### 5.2 权重折扣

复用全拼的一处编辑折扣，不另造一套：

| 来源 | 折扣 |
|---|---|
| `english-typos.tsv` 直接命中 | `ENGLISH_TYPO_FACTOR = 0.85` |
| 换位（transpose） | `TRANSPOSE_FACTOR = 0.75` |
| 替换（substitute） | `SUBSTITUTE_FACTOR = 0.70` |
| 多敲 / 少敲（extra / missing） | `EXTRA_MISSING_FACTOR = 0.60` |

候选权重 = `max(建议词词频, 1) × (1 + 用户选择次数) × 折扣`。
折扣表放在 `correction` 模块里，拼音纠错与英文纠错共用；拼音那边的「原样对不上时回补」
（`backfill`）只属于拼音读法，英文纠错不用。

直接命中的折扣高于任何一处编辑：误拼表是确定映射，比猜出来的一处编辑可信。

### 5.3 大小写与去重

- 建议词的大小写取词表里的写法（`vscode` → `VSCode`），再按现有 `english_case` 跟敲的大小写；
- 与精确词 / 补全 / 已加进池里的候选大小写不敏感去重；
- 纠错候选保留 `CandidateKind::English`，上屏吃掉整段英文输入。

### 5.4 学习

- 选中纠错候选不改写用户词表、不记「敲错」学习；
- 英文词的选择次数沿用现有 `learner.weight`，只在下次排序时用；
- 不把纠错结果写回 `english-typos.tsv`。

## 6. 技术词与标识符

- 技术词（`05_tech/`）在生成 `english.tsv` 时，词频缺失的补一个底值
  `ENGLISH_TECH_FLOOR = 1000`（Zipf 1.0 × 1000），避免 `kubectl`、`VSCode` 被常用词挤出补全；
- 底值只加在「来源是技术词表且词频为 0」的编码上，不抬高其它 0 频词；
- 纠错表生成时，建议词必须在 `english.tsv` 里，因此技术词不会被纠成常用词；
- 标识符（含大写、驼峰、下划线）不进入纠错：`push_english` 本来只处理纯小写字母段，扫描码不匹配，
  且 `kubectl` 这类词在词表里精确命中，走「精确词不纠错」。

## 7. 评测

评测集放在 `data/eval/english/`（beta.1 生成一次，随仓库保存输入与期望，不保存 2.7 MB 全表）：

- `typos-sample.tsv`：从 `06_misspellings.tsv` 分层抽 2,000 条（常用词优先），
  记录误拼、期望建议词；
- `common-words.tsv`：从 `english.tsv` 词频前 5,000 个词，用来量误纠率；
- `tech-words.tsv`：`05_tech/` 抽 1,000 条，用来量技术词误伤。

指标：

| 指标 | 目标 |
|---|---|
| `basic` recall@1 | ≥ 70% |
| `basic` recall@3 | ≥ 85% |
| `strong` recall@3 | ≥ 92% |
| 常用词误纠率 | 0%（精确词命中即不纠错） |
| 技术词误纠率 | `basic` 0%；`strong` ≤ 1%（只统计不在误拼表里的词） |
| 混合整句评测 | 首选 / 字准确率相对 alpha 回退 ≤ 0.2 个百分点 |

缺省 `off` 必须与 alpha 完全一致；上面的指标分别按档位记录，不混在一起算。

命令（设计与实现阶段共用）：

```bash
cargo run --release -p cloudime-cli -- --eval-english-typos data/eval/english/typos-sample.tsv
cargo run --release -p cloudime-cli -- --eval-text data/eval/sentences.tsv
```

`--eval-english-typos` 是 beta.1 新增的评测入口，参数与输出格式在实现计划里定。

## 8. 性能

- `basic` 档：一次哈希查找，几十纳秒级；
- `strong` 档：长度 5 时约 290 个变体、长度 20 时约 1,100 个变体，每个一次词表哈希查找；
  只在没有精确词、误拼表未命中时才跑，**不要求** `unlikely_pinyin`；
- 每键额外开销预算 < 1 ms，实测用 `cloudime-cli --typing` 对比 alpha；
- 纠错表只读，加载后不分配、不改写。

## 9. 验收

- `adress` → address、`seperate` → separate（`basic` / `strong` 都出）；
- `helo` → hello、`recieve` → receive、`teh` → the（解析器能读成拼音，只有 `strong` 出）；
- `helo` 在 `strong` 下不会既出 hello 又出 help / hell 这类噪声（最多 3 条）；
- 构造一个拼音能读通、但属于误拼表的串：`basic` 不出纠错，`strong` 出；
- `kubectl`、`VSCode`、`vscode` 精确命中，不出现纠错候选；
- 英文模式下 `helo` 不出 hello；
- `mixture_input = false` 时 `helo` 不出任何英文候选；
- `english_correction = "off"`（缺省）时与 alpha 行为一致；
- `english-typos.tsv` 缺失时退化为 `off` 并记一条日志；
- 混合整句评测不回退；
- 纠错候选上屏只出建议词，拼音行与上屏段与现有英文候选一致。

## 10. 非目标

- 不做英文句子级纠错、语法纠正；
- 不做多编辑距离（≥2）或语言模型重排；
- 不改英文模式的候选行为；
- 不把纠错开放给 Lua 脚本；
- 不改 `06_misspellings.tsv` 的上游内容，只在生成阶段筛选。
