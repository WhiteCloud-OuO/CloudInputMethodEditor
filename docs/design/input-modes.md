# v / u / i 模式（2026-10-19）

这三个模式都从中文输入状态进入；`v` 是表达式，`u` 是符号快速输入、`u@` 拆字与 `u#` Unicode 码点输入（十进制或 `0x` 十六进制），`i` 是脚本启动器。

## 进入方式

| 输入方案 | 进入方式 |
|---|---|
| 全键拼音 | 组句开始前直接按 `v` / `u` / `i`；`Ctrl+Alt+V` / `U` / `I` 也可进入 |
| 双键拼音、形码等非全拼 | `Ctrl + Alt + V` / `U` / `I`（TSF 保留键，脚本抢不走） |

全拼的 `u` / `i` 只有在**空组句**时进对应模式；已经在组句里（例如 `nu`）仍按普通拼音处理。
`Ctrl+Alt+U` / `V` / `I` 由 TSF `PreserveKey` 送到 Server，Server 也只从空组句进入；非全拼的 v 模式
由 `Engine::start_expression` 显式强制表达式前缀，不受双键拼音“`v` 是按键”的影响。
双拼下 `i` 是声母键，不直接进 i 模式；i 模式只由 `Ctrl+Alt+I` 进入。i 模式期间不显示键位映射参考，
也不把缓冲区当拼音查询。全拼没有双拼键位映射参考，i 模式不额外处理它。
中英混输的英文词仍然从模式前缀开始匹配：`v` 模式打 `very`、u 模式打 `undo`、i 模式打 `input`。

**被别的程序占用时**：`Ctrl+Alt+U/I/V` 可能在到达 TSF 之前就被全局钩子吃掉（有道词典的取词就占过 `Ctrl+Alt+V`），
`PreserveKey` 对此无能为力；DLL 在 `eats_key` 里对 `Ctrl+Alt` 的 U/I/V 兜了一层（**只认不带 Shift 的组合**），
这样即使保留键没生效也能送到 Server。
**不要**用 `RegisterHotKey` 或键盘钩子去抢：全局热键会把组合键从别的程序手里彻底夺走、且不分输入法开关场景，
LL 钩子则要 UI 线程消息循环、在提权窗口里收不到按键、还容易被安全软件判为风险行为。

`v` 模式当前内置：算式 / 数字转换、`vrq` / `vsj` / `vxq` / `vxz` 的日期 / 时间 / 星期 / 现在候选、
`v@` 车牌（`data/plates.qj`，`cloudime_plate::PlateTable`）、`v#` 取名（`data/姓氏大全.tsv`、
`data/名字大全.tsv`，`cloudime_core::name::NameTables`），以及拼音串只有一个 `v` 时的 V 模式说明窗口
和只输入 `v` 时按 `Tab` 进入高级数学计算界面的说明窗口（这两扇与 u 模式提示共用同一件说明窗口资产）。
V 模式未进高级界面时只允许基础运算（四则 / `%` / `^` / `!`）；函数、复数 `i`、`@` 只在高级界面里。
`=>` 后接 `0b` / `0o` / `0x` / 十进制整数给其余三种进制的转换结果（`shortcut::radix`）。
取名**一段一段地取**：先按姓氏表排名匹配姓氏（复姓优先、取最长的音节前缀），选中姓氏后只出名字
第一段的字（名字表里的常见字在前，词库同音字补在后面），选中后剩下的拼音接着取，最后一段选中
就整名上屏 —— 选了姓之后不会再把后面几段拼成整名。表里没有完整对上的罕姓也退回词库。

脚本可以在加载期注册自己的 V 模式前缀与候选（`cloudime.v_mode.register`，见
[v-mode-scripts.md](v-mode-scripts.md)）：`vunit` 这样的输入在内置日期 / 算式候选之后追加脚本候选。
注册表是纯数据，查询时不执行 Lua；全键 / 双键 / 形码的 V 模式都接，统一按
`body == prefix` 精确匹配（声笔、五笔里同样不做前缀联想）。

