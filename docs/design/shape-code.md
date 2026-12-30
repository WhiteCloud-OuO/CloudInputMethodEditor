# 形码输入：五笔 86 的方案目录与码表（2026-11-23）

## 0. 前提

- 输入方案由 `[input] input_schemes` **单选**决定（全键拼音 / 双键拼音 / 形码输入），**永不允许混合输入**：
  挂着形码码表时按键只按形码解释，不再走拼音切分、整句转换，`v` / `u` / `i` 也不是表达式 / 区位 / 符号面板
  （要用那三种面板走 `Ctrl + Alt + V` / `U` / `I`，见 `docs/design/input-modes.md`）。
  唯一例外是 **z 模式**（五笔与仓颉）：以 `z` 开头的输入临时交给拼音引擎（见 §4.3）。
- **本地模型**只影响拼音查询：纯五笔 / 纯仓颉不接选词 / 整句模型（码表顺序固定，便于盲打），
  但 z 模式走的是拼音引擎，启用了本地模型时临时拼音的候选与整句照常由模型排序，见 `docs/user/input/local-model.md`。
- 形码方案与码表**随仓库提供**：`InputSchemes/ShapeCode/`（含 `use_input_scheme.cfg`、`wubi/` 与 `shengbi/` 全部文件）
  进版本库，装机时由安装包铺到安装目录；`InputSchemes/DoubleKeysPinyin/` 才是本机配置，不进版本库。

## 1. 目录与文件

| 项 | 约定 |
|---|---|
| 方案目录 | **安装目录**下的 `InputSchemes\ShapeCode\`（`bundled_root()`；与双键拼音的 `InputSchemes\DoubleKeysPinyin\` 同级） |
| 顶层方案 | 一个顶层子目录：`wubi\`（独立方案）或 `shengbi\`（分组方案“声笔输入”）；**顶层目录名就是顶层方案 id** |
| 叶子方案 | 含 `scheme.toml` 的目录：`wubi\` 自己，或分组目录下的 `shengbi\shengbi-feidan\`、`shengbi\shengbi-feitian\`；叶子目录名就是叶子方案 id |
| 分组方案 | 顶层目录**没有** `scheme.toml`、但直接子目录里有含 `scheme.toml` 的方案；设置页显示分组名，并提供子方案下拉 |
| 方案文件 | 叶子目录里的 `scheme.toml`；没有 `scheme.toml` 的叶子子目录不算方案（扫描时直接跳过） |
| 用户设置 | 顶层方案目录里的 `config.toml`：`wubi\config.toml` 记五笔选项；`shengbi\config.toml` 记分组显示名 `name` 与当前子方案 `scheme` |
| 码表 | 方案文件 `[Shape] Table` 指的 TSV（缺省 `table.tsv`），相对叶子方案目录；`banks\*.tsv` / `*.txt` 并进来一起当码表读 |
| 导入词库 | 叶子方案目录的 `banks\`：设置页“导入词库…”放进去的额外词表，跟 `table.tsv` 合并（同一编码按权重排）；移除挪进 `banks\removed\` |
| 学习用户词 | 安装目录 `WordBank\ShapeCode\<叶子方案 id>\user-words.tsv`：按叶子方案分家，各学各的；旧版共享的 `%APPDATA%\CloudIME\user-shape-words.tsv` 启动时按方案复制一份并改名 `.legacy` |
| 一级简码 | 方案文件 `[Shape] LevelOne` 指的 TSV（缺省 `level1.tsv`），文件不在就是没有一级简码 |
| 当前方案 | 根目录 `use_input_scheme.cfg` 只记 `scheme = wubi` / `scheme = shengbi`；声笔选的子方案记在 `shengbi\config.toml` 的 `scheme` |
| 缺省方案 | 根 `.cfg` 没写 / 指不到时取顶层目录名升序第一个可用方案并重建；分组子方案没写 / 指不到时取第一个可用子方案并写回 `shengbi\config.toml` |
| 旧版迁移 | 根下旧的 `shengbi-feidan\` / `shengbi-feitian\` 自动搬进 `shengbi\`；根 `.cfg` 里旧选项搬到 `wubi\config.toml`，根 `.cfg` 只保留 `scheme`，旧的 `shengbi-feidan` 自动改成 `shengbi` + 子方案 |
| 数据许可 | `wubi\NOTICE.md` / `cangjie\NOTICE.md` 记码表来源与改动，各自许可证全文随方案目录一起装进安装包（五笔 MIT、仓颉主表 MIT、尾锚 LGPL-3.0、短语为内部词库派生） |

```text
InputSchemes/ShapeCode/
  use_input_scheme.cfg      scheme = wubi
  wubi/
    config.toml             五笔用户设置（见下表）
    scheme.toml
    table.tsv
    banks/                  导入的形码词库（*.tsv / *.txt；optional）
    level1.tsv
  shengbi/
    config.toml
      name = "声笔输入"
      scheme = "shengbi-feidan"
    shengbi-feidan/
      scheme.toml
      table.tsv
      extended.tsv
      reverse.tsv / strokes.tsv / hints.tsv
      NOTICE.md
    shengbi-feitian/
      scheme.toml
      table.tsv
      extended.tsv
      reverse.tsv / strokes.tsv / hints.tsv
      NOTICE.md
  cangjie/                  仓颉五代：scheme.toml / config.toml / table.tsv / stem.tsv / phrases.tsv /
                            quick-table.tsv / quick-phrases.tsv /
                            NOTICE.md / LICENSE-Cangjie5-MIT.txt / LICENSE-rime-cangjie-LGPL-3.0.txt