## i 模式：脚本启动器

`i` 模式的候选窗口列脚本。脚本名取清单 `cloudime.script{ name = … }` 的 `name`，顺序按脚本文件夹名，
即设置页“脚本”页的顺序；候选不显示来源角标。

- 缓冲区只有 `i` 时列**手动触发脚本**：`trigger_condition = "manual"` 的，以及带修饰键的组合键脚本里
  清单写了 `show_in_i_mode = true` 的；**自动触发脚本**（`time_range` / `candidate_context` /
  `focus_app` / 不带修饰键的单键）不出现，写了 `show_in_i_mode` 也只会记一条警告。
- 开了中英混输、且缓冲区长度大于 1 时，候选只匹配英文单词（与普通英文候选同一条前缀匹配）。
- 没开中英混输时，进入 i 模式后字母键、`Backspace` / `Delete` 全部吞掉；数字、方向键、空格、回车、Esc、
  `[` / `]`、PageUp / PageDown、Ctrl / Alt / Shift 仍可用。

缓冲区只有 `i` 时：

| 按键 | 行为 |
|---|---|
| `Space` | 运行高亮脚本，随后收起候选窗口 |
| `Enter` | 上屏字面量 `i`，收起候选窗口 |
| `Esc` | 收起候选窗口，不上屏 |
| `[` / `]`、PageUp / PageDown | 翻页 |
| 方向键 | 按候选窗排布方向移动高亮 / 翻页 |
| 数字键 | 直接运行该数字对应的脚本，随后收起候选窗口；同一时间只跑主运行时这一份 |
| `Ctrl + 数字` | 在候选窗口底部“额外内容”那一行显示该脚本的 `description` |
| `Alt + 数字` | 用记事本打开脚本文件和它引用的 JSON 布局 |
| `Shift + 数字` | 立即收起候选窗口并运行脚本；每个脚本最多 1 个实例（已有实例时复用，不再多开） |

脚本在 `cloudime.on("manual", function(event) … end)` 里接收运行事件；`event.app` / `event.file` /
`event.source`（固定为 `"i_mode"`）可用。脚本返回的 `commit` 会直接上屏；无论有没有 `commit`，
运行后都收起候选窗口。脚本自己创建的独立窗口不会因为候选窗口收起而关闭（后台运行同理）。
`notice` / `online` / `theme` / 窗口请求照常生效。

## u 模式：符号快速输入、拆字与码点

u 模式有**字母输入**、**符号输入**、**拆字（`u@`）**和**Unicode 码点（`u#`）**四种状态
（Server 侧 `dispatch/u_mode` 的 `UModeKind`）：

- 支持中英混输时，进入 u 模式默认是字母输入，不显示符号窗口；按 `Space` 切到符号输入。
- 没有中英混输、或混输开关关着时，进入就是符号输入，不需要按 `Space`。
- 裸 `u` 后紧跟 `@` 进入拆字，紧跟 `#` 进入码点输入（十进制或 `0x` 十六进制）；两种混输配置下都能进
  （无混输直接进符号态时，用 `fresh_prefix` 保留第一个按键的入口）。单独的修饰键按下不算用过符号模式，
  准备打 `@` 时先按 `Shift` 不会把入口吃掉。其余 `@` / `#` 在符号态仍按符号表上屏。
- 字母输入的裸 `u`、拆字 `u@`、码点 `u#` 的按键提示都在候选窗旁的“U模式”辅助说明窗口显示
  （与 V 模式说明共用 `ui::v_mode::VModeHelpWindow` 这扇辅助窗口）：裸 `u` 显示“按空格进入快速符号输入”
  “按Tab打开特殊字符输入器”以及 `u@` 拆字 / `u#` 码点的简介与例子，`u@` / `u#` 各显示对应提示。
  提示不再放进候选窗的额外内容区（`Frame.hints`），
  也不因此隐藏页码；常规候选窗经 `CandidateSink::set_u_mode_help` 更新窗口，特殊候选窗用同一份
  `Frame.v_help` 并在右侧画出。