```

`config.toml` 是标准 TOML，键名小写、大小写不敏感读取；布尔写成 `true` / `false`（旧的 `on` / `off` 字符串仍认）：

| 文件 | 键 | 缺省 | 说明 |
|---|---|---|---|
| `shengbi/config.toml` | `name` | 目录名 | 分组在设置页“方案”下拉里显示的名字（仓库带 `声笔输入`） |
| `shengbi/config.toml` | `scheme` | 第一个可用子方案 | 当前声笔方案：`shengbi-feidan` / `shengbi-feitian` |
| `cangjie/config.toml` | `mode` | `standard` | 仓颉模式：`standard` 标准仓颉 / `quick` 速成仓颉（设置页单选按钮组写入） |
| `cangjie/config.toml` | `extended_chars` | `false` | 包括扩展区字符（标准 / 速成共用） |
| `cangjie/config.toml` | `z_auto_learn` | `false` | Z 模式自动造词（仓颉；按仓颉造词规则写入当前标准 / 速成用户词） |
| `cangjie/config.toml` | `z_auto_learn_weight` | `2000` | Z 模式自动造词权重（10–65535） |
| `wubi/config.toml` | `mixture_input` | `false` | 英文混输 |
| `wubi/config.toml` | `unique_commit` | `true` | 四码唯一时自动上屏 |
| `wubi/config.toml` | `fifth_key_commit` | `true` | 第五码顶字上屏 |
| `wubi/config.toml` | `remaining_codes` | `true` | 在候选项显示剩余编码 |
| `wubi/config.toml` | `z_auto_learn` | `false` | Z 模式自动造词 |
| `wubi/config.toml` | `z_auto_learn_weight` | `2000` | Z 模式自动造词权重（10–65535） |
| `wubi/config.toml` | `key_map_reference` | `off` | 键位映射参考：`off` / `hotkey` / `always`（仓库样例带 `always`） |
| `wubi/config.toml` | `key_map_hotkey` | `ctrl+f1` | 键位映射参考组合键 |

WordBank/ShapeCode/ 里是学习到的用户词（不在方案目录）：

```text
WordBank/ShapeCode/
  wubi/user-words.tsv
  shengbi-feidan/user-words.tsv
  shengbi-feitian/user-words.tsv
  cangjie/user-words.tsv           标准仓颉
  cangjie-quick/user-words.tsv     速成仓颉（与标准仓颉分开，互不串词）
```

## 2. `scheme.toml`

```toml
[Info]
Name = "五笔86"
Version = "1.0"
Author = "极点五笔社区数据 / 云朵输入法"

[Shape]
Table = "table.tsv"
LevelOne = "level1.tsv"
Roots = "roots.tsv"
MaxCodeLength = 4