### 拆字（`u@`）与码点（`u#`）

`u@` 只查 `cloudime_core::chaizi::lookup(body, 50)`，不查 Engine 词库；`u#` 用
`cloudime_core::shortcut::unicode_code_point(body)` 把 1–8 位十进制码点，或 `0x` / `0X` 前缀后的
1–8 位十六进制码点解析成一个 `char`（拒绝空串、非法字符、`0`、代理区、`> U+10FFFF`；`unicode_decimal`
保留为等价旧名）。预编辑行原样显示 `u@body` / `u#body`，候选直接由 Server 生成：

- 拆字候选：`text = 字`、`reading = 无调读音`、`display = "字 读音"`、`CandidateKind::Shortcut`、
  `syllables` 为空；按部件读音、部件别名（`parts.tsv`）、笔画（`h` 横 / `s` 竖 / `p` 撇 / `n` 点捺 /
  `z` 折）、两者混输、隔音符 `'` 与一笔容错匹配，最多 50 条。
- 码点候选：最多一条，`text = 字`、`reading = "U+XXXX"`、`display = "字 U+XXXX"`、
  `CandidateKind::Shortcut`、`syllables` 为空。
- 两种候选的提示都按角标样式画：`Candidate::display_and_hint()` 把 `display` 末尾的
  `" " + reading` 拆成正文与提示，Cloud UI 放进 `Row.badge`，TSF 自绘窗放进 `Cell.badge`
  （序号字体小号字 + 角标色），不再用 `reading` 生成 annotation。
- 上屏走 `Engine::commit_without_retraction`：`Shortcut` 不记词频 / 选择学习 / 连续词转移，
  也不触发“删掉上一次再重打”的撤回逻辑；上屏后缓冲区清空，自然退出 u 模式。

| 按键 | 行为 |
|---|---|
| 字母（`u@`） | 追加到查询串（转小写）；最多 64 个字符 |
| 数字 / 十六进制字母（`u#`） | 十进制数字，或 `0` 后的 `x` / `X` 与 `0-9` / `a-f` / `A-F`；始终追加到码点串，不选词；十进制最多 8 位、十六进制最多 8 位 |
| 数字（`u@`） | 选当前页对应候选上屏；这一页没有该格时吞掉 |
| `'`（`u@`） | 追加隔音符，手动切开部件 |
| 方向键 / `PageUp` `PageDown` / `-` `=` | 移动高亮 / 翻页 |
| `Space` / `Enter` | 上屏当前高亮候选；没有候选时吞掉 |
| `Backspace` | 删查询串最后一个字符；查询串已经空了就退回进入 `@` / `#` 之前的字母或符号态（仍保留裸 `u`） |
| `Esc` | 清空本次 u 模式，收起候选窗 |

拆字 / 码点态不挂符号窗口（`frame.symbol_aux = None`，由 `update_u_aux` 收起 Server 侧辅助窗口）。
候选窗不显示翻译 Tip；提示改在“U模式”辅助说明窗口：
拆字是“输入笔画（横和提h / 竖和竖勾s / 撇p / 捺和点n / 折z），如“u@hhzn””与
“输入部件，如“u@ji'mu””两行，码点是“输入十进制或 0x 十六进制 Unicode 码点，空格上屏”。
候选窗仍正常显示页码与在线翻译行。

符号输入时，候选窗口固定显示六类（不带序号前缀）：

1. 常用符号
2. 序号 | 角标
3. 希腊字母
4. 西里尔字母
5. 日文假名
6. 制表符 | 箭头

候选窗口旁边同时挂出“符号输入窗口”：复用候选窗口的辅助窗口资产，位置规则与双键拼音的键位映射参考一样；
最小高度也相同（316 物理像素）。窗口里是四排正方形键格，键位固定：