[Options]
MixtureInput = true
UniqueCommit = true
FifthKeyCommit = true
KeyMap = true
PhraseAbbreviation = true
```

| 节 / 键 | 必填 | 类型 | 说明 |
|---|---|---|---|
| `[Info] Name` | 是 | 字符串 | 方案名（设置页 / 日志显示） |
| `[Info] Version` | 是 | 字符串 | 方案版本（只记录，暂无迁移逻辑） |
| `[Info] Author` | 否 | 字符串 | 作者 |
| `[Shape] Table` | 否 | 字符串 | 码表文件，相对方案目录；缺省 `table.tsv` |
| `[Shape] LevelOne` | 否 | 字符串 | 一级简码表，相对方案目录；缺省 `level1.tsv` |
| `[Shape] Roots` | 否 | 字符串 | 字根表（键位映射参考用），相对方案目录；缺省 `roots.tsv` |
| `[Shape] RootsPua` | 否 | 字符串 | PUA 字根表（配字根字体用），相对方案目录；缺省 `roots_pua.tsv` |
| `[Shape] RootFont` | 否 | 字符串 | 可选的字根字体文件，相对方案目录；不写 / 文件不在 = 没有字根字体 |
| `[Shape] RootFontFamily` | 否 | 字符串 | 字根字体的字族名；缺省 `云朵字根`。只在该字体里找，不装系统字体 |
| `[Shape] MaxCodeLength` | 否 | 整数 | 最长编码长度，1–10；缺省 4（五笔 4 键） |
| `[Shape] CodeAlphabet` | 否 | 字符串 | 合法编码字符集；缺省 `a-z`。码表校验与输入层都用它 |
| `[Shape] ZModes` | 否 | bool | 是否启用 `z` 开头 z 模式；缺省 `true`（五笔、仓颉）；声笔写 `false` |
| `[Shape] Wildcard` | 否 | bool | 是否把非开头的 `z` 当通配一位；缺省 `true`（五笔）；仓颉与声笔写 `false`（仓颉的 `z` 仍是编码字母） |
| `[Shape] CandidateDedup` | 否 | bool | 前缀候选是否按文字去重；缺省 `true`（仓颉设 `false`，同一字多码全保留） |
| `[Shape] PhraseEncoding` | 否 | 字符串 | 造词规则：`cangjie5` 标准仓颉 / `quick5` 速成仓颉，空 = 无 |
| `[Shape] Sentence` | 否 | bool | 仓颉连续输入无前缀命中时按单字码自动组句；缺省 `false` |
| `[Shape] Stem` | 否 | 字符串 | 仓颉尾锚表（`文字<TAB>尾锚码`），缺省不加载；文件不在就退回普通末码造词（速成不使用） |
| `[Shape] Phrases` | 否 | 字符串 | 可选短语码表，跟主码表一起解析（仓颉自动造词生成） |
| `[Quick]` | 否 | 节 | 速成仓颉的覆盖项：`Table` / `Phrases` / `MaxCodeLength` / `CodeAlphabet` / `CandidateDedup` / `PhraseEncoding`；未写的键沿用 `[Shape]` |
| `[Options] CangjieMode` | 否 | bool | 支持“仓颉模式”单选（标准仓颉 / 速成仓颉）；`config.toml` 的 `mode` 只在支持时生效 |
| `[Shape] DigitsAsCode` | 否 | bool | 组句时数字键优先作为编码；缺省 `false` |
| `[Shape] NamePlate` | 否 | bool | 形码 V 模式是否接 `v#` / `v@`；缺省 `true` |
| `[Shape] PinyinVModeShortcuts` | 否 | bool | 形码 V 模式的日期 / 时间用拼音 `rq/sj/xq/xz`；缺省 `false`（五笔用五笔全码） |
| `[Options] MixtureInput` | 否 | bool | 支持“英文混输”这一项（五笔特有；没写 = 不支持） |
| `[Options] UniqueCommit` | 否 | bool | 支持“四码唯一时自动上屏”（五笔特有） |
| `[Options] FifthKeyCommit` | 否 | bool | 支持“第五码顶字上屏”（五笔特有） |
| `[Options] KeyMap` | 否 | bool | 支持“键位映射参考”（辅助窗口画字根） |
| `[Options] EnglishCorrection` | 否 | bool | 支持形码混输时的“英文纠错”（五笔特有） |
| `[Options] RemainingCodes` | 否 | bool | 支持“在候选项显示剩余编码”（五笔特有） |
| `[Options] ZModeAutoLearn` | 否 | bool | 支持“Z 模式（临时拼音）自动造词”（五笔与仓颉声明） |
| `[Options] PhraseAbbreviation` | 否 | bool | 支持五笔的长码缩写（前 3 + 末字母）；缺省关，仅五笔方案打开 |
| `[Options] ExtendedChars` | 否 | bool | 支持“包括扩展区字符”开关（仓颉五代）；缺省关，关时只显示 CJK 基本区字符 |

- 节名、键名**大小写不敏感**（`[info]` / `name` 也认）。
- `Name` / `Version` 缺失、`MaxCodeLength` 不是 1–10 的整数、码表读不出来或一条能用的条目都没有 → 该方案读不出来
  （日志记原因；设置页红字列出）。一个方案读不出来不影响别的方案，最坏情况退回全键拼音。

## 3. 码表与一级简码

### 3.1 `table.tsv`

一行一条，三列，UTF-8（容忍 BOM，LF / CRLF 都行）：

```text
编码<TAB>文字<TAB>权重
wqvb	你好	20
wqvb	您好	10
ggll	一	20
```

- **编码**：`CodeAlphabet` 内的字符（缺省小写 `a`–`z`），长度 1–`MaxCodeLength`；集合外 / 超长 / 空编码的行跳过并记一条 `warn`。
- **文字**：单字或词组，空的行跳过。
- **权重**：非负整数，越大越靠前；不写按 `1`；不是整数跳过。
- `#` 开头的行与空行忽略。
- 单字与词组共用一张表：五笔的一级 / 二级 / 三级简码与全码就是同一批字的多个编码。
- **权重是固定的**：纯五笔的候选只按这张表的权重排，用户选择、学习、软件默认词库都不改变它。

**当前码表**：`wubi/table.tsv`，89,250 行（单字 26,601 行、词组 62,649 行；不同编码 77,168 个；
编码长度 1 位 50 / 2 位 656 / 3 位 5,426 / 4 位 83,118；权重 5–890）。
来源 `KyleBing/rime-wubi86-jidian` 的 `wubi86_jidian.dict.yaml`（极点五笔主词库）；上游按 MIT 发布
（Copyright (c) Kyle Bing），版权与许可全文随方案目录分发，见 `wubi/NOTICE.md` 与 `wubi/LICENSE-wubi86-jidian.txt`。

### 3.2 `level1.tsv`

一行 `键<TAB>字`，25 行（`a`–`y`；**`z` 是通配键，不占一级简码**）：