符号文字逐个字符查字体的 cmap：普通符号由主字体画，主字体缺字时改用设置里的符号补充字体
（`[candidate] symbol_font`，缺省 `Segoe UI Symbol`）；日文假名固定优先用日文补充字体
（`[candidate] japanese_font`，缺省 `Yu Gothic UI`），它也缺字时才回主字体。
补充字体只选字族，字号跟格子走；两个字体都在候选窗字体库里加载。

```text
1234567890-=
QWERTYUIOP[]
ASDFGHJKL;'
ZXCVBNM,./
```

进入时高亮第一类；方向键按候选窗的排布方向移动分类（竖排 `↑` / `↓`，横排 `←` / `→`），符号窗口里的映射跟着高亮分类换。

### 符号窗口开着时的按键

| 按键 | 行为 |
|---|---|
| 符号窗口里有的键（含 `Shift`） | 上屏对应符号，保留 u 模式与符号窗口 |
| `Esc` | 关符号窗口，再关候选窗口（清空本次 u 模式） |
| `Backspace` | 通过 `delete_before` 删光标左字符，保留 u 模式与符号窗口；宿主上下文太窄时由 DLL 补发退格键 |
| `Delete` | 通过 `delete_after` 删光标右字符，保留 u 模式与符号窗口；右字符不存在时不删 |
| 方向键 | 按排布方向切换高亮分类，同时换符号窗口映射 |
| `Space` | 有混输时切回字母输入；没有混输时吞键，不选分类、不上屏 |
| 字母输入里的 `Space` | 仅当拼音串只剩 `u` 时切符号输入；出现其它字母后按普通选词 / 上屏 |
| `Tab` | 日文假名：循环平假名 / 片假名；制表符|箭头：循环映射内容；其它分类不做 |
| 字母键 | 按当前分类的符号表上屏；要输入英文先按 `Space` 回字母输入 |

符号窗口左下角**始终预留一行**：日文假名显示“按下Tab切换平假名/片假名”，
西里尔字母显示“Ё/ё 在前斜杠键”，其它分类留空但保留高度。

### 中英混输

前提是当前输入方案支持中英混输，并且对应开关打开（全拼 `[input] mixture_input`，双键拼音方案文件的 `mixture_input`）。

- 支持混输时，进入 u 模式默认字母输入；`undo` 就是 `u` 进模式后依次打 `n` `d` `o`。
- `Space` 切到符号输入后，字母键按符号表上屏；再按 `Space` 回字母输入继续匹配英文。
- 不支持中英混输时没有字母输入状态，进入就是符号输入，字母直接按符号表上屏。
- 支持混输时，裸 `u` 字母输入的提示在“U模式”辅助说明窗口（“按空格进入快速符号输入”“按Tab打开特殊字符输入器”），符号输入的候选窗底部 Tip 显示“按空格退出符号输入”；没有混输时不显示这两类提示。裸 `u` 时按 `Tab` 打开特殊字符输入器的同时退出 u 模式、清空组句，空帧让候选窗销毁。

### 符号表

六个分类的映射在 `apps/windows/server/src/dispatch/u_mode/mapping.rs` 的 `SymbolEntry` 表里。
每个键写正常按下与 `Shift` 两套符号；没有上档的键只写正常符号，Shift 按下时不输出。
符号窗口里正常符号画在格子下方居中、Shift 符号画在上方居中。

希腊字母的 `;` 是重音状态开关，`'` 是隔音状态开关；两种状态同时打开时只保留 `i` / `y` 的 `ΐ` / `ΰ`。
西里尔字母的 `Ё/ё` 放在前斜杠键，符号窗口左下角显示备注；日文假名按 Tab 切平假名 / 片假名，
制表符|箭头按 Tab 切两套映射。

### 实现落点

- 进入 / 按键 / 分类与子状态：`apps/windows/server/src/dispatch/u_mode/`、`dispatch/key/input.rs`
- 拆字查询：`crates/cloudime-core/src/chaizi/`（数据在 `data/chaizi/`，`include_str!` 编进 Core）
- 码点解析：`crates/cloudime-core/src/shortcut/unicode.rs`
- 候选列表与 Tip：`dispatch/composed/mod.rs`
- 辅助说明窗口：`ui/v_mode` 的 `VModeHelpWindow`（V 模式 / 高级计算 / U 模式共用），常规候选窗经
  `CandidateSink::set_u_mode_help`、特殊候选窗经 `Frame.v_help` 收到同一份 `help_content`
- 提示角标：Core `Candidate::display_and_hint()`，渲染端 `ui/candidates/row.rs` / TSF `candidate_window/paint.rs`
- 符号窗口：复用 `cloud_ui::auxiliary` 的键位映射资产，新增临时符号模式（不影响用户配置的键位映射参考）
- 非全拼入口：`InputSettings::full_pinyin` + TSF 的 `GUID_MODE_U`

## 以词定字模式（`Ctrl + 主键盘 /`）

候选窗口显示（组句）时，`Ctrl + 主键盘 /`（`VK_OEM_2` + `Ctrl`，不带 Alt / Win / Shift；小键盘除号不算）
在以词定字模式与普通拼音候选之间切换；`Esc` 在任何时候直接清空组句、关闭整个候选窗口。

- **只处理当前高亮的纯中文候选**：`CandidateLayout::candidate(self.highlight)` 的文本非空且每个字符都是汉字
  （CJK 统一表意文字各区）才算纯中文，并且至少两个字；高亮候选混有英文 / 数字 / 符号、或只是单个汉字时不进入。
  其它候选里的汉字不会混进来。
- **进入**：把这个高亮候选按汉字拆成单字候选，按首次出现顺序去重（如 `云朵输入法` → `①云 ②朵 ③输 ④入 ⑤法`），
  保存进入时的 `preedit` / `cursor`，`recompose` 走 `word_locate` 分支重建候选页；Engine 里的原拼音组句不变。
- **数字键**：选当前页对应单字并直接上屏（`Engine::commit_symbol`，不记词频 / 选择学习，不改原拼音组句），
  候选窗口继续保留。鼠标左键同样走 `commit_index` 上屏单字；`PageUp` / `PageDown` / 方向键翻页 / 移动高亮。
- **空格**：`[input] smart_symbols` 关闭时直接上屏一个空格；开启时复用普通空格的
  `start_smart_space` / `release_smart_space` 智能符号流程（按住出普通空格、单双击与用户规则同一套），
  候选窗口都保留。这里目标窗口已没有行内组句，TSF 的 `smart_space_key_for` 会把“隐藏行内 preedit 的组句”
  当作未组句处理，按下记 `SpaceHold`、松开转 `KeyUp` 给 Server（否则松开那一拍不会转发，智能符号不生效）。
- **文本编辑键**：`Backspace` / `Delete` / `Enter` 保持原有功能——分别设 `delete_before = 1` /
  `delete_after = 1` 让 TSF 删文本光标前 / 后的字符，或提交 `\r\n` 在光标处插入回车换行；都不消耗原拼音组句、
  不关闭候选窗口。Caps Lock 重映射退格（`ui::caps_lock`）注入的也是 `VK_BACK`，因此模式里同样生效。
- **标点键**：复用 `apply_punctuation`（按当前中文 / 英文标点、全角、符号映射与成对补全设置），
  产生的 `Changed` / `Passthrough` 都变成显式上屏，不选候选、不清组句、不关闭候选窗口。
- **隐藏拼音串 / 屏蔽翻译 Tip**：`raw_frame` 在以词定字模式期间把 `preedit` 置空、`cursor` 归零，
  候选窗顶部不画拼音行；TSF 收到空 `preedit` 后把目标窗口的行内组句收掉（`frame` 仍有候选，
  `frame.is_empty()` 为假，所以 `shared.composing()` 保持为真，按键、鼠标点选与候选窗都不受影响），
  原拼音存在 `WordLocate` 里，退出时恢复。翻译 Tip（`tip`）、在线翻译行（`online`）与鼠标右键 / 中键的
  翻译操作在模式内全部屏蔽，退出后恢复。原来翻译 Tip 的位置改由 `Frame.tip_label = "以词定字模式"` 显示
  （CloudUI `Tone::CandidateText` / TSF `TipTone::Text`，取候选项文本色），额外内容区由 `Frame.hints`
  显示两行 `按Ctrl+主键盘/关闭`、`按Escape退出输入`（额外内容色）。CloudUI 与 TSF 的候选布局都会按
  额外内容 / 标签的最长行把窗口加宽（最多 420 点，超长翻译 Tip 仍按该上限截断），保证这两行提示完整显示。