```text
g	一
f	地
w	人
```

- 单键输入时，一级简码**永远排第一**（哪怕码表里同前缀的词权重更高），右侧画 `[①]` 角标
  （`Candidate::auxiliary = "①"`，与 z 模式反查码同一套渲染）。
- 一级简码的字如果也在码表里命中，去重时只留第一条（一级简码）。
- 选了它只消耗这一个键（`syllables = [键]`）。
- 格式不对的行跳过并记 `warn`；重复写同一个键时后写的顶上。

### 3.3 `roots.tsv`（键位映射参考的字根）

一行 `键<TAB>字根 字根 …`，按 86 版字根表把每个键上的字根尽量收全（不是只收代表字根），
键名在前、其余按口诀顺序：

```text
g	王 龶 一 五 戋
f	土 士 二 干 十 寸 雨
```

- **用理论字根，不用整字**：Q 写 `勹` 不写 `勺`、R 写 `龵`（看头）、I 写 `⺍`（兴头）、U 写 `丬`（两点）、
  G 写 `龶`（青头）、L 写 `罒`、R 写 `⺁`（反去又）、Y 写 `㇏`（捺）、T 写 `𠂉`（卧人）、Q 写 `𠂊`（然左上）
  —— 有码位的直接抄，没有的用同形字/部首；
- 借用同形假名的：`コ`（左框）、`マ` / `ス`（C）、`ク`（Q）；两竖写 `Ⅱ`；
- 还有几个字根 Unicode 里没有现成的理论字形（礻 衤 去右下的点、鱼 无尾、豕 去顶横、羊 去两点、
  氏 无七、母 无心、舟 去顶撇、丘 去底横、牛 去竖、兰 去下两横），它们靠 §3.4 的字根字体削笔画得到；
  没有字体时退回 `roots.tsv` 里的整字；
- 键位映射参考的三排键盘里，每格左上角是键、下面**最多 3 行、每行最多 4 个字根**（字根之间不空格）；
- `z` 固定显示“通配”；
- 文件可由用户直接改；改完在设置页点“应用方案”或重启输入法服务。

### 3.4 字根字体（PUA）

字根用普通汉字画时，字形受界面字体影响，也装不下“不是整字”的字根。想固定字形时，方案可以自带一份
**只给字根用**的字体 —— 仓库里的五笔方案就是这么做的：

```toml
[Shape]
Roots = "roots.tsv"
RootsPua = "roots_pua.tsv"
RootFont = "zigen.ttf"
RootFontFamily = "云朵字根"
```

- `roots_pua.tsv` 一行 `键<TAB>码位 码位…`（十六进制，`E001` 或 `U+E001`，只认 BMP 私用区 `E000`–`F8FF`），
  顺序与 `roots.tsv` 对应；
- 字体按文件**私有加载**（`FontLibrary::with_fonts_and_extras`），不装进系统、不改注册表；只给字根那一层换字族，
  键、拼音、候选词都不受影响；
- 回退规则：没写 `RootFont`、文件不在、字体解析失败（字族名对不上）、或 `roots_pua.tsv` 一个能用的键都没有
  → 退回 `roots.tsv` 的普通汉字，不会出现空白格；
- `zigen.ttf` 是**更纱黑体 SC Regular**（Sarasa Gothic，SIL OFL 1.1）的子集派生字体：收了 25 键上的
  全部字根（164 个字形）。
  选黑体是因为字根字号只有 7.5px，楷体在这个尺寸下发虚；字族改名“云朵字根”（避开 OFL 的保留字体名
  `Source` 等），许可证见同目录 `OFL.txt`；
- 其中 12 个字根不是整字，生成时用**圆头擦除**去掉多余笔画：沿笔画中心线擦一条两头是半圆的“胶囊”
  （`SHAPES` 里的 `erase`），斜笔、弯笔画出来是圆弧收口；只有“夹在两条竖画之间的横”还用矩形切
  （`cut`，圆头在那种接缝处反而会啃出尖角）。具体是 `礻` `衤` 去掉右下角的点、`鱼` 去尾横、`豕` 去顶横、
  `羊` 去上面两点、`氏` 去右下的“七”、`母` 去两点与中间一横、`舟` 去顶撇、`丘` 去底横、
  `兰` 去下面两横；`艮` 去掉上部“日”字结构；`牛` 去中竖用三段矩形切（切边压在两条横的边上，横不会被啃出缺口）；
  Q 的“流右下角”是**裁**出来的（`keep` 矩形 + `fit` 放大居中）——它右竖带钩，跟 `川` 不同；
- 重新生成（改了 `roots.tsv` 或要换源字体）：`uv run tools/root-font/gen_roots_font.py --source <OFL 字体>`，
  它按 `roots.tsv` 的顺序编号、削字形、写字体与 `roots_pua.tsv`；`--preview` 另存一张对照图。
  **`SHAPES` 里的矩形坐标是按更纱黑体量的**，换源字体（比如换回楷体、或换字重）要重新量一遍。

### 3.5 第三方字根字体

来源 / 许可不明的字根字体（例如 `HeiTiZiGen.ttf`）**不入库、不随安装包**：需要的用户自己放进
`InputSchemes/ShapeCode/<方案>/`，并在 `scheme.toml` 里填 `RootFont` / `RootFontFamily`。
自带字体时必须自己确认许可允许随方案分发，并附上许可证。

## 4. 查询

### 4.1 纯五笔

敲 1–4 键都拿**已经敲的整串**当前缀，命中码表里以它开头的编码（`Core` 的 `shape::Table::candidates`）：

1. 前缀范围靠二分定位（条目按编码升序、同码按权重降序存）；
2. 同一页里按**文字去重**：一个字 / 词在好几个编码下命中（`工` 有 `a` / `aaa` / `aaaa`）只留一条 ——
   优先权重高的，权重相同取**源文件里靠前的**（一级简码通常在前）；
3. 候选排序：**单字优先**（单字全部排在多字词前）→ 组内权重降序 → 编码短者优先 → 源文件顺序；
4. 最多回 `SHAPE_MAX_CANDIDATES = 500` 条（一键的前缀能命中几千条，够翻很多页了）。
5. **单键先放一级简码**（§3.2）；英文混输开着时再在中文候选后面追加英文词（§4.4）。

`[Shape] DigitsAsCode = true` 的方案（声笔飞单 / 飞天）把数字作为编码字符，普通数字键直接进入编码；壳层用
`Ctrl+数字` 选择并上屏对应候选，不走杀词路径。

### 4.2 通配键 `z`

> 通配（本节）只适用于 `[Shape] Wildcard = true` 的方案（五笔）；z 模式（§4.3）适用于 `[Shape] ZModes = true` 的方案（五笔与仓颉）。仓颉写 `ZModes = true`、`Wildcard = false`：`z` 开头进 z 模式，非开头的 `z` 仍是普通编码字母、不作通配（仓颉码表里有含 `z` 的扩展区 / 兼容区码）。声笔两项都写 `false`，`z` 是普通编码键，不进 z 模式、不当通配。

- 编码中间 / 末尾的 `z` 是**通配一位**：`fc*s` 命中 `fccs` / `fcis` 等以 `fc` 开头、第四位是 `s` 的编码。
  只通配一位，不能“零位或多位”；模式比编码短时仍按前缀算（`aaa*` 能命中 `aaaa`）。
- 拼音行里 `z` 显示成 `*`（`fc*s`），上屏匹配用 `*`；原始按键照旧是 `z`。
- 纯五笔的 `z` 不参与英文混输匹配（那串是在查码表，不是在打英文）。
- **第一个键**就是 `z` 时进 z 模式（§4.3），所以想通配第一位得先打别的键。

### 4.3 z 模式：临时拼音 + 反查码

`z` 后面是一段临时拼音（`zyunduo`），五笔与仓颉（标准 / 速成）共用：

1. `z` 后面的字母交给**普通拼音引擎**（软件默认词库、用户词库、第三方词库、短语库都在这一条路上）；
2. 每条中文候选右侧标上它的**当前方案完整码**（五笔 `云朵 [fcms]`；仓颉标准 / 速成码，`zxianggang` → `香港 [haetu]`；
   `[...]` 用来源角标那套字体与颜色，与候选之间隔一个空格）。完整码取该文字最长的编码（五笔 `的` → `rqyy`，
   不是一级简码 `r`；仓颉按当前标准 / 速成码表；简体 / 繁体转换后按最终显示字形重查仓颉码）；
   表里没有这个文字（用户词、第三方词、英文词）就不标；
3. 拼音行显示敲的原文（`zyunduo`），不插 `'`、不把前导 `z` 换成 `*`；
4. 选词**整段上屏**（`z` 开头的整串都被吃掉），不留下前导 `z`；
5. z 模式不做四码唯一 / 第五码顶字（它本来就不是五笔编码）；仓颉关闭扩展区时临时拼音候选也按基本区过滤；
6. 仓颉的第一个键 `z` 进入 z 模式，因此原码表里 `z` 开头的兼容区 / 部首类编码让位给 z 模式（扩展区默认关闭时本来就不可见）。

z 模式反查码只在这种候选上填（`Candidate::auxiliary`）；纯五笔的剩余编码是另一个开关（§4.5），两者不会同时出现。

### 4.4 英文混输

`wubi/config.toml` 的 `mixture_input`（缺省 `false`）开着时，**纯五笔**的候选后面再追加以敲的键匹配的英文词：

- 整段英文词 + 前缀补全，大小写跟着敲的走；
- `[input] english_correction` 对这里同样生效：关闭只查精确词与前缀补全，基本档用误拼表补常见拼错，
  强化档再按编辑距离补一次；
- 词表是用户个人英文词 + 随包英文词表（与拼音“中英混输”同一份）；
- 英文候选**追加在五笔候选之后**，不参与五笔权重排序；
- 通配码（含 `z`）不掺英文。

### 4.5 在候选项显示剩余编码

`wubi/config.toml` 的 `remaining_codes`（缺省 `true`；只有 `[Options] RemainingCodes = true` 的方案生效）
开着时，纯五笔的中文候选在完整编码比已敲前缀长时带上剩余编码：