- **退出**：再按 `Ctrl + 主键盘 /` 清掉以词定字模式状态、按原拼音重新查回普通候选；`Esc` 清空 Engine 并收起候选窗。
  其它字母 / 功能键在模式内吞掉（无效的数字键也吞掉）；`Ctrl` 的其它组合仍走 Passthrough。TSF 收到完全没变、
  也没有上屏 / 删字的帧时不再跑编辑会话上报光标（`Next::Document.skip_update`），所以这些无效按键不会让候选窗口移动位置。
- 实现：`dispatch/word_locate.rs`（`Router::word_locate`、`word_locate_toggle`、`word_locate_key`、
  `recompose_word_locate`、`word_commit_candidate`）；`composed` 的 `recompose` / `commit_index` / `raw_frame`、
  `candidates` 的来源角标、`note_displayed` 与鼠标翻译屏蔽、`session::reset_composition` 配合清理。
  TSF 组句里 `Ctrl + /` 已由 `ctrl_combo` 送 Server；`Ctrl + /` 同时列入输入法保留组合键，脚本声明它会被判无效。

## Menu 快速定位与快速以词定字

候选窗口显示（组句）期间，TSF 把 Menu 键（`VK_APPS`，键码 `0x5D`）当作辅助修饰键：吞掉 Menu 自身的
按下 / 抬起（避免应用弹右键菜单），其余只按 Menu 的组合键也吃掉（不把按键漏回应用）；非组句时完全不碰 Menu。
协议 `KeyModifiers` 增加 `menu` 位（bit4，`PROTOCOL_VERSION` 32 → 33；老 DLL 读成 false）。
脚本组合键只认低四位，Menu 组合不派发给脚本；`cloud_input` 快捷键同样不匹配。

Server 侧 `dispatch/menu_shortcut.rs` 处理只按 Menu 的组合：

- **快速定位**：未展开更多候选项，且不在 u / v / i / 逐字输入 / 以词定字 / 翻译 Tip 释义选择模式时生效；
  `Menu + 1`～`9`（主键盘 / 小键盘）把高亮移到当前页对应格子（`slot_index`），只挪高亮不上屏；
  `Menu + 字母键` 调 `Engine::move_cursor_after_letter`，在未选拼音缓冲区里从当前光标向右找该字母，
  到末尾再从开头找，移到该字母之后并重查候选（找不到或已在原位不动）。有多个同字母时重复按依次循环。
- **快速以词定字**：`Menu + [` / `]` 取当前高亮候选第一个 / 最后一个字。要求候选纯中文且不是
  `CandidateKind::Custom`（自定义短语即使纯中文也跳过）；`Engine::commit_excerpt` 按候选本身消耗拼音并记录学习，
  落进文档的文本换成截取出的单字（整段选完关闭候选窗，还有剩余拼音则继续组句）。展开更多候选项时仍可用，
  特殊模式同样不生效。
- 不适用模式 / 无效键一律返回 `Navigated`（吃掉、不动作），避免 Menu 已被 TSF 吞掉后键漏进应用。

## 与脚本的关系

输入法自己占用的组合键（包括预留给 v/u/i 的 `Ctrl+Alt+V/U/I`、以词定字模式的 `Ctrl+主键盘 /` 与候选窗显示时的
`Menu` 组合）不派发给脚本；脚本清单里声明它们会判无效（脚本 `combination_modifiers` 也不接受 `menu`）。
符号表属于输入法内置数据，暂不开放给 Lua。