- 例：云朵的编码是 `fcms`，敲 `fc` 时候选显示 `云朵 [ms]`；
- `[ms]` 与 z 模式反查的 `[fcms]` 用同一套来源角标字体与颜色，和候选之间隔一个空格；
- 已敲满完整编码、通配码 / z 模式、或者用户词没有更长编码时不显示；
- 这个开关走方案目录的 `config.toml`，不进根 `use_input_scheme.cfg` 与全局 `config.toml`。

### 4.6 Z 模式自动造词

方案目录 `config.toml` 的 `z_auto_learn`（缺省 `false`；只有 `[Options] ZModeAutoLearn = true` 的方案生效，
五笔写 `wubi/config.toml`，仓颉写 `cangjie/config.toml`）开着时，在 z 模式（临时拼音）上屏的中文词语会加入
本方案的形码用户词库：

- 只处理**两个汉字及以上**的词语；单字不造（码表里本来就有）；
- 词语在当前方案码表里已经存在（`Table::code_of` 能查到）时不重复造词；
- 不存在时按当前方案的造词规则算码：五笔按五笔词组规则（二字词各取前两码、三字词 1+1+2、四字词各取一码、
  五字及以上取前三字 + 末字第一码）；仓颉按 `Table::encode_cangjie_phrase`（标准仓颉或速成，多码字会给出多条词码）；
  任一个字没有编码就放弃；
- 权重用 `z_auto_learn_weight`（10–65535，缺省 2000），写入该方案的用户词库（标准仓颉 / 速成分开存）；
  上屏仍走普通拼音的消耗路径。

### 4.7 逐字输入模式（`/` 逐字选）

五笔进入逐字输入模式后按单字编码逐字输入（`Table::supports_character_input()`；声笔不支持）：

- `shape_character_segment` 把作用域切成每字最多 4 个码位（字母或 `;` 空码）的码段：
  满 4 个码位自动进入下一字，`'` 手动结束当前字；`;` 只占位、不进入实际查询编码；
- `query_shape` 只用当前码段查单字候选（过滤多字词、禁用一级简码、跳过用户词 / extended / 英文混输 / 提示）；
- 选中候选时 `consumed_by` 只消耗当前码段（含 `;` 与后面的 `'`），空格 / 数字走正常 `commit_index`，
  还有下一段时留在组句，整段选完一起上屏；
- `marked_parts` 把当前码段标成 `Typed`、后续码段标成 `Rest`（角标色）；
- 开启 `character_input_word` 时，整段选完后 `create_character_word` 按五笔词组规则算码，
  未在静态码表里的文字以 `shape_z_auto_learn_weight`（“Z 模式自动造词权重”，缺省 2000）收进形码用户词库。

### 4.8 仓颉五代（标准仓颉 / 速成仓颉）

`cangjie/` 是第五代仓颉方案（Jackchows `Cangjie5.txt` 一般排序，简体繁体共用；`table.tsv` 132,440 行 / 103,601 字，同一字多码全部保留；扩展区默认过滤）：

- **模式**：`cangjie/config.toml` 的 `mode`（设置页“仓颉模式”单选按钮组：标准仓颉 / 速成仓颉；`[Options] CangjieMode = true`）。`load` 按模式选 `[Shape]` 或 `[Quick]` 的码表与配置；切换模式时用户词分开存（标准 `cangjie\user-words.tsv`，速成 `cangjie-quick\user-words.tsv`）；
- **按键与 z 模式**：`a`–`z` 字母是编码键（`x` = 難、`z` = 符 / 重）；`ZModes = true`、`Wildcard = false`，第一个键 `z` 进 z 模式（临时拼音 + 仓颉反查码，标准 / 速成共用），非开头的 `z` 仍是普通编码键、不作通配（`z` 开头的兼容区 / 部首码让位给 z 模式）；标准最长 5 码，不启用五笔的一级简码 / 四码唯一 / 第五码顶字 / 逐字输入模式；`[Options] ZModeAutoLearn = true`（Z 模式自动造词按仓颉造词规则写入当前标准 / 速成用户词）；
- **扩展区开关**：`cangjie/config.toml` 的 `extended_chars`（设置页“包括扩展区字符”，缺省关；`[Options] ExtendedChars = true`），标准 / 速成共用。关闭时只显示 CJK 统一表意文字基本区（U+4E00–U+9FFF）的候选，单字查询、用户词、短语和自动组句都过滤；打开后包含扩展 A–J、兼容区等全部字符（码表始终完整加载，开关只影响输出）；
- **多码字符**：标准模式 `CandidateDedup = false`，`Table::candidates` 与 `query_shape` 都不按文字去重（`髮` 的 `shike` / `shikk` 在 `shik` 下出两条）；速成按“码 + 字”去重后设 `CandidateDedup = true`；
- **简繁输出**：简体模式沿用 T2S 把繁体候选转简体；繁体模式跳过“先 T2S 再 S2TW”的归一，码表原有繁体字形直接保留（`髮` / `發`、`裡` / `裏` 不再经简体合并），只有简体候选走 S2TW 转繁体；原有繁体候选不写入 `traditional_map`，自动造词按原字形算码保存；
- **自动造词**（`shape/cangjie/`）：标准模式 `encode_cangjie_phrase` 按 Rime Cangjie5 公式编码 2–10 字词（2 字 `AaAzBaBbBz`、3 字 `AaAzBaBzCz`、4–10 字 `AaBzCaYzZz`），排除 `x` / `z` 开头的单字码，多码字组合去重后最多 32 个；`stem.tsv` 给包围结构字提供尾锚（`'` 前的码是尾码）；`phrases.tsv` 由现有云朵中文词库预编码生成（2–10 字、权重 ≥ 1000、最多 10 万词），上屏多字词时按同一规则写形码用户词（权重 1000）；
- **自动组句**：普通前缀查表没有命中时（例如连续输入超过 5 码），`Table::cangjie_sentences` 按 1–5 码单字切片做 DP，优先段数少、其次权重和，拼出整句候选（`CandidateKind::Chinese`，占满整段输入；上屏后整句按造词规则收进用户词）；
- **许可**：主码表 Jackchows Cangjie5（MIT）；尾锚表 Rime `cangjie5.stem.dict.yaml`（独立数据文件，保留 LGPL-3.0 全文）；短语表与速成派生表为内部词库 / 主表派生；见 `cangjie/NOTICE.md`。

**速成仓颉**（对齐新速成 / Rime `quick5`，从现有 `table.tsv` 派生）：

- **码表**：`quick-table.tsv` 126,218 条 / 103,601 字。规则 `quick_code`：1–2 码保持原样，`z` 开头的符号码不归约，其余取首码 + 尾码；同一字的相同速成码去重；单字权重取云朵中文词库单字字频（没有记录为 1），按权重排序，`Table::candidates_filtered` 在速成模式下再优先精确命中（敲完 1 码先出单码字）；
- **短语表**：`quick-phrases.tsv` 114,808 条 / 92,850 个 2–5 字词（`MaxCodeLength = 10`）。每字取速成码拼接；单码字后面同时给出带 `'` 分隔（如 中国 `l'wi`、日月 `a'b`）和不带分隔（`lwi` / `ab`）两种写法；`PhraseEncoding = "quick5"` 的自动造词返回同样两种写法；
- **单码分隔符**：速成模式 `CodeAlphabet` 收 `;` / `'`（`ZModes=false`、`Wildcard=false`、`CandidateDedup=true`）。输入归一化把 `;` / `'` 都换成 `'`，去掉开头、连续重复和末尾的分隔符（`l;wi` → `l'wi`；末尾 `a;` 忽略分隔符）；组句 DP 按 `'` 强制分段，分隔符不能跨段；Server 里速成的 `;` / `'` 只在组句时进缓冲区、组句前仍是普通标点，仓颉不做声笔组合变换；原样上屏丢掉分隔符；
- **用户词 / 简繁 / 扩展区**：与标准仓颉共用家族逻辑（扩展区过滤、简体 T2S、繁体保留原字形），用户词存 `WordBank\ShapeCode\cangjie-quick\user-words.tsv`，跨模式不串词；
- **自动组句**：速成按 `'` 分段后按单字码（速成模式最长 2 码，z 符号码原样保留）做同样的 DP，候选占满整段输入。

## 5. 上屏与学习

- 纯五笔候选是 `CandidateKind::Chinese`，`syllables` 只有一项：候选命中的那条完整编码
  （前缀命中时按“音节是敲的键的前缀”对齐，整段敲的键都会被吃掉）；一级简码的 `syllables` 是那一个键。
- z 模式候选保留拼音引擎给的来源（中文 / 整句 / 英文）；`consumed_by` 在 z 模式下只消耗**候选覆盖的那几个音节**
  （拼音串去掉前导 `z` 之后对齐），剩下的拼音留在缓冲区继续按拼音匹配（`zyun'duo'shu'ru'fa` 选“云朵”
  只吃 `zyun'duo`）。会话记在 `Engine` 的 `z_session` 上：选中后余下的串没有 `z` 前缀了，仍算 z 模式，
  直到组句清空（上屏 / Esc）。
- 选中、空格 / 数字上屏、退格撤回、已选文本拼成组句、输入日志与统计都复用现有路径。
- **五笔候选只按静态权重排**：`Learner` 的选择次数不参与形码排序；纯五笔也不自动造用户词
  （形码的“音节”是编码，不能拿它造带拼音读音的词）。四码唯一 / 第五码顶字见 §6。

## 6. 自动上屏（`wubi/config.toml` 的两个开关）

这三个开关（英文混输 / 四码唯一 / 第五码顶字）是**五笔特有的能力**：方案要写 `[Options]` 里对应项
才会出现在设置页、运行时也才生效。仓颉 / 声笔没写就不显示这些开关（设置页换成那个方案自己的设置项），
`config.toml` 里就算留着 `true` 也不会偷偷生效（`current_options()` 按方案能力位清掉）。

| 键 | 缺省 | 说明 |
|---|---|---|
| `unique_commit` | `true` | **四码唯一时自动上屏**：敲满 `MaxCodeLength`（五笔 4）且候选只剩一条，直接上屏，不用再按空格 |
| `fifth_key_commit` | `true` | **第五码顶字上屏**：敲满 4 码后再按一个字母，先把当前首选上屏，再把这个字母当新一段编码 |

- 英文混输开着时，**第五码顶字会被跳过**（第五个字母可能还是英文词的一部分），即使 `fifth_key_commit = true`。
- 4 码没有候选时第五码不顶任何东西，只把这 4 个无效编码丢掉、第五码重新起一段。
- 两项都只在**纯五笔**下生效（z 模式不算）。

## 7. 与拼音方案的边界

`Engine::query_inner` 的顺序：英文模式 → 双键拼音 → **形码（z 模式 / 纯五笔）** → 表达式 / 英文直输 / 全拼。

- 形码与双键拼音不会同时挂（`[input] input_schemes` 只有一个值）；都挂着时双键拼音优先。
- `Engine::expression_mode` 见到形码码表返回 `false`；`v` 是普通编码键。
- 拼音行显示**敲的编码原文**：Shift / Caps Lock 敲的大写按原样显示，匹配按小写算；通配 `z` 显示成 `*`。
- 逐字输入模式（`/` 逐字选）：全 / 双拼按音节；形码里只有五笔（固定 4 码）支持逐字，声笔输入由
  `Router::character_input_supported` 按 `Table::supports_character_input()` 挡掉（`/` 仍是普通按键）。
- 简拼、模糊音、整句转换、辅助码与键位映射参考都不参与纯五笔查询；
  软件默认词库 / 用户词库 / 第三方词库 / 短语库只在 z 模式下使用。
- 本地模型只作用于拼音查询：纯五笔不接（码表顺序固定），z 模式仍是拼音查询，模型照常生效。

## 8. 设置页

“输入 → 输入方案 = 形码输入”那块面板：

- **方案**下拉：列 `InputSchemes\ShapeCode\` 下的顶层方案（`wubi` → 五笔86、`shengbi` → 声笔输入、`cangjie` → 仓颉五代；
  顶层目录没有 `scheme.toml`、子目录有 `scheme.toml` 的是分组方案）；读不出来的红字列原因。
  选中写根 `use_input_scheme.cfg` 的 `scheme` 行；下面有 `[刷新方案] [应用方案] [打开方案目录]`。
- **声笔方案**下拉：选中分组方案“声笔输入”时出现，列 `shengbi\` 下含 `scheme.toml` 的子目录
  （声笔飞单 / 声笔飞天），选中写 `shengbi\config.toml` 的 `scheme`。
- **方案自己的设置项**按当前叶子方案 `scheme.toml` 的 `[Options]` 生成：仓颉显示**仓颉模式**单选（标准仓颉 / 速成仓颉，写 `cangjie\config.toml` 的 `mode`，能力位 `CangjieMode`；切换后自动触发服务重读码表）、**包括扩展区字符**开关（`extended_chars`，标准 / 速成共用）与 **Z 模式自动造词**（`z_auto_learn` / `z_auto_learn_weight`，能力位 `ZModeAutoLearn`，按仓颉造词规则收进当前标准 / 速成用户词）；五笔显示**中英文混合输入**（`mixture_input`）、
  **英文纠错**（`EnglishCorrection`，复用 `[input] english_correction`）、**四码唯一时自动上屏**
  （`unique_commit`）、**第五码顶字上屏**（`fifth_key_commit`）、**在候选项显示剩余编码**
  （`remaining_codes`，缺省开）五个开关，中英文混合输入开着时第五码顶字置灰；
  另外还有 **启用键位映射参考**（`key_map_reference`）与**组合键**（`key_map_hotkey`）两项 ——
  辅助窗口画每个键的代表性字根。这些用户选项都写顶层方案目录的 `config.toml`（五笔是 `wubi\config.toml`）。
  没声明 `[Options]` 的方案只显示方案信息与按钮。
- 字根窗口复用双键拼音的辅助窗口：三排键盘、`asdfghjkl` 第二排没有 `;`、没有零声母表；
  格子里字根从键位下面开始排，字号比韵母小一档；`Z` 格写“通配”。
- 改完点“应用方案”，设置页把 `input_schemes` 原样再写一遍，Server 顺着配置热加载重读码表与开关。

## 9. 还没做

- **字根提示**：`wubi86_chaizi.txt` 的拆字列可以做成候选右侧的字根提示（需要 `HeiTiZiGen.ttf`）。
- **五笔扩展 / 用户码表**：`wubi86_jidian_extra.dict.yaml`（877 条 emoji / 网络词）与用户自定义
  五笔词没有并进方案目录；现在纯五笔只认 `table.tsv`。
- **仓颉**：五代标准 / 速成单字 / 多码保留 / 自动造词 / 自动组句 / 单码分隔符已完成（§4.8）；三代码表、增广模式开关、字根键位图与更多 Rime 快打模式尚未做。
