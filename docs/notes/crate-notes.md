# 各 crate 的实现要点

BasicRules.md 只保留目录地图与规则，每个 crate / app / tool 的实现细节收在这里：入口类型、数据文件、常数、生成命令。
改了实现要同步改这里；与代码冲突时以代码为准。

## crates/cloudime-dictionary

词库：随包只有一份 `WordBank\Dict.db`（SQLite，`dictionary/db.rs`），每张表都是 `(text, pinyin, language, weight)` 四列 +
主键 `(text, pinyin, language)`（`WITHOUT ROWID`，即去重键），外加 `meta`（名称 / 许可证 / 署名 / 来源 / 格式版本 / 总条数与各表条数 `entries_words_*`）。
中文行按固定 first-match 判据拆成 7 张表（命中即止、互不重叠）、英文行单独一张：
- `words_rare_char`：`weight == 1`（生僻字 / 方言词）
- `words_hanzi`：恰好 1 个字符（单字 / 一级二级汉字）
- `words_rare_word`：`1 < weight < 100`（生僻词）
- `words_mixed`：同时含汉字与英文字母（`B站` / `C盘` / `T恤` / `QQ空间`）
- `words_place`：末字 ∈ `省 县 乡 镇 市 区 州 府 旗`（地名，暂按末字判）
- `words_long`：字符数 ≥ 4（多字词）
- `words_common`：其余常见词
- `words_english`：`language == 英文`（只按语言，英文行不参与其它判据）
前两张是**稀有组**（生僻字 + 生僻词），其余五张是**普通组**（`words_mixed` 随普通组加载）。写盘先去重（`(text, pinyin, language)` 权重大的胜出）再归类，
所以同一条不会因权重跨判据落进两张表。
`words_mixed` 的拼音键按“字母逐个 + 汉字拼音”写（`疯狂diss` → `feng kuang d i s s`、`UP主` → `u p zhu`），拼音切分器会把 `d i s s` 并成 `di s s` 或切不动 `u/i/v`：`Dictionary::lookup_mixed` 用原始输入把单字母键逐个对齐字母、其余音节按拼音比较（忽略 `'`，兼容 `u/v`），引擎查询候选时单独查它。
装配：`DictDb::from_path` 把普通组装成 `DictDb::chinese`、稀有组装成 `DictDb::rare`、英文装成 `DictDb::english`；
`DictDb::from_path_without_rare` 只装普通组与英文，`DictDb::rare_from_path` 之后单独补稀有组。
`Dictionary::from_path`（单份中文旧入口）把普通组与稀有组合并读回。**查询仍是原来那套二分收窄**：SQLite 只当存档格式，热路径不查库，
`Match` 里的拼音仍借自内存键 arena。
读表（`dictionary/db.rs` 的 `read_tables`）改用**流式加载**（2026-12-24）：先用 SQL 统计每张表的行数与
`text` / `pinyin` 的 UTF-8 字节数（`LENGTH(CAST(... AS BLOB))`）一次性预留 arena 与 `Row` 容量，再逐行读出直接追加进最终结构，
不再先收集 `Vec<(String, String, u32)>`；`.db` schema 与排序 / 去重 / 混词键行为不变。
键按字节序排好，查询逐音节位置二分收窄（简拼位置按音节块跳扫），`lookup_pattern`（≥ 模式长度）与 `lookup_exact`（正好等长）同一套实现。
短前缀查询（2026-11-08）：`LookupLimit` 给收窄加“每键最多 `per_key` 条”与“只收不超过 `max_syllables` 个音节的键”两个上限，
`lookup_pattern_alt_short` / `lookup_exact_alt_short` 走限量版；原有 `lookup_*` 传 `LookupLimit::ALL`，结果不变。
单字母 `z` 会命中 17 万个词，Core 只对“一个还没打完的音节”用 `max_syllables = 1`，把多音节词留到音节打完再出。
稀有组懒加载：启动时只有 `[word_bank] rare_items = true` 才读；关着时装配层走 `from_path_without_rare`，配置热加载打开开关后由
`dispatch/reload` 调 `rare_from_path` 补上；再关掉开关时 `Engine::clear_rare` 丢掉这一组释放内存，下次打开重新加载。
`DictDb::rare` 交给 `Engine::with_rare` / `Engine::set_rare` 挂上，由 `Engine::set_rare_enabled` 开关；
关掉后不参与词级查询与整句词图。英文仍由 `[input] mixture_input` 门控（`push_english` 里早退），从 `words_english` 装配，不再读 `english.tsv`。
存档版本写在 `meta.format`（当前 `4`，8 张表）；旧存档仍读得回来：`format` 3（7 张表，没有 `words_mixed`，读表时跳过缺失的这张可选表）、
`format` 2（单张 `words` 带 `language`，中文行按同一判据拆两组）、`format` 1（`keys` + `words(key_id, text, frequency)`，只有中文、没有分流）。
`Dictionary::from_path` 按文件头认格式：SQLite → `db::open`（按语言与稀有度分流），老的 `.qj`（mmap）→ `open_qj`，其余当 TSV 解析（样例词库与测试里的内联词库）；
`write_db` / `DictDb::write` 按已排好的顺序整段落盘 + `VACUUM`；`tools/dict-convert word-bank` 用 `DictDb::write`。
设置页“导入词库”的 `import::import` 收现成的 `.db`：读一遍校验后原样复制进目录（不重写，保住英文行与元数据）；
非 `.db` 的格式由设置页先调 `cloudime-dict-convert import` 转成临时 `.db`（见下文 tools/dict-convert）。
词库键以 `v` 表示 ü，TSV 解析、查询与生成工具把 `lue` / `nue` 统一成 `lve` / `nve`，
`j/q/x/y` 后的 `u` 也统一成 `v`（`ju → jv`、`jue → jve`、`juan → jvan`、`jun → jvn`，`q/x/y` 同理）；输入 `ju` 与 `jv` 都接受。
旧 `.qj` 含这些键时，加载器建立规范化的内存词库。

## crates/cloudime-core

模块：`composition`（未选拼音缓冲区、已选文本段与光标；中文模式下 Shift+字母按小写进 `buffer` 参与匹配、大写记在 `shifted`，`typed_text` 还原后用于原样上屏；选中一个候选不立刻落文档，`select_prefix` 把“显示文本 + 它消耗的原样拼音”并进 `selected`，`unselect_last` 供退格撤回）/ `parser` / `correction`（拼写纠错：一处编辑的换位 / 相邻键替换读法进候选池按权重打折，`typo` 音节级变体的多敲 / 少敲写法还进整句词图，见下）/
`candidate` / `ranking`（候选排序：结构键 + 权重，见下） / `shortcut` / `chaizi`（`u@` 拆字查询，见下） / `name`（V 模式取名的姓氏 / 名字 TSV 解析） / `sentence` / `fuzzy` /
`english`（英文候选：中文模式里的中英混输与前缀补全）/ `engine`（`query::EnglishTail`：句末英文词并入整句，`woxiangxuehaorust` → 我想学好rust，尾段也像拼音时按分数与拼音读法比）。

切分展示：解析器先按音节数 / 残缺数 / 长音节给出候选切分；`query_reading` 查完词库后再按“有没有正好覆盖整个切分的词”重排一次内部切分顺序（`shangou` 的 `shan gou` / 山沟 压过 `shang ou`），供整句 / 选词模型等候选流程使用，并有完整切分时残缺切分不能靠词频插到前面（`jin` 命中 机能 也不能压过完整 `jin`）。
输入字母串显示另算一份顺序（只在 `query()` 末尾换到 `Query.segmentations`，不参与候选匹配）：音节数少（能不切分就不切分，`xian` 即使命中 西安 也不显示 `xi'an`）→ 残缺少 → 同音节数 / 完整度比较各切分“严格匹配”的候选项最高原始词频（音节写法完全一致且不是模糊音 / 前后缀扩展；`shangou` 比较 `shan'gou` 与 `shang'ou` 各自的最高静态词频）→ 解析器原顺序。单字候选不乘按字累计的全局用户权重，只保留当前输入串的 `choice_weight`，避免常选 `de` 的“的”把罕见读音 `di` 一起抬高。表达式：`shortcut::v_mode_candidates` 以固定前缀 `v`（`EXPRESSION_PREFIX`）认 V 模式，算四则运算与中文数字，并出 `vrq` / `vsj` / `vxq` / `vxz` 的日期 / 时间 / 星期 / 现在候选（`[input] v_mode_time_seconds` 控制秒数）；形码方案改由 `shape_time_kind` 把“时间 / 日期 / 星期 / 现在”在码表里的全码（`jfuj` / `jjad` / `jtad` / `gmdh`）映射到同一套候选，不再认拼音缩写。候选是 `CandidateKind::Shortcut`，上屏吃掉整段作用域。普通输入不再插这些日期 / 时间快捷候选。`Engine::expression_mode` 决定组句中数字与运算符进缓冲区还是选词。

**脚本 V 模式**（2026-11-27）：`cloudime.v_mode.register(prefix, candidates)` 在脚本加载期登记纯数据（`cloudime-script` 的 `VModeEntry`），Server 在 `Router::new` 映射成 `cloudime_core::shortcut::ScriptVMode` 后调 `Engine::set_script_v_mode`；查询只读 `ScriptVModeSet`，不执行 Lua。前缀 1–16 位小写 `a-z`，保留 `rq/sj/xq/xz`，同一前缀先注册者生效；单前缀最多 128 条、整运行时最多 8192 条。候选按 `priority` 降序、同优先级保持数组顺序，与内置候选同文本的跳过。`query_expression` 取 `v` 之后的 `body` **完全相等**才追加，全键 / 双键 / 形码 V 模式都接；选中走 `CandidateKind::Shortcut` 的整段上屏。

**V 模式取名**（`name` + `engine/query/name.rs`）：`v#` 后面是“姓拼音 + 名拼音”连写，**一段一段地取**：还没选姓时只出**姓氏**候选（`v#lixiuqin` → 李 / 黎 / 厉…），选中姓氏后只出名字**第一段**的字（`xiu` → 李秀 / 李修…），选中名字字后剩下的拼音接着取（`qin` → 李秀琴），最后一段选中就整名上屏 —— 选姓之后不会再把后面几段拼成整名（不会出现“李 + xiuqin”）。分段按完整音节切（`lixiuqin` → `li` / `xiu` / `qin`，取最长的音节前缀），用户用 `'` 隔开音节时（`li'xiu'qin`）以它为准。姓氏按 `NameTables` 的排名匹配、复姓拼音长的优先；名字先出名字表里的字（表内行序），**再补 `all_dictionaries()` 里同读音的其余单字**（罕见名字用字，按词频，排在后面）。表里没有完整对上的姓氏时才退回词库兜底（罕姓 / 复姓）——表里已经有完整姓氏时不再把词库单字当姓（`zhangwei` 里的“张伟”“长”都不是姓）。`v#wang` 这类只打了姓氏时出的是“姓”候选，壳在 `commit_index` 里用 `Engine::name_part_after` 算出选中后的组句（姓氏永远不直接上屏，`v#wang` → `v#王`）；名字字在还有下一段时同样留着（`v#王weijian` 选 `王伟` → `v#王伟jian`），最后一段选中才上屏。姓氏 / 名字表是安装目录 `data\姓氏大全.tsv` / `data\名字大全.tsv`，Server 装配时读入（缺一个就整个功能关掉）；`NameTables::from_tsv` 兼容 CRLF、BOM、重复字（留第一次出现）与复姓空格拼音。姓氏表 413 条常见姓之后另有一批罕见姓（复姓 `万俟` / `轩辕` / `公孙`…，单姓 `隗` / `禤` / `蒯` / `爨`…），排名接在后面，所以它们能候选到、只是排在后面。名字候选最多 120 条。形码方案里 `v#` / `v@` 改吃当前形码的编码（五笔 / 声笔）：每字一段、用 `'` 隔开（`v#xtay'wfnh` → 张伟、`v@iynt'c` → 沪C；声笔 `v#zg'wre` → 张伟、`v@hdoa'c` → 沪C）；取名第一段只出姓氏表里的字（没有就退回该码的单字），后面每段出该码的单字（名字表里的字排前），多字词不参与；选中姓名段时 `select_name_part` 会重新置回 `forced_expression`，否则形码里 `set_input` 起新段会把 v 模式清掉。V 模式里 `z` 在 `v` / `v#` / `v@` 的 body 开头（取名 `'` 后的新段开头也算）由 `Engine::push` 的 `v_mode_leading_z` 直接吞掉（不进缓冲区）；`v@` 的 `'` 后是车牌字母，不吞。不在开头的 `z` 由 `shape_v_pattern` 换成 `*`，按五笔通配一位参与取名 / 车牌 / 时间码匹配（`v#xtaz` → 张、`v@iyzt'c` → 沪C、`vjfuz` → 时间）。双拼方案里 `v#` / `v@` 走 `shuangpin_name_candidates` / `shuangpin_plate_candidates`：`Table::expand` 把按键解成音节（`Expansion::to_pinyin`），选中时用 `typed_covered` 把音节换回按键数、剩余按键原样留在组句，不用手动 `'`；`v@` 用完整音节的拼音加尾部单个字母查车牌。`select_name_part` 对双拼也会重设 `forced_expression`。

`shortcut::evaluator` 是**复数内核**（实部 + 虚部，`Complex`）：`+ - * / % ^ ! @`、括号、一元正负号，
**不做隐式乘法**（`6i`、`2(3+4)`、`2x3` 都是语法错，`x` 也不当乘号）；函数见 `call`（三角函数收角度、
带 `r` 的收弧度、反三角返回角度、`lg/ln/log/sqrt/sinh/cosh/tanh/arrange/combine/avg/vari/sum`）。
`pow` 两边都是实数时走 `powf`（`2^10` 精确），否则走极坐标（`sqrt(-4)` = `2i`）—— 极坐标带出来的
`cos(π/2)` 那种 1e-17 噪声由 `denoise` 按**相对**量级收掉；`Complex::new` 顺手把 `-0.0` 收成 `0.0`
（不然 `atan2(-0.0, -4)` 给出 `-π`，`sqrt(-4)` 会算成 `-2i`）。算不了（语法错、除零、定义域外、
溢出 / 非有限）一律 `None` = 空候选。

**表达式计算器面板**：`Engine.calculator`（壳只在拼音串**只剩 `v`** 时按 `Tab` 设，`Tab` / `Esc` 清，组句结束也清）——
开着时 `query_expression` 走 `shortcut::result_candidates`：候选是结果（算式空着给 `0`，算错给空；
`=>` 进制转换给三条），拼音行用 `typed_display` 显示算式本身（去掉 `v`）。壳那一侧：
`apply_function_key` 的 `TAB` / `ESCAPE` 先看 `calculator`（进 / 出面板，不展开候选窗）、
`apply_printable` 在面板里把**所有可打印 ASCII**都 `push` 进算式（标点按西文，忽略全角 / 符号映射）；
面板不再往翻译 Tip 里写“按Tab/Esc退出表达式计算”，改为候选窗旁挂“高级数学计算界面”说明窗口
（标题用候选项颜色、函数列表用额外内容颜色、底部“按Tab/Esc退出高级数学计算”用角标颜色）。
V 模式本身只允许基础运算（`+ * / % ^ !` 与括号 / 一元正负号，`shortcut::evaluate_basic`；
`-` / `=` 是翻页键，不进 `is_expression_char`，所以 V 模式也算不了减法）；
函数、`i`、`@` 只在面板里走 `shortcut::evaluate`。面板里回车走 `calculator_expression`：算得出来就上屏“算式=结果”
（`5*6=30`），否则原样上屏（`take_raw` 顺手清组句，`calculator` 由 `handle_key` 的空组句那一拍清掉）。

**进制转换**（`shortcut::radix`）：`=>` + `0b` / `0o` / `0x` / 无前缀整数，解析成 `u128` 后给其余三种进制
（2 / 8 / 10 / 16；非十进制带小写前缀）。`=` / `>` 只在高级面板里由“所有可打印 ASCII 都进算式”接收；
V 模式里 `=` 仍是翻页键，所以 `=>` 只能在面板里输入。普通算式里的 `0x` 不按十六进制解析。

**拆字与码点**（2026-12-21，`chaizi` + `shortcut::unicode`）：
`chaizi::lookup(body, limit)` 读 `include_str!` 编进 Core 的三张表 `data/chaizi/chaizi.tsv` / `stroke.tsv` / `parts.tsv`（来源、许可与 SHA-256 见 `data/chaizi/README.md`）。
`table.rs` 解析表、别名与笔顺，`align.rs` 把输入串与每种拆法对齐：每个部件要么吃一个读音（含 `parts.tsv` 俗名别名），要么吃笔顺前几笔（`h` 横 / `s` 竖 / `p` 撇 / `n` 点捺 / `z` 折），可停在任意位置（敲一半也出候选）；
读完一个部件后查询串若还有余字，余字必须是下一个部件某个读音 / 笔顺的开头（最后一个部件后不能再有残字），否则丢掉这次对齐 —— 如 `u@mumuxing` 不会拿 `梦` 的 `xi` 或 `愳` 的 `xin` 去硬对 `xing`，而 `u@mumux` / `u@mumuxi` 仍能按前缀出 `梦`；
纯笔画键再走整字笔顺表（正序、倒序、错一笔容错）；`ü` 接受 `u` / `v` 两种写法；`'` 是硬隔断。排序按吃得最多 → 切得最省 → 完全匹配，`Tier` 区分 `Reading` / `Stroke` / `Mixed` / `Fuzzy`，全部半读的弱匹配丢弃；另有 `strokes_of` 与 `has_match` 查询接口。
`shortcut::unicode_code_point(body)` 解析 `u#` 的 1–8 位十进制码点，或 `0x` / `0X` 前缀后的 1–8 位十六进制码点（都允许前导零，拒绝空串、非法字符、`0`、代理区与 `> U+10FFFF`）；`unicode_decimal` 保留为等价旧名。
`Candidate::display_and_hint()` 把 `display` 末尾的 `" " + reading` 拆成正文与提示（普通候选原样返回）；Server `u@` / `u#` 候选因此在 `display` 里带提示、`reading` 同步填提示，渲染端按角标样式画。
`Engine::commit_without_retraction` 给 `u@` / `u#` 上屏用：仍消耗整段作用域、记历史 / 输入日志并做简繁映射，但跳过 `apply_retraction`；这些候选是 `Shortcut` 且 `syllables` 为空，不记词频 / 选择学习 / 转移 / 自动造词，也不被撤回。
`Composition::move_after_letter` / `Engine::move_cursor_after_letter(letter)` 把未选拼音光标移到指定 ASCII 字母之后：先从当前光标向右找，到末尾再从开头找，光标已在目标后面 / 找不到返回 false；`Engine::commit_excerpt(candidate, text)` 给 Menu 快速以词定字用，拼音消耗、学习、个人 n-gram 与自动造词按候选本身，落进文档 / 日志 / 历史的文本换成 `text`（`LastCommit.chars` 按实际落文档文本计）。

**双键拼音**（`shuangpin.rs`，2026-10-10；方案文件与规范见 `docs/design/input-schemes.md`）：`Table`（`zero_initials` / `remapping` / `exchange` / `auxiliary` / `raw_input`）把按键还原成完整拼音。
`expand(keys)` 两键一个音节、`'` 强制分词（不上屏）、开了辅助码时**小写是拼音键、大写是辅助码**
（跟在**完整音节**后面，或者跟在**半音节**后面 —— 第二键跳过、直接敲，`yH` = “要”只按了 `y` 就敲 `H`，
这种按“声母 + 码”当**简拼**记进 `syllables`，所以**敲完还能接着打下一段**（`yHd`）；没有声母的键
（`a` / `o` / `u`）凑不出简拼、只能当末尾那半个音节，码记在 `Expansion::trailing_auxiliary` 上，
读法由 `segmentations` 从 `trailing` 凑；别的位置出现大写、落单的大写都切不出来；最多 4 位）；同键多义两端都匹配（封顶 9 种解法）、
零声母**完全按 `zero_initials` 表查**（`(两键) → 韵母`，没有内置引导、也没有通则兜底）；
`syllable()` 拼出来的组合只留 `parser::is_syllable` 认的**合法音节**（`sh` + `iang` 直接丢，否则它会先被挑走、挡住同键另一义的 `shuang`）；
拼接走 `spelled()`：`j` / `q` / `x` / `y` 后的 `ü` 统一写 `v`（`j` + `ve` = `jve`），与词库一致；标准写法 `jue` 由 `canonical_syllable` 归一；
`l` / `n` 后面的 `lve` / `nve` 本来就是词库写法，不动；
**简拼与混合读法**（2026-12-16，`[input] use_jian_pin`；设置页双键拼音面板也有开关、与全键拼音共用）：
`expand_with_abbreviations(keys, true)` 在原严格 `expand(keys)` 之外再给全简拼、首字全码 + 后续声母、前面声母 + 后续全码和任意混合读法（上限 `MAX_ABBREVIATION_ALTERNATIVES` = 32，先保留前几类再用任意混合填）；
严格两键整串解不出来时先跑 `walk_fallback`：能两键成音节就继续完整配对，拼不成（或只剩单键）时把当前键按方案声母 / 零声母组当简拼、下一键重新起音节，fallback 读法优先占位；
手动 `'` 仍是 `walk` / `walk_fallback` 的硬边界。`segmentations` 对尾巴凑不出声母 / 零声母组的解仍保留只读前半截的旧行为（前缀候选），
但 `Reading` 多带 `key_count`（参与断句的按键数，不含 `'`、含辅助码），`rank_reading_segmentations` 用各切分 `spans` 最后一位判断覆盖：
有覆盖全串的读法时直接丢掉残码切分，只剩残码时才保留并扣 `READING_UNCOVERED_PENALTY`（4.0 nat / 键）。
单键按方案 `initial(key)` 声母精确匹配（小鹤 `v=zh`、`i=ch`、`u=sh`；`z` 不匹配 `zh...`，靠 `SyllablePattern::initial` / `SyllablePattern::group`），
零声母键按 `zero_initials` 首键相同的完整音节组（`SyllablePattern::group`，首道 `u` = `e/ei/eng`，首道 `e` 同时是 `sh` 和 `en/er`）；
`Syllable` 增加 `initial` / `allowed` 字段传进 `parser::Syllable`，`fuzzy::Expanded` 保留这两种形状（不套模糊音），`SpanCache::key` / `pattern_key` 带标记避碰撞，
`Dictionary::narrow` 对这两种模式走 `scan_range` 做精确过滤。`Expansion` 增加 `key_lens`（每音节 1/2 键 + 辅助码），
`Reading.spans` 改成与 `segmentations` 一一对应的 `Vec<Vec<usize>>`（混合简拼下每个切分跨度不同）。
**读法分层与静态词库评分**（`engine/query/reading.rs` + `sentence/lexicon.rs`）：`query_reading` 在 `strict`（双拼给定读法）时调用
`Engine::rank_reading_segmentations`：完整双拼读法（除末尾未打完的前缀外全完整）为 A 层、保持原顺序在前；简拼 / 混合读法为 B 层，
按 `sentence::lexicon_viterbi_score` 的每音节平均分降序，再扣每个不完整音节的 `READING_ABBREVIATION_PENALTY`（0.35 nat）。
静态评分只用词库词频做一元 Viterbi（不接语言模型 / 个人数据），格子最多 `LEXICON_MAX_WORD_SYLLABLES`（4）个音节、
`lookup_exact_alt_limited` 每键 `LEXICON_PER_KEY`（2）条、每格留 `LEXICON_SPAN_CANDIDATES`（8）条，格子缓存在 `SpanCache` 里带 `lex:` 前缀；
`lexicon_syllable_score` 用同一 `lex:` 缓存做单音节 / 声母 / 零声母组粗排分（`reading_unigram_score`），B 层超过 `FULL_SCORE_READING_LIMIT`（8）种时先粗排取前 8 再跑完整 Viterbi；
词级查词只跑排序前 `CANDIDATE_READING_LIMIT`（4）种切分（`query_reading` 的 `lookup_count`），其余只留在 `Query::segmentations` 不逐种查词 / 排候选；
存在可出整句的 A 层读法（≥2 音节）时跳过 B 层评分，纯完整双拼延迟不受影响。`segmentations` 与 `spans` 一起重排；
`representative_segmentation` 取第一个（全键拼音的 `sentence_segmentation` 保持旧结构键逻辑）。
**双拼整句多读法**（2026-12-16，`push_shuangpin_sentences`）：整句执行前先取最多 `SENTENCE_READING_LIMIT`（3）种结构不同
（音节形状序列：完整 / 末尾前缀 / 声母简拼 / 零声母组）的读法；有可出整句的完整读法时只取它（完整层隔离），
完整读法 `plain_sentence` 为空且没有整段命中的词时才用 `fallback_sentence_readings` 给简拼读法补静态评分并取前三。
各读法调用 `sentence_paths_with_rescore(..., false)` 只生成路径不单独重打分，路径带来源读法 / 路径名次，按该顺序去重、截断
（选词模型且够长 16 条，有整句打分器 6 条，否则 6 条）后用 `rescore_paths` 合并重打分一次；单读法仍走原 `plain_sentence`。
候选进池时结构键取首要读法的 `sentence_structure`，顺序取合并 / 重排后的名次；`sentence_paths_with` 保留旧行为（默认重打分）。
简拼 / 混合读法也支持辅助码（含 `yH` / `yHd`、逐字 `nhcF`、半字 `nhcNH`）；逐字辅助码的筛选与候选项右侧显示不再按整段读法猜，
而是用 `typed_auxiliary_for_syllables` 把**候选自己的音节序列**与原始按键对齐取辅助码及是否覆盖整个输入（`keeps_candidate` / `candidate_auxiliary`），
避免多个读法的 `typed_auxiliary` 张冠李戴或前缀候选套到别的读法的码。`parser::Syllable` 增加 `auxiliary` 字段，
`shuangpin::segmentations` 把 `Expansion` 的辅助码带进切分；`join_marked` 在展开拼音显示时把它贴回音节（`kai'faF`、`ni'haoNH`），
`show_raw_input=false` 时拼音行也能看到大写辅助码；`'` 强制分段后的单键简拼照旧（`y'd` 匹配“云朵”，`yH'd` 简拼 + 辅助码）；
`typed_marked_segmentation` 按命中切分的音节（1/2 键）分组显示原始按键。
`typed_marked` 仍按 `'` 分组（一段最多两键、遇到 `'` 就收）。
`segmentations(&expansion)` 把一种解法**直接当切分**交给拼音侧（`Expansion` → 若干 `Segmentation`）：**不再让全键那套切分器重切一遍** ——
不认简拼（`kai` 会被切成 `k` + `ai`）、不放宽末尾音节、不纠错，`ceshi` 因此只读成 `ce` + `song` + 半个音节，而不是被读成 `ce'shi` 匹配到“测试”。
`lowered_leading_key(keys)`：开了辅助码时**第一个键是大写**（Caps Lock / Shift 卡着）就把它压成小写（大写只能当辅助码，
开头一个大写本来整段都切不出来）——**只动第一个键**，后面的辅助码照旧（`YpdoYP` → `ypdoYP`）；
查询与 `raw_commit_text` 都走它，候选窗里的拼音行与回车原样上屏因此是同一份。
尾巴上那半个音节（只按了一个键）按这个键**可能接出**的音节**一族一份切分**、候选取并集：声母那一族收成一条前缀（`g` → `g…`、首道的 `e` → `sh…`），
零声母那几族一个音节一份（首道 `u` → `e` / `ei` / `eng`；收成公共前缀会把同前缀的 `en` / `er` 也放进来）；两族都在就都出，一个都接不出来时尾巴不参与。
`Engine::query_reading` 拿到的 `Reading`（`segmentations` + 与之一一对应的 `spans`）里 `spans[i][n]` 是第 i 种切分前 n 个音节的按键数 —— 双拼的“覆盖多少”用**按键数**，
不用读法里的字母数：同一段按键的几种切法得用同一把尺子，不然半个音节的几种猜法会互相压（`a` 的 `ang` 比 `a` 长，候选就全被 `ang` 那一族占了）。全键拼音照旧按字母数。
`raw_input` 决定拼音行与回车原样上屏用哪一份。`AuxiliaryTable` trait + `keeps` 做“只筛选不排序”的辅助码判定：
**逐字对应 + 前缀匹配**（`Table::auxiliary` 只是个 bool，没有“位置”）：敲了码的那个字要**以敲的那几位开头**
（`is_prefix`；**敲一半也算命中** —— “侧”的 `RS` 敲了 `R` 时候选照旧在）、没敲码的字不参与；
先按**整条词码**比（敲的码按字连起来，或传统一格一位地切），对不上再逐字查单字表。
`Candidate::auxiliary` 与 `Candidate::auxiliary_typed` 是**“在候选项显示辅助码”**要画的那颗码与其中已经敲上的那几位（平台层看设置决定画不画）：`candidate_auxiliary()` 取**光标前那个音节**对应候选的那个字的码（作用域的 `segmentations[0].syllables.len()` - 1 那一位；
`ai|qg` 显示“爱”的码、`aiqg|` 显示“情”的码），单字表里没有就按整词码“一格一位”切开取那一位，
候选比那个位置短就是 `None`；只有 `table.auxiliary` + 挂着辅助码表时才填。`auxiliary_typed` 给候选窗画下划线用（敲了一半的那几位）。
**辅助码的四种匹配方式**（`crate::auxiliary`，2026-10-16，`.cfg` 的 `auxiliary_mode`）：`AuxiliaryMode`（`PerChar` 逐字（缺省）/
`DoubleHead` 双前 / `DoubleTail` 双后 / `FirstLast` 首尾）+ `keys_for_reading`（半字三种把**中间那些大写**从拼音读法里丢掉、
只留末尾那串 —— 原始按键照旧给英文匹配与拼音行用）+ `trailing_pair`（半字方式用的码：末尾那串大写的**最后两位**，多敲的丢掉）+
`wanted_code`（候选要对的码：单字取本身的码、多字词取首字与尾字各一位拼两位，多个码两两组合）+
`keeps_derived` / `derived_auxiliary`（筛选与显示，前缀匹配、单字不看首尾）。
`Engine::query_shuangpin` 里按方式分流：断句用 `keys_for_reading` 后的按键，筛选 / 显示各走 `keeps_derived` / `derived_auxiliary`
（半字方式下显示**每个候选自己的码**，与光标位置无关）；`Engine::set_auxiliary_mode` 由平台层注入。
`Engine::set_shuangpin` / `set_auxiliary_codes` 挂表；`query_inner` 里双拼分支排在 `is_raw` **与表达式之前**（`v` / `u` / `i` 三种面板仅全键拼音）；
`query_shuangpin` 把 `expand_with_abbreviations`（`use_jian_pin` 关时等同 `expand`）给出的所有读法的切分与各自按键跨度合成一个 `Reading`，一次进 `query_reading`
（`query_phonetic` 多了个 `reading` 参数：给定就**不再自己切**，同一段按键的几份切分按**并集**查，简拼 / 末尾放宽 / 纠错读法都不参与）；
逐字辅助码按候选对齐结果筛选/显示，半字辅助码仍按末尾 code，`typed_display` 用命中切分的 `typed_marked_segmentation`；
并传 `allow_extras=false`（不插英文尾段；日期 / 时间快捷候选已经只在 V 模式里，普通输入不再插）+ `english = Engine::shuangpin_mixture_input`
（`use_input_scheme.cfg` 的 `mixture_input`，`Engine::set_shuangpin_mixture_input` 挂）—— **英文词按敲的原始按键匹配**，
开着才匹配、关掉一律不匹配（与全键拼音那份 `[input] mixture_input` 各管各的），且**不做拼错纠正**；
一种解法都没有（按键不是这套方案的键、开了辅助码还大小写混用）就是
`ParseError::NoSegmentation` —— **按键一律不按全拼再读一遍**（双拼的按键不是拼音字母，按全拼读就是“另一种解释”）；
这一支在开着中英混输时按原始按键查一遍英文词（走 `english_only_query`：整段英文词 + 前缀补全，查得到就只出英文候选）。
`push_english` 依次给“整段英文词 → 前缀补全 → 拼写纠错”，要不要调用由调用方传的 `english` 决定
（全键拼音是 `[input] mixture_input`、双键拼音是 `.cfg` 那份）。纠错按 `[input] english_correction`
三档：`off` 不纠（缺省）；`basic` 只在 `unlikely_pinyin` 时查 `Typos` 误拼表；`strong` 不要求拼音不像话，
误拼表没命中且长度 5–20 时用 `correction::variants` 试一处编辑。纠错候选是 `CandidateKind::English`，
`PoolRank` 用 `exact = false`、`tier = 2`（排在精确词与补全之后），最多 3 条；折扣复用
`correction::TRANSPOSE_FACTOR` / `SUBSTITUTE_FACTOR` / `EXTRA_MISSING_FACTOR`，误拼表直接命中乘 0.85。
精确词命中时不纠；英文模式（`english::suggest`）只用精确词与前缀补全，永不纠错。
`Typos` 是 `english/mod.rs` 里的只读 HashMap，Server 从 `data/generated/english-typos.tsv` 装配（缺失降级 `off`）。
`raw_commit_text` 按 `Engine::show_raw_input`（配置 `[input] show_raw_input`，缺省开）决定回车上屏原始按键还是展开后的拼音；
拼音行同理：开着走 `Table::typed_marked`（按音节补半角 `'`：`vhgo` → `vh'go`，辅助码贴在那个音节上），
关掉时显示展开后的完整拼音并置 `Query::expanded_pinyin`（光标按这段显示算，`es` → `shou|`；Shift 那套按按键长度切的显示串这时候不能顶上来）。
`Engine::expression_mode` 见到挂着双拼表直接返回 `false` —— `v` / `u` / `i` 三种模式仅全键拼音，双拼下 `v` 只是方案键
（否则 `vhgo` 会被当表达式）。
选中候选时 `Engine::consumed_by` 先用 `Table::typed_span_for_syllables` 把候选音节序列与原始按键对齐（完整音节 2 键、单键简拼 1 键、辅助码照算；`nhc` 选 你好吃 3 键、`nhcma` 选 你好只吃 `nhc` 留 `ma`），
对不上再退回 `Table::typed_covered`（按“两键一个音节 + 辅助码”直接把几个音节换算成按键字节数；
候选**末音节只按了第一个键**时那半个音节的键也算它的 —— 那种前缀候选（`yzd` 的“云朵”，`d` 是“朵”的声母）
从前算不出按键数会落到全拼那套对齐上，只吃掉一两个键，拼音串里残留半截按键），
这样选完候选对应的按键才从缓冲区里去掉（不然拼音串里会留着 `vhgo`）；双拼下不记“敲错”（按键不是拼音本身）。
**候选的音节数按键覆盖不了时**（整句里带“少敲”变体：`buesy` 出 4 个音节的“不受影响”，
5 个键算不出 4 个音节 → `typed_covered` 返回 0）按**整段**吃掉（`whole_scope()`，与英文词 / 快捷候选同一档）——
不然选完候选拼音串原样留着（`不受影响buesy`）。

**形码输入**（`shape/mod.rs`，2026-11-23；设计见 `docs/design/shape-code.md`）：`Table::parse(source, max_code_length)` /
`parse_with_options(source, max, TableOptions)` 读“编码\t文字\t权重”三列（`#` 注释、空行忽略；编码只认
`CodeAlphabet` 里的字符、1–max 位；坏行跳过并在返回值里列原因），条目按编码升序、同码按权重降序存；`candidates(pattern, limit)` 用 `partition_point` 定位固定前缀范围，
再按 `*`（一位通配）逐个对位，按**文字去重**（一个字在多个编码下命中只留权重最高的一条，同权重取源文件靠前的），
再按“**单字优先** → 权重降序 → 编码短者优先 → 源文件顺序”排，最多 `MAX_CANDIDATES = 500` 条（`SHAPE_MAX_CANDIDATES`）。
`Engine::set_shape` / `shape` 挂表；`query_inner` 的顺序是英文模式 → 双键拼音 → 形码 → 表达式 / 英文直输 / 全拼，
`query_shape` 直接把敲的整串当前缀查（`segmentations` 为空、`tail` = 敲的原文，拼音行原样显示编码），
一个候选都没有就是 `ParseError::NoSegmentation`。候选是 `CandidateKind::Chinese`，`syllables` 只有一项
（命中的那条完整编码）—— 上屏走 `consumed_by` 的纯形码分支：直接吃掉整个作用域（声笔码里的 `'` / 标点
不能交给拼音的 `align` 按分隔符切）。
`Engine::expression_mode` 见到形码表返回 `false`（`v` / `u` / `i` 只是编码键）；`push` 里 Shift 敲的大写
和双键拼音一样按小写进缓冲区（`push_shifted`），拼音行按原样显示。形码候选只按静态权重排；
**形码用户词**（beta.2.2b-c，2026-11-28）单独插在静态候选之前（见下文）。`shape_code.rs`（platform）读 `InputSchemes\ShapeCode\`：
顶层目录含 `scheme.toml` 的是独立方案（`wubi`）；不含 `scheme.toml`、但子目录含 `scheme.toml` 的是分组方案
（`shengbi` → 显示名取 `shengbi/config.toml` 的 `name = "声笔输入"`，叶子是 `shengbi-feidan` / `shengbi-feitian`）。
叶子目录必须有 `scheme.toml`，含 `[Info] Name / Version / Author` 与
`[Shape] Table / MaxCodeLength / CodeAlphabet / ZModes / Wildcard / DigitsAsCode / NamePlate / PinyinVModeShortcuts / CandidateDedup / PhraseEncoding / Sentence / Stem / Phrases`
（节名 / 键名大小写不敏感，`Name` / `Version` 必填，`Table` 缺省 `table.tsv`、`MaxCodeLength` 1–10 缺省 4；
`PhraseEncoding = "cangjie5"` / `"quick5"` 启用仓颉自动造词（标准 / 速成），`Sentence` 启组句，`Stem` / `Phrases` 是可选数据文件；`[Quick]` 节可覆盖速成模式的 `Table / Phrases / MaxCodeLength / CodeAlphabet / CandidateDedup / PhraseEncoding`，由 `cangjie/config.toml` 的 `mode = "quick"` 选择）。
根 `use_input_scheme.cfg` **只记顶层方案** `scheme = wubi` / `scheme = shengbi`（指不到取顶层目录名升序第一个可用方案并重建该行，
`resolve_current` / `write_current` 不再保留其它行）；分组子方案由 `shengbi/config.toml` 的 `scheme` 决定
（`resolve_leaf_current` / `set_leaf_current`，指不到写回第一个可用子方案）。方案选项（混合输入 / 四码唯一 / 第五码顶字 /
剩余编码 / Z 自动造词权重 / 键位映射参考与组合键）搬进顶层目录 `wubi/config.toml`，用 `toml_edit` 写回保留其它键和注释；
根 `.cfg` 里旧版选项和旧 `shengbi-*` 根目录由 `migrate_legacy_layout` 自动迁移。`current_id()` 返回**叶子方案 id**
（声笔返回 `shengbi-feidan` / `shengbi-feitian`），`WordBank\ShapeCode\<叶子>\user-words.tsv` 与 `banks\` 按叶子分家；
`current_table()` 把码表交给 Server / CLI 的 `Engine::set_shape`。
**仓颉五代**（2026-12-24，`shape/cangjie/`；设计见 `docs/design/shape-code.md` §4.8）：`TableOptions` 增加
`candidate_dedup`（缺省 true，仓颉 false：同字多码全部保留）、`cangjie`（`PhraseEncoding = "cangjie5"`）、
`cangjie_sentence`（`Sentence`）。`Table` 在 `cangjie` 开启时建 `CangjieData`（单字 → 全部编码下标 + 可选
`load_cangjie_stem` 尾锚表）。`encode_cangjie_phrase` 按 Rime 公式编码 2–10 字词（2 字 `AaAzBaBbBz`、3 字
`AaAzBaBzCz`、4–10 字 `AaBzCaYzZz`），排除 `x` / `z` 开头的单字码，多码组合 DFS 去重、最多 32 个，有尾锚的字
优先用 `stem`（`'` 前的码是尾码）；`cangjie_sentences` 在 `query_shape` 没有普通前缀命中时按 1–5 码单字切片 DP，
段数少优先、再比权重和，产出 `CandidateKind::Chinese` 整句候选（吃掉整段作用域）；`commit_with` 对仓颉多字
候选按造词规则算出全部短语码，写入本方案 `WordBank\ShapeCode\cangjie\user-words.tsv`（权重 1000）。
平台层 `Scheme` 另外读 `[Shape] PhraseEncoding / Sentence / Stem / Phrases / CandidateDedup`：`Phrases` 文件像
`banks` 一样拼到主码表后解析；`Stem` 解析到 `table.load_cangjie_stem`。选项 `extended_chars`（能力位
`[Options] ExtendedChars = true`，缺省 false）经 `Engine::set_shape_include_extended` 控制：关闭时仓颉查询的
`candidates_filtered` / `cangjie_sentences_filtered` / 用户词都只保留基本区（U+4E00–U+9FFF）字符，打开才显示扩展区
与兼容区；码表本身仍完整加载。简体 / 繁体输出也一样：简体模式 T2S 归一；繁体模式跳过先 T2S 再 S2TW 的往返转换，
码表里原有繁体候选保留原字形，只把简体候选 S2TW 转繁体（否则 `髮` 会经 `发` 变成 `發`），自动造词按原字形算码保存。
**仓颉速成**：`TableOptions` 增加 `cangjie_quick`（`PhraseEncoding = "quick5"`）；`shape/cangjie/quick.rs` 的
`quick_code` 按 1–2 码原样 / `z` 开头不归约 / 其余取首尾派生；`Table::cangjie()` 仍是仓颉家族标志（扩展区过滤、简繁原字形保留、
组句与用户词逻辑共用），`Table::cangjie_quick()` 区分速成。速成造词 `encode_quick_phrase` 排除 `x` / `z` 开头的速成码，
按字拼接并对单码字同时给出带 `'` 分隔与不带分隔两种写法（如 中国 `l'wi` / `lwi`，最多 32 个）；`query_shape` 把 `;` / `'`
归一成 `'`（去掉首尾与重复分隔符），`cangjie_sentences_filtered` 按 `'` 强制分段做 DP；`Table::candidates_filtered` 在速成模式
优先精确命中（敲完一码先出单码字），`CandidateDedup = true` 且用户词按文字去重。`shape_combine` 对仓颉返回 `None`；`raw_mode`
在速成里把 `;` 当作分隔符不当直输段字符，原样上屏去掉 `'` / `;`；Server 的 `shape_code_char` 仅在组句时接收速成的 `;` / `'`。
平台选项增加 `cangjie_quick`（`config.toml` 的 `mode = "standard" | "quick"`，缺省 standard；`set_cangjie_mode` 写回）、
能力位 `[Options] CangjieMode = true`；`load_for_mode` 按模式选 `[Quick]` 覆盖项，速成 `MaxCodeLength = 10`、
`CodeAlphabet = "a-z';"`；速成用户词写到 `WordBank\ShapeCode\cangjie-quick\user-words.tsv` 与标准分开。
仓颉方案 `ZModes = true`、`Wildcard = false`（标准与速成共用）：第一个键 `z` 进 z 模式（临时拼音 + 仓颉反查码），
非开头的 `z` 仍是编码字母；`[Options] ZModeAutoLearn = true` 让设置页显示“Z 模式自动造词”，`learn_z_mode_word`
对仓颉调 `encode_cangjie_phrase` 写入当前标准 / 速成用户词（码表已有则跳过）；`query_shape_z` 对仓颉按扩展区开关
过滤临时拼音候选，`query()` 末尾按简繁转换后的显示文字重查反查码。
`cangjie/` 方案主表来自 Jackchows
Cangjie5（MIT，132,440 行 / 103,601 字，简繁共用），`stem.tsv` 来自 Rime `cangjie5.stem.dict.yaml`（LGPL-3.0/GPL
独立数据），`phrases.tsv` 由 `dict-convert cangjie5-phrases` 从云朵中文词库自动编码（2–10 字、权重 ≥1000、最多 10 万词）；
`quick-table.tsv`（126,218 行 / 103,601 字，单字权重取词库字频）与 `quick-phrases.tsv`（114,808 行 / 92,850 个 2–5 字词）
由 `dict-convert cangjie5-quick` 从 `table.tsv` + `WordBank/Dict.db` 派生；生成命令见 `cangjie/NOTICE.md`。
`candidates(pattern, limit)` 里的 `*` 是**一位通配**（纯五笔把敲的 `z` 换成 `*`，`fc*s` 命中 `fccs` / `fcis`；
拼音行也按 `typed_display` 显示成 `*`）。`Table::load_level_one` 读 `[Shape] LevelOne`（缺省 `level1.tsv`，
一行“键<TAB>字”，a–y，z 不占）；`query_shape` 单键时把它插到候选最前面、`auxiliary = "①"`。
`shape_z_mode` 是“方案 `z_modes` 开着、且 `z_session` 开着（或作用域以 `z` 开头）”：进 z 模式时置会话，选中一个词后剩下的拼音
已经没有 `z` 前缀，但会话没关仍按拼音查；`clear()` 与组句上屏后为空时清会话。五笔与仓颉都写 `ZModes = true`；
仓颉另写 `Wildcard = false`（`z` 在非开头位置仍是编码字母，不作通配），声笔两项都关。`query_shape_z` 把 `z` 后面的
字母交给 `query_phonetic`，再给每条候选用 `Table::code_of`（反向表按“最长码 → 权重 → 源文件顺序”挑）填
`auxiliary`（五笔 `云朵 [fcms]`，仓颉当前标准 / 速成完整码）；仓颉关闭扩展区时临时拼音候选也按基本区过滤，
简体 / 繁体输出后在 `query()` 末尾按最终显示的文字重查一次仓颉反查码。`consumed_by` 在 z 模式下按候选的音节在拼音串上对齐、只吃覆盖到的字节
（`zyun'duo'shu'ru'fa` 选“云朵”只吃 `zyun'duo`，剩下 `shu'ru'fa` 继续匹配）；`accepted_typos` 对形码一律不记；
纯形码不加用户短语、不自动造词。z 模式因为走 `query_phonetic`，**模糊音与一处编辑的纠错读法照常生效**（与拼音同一条 `query_reading` 管线，`fuzzy.expand` + `correction_hits`）；`accepted_typos` 对形码（含 z 模式）仍不记敲错学习。z 模式**本地模型照常生效**：`rerank_choices` 与
`push_sentences` 会把作用域里前导的 `z` 去掉再对齐 / 算结构键，别让模式键算进结构键；纯形码查询自己拼候选、
不调模型，码表顺序固定。
**声笔飞单**（2026-11-27，`shengbi-feidan`）：`TableOptions` 里 `CodeAlphabet` 收 `a-z`、`'`、`;`、`,`、`.`、`/`、`0-9`，
`ZModes = false` / `Wildcard = false`（`z` 是普通编码）、`DigitsAsCode = true`（数字进编码，壳不再用数字选词）、
`NamePlate = true`（V 模式接 `v#` / `v@`，每段一个字的声笔编码、用 `'` 隔开）、`PinyinVModeShortcuts = true`（V 模式日期用 `vrq` / `vsj` / `vxq` / `vxz`，
不走声笔全码）。长码缩写是五笔方案的能力（`[Options] PhraseAbbreviation = true`），声笔不声明，`phrase_abbreviation` 保持关闭。
码表由 `dict-convert shengbi-feidan --source <sbsrf>` 生成：`sbfd.dict.yaml` + `sbf.dict.yaml`，合并后
48,161 条 `(文字, 编码)`、43,283 个文字、最大码长 4、权重 0 → 1。
**飞单顶功（beta.2.1a，2026-11-27）**：`scheme.toml` 的 `[Top] Immediate = [2,3,4]` 由 `TableOptions.top_immediate`
读入；Server 的 `Router::shape_immediate_top` 在当前码长命中、新键是小写声母、编码全是小写字母且无大写标记时，
上屏首选并把新键当下一段编码。规则按 `table_popping`：二码首码声母、第二码任意；三码起首码声母、第二码任意、
其余是 `aeuio`。**大写词（2.1b）**：`[Top] Extended = "extended.tsv"` 由 `dict-convert shengbi-extended` 从
`sbfm.extended.dict.yaml` 取前 4 码生成（1,066,641 条，19.32 MB），`ExtendedTable` 用文字 arena + `code4` 范围索引；
大写第二码保留 4 字及以上，大写第三码保留 2–3 字，候选排在前缀候选之前。延迟顶、标点 / 数字顶未做。
**声笔飞天**（beta.2.2a，2026-11-28）：`shengbi-feitian` 基础表 44,922 条、1–10 码，字符集
`a-z 0-9 ; '`；`extended.tsv` 是 `sbft.extended.dict.yaml` 的 4 码前缀（1,066,637 条，21.39 MB）。
`[Top] Delayed = 42` 启用 42 延迟顶（`shape_delayed_top`：3 码 `s x s` + 第 4 码顶前 2 码，留下第 3、4 码）；
`ExtendedAlways = true` 让 4 码查询总是包含 extended；`sssS` 第四码大写保留 4 字词、`ssSs` 第三码大写保留 5 字及以上。
**过滤强度 / 动态笔画（2.2b-g）**：`[Top] FilterStrength`（飞单 6、飞天 4，0 关）由
`TableOptions.filter_strength` 读入；`Table::parse_with_options` 顺手算每个单字的最短纯字母码长
`char_lens`（至少 2），`query_shape` 用 `Table::filters_phrase` 去掉“还没敲全的二字 / 三字词”里
各字码长之和不超过强度的（敲全后不再过滤）。4 码以上继续按前缀查基础表（1–10 码），就是动态笔画筛选。
`a` 反查、部首、候选提示、组合变换、用户词已做。
**形码用户词（2.2b-c）**：`Engine::query_shape` 把上次形码查询的编码存进 `shape_keys`（`query_inner` 开头清空，
只有纯编码查询设置，z 模式 / 拼音反查 / 笔画反查都不设）；`commit_with` 看到中文候选是 2 字及以上、
且候选的第一个“音节”（完整编码）以 `shape_keys` 开头时，调 `Learner::learn_shape_word`。
`ShapeWordList`（`shape/words.rs`）存“编码 → 文字 + 权重”，`candidates(prefix)` 按编码前缀给用户词，
`query_shape` 把它们插在码表 / extended 候选之前；重复选同一个词每次 `LEARN_STEP = 100` 涨权重，
单字不记。`FrequencyLearner` 落盘到**当前形码方案自己的** `WordBank\ShapeCode\<方案>\user-words.tsv`
（`from_path_with_banks` 的第三个参数；不传才退回旧布局 `与词频文件同目录的 user-shape-words.tsv`），
格式 `编码\t文字\t权重`。切方案时壳调 `Learner::set_shape_words_path`（先把旧方案 dirty 的写回去，再读新方案的），
`MutedLearner` 照转（换文件不是学习）；`forget` 删候选时连用户词一起删；私密输入与关掉学习时照旧不写。
Server 启动时 `migrate_shape_words` 把旧的共享 `%APPDATA%\CloudIME\user-shape-words.tsv` 复制给每个现有方案，
再把原名改成 `.legacy`。形码的**导入词库**是方案目录的 `banks\*.tsv|*.txt`，`shape_code::load` 把它们拼在
`table.tsv` 后面一次解析（`ShapeScheme.imported_banks` 记文件名，设置页列出来 / 移除）。
**声笔反查（2.2b-a）**：`a` + 拼音在 `query_inner` 里先于 `query_shape` 走 `query_shape_reverse`，用普通拼音查询，
再把 `reverse.tsv`（`sbfc` 4 码 + `radicals.txt` 部首，21,143 条）注到 `Candidate.reading`（`faio [阝]`）；
`Engine::shape_reverse` 由 `ShapeScheme.reverse` 装配。`a` 前缀不显示在拼音行，选中整段吃掉。
**笔画反查（2.2b-b）**：输入全是 `aeiou` 时 `query_inner` 走 `query_shape_strokes`，用 `ShapeScheme.strokes`
（`bihua.dict.yaml` → `strokes.tsv`，21,181 条，码长 1–12）做前缀查询；候选同样从 `reverse` 标声笔码 / 部首。
`a` 开头且后接拼音时优先 `query_shape_reverse`，失败再按笔画。
**候选提示（2.2b-d）**：`hints.tsv`（`文字<TAB>码1 码2 …`）由 `dict-convert` 从词典的 `code` 与 `stem` 列聚合，
飞单 43,283 个文字、飞天 40,147 个。`query_shape` 对中文候选填 `Candidate.reading`：
`shape_hint_text` 挑长度不超过当前输入、格式 `[声母][a-z;',./]+` 的其它编码（缩减码 / 声声词），最多三条。
**声笔字 / 数选提示候选**由 `Engine::shape_prompt_candidates` 生成，`Candidate.reading` 是单键：
输入单声母或 `sxs` 时用末位声母 + `e i u o a` 精确查单字，把首选末字替换成该字；飞天在
`[Top] NumericHints = true` 时再用 `输入 + 数字` 查数选字词。提示候选插在首选之后、普通候选之前。
提示只是预览：按键仍进编码，和 Rime 的 `speller` 一致；五笔没有 `Hints` 表，不生成提示候选。
声笔的 `alternative_select_keys`（飞单 `aeuio`、飞天 `23789`）是另一套“按位置选候选”规则，本版未接。
**组合变换（2.2b-e）**：`Engine::shape_combine`（`engine/shape_combine.rs`）把当前小写编码按声母切成
2 段（`;` / `'` / Tab）或 3 段（Shift+空格 / Shift+Tab），每段用 `Table::exact` 取首选，拼成文本后走正常
`commit`；切分要求每段都有精确码候选，切不出来返回 `None`，壳把这一键照原样处理。
`;` / `'` 从前往后试切点，Tab 从后往前，`ShiftTab` 优先最后一段二码。壳在 `apply_chinese`（`;` / `'`）、
`apply_function_key` 的 Tab 分支、`apply_printable` 的空格分支接入。
形码目录 `.cfg` 的用户级开关由 `ShapeOptions`（`read_options` / `set_option` / `current_options`）读写：
`mixture_input`（英文混输，缺省关）、`unique_commit`（四码唯一自动上屏，缺省开）、
`fifth_key_commit`（第五码顶字，缺省开）。`ShapeCapabilities` 读 `scheme.toml` 的 `[Options]`
（`MixtureInput` / `UniqueCommit` / `FifthKeyCommit` / `KeyMap` / `EnglishCorrection` / `RemainingCodes` / `ZModeAutoLearn` / `ExtendedChars` / `CangjieMode`，bool），`current_options()` 按当前方案的能力位把
不支持的那几项清成 `false` —— 英文混输 / 四码唯一 / 第五码顶字 / 剩余编码是五笔特有，声笔没声明就不显示、也不生效；
`ZModeAutoLearn` 五笔与仓颉都声明（仓颉 `cangjie/config.toml` 读写同一对键，自动造词按仓颉词码规则）；设置页的形码面板
按 `ShapeScheme::capabilities` 决定放哪几个开关。键位映射参考的字根读 `[Shape] Roots`（缺省 `roots.tsv`，
一行“键<TAB>字根 字根…”），`current_key_map_layout()` **只读 scheme.toml + roots.tsv、不加载码表**，
生成三排键盘、`asdfghjkl` 没有 `;`、无零声母表的 `KeyMapLayout`（`roots = true`）；渲染器按这个标志把字根
字号降到 `ROOTS_FONT_RATIO`、从键位下面开始排、不按韵母首字母上色；`key_map_cell_for_layout` 按实际行数 /
有没有零声母表算格子，五笔在同样高度下格子更大。可选字根字体：`[Shape] RootFont`（文件在才认）+
`RootFontFamily`（缺省“云朵字根”）→ `current_root_font()` → `RouterConfig::render_settings()` 的 `root_font`
（只有形码方案才填）→ `RenderSettings.root_font`，`Painter` 用 `FontLibrary::with_fonts_and_extras` 按文件私有加载
（不装系统字体）、字体库读不到这个字族就丢掉，`Theme.root_family` 只给字根那一层换字族；PUA 字根表
`[Shape] RootsPua`（缺省 `roots_pua.tsv`，一行“键<TAB>码位…”，只认 `E000`–`F8FF`）读不出来、或没有字体
就退回 `roots.tsv` 的普通汉字。仓库 / 安装包里的 `wubi/zigen.ttf` 是**更纱黑体 SC Regular**（OFL 1.1）
的子集派生字体（25 键上的全部字根、151 个字形、字族“云朵字根”、`OFL.txt` 同行分发；用黑体是因为字根
只有 7.5px，楷体发虚），生成器 `tools/root-font/gen_roots_font.py` 还会把 `礻` `衤`（去点）、`鱼`（去尾横）、
`豕`（去顶横）、`羊`（去两点）、`氏`（无七）、`母`（只留外框带钩）削成理论字形：用的是**圆头胶囊擦除**
（`erase`，沿笔画擦一条两头半圆的槽，斜笔/弯笔收口是圆的），只有夹在两条竖画之间的横还用矩形切
（`cut`）。现在削的有 11 个：`礻` `衤`（去右下角的点）、`鱼`（去尾横）、`豕`（去顶横）、`羊`（去两点）、
`氏`（无七）、`母`（只留外框带钩）、`舟`（去顶撇）、`丘`（去底横）、`兰`（去下面两横）；
`艮` 额外用矩形切掉上部“日”字结构（E 键字根里只保留下半部）；`牛` 去中竖用三段矩形切（切边压在两条横边上）。Q 的“流右下角”是从 `流` 里裁出来再放大的
（`keep` + `fit`），因为它右竖带钩、跟 `川` 不同。
擦完还会按面积把断开的碎渣（< 4000 单位²）清掉，免得留下亚像素级的小点。
坐标按更纱黑体量的，换源字体要重新量；`--preview` 出对照图。
`コ`（左框）与 `Ⅱ`（两竖）直接用字符，不需要削。来源 / 许可不明的第三方字根字体（`HeiTiZiGen.ttf`）
仍然不入库，由用户自己放进方案目录。Server 的 `key_map_layout_for(input_schemes)` 按方案选版面，
`RouterConfig` 也按方案目录读 `key_map_reference` / `key_map_hotkey`（形码要先声明 `KeyMap`）。
`Engine::set_shape_mixture_input` 开着时 `query_shape` 在
五笔候选后追加英文词（`WordList::complete_entries` 二分取补全 + 精确词，不纠错、不进五笔排序，通配码不掺英文）；
Server 的 `shape_unique_commit` / `shape_fifth_key`（`dispatch/key/input.rs`）在敲满 `MaxCodeLength` 后
按 `RouterConfig` 的两个开关自动上屏 / 顶字，英文混输开着时第五码不顶；`Engine::shape_code_len` 在 z 模式、
v 模式（`Ctrl+Alt+V` 的 `forced_expression`）与 u / i 面板下返回 `None`，这两项都不会触发。

`Engine` 是对外唯一门面，`Learner` trait 在 `engine` 模块；词库是“用户词 + 主词库 + 稀有词库（`with_rare` / `set_rare_enabled`，缺省关闭）+ 附加词库（`set_extra_dictionaries`，按添加顺序）”的列表，**按优先级从高到低**；同一个词在靠前词库里命中后，后面的词库不再重复产出（跨词库去重、靠前优先：词级在 `Engine::lookup_across_dictionaries`，整句词图在 `sentence::span_candidates`，都按 `text` 挡重），**同一本词库内部的重复不去重**，留给 `ranking::rank` / `dedup_by` 按名次保留最高的一条。繁体输出（`traditional` 开关与 `traditional_map` 映射）依赖 `ferrous-opencc`（`s2tw`）在出候选与上屏边界转换，内部保持简体。候选在 `Engine::simplify_candidates` 里先用 `t2s` 统一成简体并按文本去重（保留排名靠前的一条、合并 `weights`），所以词库里混入的“冊 / 侧”等繁体异体不会出现在简体候选里；繁体模式再在这份简体候选上走 `s2tw` 转回去，也不会出现简繁两条重复。
- 候选排序分两级：先按**结构键**，同一结构下再按**权重**降序、`hit.text` 升序。结构键（`ranking::Scored`）依序：
  ① 覆盖的输入字母数降序（`kaif` 的 开发 先于只覆盖 `kai` 的 开）；② 非末尾的简拼音节数升序（`kai f a` 是 1、`kai fa` 是 0）；
  ③ 末音节完整匹配降序（`xian` 的 先 先于被当成没打完的 想）；④ 词库命中 `exact`（音节数正好等于查询位置数）降序；
  ⑤ 读法层级升序（原样 0 / 模糊音 1 / 一处编辑纠错 2）。不单列“音节数少优先”：覆盖满 + 末音节对上已经等价于“整段被完整读出来”。
  **两处排序键必须同序**：词级 `ranking::rank` 与候选池 `rank_pool`（`PoolRank = (coverage, abbreviated, full_last, exact, tier, weight, sentence_order)`）。
  最后一个 `sentence_order` 只在两条都是整句时参与比较（词候选恒为 0）：整句之间的先后是词图 viterbi 按语言模型排出来的，
  不能再被“词频几何平均”的权重翻一遍——2026-11-11 `就是这样子`（路径分比次优高 20 nat、词频几何平均只有 27 万）
  被 `就是这样字`（49 万）压在后面，用户看到的第一候选就是错的。整句与词之间仍按权重比。
  权重那一项对整句另有 **末字加成**（`sentence_weight_boost`，2026-11-12）：整句末字是后缀 / 语气词
  （子 / 儿 / 们 / 的 / 了 / 着 / 过 / 吧 / 呢 / 啊 / 吗 / 嘛 / 呀 / 啦）时乘 3（上调 200%）——
  这些字当单字出现时词频很低，以它们收尾的整句在“词频几何平均”上吃亏。只影响整句和词候选比权重，
  不改变整句之间的顺序；回放（835 条整句）上与不加持平，属于定向补偿而不是提分手段。
  中英混合组句（`engine/query/mixed.rs`，2026-11-15）：拼音读法在某一格出问题（中间没打完的音节 `c…`+`pu`、
  或尾巴切不动 `github`）时，把整段重切成“拼音音节 + 英文词”，英文词作为词图里的一个 span——本次查询专用一本词库
  （读法就是它自己的字母、词频按词表 Zipf×1000），汉字与英文同一个 Viterbi 排，跨段上文连续。
  四项门槛避免抢正常输入：英文词要盖住出问题那一格、≥3 个字母、本身不是合法音节、那一格不是能纠成通顺拼音的敲错。
  2026-11-15 收紧两条：小写英文段**只在这一格读不出拼音时**才认（`xinghaode` 里的 `ode` 曾把 `hao de` 切成
  `ha` + `ode`）；按 Shift 敲成大写的英文段（`CPU` / `API`）相反——**任何位置都按英文读**，
  与“组词”把大写当英文字面量一致（`has_uppercase_run` 有连续两个以上大写就试混合读法）。
  候选插进池子时 `sentence_order`：音节数 ≥ `ALTERNATE_MIN_SYLLABLES`（4）的输入给 1，排在拼音整句（从 2 起）前面
  ——`ni'de'dian'nao'cpu'xing'hao…` 的 CPU 该压过“川普型号”；更短的输入（`dee` / `woxiangdoa`）给
  `SENTENCE_CANDIDATES + 2`，先让拼音整句（的饿 / 我想的哦啊），自己只当附加候选。
  `trim_sentence_alternates` 不再把含 ASCII 字母的整句算进“最多 2 条”：这条候选是“敲的这段字母正好是个英文词”，
  与只差一两个字的拼音备选不是一类；反引号轮换也要它留在候选窗里。权重照常参与和词候选的比较。
  原先“那一格能纠成通顺拼音就让给纠错”的门（`ananjain` → 按按键）2026-11-15 去掉：真机上它把
  `ni'de'dian'nao'cpu` 的 CPU 整句整个吞掉（纠错读法 `…nao'cu'p` 的“你的电脑粗”/“你的电脑普”也能转通），
  反引号于是没东西可轮换。代价是 `ananjain` 会多一条“阿南jain”整句（排在拼音整句之后）。
  `has_correction` 现在只给句末英文词用，并要求纠错读法**整段**转成字（末尾落单字母不算）。
  连续大写字母从第二个起并回拼音缓冲区（`CP` 起整段进缓冲区，`CPU` 才能当英文词），单个大写仍是辅助码
  （`su'A` → 苏A）。回放（36744 词 / 861 整句）与改前一致：词 89.6% / 整句 80.5%（693 条命中，与改前同）。
  英文词的大小写跟 `english_case` 走（反引号轮换：小写 / 全大写 / 首字母大写）：混合整句在拼词库时按当前档位
  改显示写法、读法仍是小写；句末英文词的 `mixed_sentence` 单独也套一次。缺省小写，与整段英文候选一致。
  带这本专用词库的整句转换**不走 `span_cache`**（缓存键只有音节模式，同一读法在不同大小写档位下文本不同，
  会把上一次的 `cpu` 带过来，反引号轮换后候选仍是小写）。
  **按 Shift 敲成大写的英文词不跟轮换**：`Composition::is_shifted_span` 按缓冲区里的 `shifted` 位判断这一段是不是
  整段大写，是就保留大写（`CPU` 一直是 `CPU`），小写敲的才按档位变。
  整句的**停键延时**（`[candidate] sentence_delay_ms`，缺省 500ms，`0` 立即；Core 缺省 0，CLI / 回放不受影响）：
  设置页“停键时再整句”把它做成 6 档滑轨（`SENTENCE_DELAY_STEPS` / `SENTENCE_DELAY_STEP_MS`：0 档 `0ms`、
  1–5 档 100–500ms，缺省 `DEFAULT_SENTENCE_DELAY_MS` = 最后一档），手改的非整百值按最近一档显示。
  `Engine::sentence_delay_pending` 按最后一键的时间判断，没到点 `push_sentences` 与混合读法都不出整句；
  Server 在 `recompose` 后 `schedule_sentence`，工人循环按 `next_tick` 的剩余时间醒来，`tick` 里 `advance_sentence`
  到点重查一次、把整句补进候选窗（复用 `requery_rescored` 那条刷新路）。反引号是例外：候选里还没有英文词、
  又在延时里时先 `Engine::flush_sentence_delay`（把最后一键的时间按“等够了”算）再 `requery_rescored`，
  否则敲完最后一个字母马上按会当成普通字符进缓冲区（2026-11-15 真机）。
  词级命中权重 = `词频 × 用户权重因子 × (1+同输入串选择次数) × 上下文系数 × 纠错折扣 × 联想折扣`；同输入串选择次数取“输入串键”与“候选完整全拼键（音节空格分隔，如 `wo de`）”两者的最大值（`record_choice_with_reading` 同时记两份、`choice_weight_with_reading` 取最大；`wod` 与 `wode`、全拼与双拼之间共享记录）；上下文系数 =
  `clamp(exp(transition_log_prob − fallback_log_prob), e^-4, e^4)`（`sentence::transition_log_prob`，模型不认识时 log_prob 等于兜底 → 1）；
  联想折扣 = `0.8^k`，`k = max(0, 词字数 − 产生它的读法音节数)`（`lookup_pattern` 带出的更长词）；模糊音命中 0.5。预选按结构键 + 便宜权重
  （`词频 × 用户权重因子 × 纠错折扣 × 联想折扣`）砍到 `limit×2`，不查上下文与同输入串选择次数。
  用户权重因子 `Learner::rank_weight` 替代了原来的 `1 + 全局选择次数`：自造词的权重就是它在用户词库里的词频（初始 = 各字词库词频最大值，
  每次重选 ×1.2），其余词按全局重复次数每次 ×1.15（封顶见 `cloudime-learning`）。
  脚本给的加权 / 降权（`Engine::set_word_adjustments`，词文本 → 系数）也乘在这一层：结构键、读法层级、纠错与联想折扣
  都不动，所以系数只改“同一档里谁更靠前”，覆盖少的词再重也不会跑到覆盖满的词前面。Core 还把这层的分数按文本
  记进 `Query::weights`（`rank_pool` 交回“候选 + 权重”，平台层用它给脚本看排序依据）。
- **紧接数字后的单位 / 量词加分**（`engine/digit_context.rs`）：`Engine::has_adjacent_number()` 优先读壳送来的
  `rescoring_before`，没有时用 `DigitContext.tail`（`note_passthrough` 保留末尾 32 字、`note_committed` 只在以数字结尾时接上、
  `note_backspace` 裁一个字、`note_caret_moved` / `break_chain` / `enter_input_box` / `set_application` / `set_private` /
  转换出的全角标点清空；`ends_with_adjacent_number` 排除 `v1.3`、`1.2.3`、`HTTP2`、`UTF-8`、`foo_2` 这类编号）。
  数字后查询时，原样完整命中、非模糊 / 纠错且 `is_unit(text)` 的单位词词级得分加 `DIGIT_UNIT_BONUS`（3.5 nat），
  同输入串选择次数按同音覆盖满的候选里最大值算；预选阶段不查上下文。标点侧的“数字后 `.` 保持半角”记
  `digits_before`（`punctuation.rs`）：`note_passthrough` / `note_committed` 数末尾连续 ASCII 数字，
  `note_composing` / `note_caret_moved` / `note_backspace` 清或减；只有紧挨光标前的数字后标点才留半角。
- 中英混输的英文词、整句与中文词一起进同一个池子按上面的键排。英文词没有音节读法，结构键借用整段读法的简拼数与末音节完整性
  （敲的是同一串字母），否则英文词会凭“没有简拼、末音节必然完整”天然压过同覆盖的中文简拼读法（`mp` 的 MP 压 门票）；
  英文权重 = 英文词频 × (1+选过次数)，没有词频按 1.0。句末英文词并入整句（`EnglishTail`）不受影响。
- `custom_phrase`（`CustomPhrase` = 输入码 + 上屏文本 + 可选候选显示内容 `title` + 固定候选位置）：`validate_phrases` 保存与加载共用
  （输入码 1–32 个小写字母、文本非空、位置 1–9、同码同文本不重复；`normalize_phrases` 把 `title` 去首尾空白、空串归一成 `None`）；
  `code_matches` 判断是否命中输入码：拼音模式要求敲全；五笔（纯形码，不含 z 模式与 v/u/i 面板）里输入码超过 4 个字母时，
  还可以只敲前 3 个字母 + 最后一个字母（`wujiaoxing` → `wujg`），码表里没有的输入码也靠这条出候选。
  `insert_custom_phrases` 把命中的短语插到指定位置（1 第一位、2 第二位……），同码多条按位置升序占位、位置相同的按保存顺序往后排、越界的排到最后；
  候选的 `display` 取 `title`（为空时渲染侧回退到 `text`，上屏始终是 `text`）。`merge_replacements` 仍把外部给的“输入码 → 短语”表并进来（新条目用缺省位置 2），Core 不管数据从哪来。
  短语不再进配置文件，存在安装目录的 SQLite（`cloudime_platform::phrase::PhraseStore`，固定 `Phrases\Phrase.db`，两张表 `user` / `cloudime_default`）；
  内置那份随升级更新的做法是**同步源**：安装包把同一份文件另存为 `{安装根}\data\phrase-default.db`（每次升级都覆盖），
  `Phrases\Phrase.db` 用 `onlyifdoesntexist` 保住用户短语；Server 启动时 `sync_defaults` 把源里的 `cloudime_default`
  与当前比对，不同才整表替换（`user` 不动），相同 / 源不在则什么都不做。
  旧数据目录里单表 `phrases` 的库由迁移读一次（位置列 `position` 旧 0 基或 `weight` 都换算成 1 基）。Server 启动与热加载（看文件 mtime）时经 `set_custom_phrases` 装进引擎；`CandidateKind::Custom` 不带位置载荷。
- 整句候选同样进这个池子：整句按整段读法给结构键（覆盖满、无简拼、末音节完整、`exact` 为真）；整句权重 = 路径词权重（`词频 × (1+选择次数) × 联想折扣`）
  的几何平均 × 模型系数（`rescore_paths` 里 `clamp(exp(λ·(神经分 − 静态分)), e^-4, e^4)`，没拿到神经分 1.0）。Viterbi 为每条部分路径累计 `log_weight`，
  `Conversion` 带 `log_weight` / `neural_factor`；同文本同读音的词候选不重复插、同文本不同读音的去掉词级那条、整句顶上。
  接了选词模型且输入 ≥4 音节时，`plain_sentence` 一次要 16 条整句路径（否则最多 3 条；短输入只 1 条）：
  `sentence_paths` 把 `k=16` 传给 Viterbi，后者按 `k > BEAM_WIDTH` 开 `NBEST_HISTORIES=4` 条来路、束宽 ×4；
  13 音节以上再沿最优路径每个词界拼最多 3 条“只改一处”的备选（`sentence/viterbi/splice.rs`），
  并按改动处排开（`diverse.rs`，同一处最多留 1 条在前）。重排后 `trim_sentence_alternates` 只保留前
  `SENTENCE_CANDIDATES=2` 条整句，避免把第一页的词候选挤走（2026-11-12 从 3 条收到 2 条）。
- 拼音词级候选在 `rank_pool` 之后、`rerank_choices` 之前由 `engine/query/arrange.rs::arrange_chinese` 按类别重排
  （只动中文候选槽位，整句 / 英文 / 快捷不动）：单字前最多 `WORDS_BEFORE_SINGLE_CHARS=6` 个词，完整同音词再多占
  `EXACT_WHOLE_WORDS_BEFORE_SINGLE_CHARS=7` 内的一个位置（`jushou` 的句首类同音词不被挤到单字后）；首音节单字后
  至多 `SINGLE_CHARS_BEFORE_SPLIT=9` 个先出，拆开完整音节读出的词（`yanpai` 的 `y… an`、`gongfang` 的 `g…`）
  不夹在单字中间：优先按与敲入拼音的编辑距离把贴近的至多 `SPLIT_READINGS_BEFORE_SINGLES=3` 条留在头一批单字后，
  其余排到全部单字之后；无原样整词、无原样多字前缀时留 `UNWORDED_SPLIT_PREFIX_FALLBACK=1` 条与整串只差一次编辑的
  拆读前缀在单字前（`wodei` 的 我的、`cankai` 的 参考）。`Scored.split` 标出 `clean` 输入下含不完整音节的切分
  及其不完整前缀（双拼不算）；这类拆读词在完整全拼下不继承 `y` / `yan` 等短键选词记录（`jietu` 的 饥饿 不抢
  捷途）。整句截完、模型重排后 `keep_single_char_on_first_page` 再把单字前离它最近的未选词挪到单字后，
  保证第一个单字在第一页（`FIRST_SINGLE_CHAR_BY=9`）；辅码筛选态与单音节输入不挪。
- 拼写纠错（`correction`）分两路，都按权重打折、原样读法的候选一直保留：
  ① 整段一处编辑（`engine/query/spelling.rs`）：拼音“不像话”（`unlikely_pinyin`）或末尾落单字母（`trailing_single_letter`）时，把**换位 / 键盘相邻键替换**
  能整段切分的纠正读法作为额外候选（`tier` 2，`correction::loose_segmentation` 允许换位末尾没敲完）；仅末尾落单字母触发时只试换位。折扣换位 0.75、替换 0.70。
  原样输入本身能整段对上一个词 / 短语（`hit.exact` 且读法覆盖整段，或自定义短语 `p.code == scope`）时**不再加任何纠错读法**（否则 `cpan` 会用补出来的
  字母凑成 磁盘 把 C盘 挤掉），折扣也保留不加回补；否则再乘 1.2 / 1.15。
  ② 音节级敲错边（`correction::typo`）：`Engine::expand_positions`（只给整句词图，词级候选不加）对每个完整音节补 **多敲 / 少敲** 仍是合法音节的写法
  （`gan` → `guan`），按 `TypoCosts::typo_cost`（个人敲错表打折）进词图，命中的词 `tier` 1，这样整段合法却不通的 `meiganxi` 也能转出 没关系；
  **删 / 插都不碰首字母**（2026-11-11）：`zhe` 不再是 `he` 的变体，`hao` 不再是 `ao` 的。音节表 413 个里 211 个能靠删首字母变成另一个合法音节，
  放开它等于给每个音节配一批同韵常用字（`zhe` → 和/河/喝/合），个人 n-gram 稍有偏好就把“应该是和羊”顶到“应该是这样”前面；
  声母的省略与混淆分别归简拼和模糊音管。**两字母音节不做删 / 插**（`MIN_MULTI_KEY_LETTERS` = 3）：`zi` 插一个字母就是
  zai / zei / zhi / zui，80 个两字母音节里 72 个有这种落点，全是“在/再/最/只”这类高频字（2026-11-11“就是这样再”）；
  换位（`an` → `na`）与相邻键替换（`zi` → `xi`）照旧。**代价按音节长度缩放**：3 个字母是基准，
  `TypoCosts::typo_cost(kind, accepted, letters)` 对删 / 插乘 `3/letters`（2 字母 ×1.5、4 字母 ×0.75、6 字母 ×0.5），
  换位与替换不缩放。`accepted_typos` 用同一张表，所以这类敲错对也不会再被学习；
  换位 / 替换不在这里补（走①），整段一处编辑的变体上也不再叠。不到 `correction::MIN_LETTERS`（4）或非末尾带简拼 / 残缺音节的切分不加；
  `typo` 变体表按全部音节算一次（几毫秒），在 `Engine::new` 预热，别让第一个用到的按键买单。
  上屏对齐（`commit` 的 `syllable_steps`、`correction_reading_for`、`Correction::typo_pair`）一律按写法归一后再比：
  词库音节是 `v` 写法（`yvn` / `jve`），键盘敲的是 `yun` / `jue`（`standard_syllable` / `canonical_syllable`）。
  不归一的话 `yunnduo` 选 云朵 只吃掉 `yun`、剩下 `nduo` 留在拼音串里（2026-12-13）。
  `syllable_steps` 里整段命中模糊音 / 敲错变体排在“原样写法只覆盖段落开头”之前：`jin'jing` 选 仅仅 时
  最后的 `jin` 要把整段 `jing` 按 in/ing 模糊吃掉，不能先按原样 `jin` 吃掉三个字母、把最后那个 `g` 留在缓冲区
  （没打完的前缀仍排在变体前，`shijia` 选 时间 仍是 `jian` 没敲完）。
  `Query::correction` 恒为 `None`、缺省拼音行不画删除线；`Scored.correction_id` 记录每条候选来自哪一条一处编辑纠错读法，
  查询结果 `Query::display_correction` 取排得最靠前的纠错读法对应的 `Correction`。`[candidate] correction_display`（设置
  “输入字母串纠错显示”，缺省关）打开时 `marked_segments_with(true)` 用 `Correction::marked_segments()` 输出纠正后拼写和
  `MarkedKind::Corrected` 原错误字母，`marked_segments_with(false)` 保持敲的字母原样。渲染端 `PreeditStyle::Struck`
  在 CloudUI（顶层行 / 候选窗）和 TSF 内绘窗都用 `extra`（额外内容色）画删除线，不改 `Tone::Online` 等其它用途。
  上屏按那处编辑或音节级敲错换算消耗与敲错对。`engine/correcting.rs` 已删；
  `TypoCosts::correction_penalty` / `correction_transpose_discount` 已无路径调用（类型保留，CLI `--tune` 的 `correction` / `correction-transpose` 已移除）。
- 中文音节纠错（`correction::proofreading`）：随包 `data/proofreading/中文音节纠错.tsv`（`词\t正确读音\t错误读音`）。Server 启动时读入 `SyllableCorrections`，
  `Engine::set_syllable_corrections` 挂上；`query_reading` 在整段输入正好等于错误读音时，按正确读音查词库，把命中的词以 `correction = 0.9`（原权重 90%）加进候选池，
  `Scored.proofreading` 记规则下标。候选的 `syllables` 仍用错误读音（上屏按用户实际敲的音节消耗），`Candidate.syllable_correction` 记纠正的字下标与正确读音；
  Server 的 `row::from_candidate` 把它变成 `Row.inline`，渲染器给纠正的字用 `Tone::TranslateFresh` 色、读音用翻译字体；TSF DLL 的 GDI 候选窗也按
  `syllable_correction` 分段，用候选 / 翻译字体和 `tip_fresh` 色画。上屏时 `commit_with` 见到
  `syllable_correction` 跳过 `Learner::record` / `record_choice` 与形码 / z 模式学习，也不记 `LastCommit.chosen`，不会反向抬高正确词。
  协议 v29 给 `Candidate` 加了 `syllable_correction`，DLL 必须同源重装。

`EngineSession` 保存可挂起的组句、标点、历史与学习链，`Engine::swap_session` 在同一个引擎里交换输入状态，共用词库与落盘服务。切换上下文时清除查询及异步重排缓存，并由平台恢复各自私密状态。

逐字输入模式（`Engine::set_character_input`）：查询生成完候选后只留**第一个音节的单字**（`keep_single_characters`；按第一切分的音节文本匹配，残缺音节按前缀），选一个字后 `Composition::select_prefix` 把该音节连同后面的 `'` 一起吃掉，剩余拼音进入下一个音节。拼音行由 `marked_parts(..., character)` 把最后一段拼音按第一音节切开：当前音节 `Typed`，剩余音节 `Rest`；renderer 把 `Rest` 画成角标色（`theme.colors.badge`）。回车是“这个字母不当拼音”：`Engine::commit_literal_letter` 把最前面那个**字母**原样并进已选文本（`dian'nao'cpu` 选完 电、脑 后剩 `cpu`，回车输出 `c`，再按输出 `p`，再按输出 `u`；`pu` 这种完整音节也只吃一个字母），还剩字母时返回 `None`、整段选完才交给应用；按 Shift 敲的字母按 `shifted` 位还原成大写。拼音行在提交过字母之后整段画角标色（`Composition::last_selected_is_letters` → `marked_parts(..., rest_from_start)` 让 `split_character_rest` 以 0 切分）：剩下的不再是“当前音节”，接着按回车输出的仍是字母。主键盘 `/`（`VK_OEM_2` + 字符 `/`，不带 Ctrl / Alt / Win / Shift；小键盘除号不算）只在候选窗口显示（组句中）的中文状态、且当前方案支持时由 TSF `would_eat` 吃掉、送 Server 的 `character_input_key` 切换；`/` 在组句外走普通标点。全拼 / 双拼逐音节；形码里五笔（`Table::supports_character_input()`，固定 4 码、关闭数字编码、开 z / 通配）逐字，声笔不支持（`Router::character_input_supported()` 按当前表挡掉）；热加载换到不支持的方案时 Server 会 `set_character_input(false)`。右 Alt / AltGr 不再被输入法占用，原样交给应用。候选窗口销毁（`Composed` 变 `None` / `reset_composition`）时自动 `set_character_input(false)`。
五笔逐字输入模式：`shape_character_segment`（`engine/mod.rs`）从作用域开头切第一个单字码段，每字最多 4 个码位（字母或 `;` 空码），满 4 自动分段、`'` 手动分段；`query_shape` 只用当前码段查表并过滤多字词 / 禁用一级简码 / 跳过 user_hits、extended、英文混输与提示；`consumed_by` 只消费当前码段（`select_prefix` 顺带吃掉后面的 `'`），空格走正常 `commit_index` 选当前高亮候选；`marked_parts` 按码段切出当前 `Typed` 与后续 `Rest`（`split_shape_character_rest`）。Server 在 `apply_chinese` 里让字母 / `;` / `'` 直接 `engine.push`，绕过四码唯一 / 第五码顶字 / 组合变换；`character_input_supported` 用当前表判断而不是只看方案枚举。

逐字输入模式时造词（`Engine::set_character_input_word`，缺省关）：`commit_with` 在逐字输入模式下选中中文时置 `character_selected`；整段正常上屏前若置位，`create_character_word` 把 `Composition::selected_text()` 整段当用户词：拼音方案 `knows_word` 为真只 `record` / `record_choice` 加重，否则 `learn_word` 初始权重 2000；五笔方案按五笔词组规则算码（`Table::word_code`），静态码表里已有该文字就不重复造，否则 `learn_shape_word` 初始权重取 `shape_z_auto_learn_weight`（“Z 模式自动造词权重”，缺省 2000，不看 `z_auto_learn` 是否开启）收进形码用户词库。`Esc` / `Enter` / `Insert` / `Shift+Enter` 不走这条路径；按 `/` 开关本身不改标记。

V 模式人名输入造词（`Engine::set_v_mode_name_word`，缺省开，`[input] v_mode_name_word`）：`commit_with` 在 `v#` 取名模式下、且这一项不是“还留在组句里的姓氏 / 名字字”（`name_selection_keeps_composing` 为假）时记下人名；整段上屏前 `create_name_word` 按姓氏表（最长匹配，复姓优先）与名字表逐字还原读音（`name_pinyin`，`segment_longest_prefix` 切分复姓如 `ou yang`），表里查不到的字不造（宁可不记也不写错读音），`learn_word` 的初始权重取 `initial_user_weight`。

全拼的英文字面量：`Engine::push` 遇到大写字母走 `Composition::push_literal`，大写不进拼音缓冲区（不参与匹配），按 `literals: Vec<Literal { at, text }>` 记在缓冲区字节偏移上；`select_prefix` 把开头 / 结尾的字面量并进已选文本（`su'A` → “苏A”、`K'ba` → “K吧”），后面还有未选拼音时正好落在边界上的字面量归剩余拼音（`quGitHub…` 选 去 后仍剩 `GitHub…`），`typed_text` / `typed_scope` 按位置插回去给拼音行；双拼辅助码仍走 `push_shifted`，大小写规则不变。带字面量的整词查询按 `typed_scope`（`Composition::typed_letters` / `typed_letter_offset`）：`push_english` 用小写后的原样输入匹配并保留字面量位置的大写（`Run` → Run、`GitHub` → GitHub），`split_mixed` 用带原样大写标记的输入切分并让大写英文词在同段数时优先于拼音读法（`nidediannaoRun` → 你的电脑Run；专用词库的英文词读法键用大写，与主词库的小写拼音键隔离，同音汉字不抢英文词）；整段拼音切不动但中英混合能切成「英文词 + 拼音」时（`GitHub上下载`）直接出这条整句（`mixed_only_query`）；`commit` 的 `literal_candidate_input` 对已含字面量字母的中文 / 整句 / 英文候选整段吃掉字面量，`typed_display` 在 `english_only_query` 里也按原样显示。

`InputHistory`（`history.rs`）按应用分桶保存最近上屏的文本：每个应用 256 字、最多 16 个应用，默认 60 秒没上屏就过期；应用读不到光标前文时，整句模型与选词模型用它当前文。`Engine::set_application` 切桶，`Engine::enter_input_box` 清当前应用（DLL 送来的 TSF 上下文标识变了时由 Server 调）；时长由 `[candidate] context_memory_seconds` 控制，0 表示永不过期。

`Engine::raw_preedit()`（`engine/raw/`）只读返回 `RawPreedit { text, cursor_bytes }`：完整未上屏组合（已选文本 + 未选拼音）及 UTF-8 字节光标，与随后 `take_raw()` 共用文本生成，保留大小写、显式分隔符及光标后的剩余内容；不运行候选查询、不学习、不记日志、统计、历史或展示回报。首位固定 0，末位固定完整文本长度；`take_raw()` 的提交和清理顺序不变（回车 = 已选文本 + 剩余拼音原样，去掉手敲的 `'`；已选段在选中时已各自记过输入日志，这里只补未选拼音那一段）。

拼音串**显示**走另一条路：`Query::marked_segments()` 把最优切分按音节用 `'` 拼起来（`join_marked`），光标后的剩余拼音另起一段、前面带一颗 `'`，所以显示串可能与敲的原文不同（`ni'hao` 是拼出来的）。光标前**末尾**那颗手敲的 `'` 没有“下一个音节”可接，`join_marked` 会丢，所以在 `marked_segments` 里补回来（光标后还有拼音时不补 —— 那一段自己就带一颗）；`segments_cursor` 早就按“显示串里有它”算光标，补上正好对齐。
双键拼音关掉“显示原始输入按键”时显示的是**展开后的拼音**（`es` → `shou`），显示串的字母跟敲的按键不是一回事，`Query::expanded_pinyin` 让 `segments_cursor` 把光标落在这段显示的末尾（不然它会拿“光标前有几个按键”去数展开串里的字母，`es` 就画成 `sh|ou`）。

`Engine::discard_input` / `EngineSession::discard_input` 用于隐私能力变化时无痕清理输入，包括透传缓冲、学习链和暂存词汇曝光；`set_private` 只切换写入开关，保留已输入的组句。

## crates/cloudime-learning

- `FrequencyLearner`：用户选择次数（`user.tsv`）、按输入串 / 候选完整全拼记的选择（`user-choices.tsv`，词级排序里同输入串或同完整拼音选过的优先）、
  导入 / 旧版用户词（`user-words.tsv`，主词库同格式，词频固定 `USER_WORD_FREQUENCY` = 100）、个人英文词（`user-english.tsv`，
  回车原样上屏的英文词与选过的英文候选，与随包英文词表一起出候选且在前）、
  个人敲错表（`user-typos.tsv`，接受过的 (敲的, 要的) 音节对；上屏纠错读法时用它算敲错对，整句词图的音节级敲错边也按它给 `TypoCosts` 打折）与个人 n-gram（`user-ngram.tsv`，Core `sentence::UserNgram`，
  二元 + 三元在线计数，整句转换与词级排序里与静态模型插值）。`Learner::is_user_word`（在自造词库或导入的用户词里）给候选窗的“造”角标用。
  2026-11-11 给个人 n-gram 加了三道闸（都在 `sentence` 里）：“应该是和羊”就是这套连招打出来的——
  ① 三元要 `MIN_TRIGRAM_SUPPORT`（5）次证据才启用，`应该是 和 羊` 只见过两次、分母也是 2，原本会被平滑成 0.63 的“铁律”；
  ② 单条边最多比静态模型高 `MAX_BLEND_BOOST`（6 nat），个人偏好不能一个人把整句翻过来；
  ③ 学习用的上文不跨组句：`CommitChain::learn_context` 只在“前两个词出自同一段拼音”时给三元上文，隔几秒的两次单独输入只记二元
  （打分仍用完整 `context`，文本衔接是事实，只有学习要保守）。重排那一侧也加了一条：带纠正代价的路径不给模型加分
  （`rescore_paths` 把 δ 钳在 ≤0），纠正该不该赢由静态模型定，模型只负责在同等代价的路径之间挑。
  自动造词另有单独的 SQLite 自造词库（`UserWordBank.db`，`user_word_bank`）：位置由壳决定，Server 按 `[word_bank] user_file`
  解析（缺省 `WordBank/UserWordBank.db`，即安装目录的 `WordBank\`；也可写绝对路径），CLI 缺省仍与词频文件同目录（`FrequencyLearner::from_path`）；
  连着选出的两个词合起来词库没有、且连续两次
  （同一段拼音分次选完 / 分两段打，两条阈值都是 2）就记成用户词；初始权重 = 各字在词库里的词频最大值（上屏时 `Engine::initial_user_weight` 算好传给 `learn_word`），
  之后每重选一次 ×1.2、撤销退一次，权重直接当用户词库的词频用，与 `user-words.tsv` 合成一张小词库（`rank_weight` 对自造词返回 1、其余词按全局重复次数每次 ×1.15，撤销靠 `counts` 回落）。
  同段分次选完的是手动自造词（`learn_word`），两段打的是低意图自动造词（`learn_auto_word`）：自动词的 `base` 同样记真实初始权重，
  未转正时 `BankWord::weight()` 把它压到 `AUTO_WORD_MAX_WEIGHT` = 20，复用满 `AUTO_WORD_PROMOTION_REPEATS` = 3 次转正后恢复按 `base` 算出的正常权重；
  旧库里只存过 20 的自动词转正时最低抬到 `PROMOTED_AUTO_WORD_WEIGHT` = 2000（与逐字输入造词一致）。
  分次选词、整句上屏与两段连选再次拼出已有的自造词都算一次复用（`Learner::reuse_user_word`，同一趟上屏 `try_auto_word` 与 `finish_buffer` 只记一次），
  整词候选直接选中走 `Learner::record`，都会让这条 ×1.2、自动词复用满 3 次转正。
  表里还有一列 `language`：`中文`（自动造词 / 整句收录，按拼音音节查、进用户词库）与 `英文`（Ctrl + 回车 收录的整串字母，进个人英文词表、大小写不敏感地整串匹配，
  初始权重固定 `ENGLISH_WORD_WEIGHT` = 1000）。旧库没有这一列时按中文读。
  设置页“词库”的“用户自造词”表列出这份库（`cloudime_learning::user_word_bank` 公开了 `load` / `save` 与 `BankWord::set_weight`）；
  读列表前先调 `server::flush_learning()` 请 Server 把内存里的最新自造词落盘（新建窗口、切到词库页、点刷新列表都会走），免得刚学的词还在内存里看不到。
  改权重 = `base = 新权重`、`repeats = 0`、清 `auto`（显式改权重视同转正，之后的选择从新权重继续涨），删除就是整条去掉。
  Server 在跑时走 `ClientMessage::UserWord` 由它改内存并立即 flush（否则退出时刷盘会把设置页改的文件盖回去）；
  连不上 Server（没在跑）时设置页直接读写 `UserWordBank.db`。
- `InputLog`：输入日志（`input-log.jsonl`，每次上屏一行：敲的键、切分、看到的前几个候选、选了第几个、来源、纠错（字段保留、现已恒 false）、撤销，
  Core `InputLogger` trait 的落盘实现，`[general] input_log` 缺省开，只写本机，给离线回归评测与个人模型用）。
- `UsageStats`：输入统计（`usage.tsv`，按天记汉字 / 中文词 / 英文词 / 上屏次数，Core `UsageMeter` trait 的实现，Engine 每次上屏 `Usage::of_text` + 按来源定词数，
  整句按 `segment_text` 切词数；与输入日志无关，设置“调试”页的“输入统计面板”显示）。
- `VocabularyBook`：词汇记录（`user-vocab.tsv`，Core `VocabularyTracker` trait 的实现：候选窗口里出现过 / 上屏过的词各记几次；Core 私密输入统一跳过曝光和提交写入；“看到”按上屏那一刻屏幕上那一页算，壳每次画完 `Engine::note_displayed` 告知当前页；`[general] vocabulary` 关掉后 `Engine::recording_vocabulary()` 为假，曝光与上屏词汇都不再记，候选与翻译 Tip 照常显示）。
- 各表落盘走 Core `storage::write_atomic`（临时文件 + fsync + 改名），加载按行容错（坏行警告跳过，真读不了壳退回内存学习），
  Server 处理消息时顺带按 `LEARNING_FLUSH_INTERVAL`（60 秒）调 `Engine::flush_learning` 落盘；崩溃由 Server 进程兜底重启，见 architecture.md“崩溃不丢”。

## crates/cloudime-format

`.qj` 数据容器（`Container` mmap 读、`Writer` 写、`Table<T>` / `Text` 零拷贝视图、`hash` 可落盘哈希索引、`Metadata` 名称 / 许可证 / 署名）。
魔数是 `CLOUDIME`；改名前的 `QINGJIAN`（随包 `data-v2` 还是它）读的时候一并接受，容器布局一字未动，写出去仍是 `CLOUDIME`。随包数据重生成、`data.lock` 换到新 tag 后可删这段兼容。
语言模型能 `write_qj` / 从 `.qj` 打开，启动 50 ms；`cargo run --release -p cloudime-dict-convert -- pack lm --name … --license …`
生成 `data/generated/lm.qj`，Windows 打包（`apps/windows/installer/build.ps1`）在 TSV 更新时自动重打并只把 `.qj` 与 `WordBank\Dict.db` 打进包。词库改走 SQLite（`word-bank` 子命令写 `WordBank\Dict.db`）。设计见 `docs/design/architecture.md`“数据文件：`.qj` 容器”。

## crates/cloudime-ids

汉字 IDS 组字索引：`⿰木木` → `林`。数据文件是 `Kind::Ids = 8` 的 `.qj`，打开即 mmap：

| 分节 | 内容 |
|---|---|
| `TEXT` | 规范化 IDS 首尾相接（UTF-8） |
| `KEYS` | `IdsKey`（16 字节：`start` / `first_entry` / `len` / `entry_count` / 两个预留 `u16`），按 IDS 字节序排序 |
| `HASH` | 开放寻址表，槽里是 `KEYS` 下标（`cloudime_format::hash`） |
| `ENTR` | `IdsEntry`（8 字节：码位 / 来源位图 / 标记位图） |
| `BYCH` | 可选；`CharKey`（8 字节：码位 / `KEYS` 下标），按码位排序，每个字只留第一条 IDS（递归展开用） |
| `COMP` | 可选；难输入部件表（第二版）：`Component` 28 字节（码位 / 五类千分比 / 笔画 / 主分类 / 标记 / 预留 / SVG 偏移与长度 / 预留），按码位排序 |
| `CTEXT` | 可选；部件 SVG 文档首尾相接（UTF-8） |

来源位图按 BabelStone 文件里的字母顺序：`G/H/M/T/J/K/P/V/U/S/B/X/Z`（`SOURCE_LETTERS`）；
`[K]` 这类方括号里是“虚拟字形”的来源，与括号外一样计入；`UCS2003` 单独一位（`SOURCE_UCS2003`）。
标记位 `FLAG_VARIATION`（`〾`）、`FLAG_UNENCODED`（`{n}`）、`FLAG_WILDCARD`（`？`）。

解析：前缀递归下降，支持标准运算符、两字母缩写（`LR/UD/OC/…`）、`？ ? ⬚` 统一成全角 `？`、
`{n}` 记为未编码叶子；`〾` 可以出现在任意子树前（数据里有 `⿸{13}〾⿻一㇄`），解析时去掉、只留标记。
精确查询不接受 `？` / `{n}`；哈希没命中时再按 `KEYS` 扫一遍“递归展开”：数据里的叶子用 `BYCH`
换成它自己的 IDS 再比，深度上限 12，按字去重（`⿱口⿰口口` 因此能查到“品”，数据里存的是 `⿱口吅`）。
比较叶子时 `variants.rs` 把“同一部件的书写变体”归一：`釒/钅→金`、`氵/氺→水`、`亻→人`、
`讠/訁→言`、`扌→手`、`忄/㣺→心`、`礻→示`、`衤→衣`、`刂→刀`、`灬→火`、`艹→艸`、`辶→辵`、
`饣/飠→食`、`纟/糹→糸`、`爫→爪`、`罒→网`（“鑫”= `⿱金鍂`、`鍂` = `⿰釒金`，不归一查不到）；
不做形近、简繁合并。通配查询按 `KEYS` 扫描，`？` 匹配任意单个子树，结果按码位升序、
按字去重，最多 200 条。

生成（实测：108,175 个规范化 IDS 键、97,680 个字、108,403 条记录；
`〾` 去掉后少数键合并，所以比源文件的 108,425 条少）：

```powershell
cargo run --release -p cloudime-ids-build -- --ids assets/ids/IDS.TXT --out data/generated/ids.qj
```

本机 release 实测：精确查询整进程约 12 ms（大头是打开时校验 10 万条键），
`⿰木？` 通配整进程约 25 ms，UI 常驻打开后单次查询远低于这个数。

命令行冒烟：`cargo run -p cloudime-ids --bin ids-query -- "⿰木木"`（缺省读
`data/generated/ids.qj`，`--data` 可换路径）。

源数据：`assets/ids/IDS.TXT`（BabelStone，Unicode 16.0，97,680 字，108,425 条 IDS，
SHA256 `CC2A0A97E6A51ED6EBE59870EF2AF66E83F3C3C27387D79B4441BB2D791D78B1`）。
文件头自相矛盾（顶部 16.0 / 97,680，正文第 3 节仍写 15.1 / 97,058），以实测 97,680 行为准。
`.gitattributes` 把它标成 `-text`，避免换行转换改字节。

`assets/ids/components.tsv` 是难输入部件清单（554 项）：字符 / 笔画（13 = 13+）/ 分类（留空 = 自动算）/ 启用。
初始清单按字统网的笔画分组整理，字符与笔画是事实数据；分类由 `ids-build` 从 IDS 树的位置统计算出。

`IdsDatabase::components()` / `component(char)` / `components_with_stroke(u8)` 读 `COMP`；
`ComponentRole::{Surround, Top, Side, Bottom, Other}` 对应 `0..=4`；分类页用 `roles` 千分比
（阈值 100‰）决定一个部件出现在哪些分类下。

## crates/cloudime-plate

车牌对照表：`Kind::Plate = 7` 的 `.qj`，`PLAT` 定长记录（key / 车牌 / 完整地名 / 短地名的 `TEXT` 偏移与长度）+ `TEXT` 字符串 arena，打开即 mmap。
key 是“省份简称拼音 + 字母”小写（`苏A` → `sua`），记录按 key 排序，`PlateTable::lookup` 精确查、`prefix` 前缀查（最多 `limit` 条）。
生成：`cargo run --release -p cloudime-dict-convert -- plate --out data/generated/plates.qj`，原始 xlsx 在 `assets/plates/`；
安装包把它装到 `{app}\data\plates.qj`，Server 装配时读进 `Engine::set_plates`，V 模式 `v@` 用它出“苏A / 江苏省南京市 / 江苏南京”。
拼音方案按 key 前缀查；五笔方案改按省份字的五笔编码解析（`v@iynt'c` → 沪C），扫表匹配 `plate` 的第一个字与 `'` 后的字母（忽略大小写），等价取前 12 条记录。

## crates/cloudime-translate

本地词典与翻译 Tip：查词条释义（`.qj` 青简容器按 `Kind::Glossary = 3` 映射读取，或 `.db` SQLite），
以及“这个词条学没学会”的学习状态。词典有两处来源：安装目录 `LocalDictionary\`（随包）
与用户目录 `%LOCALAPPDATA%\CloudIME\LocalDictionary`（下载）；两份 `dictionaries.list` 由
[`Manifest::load_layered`](../../crates/cloudime-translate/src/manifest.rs) 合并，用户目录优先、同名文件只列一次，
`path_of` 先找实际存在的文件。词典文件只读、学习状态在用户数据目录的 `translate.db`。安装包只带英文
`glossary-en.db`；德语 / 西语 / 日语 / 越南语在“设置 → 翻译 → 下载其他词典”里获取（见 `crates/cloudime-glossary-store`）：

```sql
CREATE TABLE entries (dictionary TEXT, word TEXT, input_times INTEGER, learned INTEGER,
                      PRIMARY KEY (dictionary, word));
```

`.db` 词典的表结构（见 `glossary/db.rs` 的文件头注释）：总表 `words(id, word, translation, pos, reading)`（一个中文词可有多条、
每条一个译词，`pos` 可复合、`reading` 是译词的读音（日语假名），没有就空）+ 副表 `contents(id, initials, pinyin, word, reading)`
（拼音首字母 / 拼音 / 中文词的索引，`reading` 与 `pinyin` 同值；查词先走它、再回总表；副表要列全，漏登记的词查不到）。
读取端对**没有 `reading` 列的老结构**降级兼容（`Db::has_reading`，查不到读音、其余照常）。
`Learning::record_commit` 把译文上屏的次数 +1、到 `need_times` 就把 `learned` 置上；“重置学习内容”= `reset`（删掉该词典的行）。
`.db` 词条的写入 API 在 `glossary/edit.rs`（`create_database` / `list_database_entries` / `save_database_entry` /
`delete_database_entry`）：只改 SQLite 词典，短事务并等锁（2 秒）、兼容无 `reading` 列的旧表；
保存时同时重写 `contents` 副表的那一行，`pinyin` 留空则索引行不带拼音；`.qj` 仍是只读容器。
`TranslateError::Invalid` 用于空词条 / 空释义 / 词典已存在等调用方输入错误（文案中文，`#[error]` 直接透出）。

两种词典的查词开销（`cargo test -p cloudime-translate --release -- --ignored --nocapture lookup_latency`，
拿 `glossary-en.qj`（232213 词）与它转出来的 `.db` 各查 2 万次命中 + 2 万次未命中，三轮取稳）：

| | 打开 | 命中 | 未命中 |
|---|---|---|---|
| `.qj`（mmap + 开放寻址哈希） | ~11 ms（逐条校验偏移，安全换来的） | **0.30 µs** | **0.07 µs** |
| `.db`（SQLite，`prepare_cached` 复用语句） | ~0.6 ms | 42 µs | 20 µs |

差两个数量级，但**开销在 SQLite 的每次查询机制上**（VM 执行、B 树定位、行解码、`TEXT` 拷成 `String`），
不是读盘：开 `PRAGMA mmap_size` 只快约 12%（42→37 / 20→18 µs），所以读取端不开它、留住小页缓存。
对翻译 Tip 没有影响——每帧只查**高亮那一个**候选（按键 / 轮询时才出帧），40 µs 在噪音里；
真要为“一屏全查”这类批量用法铺路时，`.qj` 才是那份快的格式。

## crates/cloudime-glossary-store

“设置 → 翻译 → 下载其他词典”的下载端。云朵仓库只放一个极小索引
[`assets/glossary/index.json`](../../assets/glossary/index.json)（`version` / `glossaries[]`），数据文件仍指向
青简 `qingjian-dicts` 的 Release，不镜像：

- 索引默认从 `raw.githubusercontent.com/WhiteCloud-OuO/CloudInputMethodEditor/main/assets/glossary/index.json`
  取，失败回退 jsDelivr；`CLOUDIME_GLOSSARY_INDEX` 可覆盖（调试 / 镜像）。成功取到的索引缓存在
  `%LOCALAPPDATA%\CloudIME\cache\glossary-index.json`，编译期还用 `include_str!` 嵌一份兜底；
- 每条 `Entry` 钉 `bytes` / `sha256` / `urls` / `license` / `author` / `source`；下载时按 `urls` 顺序回退，
  流式写临时文件并校验大小与 SHA-256；
- `.qjz` 是 gzip 压过的 `.qj`：解压到 `.qj.part`，限制压缩比与解压后大小，`Container::open(..., Kind::Glossary)`
  校验通过后才改名成 `glossary-<语言>.qj`，并写 `glossary-<语言>.qj.version` 边车；
- 失败 / 取消都不动旧文件；删除只删 `.qj` 与边车，不碰配置与学习库；
- 索引更新工具 `tools/release/glossary-index.py`：读青简 `index.json`，逐个 Release 读 `manifest.json`，
  生成云朵索引；`--check` 校验格式、哈希、许可与 URL。

## crates/cloudime-neural

`CharScorer`，Core `sentence::SentenceScorer` trait 的实现：candle 加载字级 Transformer（GPT-2 风格 decoder，训练仓库（本地 `../train`，私有，不在本仓库）导出的
`model.safetensors` + `config.json` + `vocab.json`），给“前文 + 整句”按字累加 log 概率；前文的每层 K / V 缓存（`PrefixCache`），
同一段前文只算一次，每个候选只算自己那几个字。缺省 CPU（candle 自带的 gemm）；crate 还留着 `accelerate` / `metal` 两个 features，Windows 上没人开。
`.qjm`（`qjm` 模块：`.qj` 容器 `Kind::Model` 装 `config` / `vocab` / 权重三节）是随包与用户目录的形态；`find_model` 在目录里挑模型时优先**词表含汉字**的那份（各用途的模型可以放在一起），都不像字级才退回文件名排序第一份。

Engine 侧在 `engine/rescoring/`：接了打分器就取 Viterbi 前 `RESCORE_PATHS` = 6 条路径按 `路径分 + λ·(神经分 − 静态二元分)` 重排（λ `NEURAL_WEIGHT` 0.5，
个人 n-gram / 用户加分 / 代价不动），分走“前文 + 文本 → 神经分”缓存 `NeuralCache`；同步打分器（`with_sentence_scorer`，CLI 评测）当场补分，
异步的（`with_async_sentence_scorer`，后台线程 `RescoreWorker`）查询不等模型：缺分的记下来，壳停键后 `request_rescoring`、`poll_rescoring` 到了再 `query` 一次。
前文优先用壳给的应用光标前文（`set_rescoring_context`），没有用本会话最近 64 个上屏字符。CLI `--neural <导出目录>`（`--neural-weight` / `--neural-context` / `--neural-async`）。

`zhiyi`（feature `zhiyi`，Windows 用）是知意 1.4V2-Long-L12 的 int8 ONNX 选词模型：`ChoiceScorer::load_onnx(dir, onnxruntime.dll, threads, cache)` 运行时动态加载
ONNX Runtime，读 `laya.int8g.onnx`、`tokenizer.json`、`unified_vocab.json`；`threads` 取 `[candidate] zhiyi_threads`（缺省 4，1–32；设置页列 2 / 4 / 8 / 16）。
只走 CPU：DirectML / GPU 路径已于 2026-12-13 移除，设置页也不再提供 GPU 开关；以后接入的模型同样只走 CPU。
输入序列 `<bos> 前文 <eos> <mask>×拼音单元 <eos> <mask>候选… <eos>`，
`f:zhong` / `p:g` 对音节完整 / 前缀；解析器与词库用 `v` 写 ü（`jve`），发给模型前经 `unit_name` 映射回模型的标准单元（`f:jue`、`p:ju`，未打完的前缀把 `v` 换回 `u`），
`score` 给每条候选一个 logit，`compose` 用 composition 头给每个音节一行字表 log 概率。
模型字表与词库 / 语言模型相互独立：换成万象词库后，含章与知意字表按词频加权的覆盖率仍分别在 99.97% / 99.91%，不需要重训。
选词档位 `[candidate] zhiyi_tier`（`smooth` / `balanced` / `precise`）由 `cloudime-platform/src/config/zhiyi_tier.rs` 的 `ZhiyiTier` 映到 Core 的 `ChoiceTier`：
候选窗 5 / 9 / 18 条、中文前文 32 / 64 / 128 字（英文 ×1.5），常数在 `cloudime-core/src/engine/choice/tier.rs`。
Server 热加载时 `apply_model_config` 只调 `set_choice_tier`，不卸载模型；`ChoiceRequest` 的缓存键含前文与候选文本，换档后自然不命中。
知意分词（`zhiyi/bpe.rs`，只做编码）不再用大 `HashMap` / `tokenizers`：词表是字符串 arena + 定长条目 + `cloudime_format::hash`
开放寻址槽，合并规则按 `(left, right)` 排序存 `Vec<MergeRule>`，加载时直接流式反序列化建表并 mmap 只读解析 `tokenizer.json`
（不先把 32 MB 文件拷进堆）；重复合并规则仍后一条为准（等价于旧哈希表覆盖）。
ONNX 会话保留默认的 CPU arena 与内存模式：2026-12-24 实测（ORT 2.0 rc13 + int8 图，优化缓存加载）关闭
`with_memory_pattern(false)` + CPU `with_arena_allocator(false)` 只省约 1–3 MB 稳态私有内存，短输入慢约 5%、
长上下文慢约 30–60%（20–21 ms → 26–33 ms），因此不关；优化图缓存逻辑与线程数不变。
`zhiyi::choice_model` 把它接到 Core 的 `ChoiceModel`。模型权重 Apache-2.0，随安装包放在 `Models\laya-zhen-long-l12-int8g\`
（用户目录 `%APPDATA%\CloudIME\models\zhiyi-onnx\` 可作为替换）；运行库装到 Server exe 旁边
（`apps/windows/scripts/fetch-onnxruntime.ps1` 取 Microsoft.ML.OnnxRuntime 1.24.4 的 CPU 包，约 14.2 MB）。

Core 侧 `engine/choice/`：`ChoiceTier`（流畅 5 条 / 32 字、均衡 9 / 64、精确 18 / 128）、`ChoiceRequest`（前文 + 拼音单元 + 候选文本），
`ChoiceWorker` 后台线程只算最新一页 / 一批出字，`ChoiceRanker` 缓存最近一页分与 8 张 `CharTable`。
`rerank_choices` 在候选排序后只把前 N 条里盖住整段输入的候选按“模型 log softmax + 二元 LM + 原位置先验”挑最好的挪到组首；
其余整句备选也按融合总分降序填回整句槽位（`70a28977`），避免随后 `trim_sentence_alternates` 按长度先到先得
裁掉模型真次优的整句；首位是未学过的词库词且前文至少 `UNLEARNED_CONTEXT_MIN_HAN=2` 个汉字时，
敲出读音那一组的 LM 与位置先验分别乘 `UNLEARNED_CONTEXT_LM_SCALE=0.7` / `UNLEARNED_CONTEXT_PRIOR_SCALE=0.25`
（`19b479dc`，已学词仍用完整先验）；一处编辑纠错候选按纠正后的拼音串再尝试 `align`（`2446e32d`），
`display_corrections` 交给 `rerank_choices` 用来对齐与查已学词记录。
短语输入（4–8 音节）整句备选很容易占满模型窗口，正确的词根本没进比较：这里会把重排前最好的词候选补进
`ChoiceRequest`，它的位置先验 / LM 按 `FALLBACK_TERMS_SCALE=0.1` 算（原排名被整句候选挤乱，不能照算），
让模型分自己决定能否升到第一；重排后 `keep_word_candidate_near_top` 再把它保在前 `SENTENCE_CANDIDATES`（2）条。
2–3 字词本来就在窗口里，不补（补进去反而会把正确的词挤掉）；>8 音节交给整句候选，不抢长句第一页。
不再为短语单独加载基本模型：补窗后知意短语的 Top1 明显高于基本，Top3 基本持平；多加载一份只会多占内存。
`char_table` 给 Viterbi 的词加 `char_emission`（字分布相对该槽最好的字，下限 −12，改读音固定 −4，×0.5）。
`rescoring_pending` / `request_rescoring` / `poll_rescoring` 与整句重打分共用同一条停顿后后台链。
试探性转换（纠错比分 `best_correction_score`、句末英文比分 `mixed_score_against_correction` / `mixed_beats_plain`、
跨音节换位试探 `boundary_transpose_candidate`、上屏后的学习复盘）只读已有 `CharTable` 缓存，不往后台出字队列记新请求：
否则像 `zimuchaun`（末尾 `un` 撞上英文缩写 `UN`，纠错变体有十几种切分）一次查询会请求超过 8 张表，缓存来回淘汰，
`compose_wanted` 永不清空，壳反复重查导致整句候选疯狂闪烁。

## crates/cloudime-lm

`BigramModel`，Core `sentence::LanguageModel` trait 的实现，从 `data/generated/lm.qj`（或 `lm-unigram.tsv` / `lm-bigram.tsv`）加载
（没有这两个文件就退化为一元词频整句）。数据由 `tools/corpus/parquet_to_text.py`（HF parquet → 简体纯文本）加
`cargo run --release -p cloudime-dict-convert -- bigram --dict data/generated/dict.tsv --brand assets/lexicon/brand.tsv --brand assets/lexicon/mixed_words.tsv --max-bigrams 6000000 data/corpus/wiki/*.txt data/corpus/lccc.txt` 生成；
语料在 `data/corpus/`（gitignore）：中文维基 `wikimedia/wikipedia` 的 `20231101.zh` 六个分片 + LCCC `thu-coai/lccc` 的 base/train，共约 4,750 万行。
再 `pack lm` 打包成 `.qj`；2026-11-26 用万象词库重建后是 140 万词 / 600 万条二元，文件约 100 MB（旧模型 13.9 万词 / 486 万条 / 44 MB）。
打开 `.qj`（`BigramModel::from_path`）只校验不触页的结构条件（哈希表容量 / CSR 偏移长度与末段范围），不再遍历全部 `entries`、
`offsets`、600 万条 `Successor`；查询 `word_id` / `bigram` 对损坏偏移做边界检查按查不到处理。一元计数总和 `total` 用 `OnceLock`
延后到第一次 `log_prob` 再统计。映射文件按需触页，`local_model = "off"` 时也保留映射但只触查询用到的页；Server 启动时由后台低优先级线程顺序读一遍 `lm.qj`
暖系统文件缓存（不进进程工作集），缓解冷启动第一键的缺页延迟。
换万象词库后不再需要旧短语层 `assets/lexicon/phrases.tsv`（万象本身收 我的 / 不知道），`--phrases` 仍留给人工挑的领域词；
短语层不当 token 统计（分词时摘掉、统计完按成分合成一元 / 二元，见 `bigram.rs` 模块注释）。品牌词按给定次数写进一元与句首二元，
词表里没有的品牌词 / 中英混杂词（云朵输入法 / C盘）会自动补进模型。

## crates/cloudime-platform

`Config`（TOML 配置文件，`[input]` / `[candidate]` / `[general]` / `[phrase]` / `[word_bank]` / `[status_bar]` / `[debugging]` / `[update]` 分节，首次运行写模板，
`set_value` 用 toml_edit 原地改键保留注释（分节可带点，`candidate.pinyin_font` 这种子表也走它））；
`[candidate]` 收拢候选窗口那一套：`local_model`（`off` / `basic` / `enhanced` / `hybrid`；原 `[model] enabled` 与旧布尔键 `use_local_sentence_organization_model` 仍按 `basic` / `off` 读，`CandidateConfig::resolved_local_model` 处理优先级）、`context_memory_seconds`（读不到光标前文时历史多少秒过期，缺省 60，0 为不过期）、`candidate_arrangement_direction`、
`candidate_count`（夹 5–9）、`candidate_association_counts`（联想候选项目上限，夹 0–4；候选列表里“比读法更长的词”最多留几条，
见 `ranking::rank` 的 `association_limit`；缺省 2）、`pinyin_font` / `candidate_font` / `item_number_font`（各 `family` + `size` 的子表；
缺省更纱黑体 UI SC 11 / 13 / 11 pt；字体没装时渲染器回退字体库默认链「更纱黑体 UI SC → 微软雅黑」，旧配置里仍是 `微软雅黑` 的项会在迁移时改为 `Sarasa UI SC`）、`symbol_font` / `japanese_font`（u 模式符号窗口的补充字族，只存字族名；缺省
`Segoe UI Symbol` / `Yu Gothic UI`）、
`item_number_style`（decimal / circled / roman / dingbat / parenthesized）、`candidate_box_minimum_width`（物理像素，竖排与横排都生效；缺省 180）、
`show_more_candidate_items`（缺省关；开着时组句里 Tab 把候选窗展开成一整屏，见候选窗那一节）、`mouse_word_selection`
（off 关闭（缺省）/ more_candidates 仅展开成网格时 / always 全部开启；只控制**常规候选窗口**的鼠标点选与悬停，
特殊候选窗口不响应鼠标；见候选窗那一节）、
`candidate_size_transition`（缺省关；候选项内容 / 数量变化导致候选窗口尺寸变化时的过渡动画，经
`RenderSettings.candidate_size_transition` 下发；模式切换的过渡不受它影响）、
`candidate_item_maximum_width`
（展开后每格的最大宽度，物理像素 / 点；缺省 420，0 不限 —— 在 `matrix_cells` 里给格宽封顶，超出的候选截尾加“…”；
`Theme.max_cell_width` ← `RenderSettings.max_cell_width`）、`program_list_of_hiding_candidate`（名单里的 exe 完全不接管，
`InputSettings.raw_input` 通知 DLL；每行开关关掉后名字留在名单里、记进 `program_list_of_hiding_candidate_disabled`，
`hides_candidate_for` 不再命中）、`host_drawn_candidates`（名单里的 exe 在宿主读走候选串后让出候选绘制权，
`InputSettings.host_reads_opt_in` 通知 DLL 为它创建 UIElement；普通宿主不要加；缺省由
`DEFAULT_HOST_DRAWN_CANDIDATES` 带 `MapleStory.exe`，显式写 `[]` 可清空）、
`in_process_candidates`（缺省 `true`：开始菜单 / 任务栏搜索 / Shell 浮层这类高 z-band 宿主里由 TSF DLL 在宿主进程
自绘候选窗，`InputSettings.in_process_candidates` 通知 DLL）与 `in_process_programs`（exe 文件名名单，不区分大小写：
额外让这些程序也走进程内自绘，给无边框全屏游戏用；`DEFAULT_IN_PROCESS_PROGRAMS` 固定带 10 个 Windows 10 / 11
系统界面宿主，新用户由配置模板写全，老配置打开设置页时自动补齐这些项并写回，页面上只能关开关不能删，
`InputSettings.in_process_for_app` 按会话 exe 名算出来）；名单里被设置页开关关掉的程序记在
`in_process_disabled`，`InputSettings.in_process_excluded` 会告诉 DLL 连沉浸式宿主的自动判断也别走、交回 Server 画）、
`preedit`；`[status_bar]` 只剩位置（开关删了，状态条常开，只跟“当前输入法是不是云朵输入法”走）；
`[status_bar]` 有 `show_status_bar`（缺省开；`StatusBarConfig` 手写 `Default`——`#[serde(default)]` 取的是结构体的 `Default`，不写就变成 `bool::default()` = 关，老配置会莫名其妙不显示工具条）：关掉后 Server 的 `reconcile_status` 始终收起，桌面上不再出现那条工具条（按钮位置 `x` / `y` 照旧）。
`[debugging]` 只有 `auto_hide_float_tool_bar`（缺省关）：开着时前台**铺满**全屏（`ui/status/fullscreen.rs` → `crate::fullscreen`，300ms 缓存）收起悬浮工具栏，
关掉后铺满也不收；切到别的输入法 / 云朵被禁用时始终收起，与这一项无关（`RouterConfig.auto_hide_float_tool_bar` → `StatusView.auto_hide_fullscreen`）。
**D3D 独占全屏不受这个开关控制，始终收起**（物理上盖不上去）。
`crate::fullscreen` 用 `SHQueryUserNotificationState` 的 `QUNS_RUNNING_D3D_FULL_SCREEN` / `QUNS_PRESENTATION_MODE`
判 **D3D 独占**，再用前台窗口矩形铺满显示器判 **Covering**（无边框 / F11）。独占时 `CandidateWindow::suppress` 收起候选窗并隐藏资产，
`StatusTip` 也不弹；退出全屏 `restore` 按保留的锚点原样恢复。压制期间 `Frame.preedit_mode` 强制 inline（`composed::preedit_mode_for`），
编码留在宿主组合区；否则候选窗和编码栏会同时消失。探测只在 UI 线程、结果缓存 300ms，工人线程只读 `exclusive_cached()`，按键路径不查 shell。
**Civ VI（DX12，2026-11-10 实测）**：存档名输入框走 IMM32 桥接，`SHQueryUserNotificationState` 绝大多数时间是
`QUNS_BUSY`（2，只说明有全屏应用），只有真正切独占时短暂返回 3；第一次按键时游戏自己从独占切到无边框（黑屏闪一下，
微软拼音同样闪），候选窗是在切换之后才恢复显示的，不是我们的窗口把游戏踢出去。游戏进程里还会多一个
`CiceroUIWndFrame`（系统默认 IME 界面，右上角，显示当前编码），不是我们的窗口，留给 P1/P2 的 per-app 兼容。
`auto_disable_without_text_input`（缺省关）的判断与动作都在 DLL，见 TSF 那一节。

**装机默认值**（`Config::default` 与 [`TEMPLATE`]，两者一致由 `template_parses_to_defaults` 盯着；这是产品定的起点，改要一起改）：
联想上限 2、候选框最小宽度 180、符号映射**全关**（`DEFAULT_PUNCTUATION_MAPPING` = 0）、Tab 展开更多候选关、
候选字体 13pt / 序号 11pt、全屏不自动收起悬浮工具栏、翻译词典缺省 `glossary-en.db`、`translate.reset_counter` 缺省 0
（它是“重置学习内容”的计数器，不是开关：改小 / 改大都会让 Server 把那本词典的学习记录清掉）。
配置按“输入 / 候选 / 词库 / 短语”四节重排完成：`[input]`（原来散在 `[general] traditional`、整个 `[fuzzy]`
与写死在 Core 里的标点规则）：`input_schemes`（`InputScheme`：`full_pinyin` 全拼（缺省）/ `dual_key_pinyin` 双键拼音 /
`shape_code` 形码输入；**双键拼音与形码输入都已实现**（双键的方案文件与解码器见 `docs/design/input-schemes.md`，
形码的方案目录与码表见 `docs/design/shape-code.md`；使用简拼在全键拼音与双键拼音面板都有（读写同一项；双键的简拼 / 混合读法见 `shuangpin.rs` 那段），中英文混合输入两份各管各的，模糊音只在全键拼音面板生成——双键拼音与形码的 z 模式共用这套设置）、`show_raw_input`（双键拼音下显示原始输入按键，**缺省开**；见 `Engine::show_raw_input`）、`use_jian_pin`、`switch_shift_side`（`SwitchShiftSide`：`left` 左 Shift / `right` 右 Shift / `both` 两侧 Shift，缺省 `both`；设置页“中 / 英切换键”写它，Server 经 `InputSettings::switch_shift_side` 下发 DLL）、`mo_hu_yin_list`（位图，**一位一条规则**共十二位：zh/z 1、ch/c 2、sh/s 4、r/l 8、n/l 16、
f/h 32、u/ü 64、uo/o 128、an/ang 256、en/eng 512、in/ing 1024、wang/huang 2048，`MO_HU_YIN_BITS`；0.0.3 起从“五组合并位”改成一位一条，
老配置同一数值的含义会变，用户重勾一遍即可。Core 侧的规则见 `FuzzyRules`：`uo_o` 走 `luo`↔`lo` 这类合法音节对，
`wang_huang` 是 `wang`↔`huang` 整音节成对互换，只对完整音节生效）、`simp_trad_chinese_chars_toggle`、`mixture_input`、`smart_space_between_english_words`（英文单词之间智能插入空格，缺省 `true`；全键拼音和双键拼音面板各有一个开关、读写同一项）、`chinese_western_punctuation_marks_toggle`（`follow` / `chinese` / `western`；旧键 `full_half_punctuation_marks_toggle` 与旧值 `full` / `half` 只读兼容）、
`smart_symbols`（智能符号，缺省 `false`；设置页“智能符号（空格）”写它）、
`[input.punctuation_marks_mapping]`（位图：`/`→`、` 1、小键盘 `/`→`÷` 2、小键盘 `*`→`×` 4、`~`→`～` 8、`·`→`` ` `` 16，
`PUNCTUATION_MAPPING_BITS`，只做单键替换；老配置里的表与 `~=` 这类两键规则已下线，读到表退回缺省位图）、`punctuation_marks_pairwise_completion`（位图）、
`use_half_wide_punctuation_marks_after_digital`、`smart_space_between_chinese_and_western`（缺省 `false`：在中文和英文 / 数字之间插入空格，仅中文输入时有效，设置页“其他输入习惯”在“逐字输入模式时造词”下方切它）；`[general]` 里 `Shift` + 字母那一项已删（固定进组句，见上），`page_keys` 也已删，
`[general] vocabulary`（缺省 `true`：生词本开关，`Engine::set_vocabulary_enabled` 控制词汇记录；关掉后不记曝光与上屏词汇，候选与译文照常显示）；`[candidate] candidate_brackets_page`（缺省 `false`：`[` / `]` 移输入光标、`-` / `=` 翻页；`true` 互换），
`[shortcut]` 整节删除（表达式前缀固定 `v`，问字与删候选整体下线）；`[phrase]` 只有 `use_default_phrases`（缺省 `true`：软件自带短语是否参与；短语库固定在安装目录 `Phrases\Phrase.db`，不再有 `file`），
短语读写走 `phrase.rs` 的 `PhraseStore`（SQLite：`user` / `cloudime_default` 两张同构表，字段 `id / code / text / title / position`；`load(use_default)` 先读 `user`、自带那份里 `code` 已被用户占了的丢掉，`save_user` 只覆盖 `user`——先把现有文件拷到同目录临时文件再在临时文件上重写，`cloudime_default` 原样保留——连接都设 busy timeout；`import_file` 读外部 `.db` 时优先非空 `user` 表、为空时退回 `cloudime_default` 并校验内容，`export_user` 写新库时建同构的两张表、短语写进 `user`、`cloudime_default` 留空）；
`[word_bank]` 分节有 `rare_items`（缺省 `false`：开启后候选与整句才从稀有组取词，关闭更快；第三方词库目录固定随包根的 `WordBank\`）
与 `user_file`（用户自造词库位置，相对安装目录、缺省 `WordBank/UserWordBank.db`，也认绝对路径；`DEFAULT_USER_WORD_BANK_FILE`）；
`word_bank.rs` 有 `locate` / `path` / `user_file` / `files` / `imported` / `is_builtin` / `describe` / `load_except` / `main` / `snapshot` / `snapshot_files`
（`user_file` 就按 `[word_bank] user_file` 解析：绝对路径直接用，相对路径相对随包根，即 `WordBank\` 的父目录），
随包主词库是 `WordBank\Dict.db`（8 张表：中文普通组（含 `words_mixed`）/ 稀有组 + 英文；附加词库按 `Dictionary::from_path` 整份读，不拆稀有组），
设置 → 词库页只列导入的第三方词库（`imported` 过滤掉内置 `Dict.db` / `UserWordBank.db`；两者没有开关、始终加载），
`load_except` 也把这两个内置排除在外——自造词库挪进 `WordBank\` 后不能再当第三方词库装一遍（它由 learner 专门管）；
用户导入的附加词库是同目录下另外的 `.db`（目录里有的全部加载，没有 List.dat 启用清单）；
原来的 `[dictionaries] domains / disabled` 与
`%APPDATA%\CloudIME\dicts\` 都删了；
中英切换键的旧选择与内置英文模式开关没有配置项：`[shortcut] switch_mode`、`[general] english_mode` 与整个 `[apps]` 分节都已删（缺省配置模板里也没有），
`SwitchKeys` 类型只为协议留着（`InputSettings::switch_mode`），Server 恒发 `SwitchKeys::default()`；Shift 左右侧别由 `[input] switch_shift_side` 选（缺省 `both`）；
`migrate.rs` 是升级时的一次性迁移（`cloudime_platform::migrate::migrate(config_path)`，Server 与设置程序都在读配置前调一次，
幂等）：旧 `[general] page_size / layout / font / preedit / traditional / page_keys`、`[fuzzy]`、`[model] enabled`、`[status_bar] enabled`、
整个 `[shortcut]`（`expression` / `question` / `question_mark` / `delete_candidate`）、
`[[custom_phrases]]`（位置 1–9 直接夹到 1–9）与老数据目录的 `Phrase.db`（单表 `phrases`，位置换算成 1 基；只在新的 `user` 表为空时搬，搬完改名 `Phrase.db.migrated`）搬进短语库的 `user` 表，
`[dictionaries] domains / disabled` 删，写回前留一份 `config.toml.bak`；重写用 `config::write_with_template`（从模板起步保住注释，再把序列化出来的值覆盖上去）。
配置顶层有 `config_version`（当前 `CONFIG_VERSION = 1`，缺省按 0 起算）：旧配置先改旧标点键再搬迁旧键、最后 `ensure_config_version` 补版本号（保留注释与键顺序）；已是当前版本则整次迁移什么都不写，版本比当前新时跳过配置迁移；配置模板也带 `config_version = 1`。
`protocol` 模块是 Windows Server ↔ TSF DLL 的 IPC 协议类型
（`ClientMessage` / `ServerMessage` / `Frame` / `PreeditSegment`，全 serde，两端共用，见 `docs/design/architecture.md`“Windows：TSF”；
`PROTOCOL_VERSION` 目前是 33；v28 加设置页改用户自造词的 `UserWord`，v31 加 `Frame.tip_label` 与以词定字模式空格处理，v32 加设置页“重置学习数据”的 `ClientMessage::ResetLearning` / `ServerMessage::LearningReset`，v33 给 `KeyModifiers` 加 `menu`（见下）。同一周期后续给 `InputSettings` 加了可选字段 `switch_shift_side`（带 `serde(default)`，缺省 `both`）：老 DLL 忽略该字段、仍按两侧 Shift 切换，新 DLL 读不到也回退两侧，不另升版本。下面按时间记每次 +1 的原因（v9 删掉 `CandidateKind::Emoji` 变体——删枚举变体老 DLL 同样整条帧解析失败；
v10 给 `InputSettings` 加了 `full_width_chars`；v11 给 `ServerMessage::KeyResult` 加了 `caret_shift` 与 `delete_before`
（成对补全把光标停在括号中间、两键符号规则撤掉上一个键的输出）；v12 给 `InputSettings` 加了 `raw_input`（“不显示候选框”名单里的
程序完全不接管）；v13 去掉 `CandidateKind::Custom` 的固定位置载荷（短语改成按权重整体排在最前）；
v14 把中英的布尔换成三态 `InputMode`（中文 / 英文 / 禁用，`ModeChanged` 与 `ModeSync` 的字段跟着变），
`IndicatorCommand` 加了 `ToggleCharWidthType` 与 `ToggleSimpTrad`（`Shift + Space`、`Ctrl + Alt + .` 两个内置热键）；
v15 给 `IndicatorCommand` 加了 `RestartServer`（托盘菜单的“重启输入法服务”，见 apps/windows 一节）——加 / 删枚举变体
与删字段一样，老 DLL 整条帧解析失败、必须 +1 并重装 DLL，老 Server 下点了这一项没反应）。
v15 之后给 `Candidate` 加了 `display`（候选里显示的内容，上屏仍用 `text`）：带 `serde(default)` 的新字段两边仍能对话，
老 DLL 只读候选条数、不读内容，行为不变，所以没有 +1。
再往后 +1 的三次：**v16** 给 `ServerMessage::Update` 加了 `commit`（鼠标点候选窗上屏，`Frame` 顺带加 `columns`）；
**v17** 给 `ClientMessage::SyncMode` 加了 `in_text_input` / `caps`（状态切换提示）；
**v18** 给 `InputSettings` 加了 `script_key_modifiers`（组合键脚本在清单里声明的 `combination_modifiers` 的并集：修饰键位图的第 N 位置位 = 那一套组合键要送上来）；同一版还加了 `script_keys`（脚本 `keys` 声明的键：虚拟键码的 256 位位图 `[u64; 4]`，这样 `InputSettings` 仍是 `Copy`，DLL 据此在没组句时也把这些键送来）与 `script_wants_text`（有脚本写 `needs_context = true` 时为真，DLL 每个按键前现读一份光标前文送上来）。三者都带 `serde(default)`，老 DLL 不读也不受影响，所以没有再次 +1。

v32 同一周期后续给 `Frame` 加了 `hint_badges: Vec<Option<String>>`（额外内容每行的脚本定义角标，与 `hints` 下标对齐）与给 `InputSettings` 加了 `cloud_hotkeys: [ScriptHotkey; 32]`（`cloud_input` 脚本清单声明的上屏快捷键，只在组句里精确匹配着送上来）；二者都带 `serde(default)`，老 DLL 忽略、不单独升版本。组合键解析 / 保留键判定 `parse_key_name` / `is_reserved_combination` / `combination_name` 收口到 `cloudime-platform::config::key_combo`，`cloudime-script` 与平台层共用同一份。

**v33** 给 `KeyModifiers` 加了带 `serde(default)` 的 `menu`（`VK_APPS`，位图 bit4；`has_command_key` 包含它，`is_menu_only` 判只按 Menu）：只用于候选窗口显示期间的 Menu 快速定位 / 快速以词定字。老 DLL 不带该字段读成 `false`，表现为这两个功能静默失效；新 DLL 还会在组句里吞掉 `VK_APPS` 并在组句中把只按 Menu 的键都交给 Server，老 Server 不认识这套语义，所以 +1 并同源重装。脚本 `combination_modifiers` 仍只认低四位，Menu 组合不派发给脚本（`wants_script_key` / `wants_cloud_commit_key` 遇到 `menu` 直接返回 false，避免移位溢出 / 误匹配）；`InputSettings.script_key_modifiers` 仍为 `u16`。

**v19** 给 `InputSettings` 加了 `key_map_modifiers` / `key_map_key` —— “键位映射参考”在“按下组合键时”那种显示方式下用的那**一个**组合键
（修饰键位图 + 虚拟键码，`input_schemes::KeyMapModifiers::mask()` / `KeyMapKey::virtual_key()`）。
DLL 据此在**组句里**把这一个键送来问一趟（`eats_key` 里那条规则）：`Ctrl+Alt` / `Alt+Shift` 不在“带 Ctrl 的组合”那条里，
没有它就到不了 Server；Server 不吃照旧回 `Passthrough` 重放回应用。不选那种方式时两个字段都是 `0`，按键路径与以前逐字节一致。
老 DLL 读成 `0` = “设成组合键那种方式时按不出来”，是静默少一个功能，所以按规矩 +1。同一版里给
`Candidate` 加了 `auxiliary`（候选右侧要显示的辅助码，见“双键拼音”那段）：与 `display` 同理，老 DLL 不读候选内容，不单独影响版本。

**v20** 给 `ServerMessage::KeyResult` 加了 `want_caret`（脚本 `cloudime.caret()` 要光标位置），并新增
`ClientMessage::Caret`（DLL 量到的插入点屏幕矩形）。老 DLL 不读 `want_caret`、老 Server 也不认
`Caret`，脚本的“按键后取光标”会拿不到位置 —— 静默少一个功能，按规矩 +1。DLL 侧用一次**异步只读编辑会话**
量插入点（`com/edit/caret.rs`，与读光标前文同一套，不能同步）；Server 把矩形按所在显示器 DPI 换算成点
（另带工作区）派 `caret` 事件。

**v21** 给 `ServerMessage::KeyResult` 加了 `delete_after`（U 模式符号窗口开着时按 `Delete` 删光标右字符，
与 `delete_before` 对称）。老 DLL 不读新字段，表现为 `Delete` 没反应，所以按规矩 +1。DLL 侧 U 模式符号窗口
强制用 `PreeditMode::Window`：行内组句会让 Windows 11 记事本把 TSF 上下文收成 `0..0`，已上屏的符号落在
上下文外，`ShiftStart` / `ShiftEnd` 都拉不开范围；范围删不动时改为 `SendInput` 补发一个退格 / 删除键，并把
它登记在 `Shared::injected_key` 里让 `OnTestKeyDown` / `OnKeyDown` 放行，应用自己删。

**v22** 给 `InputSettings` 加了 `smart_symbols`（智能符号）：DLL 据此在中文状态、没组句时把空格也吃掉送来，
并像 `script_wants_text` 那样在按键前现读光标前文 —— 否则 Server 不知道空格前那个字是什么。老 DLL 不带这个
字段、读成 `false`，表现为“中文模式下空格不会按前一个字换成标点”，静默少一个功能，按规矩 +1。
`RouterConfig.smart_symbols` 来自 `[input] smart_symbols`（缺省 `false`；设置页“输入”里是“智能符号（空格）”开关，
放在“中文模式下符号映射”上方，写 `input.smart_symbols`）。Server 侧的规则在 `cloudime-core::punctuation`（`smart_space_single` / `smart_space_double`），
`dispatch/key/smart_symbol.rs` 管两次按键：第一击上屏 `，` 并记住原来光标前的字，第二击（与第一击间隔
**小于 1 秒**）用 `delete_before` 撤掉第一击再按那个字换成 `？` / `！` / `——` / `。`，`说` 换成 `：“`
（成对补全开着时连 `”` 一起补、光标停在中间）。超时的那一下按普通空格处理，不另起后台定时器，
只记第一击的 `Instant`，第二击进来时比较。

2026-11-15 加了**用户自定义规则**（`dispatch/key/smart_symbol/rules.rs`）：第二击先拿光标前那一整句
去匹配 `%APPDATA%\CloudIME\intelligent-symbol.json`（文件是一组 `{ "symbol": "？", "trigger": ["吗$"] }`，
顶层数组或 `{ "rules": [...] }` 都认，正则按 `regex` crate 编译、坏的一条只跳过那一条），命中就用用户符号；
没命中再走 `smart_space_double`，最终兜底句号。**整句**的边界是句号 / 问号 / 叹号 / 省略号 / 换行
（`rules::current_sentence`）；逗号 / 顿号 / 分号不断句，符合现代汉语的句子划分。文件路径与缺省内容在
`cloudime_platform::smart_symbol`：`SMART_SYMBOL_FILE` 是文件名，`SMART_SYMBOL_TEMPLATE` 是
`include_str!("../../../assets/defaults/intelligent-symbol.json")`（**单一来源**，别在代码里另抄一份 JSON）。
这份缺省文件由安装器放进 `%APPDATA%\CloudIME`（`cloudime.iss` 的 `[Files]`，`Flags: onlyifdoesntexist`，
升级不覆盖用户改过的）；设置页那个开关右边的“修改配置”按钮负责“文件不在就按模板补一份、再用默认程序打开”。
缺省里既有与内置规则等价的几条（`说` / `吗` / `啊` / `呜` 这些），也有内置表达不了的
`{ "symbol": "、", "trigger": ["^[一二三四五六七八九十]$"] }` —— `smart_space_double` 只看最后一个字，
“整句就是一个中文数字”只能靠自定义规则（`^…$` 锚整句，所以 `三四` / `第六` 不命中）。
`？` 那份列表的每条简体触发词都配了繁体副本（`说没说` / `說沒說`、`干不干净` / `乾不乾淨`）。
规则文件按 mtime 随配置那一拍热加载（`reload::poll_config_reload`）。`Router.smart_text` 是
本地那份光标前文（DLL 前文 + 本进程刚上屏的文本，最多 160 字）：**组句里敲的拼音字母不算**（它们只是候选的
输入，`note_key_result` 只在没在组句时把直通字符并进去，否则整句会变成 `san三`）；`smart_before` 仍只记
最后一个字给内置规则用。
`Router.smart_before` 由 DLL 前文与本进程刚上屏的文本共同维护；`stop_rescoring` 清 `surrounding` 时**不**清它，
否则每次选完词都要等下一份前文。

**在中文和英文 / 数字之间插入空格**（2026-12-29）：纯规则在 `cloudime-core::spacing`（`needs_space` / `space_inner`：
汉字 / 假名与半角 ASCII 字母数字相邻补空格，标点、全角与已有空白不补），Server 侧开关是
`RouterConfig.smart_space_between_chinese_and_western`（`[input] smart_space_between_chinese_and_western`，缺省 `false`，
设置页“输入 → 其他输入习惯 → 在中文和英文 / 数字之间插入空格”）。**仅 `Router.mode == InputMode::Chinese` 时生效**：
英文模式与禁用不补，不需要改 TSF 的英文纯直通。`dispatch/key/smart_symbol/mod.rs` 的
`apply_chinese_western_space_to_text` 先用 `space_inner` 处理文本内部交界（整句 / 混合候选“感谢Panic大佬”→
“感谢 Panic 大佬”），再按 `smart_text` 末尾前文与文本首字决定是否补前导空格；候选（`commit_index` / Ctrl+数字整句 /
形码顶字等）走 `apply_candidate_spacing`（自定义短语与快捷候选按原文上屏），原样上屏（回车 / Ctrl+回车 / 逐字字母 /
i 模式 / 失焦原样交出）走 `apply_text_spacing` 或中西文那一层；中文模式下直通数字在 `apply_punctuation` 里先看
`auto_space_before_char`，要补就改由输入法插入 `" 3"`（并记进 `smart_text`），数字后的数字继续直通；译词也按候选
补边界空格。与原有“英文单词之间智能插入空格”可叠加，互不重复：一个看中西文交界、一个看 ASCII 字母后接纯英文词。
不知道上文（`smart_text` 为空且应用没给前文）时不补；换输入框 / `CaretChanged` / 失焦照旧清 `smart_text`。

**英文单词之间智能插入空格**（2026-12-16）：`RouterConfig.smart_space_between_english_words` 来自
`[input] smart_space_between_english_words`（缺省 `true`，设置页全键拼音 / 双键拼音面板都写它）。
`dispatch/composed/mod.rs::commit_index` 在 `Engine::commit` 返回整段上屏文本后调
`Router::apply_english_word_space`（在 `dispatch/key/smart_symbol/mod.rs`）：只认 `CandidateKind::English`
且最终上屏文本全是 ASCII 字母，`Router.mode == InputMode::Chinese`，当前方案对应的中英混合开关开着
（全键拼音 `Engine::mixture_input()`、双键拼音 `Engine::shuangpin_mixture_input()`，形码不参与），
再看 `Router.smart_text` 最后一个字符是不是 ASCII 字母，是就在前面补一个半角空格。
**不能用 `smart_before`**：组句期间敲的拼音字母会把 `smart_before` 改成最后敲的键，不是应用里的光标前文；
`smart_text` 只在 DLL 前文与真正上屏时更新（组句里输入不入），正好是 `hello|` 里的 `o`。
键盘选词、鼠标点候选、UIElement `Finalize` 都走 `commit_index`，统一生效；中英混合整句（`Sentence`）
不处理，光标前是中文 / 空白 / 标点 / 行首也不补。
回车原样上屏（普通回车、Ctrl+回车的 `take_raw` / `take_raw_english`，以及逐字输入模式上屏）调用
`apply_english_word_space_to_text`：不再看候选类型，只要求待上屏文本非空且全是 ASCII 字母（含中文的
`Json文件` / `电脑CPU` 自然跳过），其余设置 / 模式 / 混合输入 / `smart_text` 前文条件与候选路径共用。
`Surrounding.context` 变化（换输入框 / 新窗口）时 `set_surrounding` 调 `clear_smart_text` 清掉上一处的
`smart_text` / `smart_before`；TSF 组句起始即使读不到光标前文（比如空白新文档）也仍发一条空的
`Surrounding` 带上 `context`，这样新开的空白记事本不会误用上一输入框末尾的英文判断，
同一输入框里读不到前文的宿主仍靠本地 `smart_text` 兜底。
协议 v30 新增 `ClientMessage::CaretChanged { session, context, virtual_key }`：TSF 的 `OnTestKeyDown` 发现**没被输入法吃掉**
的按键会改文档 / 光标（退格、删除、方向键、导航键、英文直通字符、命令组合等；空闲的 Esc / Insert 不算）时
直接通知 Server，Server 只在聚焦会话且输入框上下文匹配时 `clear_smart_text`。记事本清空文本（Ctrl+A / 退格）
后再次输入不会沿用清空前 `smart_text` 里的旧英文末尾；TSF 对应跳过这一次按键前的 `SurroundingSession`
请求，避免旧前文异步补回来。

**v23** 给 `ClientMessage::Surrounding` 加了 `context`（DLL 侧 `ITfContext` 指针）：Server 发现它变了就
`Engine::enter_input_box()`，把当前应用的上下文历史清掉。老 DLL 不带、读成 `0`，只少这个重置，不坏已有输入；
按规矩 +1 并重装 DLL。

**v24** 新增 `ClientMessage::UiElementState`（宿主 UI-less / 自绘 / 读走过候选串的状态，变化时才发、
不等回话）与 `ClientMessage::UiElementAction`（宿主的 `Select` / `Finalize` / `Abort`，同步回
`ServerMessage::Update`），并给 `InputSettings` 加了 `host_reads_opt_in`（服务端按会话 exe 查
`[candidate] host_drawn_candidates`）。老 DLL 不认识这两条消息、也不会创建 UIElement，
UI-less 游戏里仍会弹我们自己的候选窗；按规矩 +1 并重装 DLL。

**v25** 给 `KeyEvent` 加了 `pressed`（智能符号：空格按下先被输入法吃掉；没按满 1 秒就在松开时决定
普通空格还是单 / 双击换标点，按满 1000ms 则由 DLL 的 80ms 轮询定时器**立刻**补一个普通空格，不等松开）。
老 DLL 不带 `pressed`、
老 Server 也只按“按下”处理，表现为“长按空格等松开的规则不生效”，按规矩 +1 并重装 DLL。
**TSF 的坑**：只在 `OnKeyDown` 答“吃”不够，`OnTestKeyUp` 也要对这颗空格答 `TRUE`，否则 TSF 不调
`OnKeyUp`，按下被吞、松开没人处理，表现成“新开的应用里空格完全没反应”（2026-12-12 真机踩过）。
`space_hold`（`Pending` / `Fired`）只在“没组句 + 智能符号开”的空格上置位：`Pending` 等 key up 或
1000ms 定时器；定时器补完置 `Fired`，后续自动重复的 keydown 与真正的 key up 都只吃掉、不重复上屏。
组句里的空格在按下那一拍已经选词，不进这个状态。

**v26** 给 `InputSettings` 加了 `in_process_candidates` / `in_process_for_app` 与 `candidate_style`
（`CandidateStyle`：候选 / 序号字族、字号、字重、背景 / 文字 / 高亮 / 序号 / 页码 / 描边色、圆角 / 内边距 / 行距）。
DLL 在系统界面宿主与 `[candidate] in_process_programs` 名单里用它们在宿主进程自绘候选窗；老 DLL 照旧
只把位置报给 Server，在开始菜单 / 搜索里表现为“窗口被盖住、看不见候选”，静默少一个功能，按规矩 +1。
`InputSettings` 因此不再派生 `Eq`（`CandidateStyle` 带 `f32`），`ServerMessage` 跟着去掉了 `Eq`；
两端比较仍用 `PartialEq`。v26 后来把 `CandidateStyle` 的字体族改成 `String`（从 `[candidate]` 的候选 /
序号字体下发），`InputSettings` / `CandidateStyle` 不再 `Copy`，DLL 侧改用 `RefCell` 保存。
设计见 `docs/design/in-process-candidate-window.md`。

**v27** 给 `ClientMessage::UiElementState` 加了 `reversed`（特殊窗口当前是否竖排反向，Server 据此翻转上下键）
与 `in_process`（DLL 正在宿主进程内画候选窗，Server 据此收起自己的辅助窗口）。
同版 `InputSettings` 加了 `in_process_excluded`：设置页把名单里的程序关掉时通知 DLL 连沉浸式宿主的自动判断也别走。
同版 `CandidateStyle` 还加了 `min_width` / `compact` / `reverse_above` / `max_cell_width` /
`item_number_style` / `tip_family` / `tip_size` / `tip_learned` / `tip_fresh` / `tip_meta` / `pinyin` /
`pinyin_size` / `pinyin_caret` / `extra` / `badge` 与字体族等字段。
老 DLL 不认识 `reversed`：反向时上下键方向相反，按规矩 +1 并重装 DLL。
**v28** 加了 `ClientMessage::UserWord` 与 `ServerMessage::UserWord`：设置页直接让 Server 改内存里的自造词库
（`Some(权重)` 写绝对值、`None` 删除）并立刻 flush，避开“改文件 + Server 退出时把内存刷回去”的覆盖问题；
只有设置页发，DLL 不发。协议枚举变了，同版 +1 并同源重装。
**特殊候选窗口不参与鼠标交互**（2026-12-12 定稿）：`WM_NCHITTEST` 一律回 `HTTRANSPARENT`，点击 / 悬停 /
滚轮全部穿透给宿主；因此协议里没有特殊窗口的鼠标动作，DLL 也不装低层鼠标钩子、不 `SetCapture`。
配置 `[candidate] mouse_word_selection` 只约束**常规候选窗口**的点选。

Server 对低于 `PROTOCOL_VERSION` 的会话仍照常服务（老 DLL 忽略新增字段），并在该会话第一次出候选时
在候选窗顶部提示“输入法已升级，请重启 app”；每个会话只提示一次。

**主题文件**（`theme.rs`）：`Themes\*.json` 装候选窗口 / 悬浮工具栏 / 状态切换提示三个窗口的 21 个颜色，分 `candidate`（15 项）/ `bar`（背景 / 图标 / 阴影）/ `tip`（同三项）三组；`ThemeColor` 是一个 `#AARRGGBB`（也认 `#RRGGBB`，serde 走字符串、缺键回缺省，`Default` 对齐现有观感）。`ThemeFile::{load, save}`（`save` 建父目录 + 美化 JSON）；`theme_dirs(bundled_root)` 给出两个候选目录 —— 用户目录 `%APPDATA%\CloudIME\Themes`（可写）与随包目录 `<安装目录>\Themes`（只读），`list_themes` 两处都扫、**用户目录优先**（同名盖掉随包的）、按名字排序，`find_theme` 在它上面按名字找（可带 / 不带 `.json`、大小写不敏感）；`DEFAULT_THEME_FILE` = `Default.json`（随包另有一份 `Panic.json`，两份都是内置主题）、`THEMES_DIR` = `Themes`。`[theme]` 只有一个 `curr_theme`（文件名，不是路径；缺省 `Default.json`），设置页“主题”页写它、Server 靠它选主题。注解色（`gloss` / `pos` / `fresh`）暂不进主题文件。

**输入方案文件**（`input_schemes`，2026-10-10；规范见 `docs/design/input-schemes.md`）：`double_keys.rs` 读双键拼音方案文件（`.toml` / `.ini`）——
两种格式各自先读成同一张**大小写不敏感**的键值表（`flatten_toml` / `flatten_ini`，值统一成字符串、数组按逗号拼），
再走同一套 `validate`；`[Exchange]` 仅 TOML、`;` 键 TOML 写 `";"`、INI 写全角 `；`（`single_key` 归一成半角）。
校验一次列全（`Vec<SchemeError>`，thiserror）：必填缺失、辅助码那一节写了 `Location` / `File`（已经不认这两项了）、
布尔不是 0/1/true/false、韵母拼错（对着一张 34 个韵母的白名单）、未知节 / 未知键、INI 里出现 `[Exchange]`、交换键链式、
`[Shengmu]` 缺节 / 左边不是零声母韵母 / 右边不是两键 / 两组撞键 —— 都判该方案无效。
`SAMPLE_SHOUDAO` / `SAMPLE_XIAOHE` / `SAMPLE_ZIRANMA` 是三份内置样例（键位表与零声母表取自青简时期的 `shuangpin/table.rs`）。三份都把 ü 那一族挂在 u 那一族那个键上（`un,vn` / `uan,van` / `ve,ue`），
`required_finals()` 校验 `[Remapping]` 里这六个韵母一个都不能少（少一个整份无效，报缺哪几个）—— 与 `FINALS` 白名单（36 个，`v` / `ve` / `vn` / `van` 与 `u` / `ue` / `un` / `uan` 都在）配套。
`SAMPLES` 按 id 升序排（`shoudao` 在前 → 缺省方案就是首道双拼）。`DoubleKeysScheme::using_auxiliary_codes` 就是
`[Auxiliary] UsingAuxiliaryCodes` 那一个开关（**没有“辅助码位置”**：辅助码逐字对应、紧跟在它那个音节后面，
`current_table` 转成 Core `Table::auxiliary` 那个 bool）。
**用哪份辅助码表不在方案文件里**，只由 `use_input_scheme.cfg` 的 `auxiliary` 行说了算（用户级）。
`mod.rs` 管**方案目录**（`bundled_root()` 下的 `InputSchemes\DoubleKeysPinyin` = `double_keys_dir()`；
装机就是安装目录，安装程序已给 `InputSchemes\` 授“普通用户可写”）：
`list` 扫目录（同名只认 toml、按文件名升序）；`ensure_sample` 在空目录把 `SAMPLES` 全写出来、顺手建 `AuxiliaryCodes\`；
`use_input_scheme.cfg` 是**键值行**（`scheme = ` / `auxiliary = ` / `mixture_input = ` / `key_map_reference = ` / `key_map_hotkey = `，
老的单行格式不再认）——`read_config` 解析、`read_current` / `read_auxiliary` / `read_mixture_input` 取值、
`set_current` / `set_auxiliary` / `set_mixture_input` / `set_key_map_reference` / `set_key_map_hotkey`
读-改-写（互不覆盖）、`resolve_current` 指不到就回到第一个并重建（`auxiliary` 沿用原值；从来没写过时只有随包默认表 `DEFAULT_AUXILIARY` = `万象自然码.tsv` 还在 `AuxiliaryCodes\` 才写它，与按文件名升序选第一份一致）；
`mixture_input` 是双键拼音那份“中英混合输入”（`flag_of` / `flag_key`：写 `on` / `off`，也认 `1` / `0` / `true` / `false`，
缺省**开**），`input_schemes::mixture_input()` 给 Server / CLI 挂到 `Engine::set_shuangpin_mixture_input`；
`candidate_auxiliary` 是“在候选项显示辅助码”（同一套 `flag_of` / `flag_key`，缺省**关**），
`auxiliary_mode` 是“辅助码怎么对”（`auxiliary::mode_key` / `mode_of` 读写，缺省 `per_char`；`MODES` 是四种方式的顺序，
`mode_label` 给设置页下拉），`read_auxiliary_mode` / `set_auxiliary_mode` / `current_auxiliary_mode` 与上面几个同一套读-改-写；
`input_schemes::candidate_auxiliary()` 给 Server 落到 `RouterConfig::candidate_auxiliary`（只有双键拼音才认它）；
`key_map.rs` 是“键位映射参考”的那两个用户级设置与**版面**：`KeyMapReference`（`off` / `hotkey` / `always`，老版本写的 `1` / `0` 仍读得出来，
`1` = `hotkey`）、`KeyMapModifiers`（四套修饰键，`mask()` 给的是与 DLL 对齐的位图）、`KeyMapKey`（`F1`–`F12`，`virtual_key()` 给虚拟键码）
与 `KeyMapHotkey`（`ctrl+f1` 这样读写），以及 `KeyMapLayout` / `KeyCap`（三排键盘格子 `KEYBOARD_ROWS` + 零声母表，
`DoubleKeysScheme::key_map_layout()` 按当前方案填）；
`list_auxiliary` 列 `AuxiliaryCodes\` 下的 `.tsv` / `.txt`。
`auxiliary.rs` 读辅助码表（两列 `词 \t 码`，`AuxiliaryCodes` 那张 `词 → 若干码` 的表）：
**读进来把码统一 `to_uppercase`**（用户拿到的表常是小写，组句里敲的那一份必须大写），
一个词多个码就写多行（去重）、码最长 `MAX_AUXILIARY` 位；格式不对的行跳过并记一条 `warn`（数据文件按“坏行跳过”处理）。
`ensure_sample` 在发现辅助码表（`assets\auxiliary\` 顶层的 `.tsv` / `.txt` → `seed_auxiliary`）时把它们播种进 `AuxiliaryCodes\`：
开发布局（仓库根）可用；**同名已有就不动**（用户改过的 / 自己放的不覆盖，升级也不会冲掉），目录不存在就什么都不做；
子目录 `licenses\` 与 `samples\` 不会被扫到。安装包随包安装 `assets\auxiliary\README.md`、`墨奇码.tsv`、`万象自然码.tsv`
与 `assets\auxiliary\licenses\` 的许可原文；首次运行播种两份表，设置页辅助码下拉直接可选，用户仍可自行放 `.tsv` / `.txt`。
`current_table` 转给 Core 解码器；`current_auxiliary[_boxed]` 按 `auxiliary` 行到 `AuxiliaryCodes\` 取表
（方案没开辅助码 / 没选表就不装）。
`set_using_auxiliary_codes`（+ 纯文本的 `rewrite_auxiliary_flag`）给设置页那个“使用辅助码”开关用：
只改 `[Auxiliary]` 节里的 `UsingAuxiliaryCodes` 一行，别的行（含注释、`\r\n`）原样不动。

## crates/cloud-ui-render

> 本节讲统一后的 `crates/cloud-ui-render`（从 CloudUI 同步）：候选窗 / 状态条 / 脚本窗口都走它。
> 旧 `crates/cloudime-render` 已删除；旧的 `Element::TextEdit` / `TextBox` 布局标记、`SvgAlign`、
> `TextBoxScroll`、`Document::text_edits/text_boxes` 已于 2026-12-14 清理，IME 自有的候选纠错等扩展仍按内容合并保留。

矩阵：`Frame::columns` 不为 0 时走 `renderer/matrix.rs`（展开“更多候选项”就是这条；竖排 5 列 / 横排 5 行都是它），
每格一样宽——取收起时那条高亮条的宽度（`Frame::min_cell_width`），比它长的候选截尾加“…”；没给这个宽度时
（这次组句还没画过收起态）退回“一屏里最长的那条”、单格封顶 `MAX_CELL_EMS` = 4 字宽。候选不够一屏时不补空列。
**展开态另有两条按候选字宽算的下限**（`Renderer::char_width` 量一个汉字，
`horizontal_min_cell_width` / `badge_char_width`）：

- **横排**：每格最小宽度 = 6 个字宽 + 该屏最宽的角标；**收起**时来源角标离自己的候选词（有辅助码时是辅助码）
  也只留 `BADGE_GAP` = 4pt——必须小于项间距 `column_gap`（8pt），否则角标会看着挂到下一项上。
- **竖排**：每格最小宽度 = 这一屏最长的候选 + 2 个字宽 + **一个角标字宽**（`badge_char_width` 量“造”，
  不管这一屏有没有角标都算），所以格子一定装得下最长那条、不会被截断。

格子里的角标一律**贴格右边缘**（`matrix.rs` 用 `BADGE_GAP` 往里的位置），并把它占的这点位置算进 `chrome`
（候选词的截断上限跟着让出来，文字与角标不会叠）。矩阵横竖共用，所以两条下限各按 `Layout` 走
（`matrix_size` / `draw_matrix` / `matrix_cells` 因此都要传 `Layout`）。预览示例里有 `matrix-horizontal` /
`matrix-vertical` 两个场景（矩阵那个带一个“造”角标，竖排那屏里还有一条 12 字的候选）用来看这两条规则。
网格下固定留一行信息（被截断的高亮候选全文、译文、页码）。
（早期那套“列宽由帧给 `column_ems`、滚动时不跳宽”的设计已随 `Frame::column_ems` 一起删掉——没有壳在用它。）

**候选词右侧的辅助码**（`Row::auxiliary: Option<Auxiliary>`，双键拼音“在候选项显示辅助码”用）：`Auxiliary { typed, rest }` 两段 ——
**已经敲上的那几位画下划线**（`Auxiliary::split` 按 `Candidate::auxiliary_typed` 拆，`[` `]` 两头由渲染器补、不参与下划线；`TextStyle::underline`）；
紧跟候选词、中间隔**一个空格**
（`Renderer::space_width` 量那个空格），字体与颜色跟来源角标同一套（`badge_style` = `index_font` + `colors.badge`）；
宽度 = `Renderer::auxiliary_width`（一个空格 + 码本身），横排算进 `Item::auxiliary_width`、竖排算进候选词那一列
（`Columns::text_width` 按 `text + auxiliary` 取最大）、展开态算进 `chrome`；三套排布各在 `draw_horizontal` /
`draw_vertical` / `draw_matrix` 里紧跟 `draw_word` 画一处（调用方先量好 x 再调 `draw_auxiliary`，避免同时借 `self`）。
预览示例里有 `auxiliary-vertical` / `auxiliary-horizontal` 两个场景（`ai'qg` 那一拍：`爱情 [XH]`、单字的“爱”没有码、
第二行同时带“造”角标）。

**反向竖排 / 紧凑横排**（`[candidate] auto_reverse_candidate_order` / `compact_candidate_window`，缺省都关）：
`CandidateView` 多了 `reverse_vertical` / `compact_horizontal` 两个展示开关，由 Server 的候选窗按配置填。
反向竖排（含展开成网格）只在竖排生效：Server 先按正常顺序画一帧、用 `place_with_side` 拿到“上方 / 下方 / 侧面”，
在光标上方再按 `reverse_vertical` 重画一帧（两种排法高度相同，不会改变上下判断）。收起态从上到下依次是
额外内容、Tip（含页码）、候选行、拼音行；候选序号从下往上 1..n，默认高亮的第 1 个贴着拼音行。
展开成网格后同样翻转整块顺序，并从最下面一行开始填、往上递增。`draw_candidate_info_reversed` 把在线翻译放到 Tip 上面。
候选窗每画一帧把 `reverse_vertical` 写进 `UiHandle` 的共享 `AtomicBool`（`CandidateSink::reversed_vertical`），
工人线程处理 ↑ / ↓ 时据此把上下反一下（收起态、展开网格与 i 模式都一样）。
紧凑横排只在非展开的横排生效：`horizontal_top_size` 把 Tip 算进拼音行宽度并在右侧右对齐，
页码画在候选行最右侧并垂直居中，`horizontal_info_height` 只给额外内容留高度。展开成网格后紧凑开关不生效
（网格排行由 `columns` 决定）。

底部那一行（`Frame::tip` + `Frame::footer`）：**左侧翻译 Tip、右侧页码**，由 `Renderer::bottom_line_height` /
`draw_bottom_line` 统一画，竖排 / 横排 / 矩阵三条路都走它（矩阵原来那行“被截断候选的全文 + 译文”被它取代）。
横排没有译文时它排在候选行**下面**：`render_candidate_horizontal` 的 `info_top` 要从候选行顶 `top` 起算，
漏掉拼音行高就会把页码画到候选行上（有译文时则从候选行 + 译文高度起算）。
页码一直显示（只有一页也是 `1/1`，由壳决定内容），颜色用 `colors.footer`（主题里的“候选窗口页码颜色”，缺省 `#888888`）。
Tip / online / extra 都是 `Vec<TipSegment>`（文本 + 深浅 + 是否斜体 + 是否角标 `badge`；角标段用 `badge_style` 的
序号字体 + 角标色画、段间留 `BADGE_GAP`，额外内容每行可带一个）：词性、释义之间的分隔符、读音括号统一走
[`Tone::TranslateMeta`]（词性再叠斜体；统一 `colors.translate_meta` —— 主题里的“翻译 Tip 词性和分号颜色”，缺省 `#333333`），
释义按词条 `learned` 取 `colors.translate_fresh`（主题“未学习释义颜色”，缺省 `#ff7f27`）或 `colors.translate_learned`（主题“已学习释义颜色”，缺省 `#333333`）。
斜体要真的斜得有斜体字面：`fonts/windows.rs` 因此补了 `segoeuii.ttf` / `ariali.ttf`
（微软雅黑没有斜体面，只请求 `Style::Italic` 会回落到正体）。Tip 放不下时截断加“…”（窗口宽度不为它撑大）。

底部信息区还在本地 Tip 那一行**下面**多画一行**在线翻译**（内容由脚本给，见 `docs/design/online-translate.md`）：
`Frame::online` 与 `Frame::tip` 用同一套 `TipSegment`，`Tone::Online` 走 `colors.extra`（主题里的“候选项额外内容颜色”，缺省 `#0f6cbd`）；
两行合起来的高度由 `Renderer::info_height` / `draw_info` 算并画（竖排 / 横排 / 矩阵三条路共用），
等待“翻译中…”、成功译文、失败原因三态的颜色由壳在 `ui/candidates/render_data.rs::online_segments` 里定。
`examples/preview.rs` 的两个 `online-*` 场景就是拿来看这一行的。

自绘渲染器：候选窗一帧 + 主题 → 预乘 RGBA 位图，tiny-skia 栅格 + cosmic-text 文字（fontdb 按清单只加载几个字体文件、不扫系统），
自己解析 `trak` 字距表、按主题 gamma 加深笔画；配色只有一套（`Theme::new()` / `Palette::new()`，浅色单套，不再分深浅；拼音串与候选项序号是纯黑，页码仍是弱化的灰）；
`Palette` 里三个窗口那 21 项可被主题文件覆盖（`candidate` / `bar` / `tip`，壳侧 `apply_theme_colors` 从 `ThemeFile` 套进去），`gloss` / `pos` / `fresh` 这些注解色还没进主题文件；
cosmic-text 打了 `opsz` 光学字号补丁（qingjian-team/cosmic-text 分支 `qingjian-opsz`，workspace `[patch.crates-io]` 钉 rev）。
状态条是一排 `StatusCell::Icon`（整份 `<svg>` 源码）：`svg.rs` 用 resvg 0.48（workspace 钉版、`default-features = false`，
不扫系统字体、不要 svgz 与光栅图解码）解析光栅化，按 SVG 宽高比缩进 `BUTTON_SIZE` = 20 pt 的方按钮居中叠上去，解析失败返回 `RenderError::InvalidSvg`；
`draw_svg` 收一个 `Option<Color>`，给了就按每个像素的 alpha 把整张图标染成这个颜色（工具栏 / 提示窗的图标色靠它，SVG 里写的是什么色都只取轮廓）；
`render_status` 只画图标、不留文字格与分隔线，按钮之间与四周各留 `BUTTON_GAP` = 6 pt，返回各按钮右边界供点击命中；背景与阴影由壳按窗口传入（工具栏 / 状态切换提示各一套主题色）。
`examples/preview.rs` 出 PNG 与真机截图并排比、`--measure` 量宽度。Windows 壳候选窗口与悬浮状态条都走这条渲染路径（`cloud_ui::painter`，`cloud_ui::layered` 贴位图），
字体库加载失败时都不绘制、不显示并记日志；`[general] font` 是候选窗字族名（空为系统字体，`fonts/directwrite.rs` 按字族名找字体文件只加载那几个，没装就回系统字体；
设置页 `candidates.rs` 的字体框是边输入边提示的自动补全）。设计与验收见 `docs/design/rendering.md`。
候选窗口（2026-10-22）已从直接位图绘制迁到自绘面板：`Renderer::render` 仍接收 `Frame`，但排版函数改为
对 `ControlRender` 泛型，由 `renderer/record.rs::DrawRecorder` 把文字 / 矩形 / 圆角矩形 / 高亮录成
`SelfDrawingPanel.draw`（文字用 `Element::StyledText` 保留字族、行高、删除线、下划线与 gamma），最后走
`render_document`。旧的直接绘制保留为测试用的 `render_direct`，逐像素对照；阴影 + 非整数缩放只在面板边缘
有少量抗锯齿差。新的 `CandidateView` + 页面树路径（`render_candidate_view`）已覆盖竖排 / 横排 / 矩阵：
拼音行、每个候选行 / 格、底部信息都是 `PageTree` 节点，Document 直接从节点矩形生成；三种布局都和旧路径
做了逐像素对照。Server 的候选窗口已切到 `CandidateView` / `render_candidate`，协议 `Frame` 只留在 IPC；
旧 `cloud_ui_render::Frame` 渲染只给设置页预览和测试对照。`Rendered.regions` 同步生成 `candidate_<index>` 候选行区域（内容区点坐标），候选窗口的
`cell_at` 优先按区域找行、再回退到旧的 `highlight_rects`。`Renderer` 还缓存上一帧内容不变时的 draw 列表：
高亮滑动只改 `SelfDrawingPanel.draw` 里的高亮矩形再走 `render_document`，不重新排版 / 录制；位图本身仍整块重画。
候选行右侧的**来源角标**：`Row.badge`（Server `dispatch/candidates/mod.rs::badges_of` 按 `kind == Custom` 判“短”、
`kind == Sentence` 判“句”、`Learner::is_user_word` 判“造”，其余没有），用序号字体、`Palette.badge` = `#888888` 右对齐画在候选格内（间距 4 pt）；
横排按项宽、竖排按行宽给它留出位置。
**高亮条移动动画**：`Frame::highlight_animation`（`HighlightAnimation`，起点矩形 + 进度 0..=1）让渲染器从起点矩形 lerp 到目标行矩形
（`frame/highlight/rect.rs` 的 `HighlightRect`，内容区坐标，`HighlightRect::lerp`）；没有它就画在高亮行。三种布局都先把各行 / 各格的高亮矩形量好再把条子画在文字之前，
并把这份矩形随 `Rendered::highlight_rects` 交给壳（壳连按方向键时按当前视觉位置续滑）。纯展示，不影响排序与按键。
壳侧起不起滑动由 `ui/candidates/mod.rs::plan_slide` 判：高亮变了、且“内容没变”才从上一格续滑。**“内容没变”里不比
翻译 Tip**——Tip 显示的就是高亮候选的译文（壳每帧跟着高亮重算），拿它判断会让“挪到有译文的候选”统统被当成内容变化、
滑动被清掉，真机表现是“一部分候选之间有动画、一部分没有”。

**候选窗过渡**由壳做（`ui/candidates/mod.rs`），两处触发：

1. **模式切换**由 `transition_plan` 判 `RenderData.mode` 变化——展开 / 收起更多候选项（`columns` 0 ↔ 非 0）、
   进入 / 退出多释义翻译选择（`tip_choices`）、以词定字模式（`tip_label`）、V 模式高级计算面板（`hide_index`）
   以及 `hide_page` 等结构模式开关。
2. **同一模式下候选项内容 / 数量变化引起尺寸变化**由 `content_resize_transition` 判：上一帧已显示、DPI / 缩放未变、
   视图确实变了、且新渲染的 `content` 与上一帧尺寸不同就起 `Resize` 过渡（尺寸没变、首帧、重送同帧、
   DPI / 缩放变化不起）。这一路只在配置打开 `[candidate] candidate_size_transition`（缺省关，
   `RenderSettings.candidate_size_transition`）时才走；模式切换那一路不受这个开关影响。只在尺寸真的变了才额外渲染一次内容位图，
   普通同尺寸按键不增加渲染。
   横排还多一道闸：`Router::sentence_model_pending`（停键整句延时、异步 rescoring pending / in-flight）期间
   `CandidateSink::show` 把 `sentence_pending` 随帧传给候选窗：窗口保持原来的内容尺寸（新内容先贴进原尺寸面板、
   不更新 `last_content`），等整句模型结果在候选上显示好之后再从旧尺寸过渡到最终尺寸，避免候选窗先变窄、
   结果回来又突然变宽或无动画可播。

起点取上一帧真正贴出去的尺寸（`last_content`）。首帧渲染完成后才记录起始时刻并贴出切换前的大小，之后每 16 ms 的定时帧
复用缓存的**内容**、用 `transition_size` 在旧 / 新尺寸之间插值（总时长 `TRANSITION_MS = 320`；
展开用归一化时间指数 `(e^t - 1)/(e - 1)` 从慢到快，收起用归一化时间对数 `ln(1 + (e - 1)t)` 从快到慢
（两者互为反函数），其他模式切换沿用 cubic ease-out）：

- **展开（0 → 非 0）**与**收起（非 0 → 0）**走同一套逻辑：先预渲染切换后的完整**内容位图**
  （`Painter::render_candidate_content`，不带阴影、就是内容区），首帧按切换前的窗口大小生成；
  之后每帧用 `Painter::render_candidate_panel` 按当前动画尺寸画一块带正常阴影的空面板，再用 `overlay_pixmap`
  把缓存内容叠在左上角（内容不缩放、保持最终字号；展开时面板逐步露出更多内容，收起时面板收缩露出完整内容）。
  横排 / 竖排同一套逻辑，不再用旧展开帧裁切或缩放，避免横排宽高同时变化时切碎格子 / 压扁文字。

动画**不改透明度**（`layered::present` 固定传 `255`）、**不重新排版内容**。进度走完那帧用正常阴影重画最终帧，并在下一个
定时器 tick 再固定重绘一次最终帧（`final_repaint`）后停定时器；过渡途中只是重送同一帧（例如光标矩形变了）不打断动画，
只有新内容或 DPI / 缩放等重画才取消过渡、按最终态显示。定时器与高亮滑动共用（`SLIDE_TIMER_ID` / 16 ms）；`sync_timer`
只要过渡已经开始（有缓存和起点）就保留定时器，直到 `advance_transition` 播完并清掉——别按 `elapsed < TRANSITION_MS` 判，
否则重送帧触发的 `sync_timer` 刚好超过时长时会把还没走收尾重绘的过渡直接杀掉（收起卡在半路的根因）。
两个动画都走完才 `stop_animation`；起止各留一行 `info` 日志（含帧数），排查这类问题很有用。
`UpdateLayeredWindow` 的 `SourceConstantAlpha` 仍留在 `layered::present`（其它窗口的淡入淡出要用），候选窗固定 `255`。
`SlidePlan::Clear` 只停滑动、不能顺手停过渡：Tab 换内容时 `plan_slide` 判的正是 `Clear`，否则会完全没有动画。

底部那一行（Tip + 页码）的**基准三处布局统一**：竖排 / 横排 / 矩阵都画在“最后一行的底边 + 一个行内留白”处
（矩阵原来多算了 `row_padding / 2`、横排多算了一个 `row_padding`），展开 / 收起切换时 Tip 不会上下跳那几像素。

**横排里信息区排在“高亮候选的译文”那一行下面**（`draw_horizontal`）：横排的译文是候选下面单独一行
（竖排它在候选右侧那一列），`horizontal_size` 预留的高度本来就是“候选行 + 译文 + 信息区”，
但画的时候信息区落在 `top + row_height`、译文落在 `y + row_height + row_padding() / 2`，
两段同一处 —— 译文长一点就和 Tip / 页码叠在一起（预览 `nihao-horizontal` / `online-horizontal` 能看出来）。
现在有译文时信息区改画在 `y + row_height + annotation_height`（与预留一致），没有译文时保持原基准不动。

**缩放只有一个倍数**：渲染器只认“点 → 像素”一个 `scale`，主题里所有长度（字号、留白、间距、圆角、阴影）都乘它。
所以壳的滚轮缩放不用改渲染器：候选窗把缩放的倍数折进传给 painter 的 DPI（`ui/candidates/mod.rs::effective_dpi` =
显示器 DPI × `1.2^级数`），框、字、留白、阴影就一起变。级数存的是整数，上去再下来精确回 100%；`hide()` 里归零
（窗口一关就回 100%，与“收起态宽度”一样属于这次弹窗的临时状态）。两处随之放宽：`cloud_ui::painter::scale` 不再拿 96 当下限
（缩小时倍数小于 1），`preferred_size` 里的最小宽度改成按点算（`m.px(theme.min_width_pixels)`，原来是
`min_width_pixels / scale`，缩放时会朝反方向跑）。

**矩形填充与边框吸附到物理像素**（2026-12-10）：`canvas.rs` 的 `fill_rect` / `fill_round_rect` / `stroke_round_rect`
在落笔前统一走 `snap_rect`——四边各自取整（不是只取整原点与长度），相邻两块共享的边因此仍重合，不会漏缝或叠色。
描边线宽也取整且至少 1 像素，路径再往里缩半个线宽，1 点线在 125% 下不再铺成 1.25 像素的糊边。
面板（`view/mod.rs::add_panel`，路径描边的那种）在生成元素时同样按 `scale` 吸附，并把线宽折成整像素；
列表盒的层尺寸、填充与边框也改按整像素建立（内容层宽度从整数层宽推出来，避免右侧被裁 1 像素）。
圆角与曲线只吸附边界，角上的抗锯齿保留。回归测试在 `canvas.rs`（吸附后正好盖住整像素、相邻块共享边）
与 `renderer/mod.rs::panel_border_covers_whole_pixels_at_fractional_positions`（1.25 倍下边框只占一列）。

**DPI、多屏与摆位**（2026-11-08）：DLL 的 `GetTextExt` / `GetCursorPos` 给的是宿主进程坐标空间里的屏幕矩形；
宿主不是 Per-Monitor DPI aware 时 Server（PerMonitorV2）不能直接当物理像素用，`com/edit/anchor.rs::to_physical`
用 `LogicalToPhysicalPointForPerMonitorDPI(宿主窗口)` 换算，aware 宿主是恒等。Server 取光标**矩形**所在显示器
（`monitor::work_area_near_rect` / `dpi_near_rect`，底层 `MonitorFromRect`），不再只拿左上角一个点；
`WM_DPICHANGED` 按新 DPI 重画、`WM_DISPLAYCHANGE` / `WM_SETTINGCHANGE(SPI_SETWORKAREA)` 重新取显示器再摆。
`place_in`：下方优先，放不下放上方；两边都放不下先摆光标左右侧（宁可盖旁边也不盖正在输入的那一行），
再不行才按空间大的一侧夹进工作区；间隙 `caret_gap` 按有效 DPI / 缩放折成物理像素。窗口四周的阴影留白在
`WM_NCHITTEST` 里返回 `HTTRANSPARENT`，点阴影会落到下面应用，不再被透明但可命中的分层窗吃掉。

**游戏宿主的光标矩形**（2026-11-10，Civ VI 实测）：每段组合的**第一个键** `GetTextExt` 返回屏幕右下角
`(2559,1439)-(2560,1439)` 的 1×0 假矩形，第二个键起才给有效矩形。`com/edit/anchor.rs::range_rect` 把零高度矩形
判为无效；退路依次是**本进程里可见的 `CiceroUIWndFrame`**（TSF 桥接层的默认 IME 小窗，候选窗正好落在它下方，和清风一致）
→ **同窗口 10 秒内的上次有效矩形**（`LAST_VALID`，`thread_local`、按宿主进程隔离、换窗口作废）→ 鼠标。
三个都没有时**先不报位置**（候选窗保持原样，不会先闪到鼠标处），由轮询定时器每 80ms 补报一次
（`retry_pending_candidate`，组句期间本来就在跑）；等满 500ms 还没等到小窗才退回鼠标。等待/补报都写 TSF 日志
（`候选锚点：…`），方便对照不同宿主。

**Firefox 的插入点**（2026-12-13）：新开的 Firefox 在**按键编辑会话**里对组句范围和选区范围 `GetTextExt`
都返回 `TF_E_NOLAYOUT`（0x80040206），只看同步结果会一路退到鼠标，候选窗跟着鼠标跑。
`com/edit/caret.rs::CandidateAnchorSession` 由轮询定时器申请一个**异步只读编辑会话**，等宿主布局完成后
`caret_anchor` 再量选区末端（克隆选区、`Collapse(TF_ANCHOR_END)`、`GetTextExt`），成功就
`position_candidates_now` 摆候选窗。请求必须放在轮询借引擎**之前**：会话回调里要给 Server 发位置，
外层还拿着 `try_borrow_mut` 就会把位置吞掉，表现为“异步量到了但窗口不出现”。
完整顺序：组句范围 → 选区插入点 → 异步会话补量 → `CiceroUIWndFrame` → 上次有效位置 → 鼠标。

**文本列表**（2026-11-16，`text_list.rs`）：`TextListStyle` + `visible_items` + `build_text_list`。
数据只有一组字符串，**没有子页面 / 行内控件**；行照样装进 `ListBox`，所以裁剪、滚动条、选中 / 悬停
都复用渲染器那一套。`visible_items` 做模糊过滤（子序列，大小写不敏感；整串相等 > 前缀 > 子串 >
子序列，按分数、文本、原下标定序）与可选文本排序，`cloud-ui::view` 与 `cloudime-script` 的元素表
共用这一份顺序。`build_text_list` 把 `items` 的**原下标**映射成可见行（`selected` / `hovered` 传原下标），
行的 `key` 就是行文本（脚本事件里的 `event.item_key`）。长文本按 `allow_text_wrapping`（缺省 true）
二选一：true 用 `measure` 截到可视宽度并补“…”，false 把内容宽度交给 `ListBox.content_width`、
底部出水平滚动条（`h_scroll_offset` / `h_track_rect` / `h_thumb_rect`，脚本窗口里 Shift+滚轮或拖滑块，
`cloud-ui` 的独立窗口由壳内建处理）。两条滚动条互相让位（`ListBox::scrollbars` 迭代两次求稳定）。
固定视口装不下全部行时，`auto_item_gap_averaging = true`，剩余高度平均到可见行之间（与列表盒同一套
`row_view_top`）；`cloud-ui::view` 的悬停 / 命中区域也改用 `row_at` / `row_view_top`，不再按固定 stride 估算。
`TextListStyle.auto_height`（缺省 true）按可见行数算高度，并用 `content_inset()` 把项目到上下边框的
间隙取成 `gap`；`auto_height = false` 时才用显式 `height` 与 `content_gap`。`show_border`（缺省 true）
为 false 时 `edge()` 返回 0，边框描边与内缩一起去掉。
（2026-12-14：v2 页面树与旧 v1 元素表 / `text_list` 缓存均已删除；脚本窗口只走 AppLayout，`cloud-ui::view` 仍使用本节的文本列表与滚动几何。）

**滚动句柄**（2026-11-16，`document.rs`）：`ScrollHandle` 用 `Arc<AtomicU32>` 存 f32 位模式
（`Document` 要从脚本工人线程交给 UI 线程，不能用 `Rc<Cell>`）。`Document.scroll_targets` 里每项
记一条滚动条的 `area` / `track` / `thumb`（绝对文档坐标）、`max`、滚轮 `step` 与共享句柄；
`ScrollTarget::offset_for(x, y, grab)` 把指针换算成偏移，`scroll_by(delta)` 给滚轮用。
这些几何由 `cloud-ui::view` 的 `View::build` 登记，脚本路径不填（脚本窗口自己管拖拽）。

## crates/cloud-ui-core

页面树与布局核心（2026-10-21 建立）：放几何 / 约束 / 页面树节点 / measure-arrange 布局引擎，
不依赖 Windows、脚本运行时或渲染器；`cloud-ui` 的 view 层（标题栏、文本列表、滚动页等）
继续用它排版。

**2026-12-14**：`cloudime-script` 的旧 v2 页面树解析器（`page_layout.rs`）、子页面脚本、列表虚拟化与
`PageLayout` 路径 API 已删除；脚本窗口改用 CloudUI AppLayout，不再使用这里的页面树。之前关于
`cloudime-script` v2 绑定、`PageLayout`、`subpage` 实例化与 `list_box` 虚拟窗口的说明均为历史记录；
`Document.instances` 与事件载荷里的旧实例字段仍留在数据结构中，但当前脚本布局不再生成实例。

**自动列网格与标签截断**（2026-12-10）：`LayoutSpec::Grid` 多了 `min_column_width`。给了它就按宿主
content 宽度算列数（`floor((宽度 + 列距) / (最小列宽 + 列距))`，至少 1 列、最多每格一个），列轨道一律
`1fr` 等宽；`columns` 必须留空。JSON 侧用 `layout.min_item_width` 触发，和 `columns` 互斥（解析期报错）。
`Node::truncate` 标在静态文字节点上：横向 flex 摆放时按剩余宽度重新测量并收缩，`View` 画成
单行 `TextBlock`（`max_lines: 1` + 省略号）；`emit` 里用同一套字形比较自然宽度，刚好放得下时仍画普通
`Element::Text`，避免边界上多出“…”。设置页“输入-模糊音 / 符号映射 / 成对补全”已改用这种网格。

## crates/cloudime-ui（2026-12-14 已删除，历史记录）

> **2026-12-14**：Server、IDS、SSI、脚本窗口与设置程序已全部改用 `crates/cloud-ui`；`crates/cloudime-ui`
> 与 workspace 依赖已删除。下面关于旧 IME UI 栈的内容只作历史实现记录，现行实现见上面各 crate / CloudUI 同步章节。

> 2026-12-08 全量同步后：旧的 IME UI 栈改名为 `crates/cloudime-ui`（包名 `cloudime-ui`，Rust 路径 `cloudime_ui`），
> Server / IDS / SSI 使用它。新 CloudUI（`AppLayout`、JSON 页面、新控件、自绘文本编辑）在 `crates/cloud-ui`，
> 配套 `crates/cloud-ui-render` / `crates/cloud-ui-text`；旧 `crates/cloudime-render` 已删除，
> `TextBox` / `TextEdit` 只是文本控件的布局 / 命中 / 滚动条标记，文本编辑已全部自绘。
> 下面这段历史说明里的 `cloud_ui::` 现在对应 `cloudime_ui::`。
>
> **2026-12-14**：`script_window` 模块已删除，`cloudime-ui` 不再带 `script` 特性、也不再依赖
> `cloudime-script`。脚本独立窗口 / 辅助窗口 / 同步对话框都由 Server 的 CloudUI 宿主线程处理；
> Server 的候选窗 / 状态条 / 状态提示 / 键位映射参考 / V 模式说明已迁到 `cloud_ui`；
> IDS / SSI 随后也迁到 `cloud_ui` 的 `TextEditField` / 主题 / 窗口宿主，本 crate 已删除；
> 下面提到 `ScriptWindows` 的段落是历史说明。

Windows 壳的公共层（2026-10-20 从 `apps/windows/server/src/ui/` 抽出）：`cloud-ui-render` 只负责把内容画成位图，
这里管分层窗口、窗口模板、资产 / 焦点与文本宿主。依赖方向是
`cloud-ui-render` / `cloud-ui-types` → `cloudime-ui`；IME 专用的 `cloudime-platform` 只在 `ime` 特性下引入。
`cloudime-ui` 不反向依赖 Server。
`cloudime-ui` / `cloud-ui-core` / `cloud-ui-types` 在 `D:\Programming\RUST\CloudUI` 有独立副本；改旧 IME UI 的接口、
行为或对应文档时，同一个任务里要同步过去（两边分别 fmt / clippy / test）。

`cloud-ui-types` 放独立 UI 也需要的数据类型：`LayoutMode`、`ItemNumberStyle`、
`ThemeFile` / `ThemeColor` 与三个窗口主题；`cloudime-platform` 只 re-export 这些类型并继续负责主题目录扫描。

- **共享渲染器**：`painter` 的 `Painter` / `SharedPainter` / `StatusKind` 与 `RenderSettings`（原先在
  `dispatch/candidates/sink.rs`，现在 Server 的 `dispatch` 只做再导出）。候选窗、状态条共用同一份字体缓存；
  脚本窗口迁到 CloudUI 后走 CloudUI 自己的渲染链路。
- **自绘文本编辑**：`view/text_edit.rs` 的 `TextGeometry` / `add_self_drawn` / `add_self_drawn_content` /
  `push_scroll_target` 负责几何与绘制（后者只画文字层，给旧脚本窗口 / 列表行宿主窗口用）；
  `view/shaper.rs` 把 `Painter` 包装成 `TextShaper`；`text_tsf` 给 TSF 输入法提供 `ITextStoreACP` 文本存储，
  `clipboard` / `text_menu` 提供剪贴板与右键菜单。内置 `TextInputDialog` 与旧脚本窗口文本宿主已改用这一套
  （`dialog/text_editor.rs`、`text_edit/self_drawn.rs`；脚本窗口宿主已迁出本 crate）。
- **窗口模板**：`independent_window_template`（独立窗口壳 + 名下资产）、`auxiliary_window_template`（辅助窗口面板，
  含内置 dialog）、`mask`（共享蒙版窗口，原先在 `app/mask.rs`；`app` 与脚本窗口共用）、
  `layered`（预乘 RGBA → BGRA → `UpdateLayeredWindow`）、`monitor` / `window_class` / `window`（工作区、窗口类、模块句柄与鼠标穿透）。
- **资产模型**：`auxiliary` 的 `Asset` / `Assets` / `Bridge` / `Host` / `Focus` / `DesignatedAssetToGetFocus`。
  候选窗口的键位映射参考 `KeyMapWindow` 仍是候选专属，留在 `apps/windows/server/src/ui/key_map/`；说明窗口 `VModeHelpWindow` 在 `ui/v_mode/`（静态 `Document`，标签用候选项色、正文用额外内容色；V 模式文案按当前输入方案选 `HELP_PINYIN` / `HELP_DOUBLE` / `HELP_SHAPE`，双拼说明不用手动加 `'`，形码里 `@` / `#` 写五笔编码示例；同一扇窗还承载高级计算说明和 u 模式提示 `HELP_U_LETTER` / `HELP_U_CHAIZI` / `HELP_U_UNICODE`，标题都是“U模式”）；脚本辅助窗口已迁到 Server 的 `ui/script_host/`，不在本 crate。
  **模态**：`AssetKind`（`Auxiliary` / `Dialog`）+ `Asset::set_modal` + `Assets::set_modal(name, modal)`。
  普通模态同时只允许一件（已有模态时再设另一件返回 `false`）；`Assets::modal` 是 `Vec<ModalEntry>` 栈，
  dialog（`AssetKind::Dialog`）由 `Assets::add` 自动压栈，并先把原栈顶 `set_modal(false)` 挂起，dialog 销毁时
  再 `set_modal(true)` 恢复；可嵌套。对 dialog 调 `set_modal(false)` 走 `std::process::abort()`（不是 panic）。
  模态期间 `IndependentWindowTemplate::sync_input` 让所有者鼠标穿透、脚本窗口的文本宿主
  `set_input_blocked(true)`（`WM_NCHITTEST -> HTTRANSPARENT` + 放掉焦点），桥接 / `sync` 照旧。
  辅助窗口建出来就是宿主的 owned window（`AuxiliaryWindowTemplate::new` 的 owner 参数），所以总在所有者上面；
  设模态与每次 `show` 再 `HWND_TOP`，脚本窗口在模态期间不再 `raise` 文本宿主。模态随 `retire` /
  `retire_named` 自动取消（先取消再销毁），普通 `hide` 不取消；dialog 不允许 `hide`。
  **内置 dialog**：`AuxiliaryWindowTemplate::dialog(painter, owner, DialogOptions { mask })` 建 `AssetKind::Dialog`，
  创建即显示 / 置顶 / 模态；`DialogOptions::mask` 时第一次 `sync` 用 `Bridge::mask` 记下原蒙版、`Bridge::set_mask`
  切到 `WindowMask::dim(0.35)`，`Asset::detach` 在销毁前恢复。具体 dialog 种类由独立模块提供，
  `Content::Empty` 只是通用 dialog 的占位。
  焦点：`Assets::add` 对 dialog 会把焦点从其他资产经 `return_focus_to_owner` 收回，再指定给 dialog。
  **对话框都是类**：`MessageDialog::new(title, text, icon, &buttons)` /
  `TextInputDialog::new(title, text, allow_multiline, default_text)` /
  `TextListDialog::new(title, text, items)` 返回实例，`pub style: DialogStyle`
  可改字体槽 / 字号 / 五种颜色；`show(self)` 吃掉实例并同步阻塞，所以“属性只在 show 之前有效”
  在 Rust 由编译器保证。`DialogStyle`（`dialog/style.rs`）把颜色覆盖写进主题副本，字号 / 字体槽由各对话框
  传给 `dialog/layout.rs` 的标题 / 正文 / 按钮绘制。
  **消息对话框**（`crate::dialog::MessageDialog`，`cloud-ui` 的 `dialog` 模块）：`show(self) -> u8`
  同步阻塞；`current` 线程本地当前窗口提供 owner / painter，`AuxiliaryWindowTemplate::dialog` 建 owned window，
  `show_centered` 居中，`EnableWindow(owner, false)` 挡住所有者，嵌套 `GetMessageW` 循环等按钮点击。
  布局是 `Document`：标题栏（与 demo 主窗口同款，无关闭按钮、无分隔线）/ 图标 + `TextBlock` / 按钮组；
  `buttons` 1..=4，空或超长 abort。按钮区域名 `message.button.<index>`，点击回填 `AtomicI32` 并 post 唤醒消息。
  背景由对话框自己的整块 `Element::Rect` 画，`AuxiliaryWindowTemplate::set_background(false)` 关掉模板底色，
  避免深色模式下窗口面板底色与文档背景两套圆角在边缘叠出浅色亮边。
  `icon` 取 `""` / `failure` / `success` / `query` / `warning`，四张 SVG 直接作为 `&str`
  常量内嵌在 `dialog/message.rs`；空串不画图，源色保留。
  **文本输入对话框**（`crate::dialog::TextInputDialog`）：`show(self) -> String`。
  布局 / 背景 / 嵌套循环与消息对话框共用；内容区是 `TextBlock` + 自绘编辑框，按钮固定确定 / 取消。
  编辑框改用自绘文本：`dialog/text_editor.rs` 的 `TextEditor` 持一个 `cloud-ui-text::Editor`，
  键鼠 / 剪贴板 / 撤销 / 右键菜单 / 光标闪烁都在 `BlockingPanel` 的嵌套消息循环里先拦消息
  （`BlockingPanel::set_filter` + `FilterAction`，消费掉的 `WM_KEYDOWN` / `WM_CHAR` / `WM_IME_*` 不再派发）；
  绘制走 `view/text_edit.rs` 的 `add_self_drawn`（背景 / 边框 / 选区 / 字形簇 / 光标 / 滚动条全写成文档元素），
  每次编辑后重建 `Document` 再 `show_centered`。对话框窗口在 `BlockingPanel::open` 里拿到键盘焦点。
  IME：`text_tsf`（`ITextStoreACP` + `ITfThreadMgr`）给 TSF 输入法提供文本镜像与光标矩形；微软拼音走 IMM32
  组合串（`WM_IME_COMPOSITION` + `ImmSetCompositionWindow`），数值 / 只读模式不建输入法。
  字体测量 / 整形通过 `view/shaper.rs` 的 `TextShaper` / `PainterShaper` 转给 `Painter::measure_text_family` /
  `Painter::shape_text`。
  打开即全选缺省文本，直接输入替换；确定返回编辑框文本，取消返回 `default_text`（空则空串）；
  单行模式先把 `default_text` 的换行转成字面量 `\n`。
  **文本列表选择对话框**（`crate::dialog::TextListDialog`）：`show(self) -> i32`。
  布局是标题 / 提示 `TextBlock` / `TextList` / 确定取消按钮；列表用 `build_text_list`，固定视口，
  每行写 `text_list_dialog.item.<原下标>` 命中区域，滚轮按行高滚动。每次显示都从未选中（-1）开始；
  点行只更新选中项并 `set_document`，不关闭对话框；双击同一行（系统双击时间内）直接返回该下标。
  确定返回选中项原下标（0 起），取消 / 关闭 / 空列表 / 未选中返回 `-1`。
  `BlockingPanel` 为此新增 `open_with`：事件线程只把非按钮点击 / 滚轮入队并唤醒，
  `pump_value` 在 UI 线程取出队列交给 `on_event` 更新文档；`pump_value` 用 `i32::MIN` 当“还没选”哨兵，
  `pump` 仍只返回 0–255 的按钮下标。辅助窗口模板没有 `WM_PAINT` 重绘路径，换文档后要由
  `DialogHandle::set_document` 再 `show_centered` 一次才会重新出图。
  **共用部分**：`dialog/layout.rs` 独占尺寸常数、折行、标题文字与按钮绘制；`dialog/blocking.rs` 的
  `BlockingPanel` 独占“禁用所有者 → 屏蔽文本宿主 → `show_centered` → 嵌套 `GetMessageW` → `Drop` 恢复”。
  所有者名下的文本宿主列表来自 `current::CurrentWindow.edit_hosts`（独立窗口进入 `current` 时传入），
  不再回查 `AppWindow` —— 对话框是在 `Application::update` 里打开的，那时 `AppWindow` 正被可变借用，
  `try_borrow()` 会失败；关闭时逐个 `set_input_blocked(false)` 并恢复原焦点。
  新增对话框只写自己的内容区文档与“区域名 → 下标”映射，再按类的方式暴露属性。
  **拖拽**：`AuxiliaryWindowTemplate` 只对 `AssetKind::Dialog` 生效：`WM_LBUTTONDOWN` 记光标与两块窗口起点
  （按在区域上不拖），`WM_MOUSEMOVE` 超过 4 像素后同时 `SetWindowPos` 对话框和 `owner`，`WM_LBUTTONUP`
  结束拖拽并抑制这次点击；`SetCapture` / `WM_CAPTURECHANGED` 保证拖出窗口也连续。所有者保持 `EnableWindow(false)`。
  编辑框宿主 / 蒙版是独立顶层窗口，不会跟着父窗口走：`BlockingPanel` 通过
  `set_owner_followers(current.edit_hosts, current.followers)` 交给模板，拖拽时按相同位移 `move_by`
  / `SetWindowPos`；文本输入对话框的编辑框已经画在对话框自己的文档里，不再需要额外宿主。
  这条不能依赖 app 的 `WM_MOVE`：
  dialog 的嵌套消息循环跑在 `Application::update` 里，`AppWindow` 一直被可变借用，`with_window` 拿不到它。
  脚本所有者的缓存位置仍靠 `ScriptWindow::external_move`（`WM_MOVE`）重算，宿主 / 蒙版最终位置与模板搬的一致。
  **克隆 / 窃取**：`Asset::as_clonable` 缺省 `None`，资产要额外实现 `Clonable` 才允许；来源侧
  `Assets::clone_asset` / `steal_asset` 先调 `ensure_cloneable`，**模态资产直接 panic**（检查放在查
  `Clonable` 之前，没实现 `Clonable` 也绕不过去）。`steal_asset` 先克隆成功才 `retire_named` 原件。
- **脚本窗口（历史，2026-12-14 已删除）**：原 `crates/cloudime-ui/src/script_window/`（`ScriptWindows` / `ScriptWindow` / `ScriptAuxiliary`）。文本编辑统一走
  `text_edit::SelfDrawnTextHost`（2026-12-08 起）：一块弹出的分层窗，内部 `cloud_ui_text::Editor`，
  只画文字 / 选区 / 光标（`view::text_edit::add_self_drawn_content`），背景 / 边框 / 内部滚动条仍由
  脚本窗口的文档元素画；`WM_TEXT_CHANGED` / `WM_TEXT_KEY` / `WM_TEXT_FOCUS` / `WM_TEXT_SCROLL` /
  `WM_TEXT_WHEEL` / `WM_TEXT_TRIPLE_CLICK` 契约不变。`ScriptWindows`、`ScriptWindowEvents` 是给
  Server 的入口；请求 / 事件类型仍来自 `cloudime-script`。
  Lua 侧 `win:set_modal(true/false)` 走 `WindowRequest::SetModal`，只有辅助窗口有效；dialog 上取消会 abort。
  `create_dialog{ owner, mask }` 走 `WindowRequest::CreateDialog`，UI 侧 `ScriptAuxiliary::new_dialog` 建
  `AuxiliaryWindowTemplate::dialog`，自动显示并压模态栈；`mask` 时脚本窗口用共享 `mask::MaskWindow` 开蒙版
  （`ScriptWindow::sync_mask` 按内容区 + 主题圆角摆放，蒙版抬到最前后再 `raise_modal`，不会盖住 dialog）。
  `cloudime.window.message_dialog{…}` / `text_input_dialog{…}` 返回**实例**（mlua userdata）：
  内容字段与 `DialogStyle` 都走 `add_fields` 的字段 getter / setter，`show` 是 `add_method_mut` 的方法；
  设过 `shown` 之后所有 setter 与第二次 `show` 都返回 Lua 错误。`:show()` 时把请求（含 `style`）
  发给 UI 线程**同步**等回复：Runtime 的 hook 由 Router 在 `set_script_window_sink` 时装到 sink 上；
  `UiCommand::MessageDialog` 回 `u8`、`UiCommand::TextInputDialog` 回 `String`，
  UI 线程 `ScriptWindows::message_dialog` / `text_input_dialog` 进入宿主 `current` 上下文后构造
  `MessageDialog` / `TextInputDialog` 实例并 `.show()`；脚本侧 `cloudime_script::DialogStyle` 到
  `cloudime_ui::DialogStyle` 在 `script_window` 里用 `From` 转一次。
  这条依赖由 `script` 特性控制（缺省关）；Server 显式开 `script`（连带 `ime`），独立 exe 默认不拖进 LuaJIT。
  `ime` 特性才引入 `cloudime-platform` 的输入方案类型与辅助窗口模板；`app` / `painter` / `text_edit` 默认不依赖平台。
  `auxiliary_window_template` 现在**不再**依赖 `ime`（键位映射那部分单独 gated），消息对话框因此默认特性可用。
  面板的光标：窗口类注册 `IDC_ARROW`，`WM_SETCURSOR` 在 `HTCLIENT` 一律显式恢复箭头；
  编辑框的 I 型光标由 `text_edit` 的宿主自己设，鼠标从宿主移回对话框 / 所有者时不会再停在 I 型。
- **独立应用宿主**（2026-10-28）：`app` 模块给普通 exe 用。`run_native` 默认建
  `WS_OVERLAPPEDWINDOW | WS_EX_APPWINDOW`，跑 Win32 消息循环；`WM_PAINT` 时调
  `Application::update` / `view`，把 `Document` 经 `Painter::render_document` 出图后
  `StretchDIBits` 贴到客户区。事件是 `AppEvent`（尺寸 / 鼠标移动与离开 / 滚轮 / 键盘 / 字符 / 焦点；
  `WM_MOUSELEAVE` 发 `MouseLeft`，重复坐标的 `WM_MOUSEMOVE` 会去重，避免重绘反馈环），
  `Context` 提供尺寸、DPI、`request_redraw`、`close`、最小化 / 最大化 / 显示 / 隐藏
  （`minimize` / `toggle_maximize` / `show` / `hide`）。窗口仍只在 UI 线程用，`Application` 不要求 `Send`。
  `apps/cloud-ui-demo` 已迁到 `D:\Programming\RUST\CloudUI\apps\cloud-ui-demo`，是最小回归示例；
  那边的 `installer/` 是独立应用打包参考（`build.rs` 嵌 manifest + 图标，Inno Setup 按用户安装 / 卸载）。
  本仓库不再构建该示例，只保留输入法集成所需的 `cloud-ui` 代码副本。
  `View::text_edit` / `text_box` 生成的 `Element::TextEdit` / `TextBox` 由 `app` 的 `sync_text_edits`
  配文本宿主（`Document::text_edits()` + `text_boxes()` 统一处理）；多行宿主建好后要
  `ensure_layout()`，再把 `scroll_info()` 回写成 `TextBox.h_scroll` / `v_scroll`，渲染器才画内部滚动条。
  `TextEditStyle.auto_line_wrap = false` 时多行框不换行、底部出横向条；`sync_text_edits` 把两条
  滚动条登记给窗口壳（偏移经 `EditScrollOwner` 写回文本宿主），文本区滚轮由宿主转 `WM_TEXT_WHEEL`、
  主窗口只滚竖向。比较文本前先归一化 `\r\n` / `\n`（`same_text`），否则每帧 `set_text` 会重置滚动。
  `AppEvent::TextChanged` / `TextFocusChanged` / `TextKey` 把编辑状态交回应用，文本仍由应用保存。
  `Decorations::None` 改走分层窗口（`WS_POPUP | WS_EX_LAYERED` + `UpdateLayeredWindow`），
  四周按 `Shadow::panel().margin()` 留透明边、内容区从留白内沿算起；`shadow` / `corner_radius` 决定
  阴影与圆角（`Painter::set_corner_radius` 改主题圆角，`View::background_rounded` 画可见底板）。
  `UpdateLayeredWindow` 的目标点是**窗口左上角**：位图本身含白边，传内容坐标会让窗口每帧漂移。
  留白区 `WM_NCHITTEST` 返回 `HTTRANSPARENT`；`caption_height`（点）设了才有自绘标题栏拖动区：
  区域内命中任意 `Document.regions` 回 `HTCLIENT`（按钮可点），其余回 `HTCAPTION`（拖动 / 双击最大化）。
  带标题栏的 `WS_POPUP` 补 `WS_MINIMIZEBOX | WS_MAXIMIZEBOX`；最大化时 `WM_GETMINMAXINFO` 用当前显示器
  工作区限制，宿主按 `IsZoomed` 把白边当 0、关阴影；`Context::minimize` / `toggle_maximize` / `close`
  只写 `WindowCommand`，`WM_PAINT` 借用结束后才 `ShowWindow` / `DestroyWindow`，防止同步 `WM_SIZE` 重入 `RefCell`。
  **多窗口**：线程本地 `WINDOWS` 表（HWND → `AppWindow`）代替单例，窗口过程按 HWND 取；
  `Context::open_window(options, app)` 建隐藏窗口、登记、返回 `WindowId`，显示推迟到这一帧 `WM_PAINT`
  借用结束（`PENDING_SHOW`）；`WM_NCDESTROY` 摘表项，最后一个窗口销毁才 `PostQuitMessage`。
  关闭时先把 `edits` / `retired` 摘出窗口再析构，宿主析构里的 TSF / 焦点回调不会重入 `RefCell`。
  **托盘**：`WindowOptions::tray`（`TrayOptions`：提示文字 + `TrayMenuItem` 列表）在窗口创建时
  `Shell_NotifyIcon(NIM_ADD)`、销毁时 `NIM_DELETE`；图标用 `LoadImageW` 按 `SM_CXSMICON` 取 exe
  资源 ID 1，取不到退回 `IDI_APPLICATION`。回调消息是 `WM_APP + 0x50`，鼠标 / 菜单项都走
  `AppEvent::Tray(TrayEvent)`；`Context::show` / `hide` 仍走窗口命令队列。窗口隐藏 / 最小化时没有
  `WM_PAINT`，托盘消息里直接 `pump` 一遍 `Application::update`（不渲染），否则菜单项不会生效；
  主窗口不可见 / 不在前台时菜单 owner 换用离屏 1×1 `WS_POPUP | WS_EX_TOOLWINDOW` 窗口，否则
  `TrackPopupMenuEx` 一弹就收（或把主窗口强行提到前面）。监听 `TaskbarCreated` 广播，
  Explorer 重启后重新注册。
  `apps/cloud-ui-demo` 的托盘菜单有“显示窗口 / 隐藏到托盘 / 退出”。
  **窗口蒙版**：`WindowMask { color }` 把 `Color::a` 当整体不透明度；`WindowOptions::mask` 是初始值，
  `Context::set_mask` 运行时开关。实现是一块 owner = 应用窗口的顶层分层窗
  （`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`），位置跟客户区
  （无边框时扣阴影白边）；圆角用 `cloud_ui_render::rounded_rect_pixmap` 生成预乘 RGBA 位图，
  经 `UpdateLayeredWindow` 逐像素贴上（最大化时按 0 圆角）。不用 `SetWindowRgn` 的硬区域，
  圆角 AA 边缘与窗口背景一致，不会漏出没被蒙版覆盖的像素；`WM_NCHITTEST -> HTTRANSPARENT`、
  `WM_MOUSEACTIVATE -> MA_NOACTIVATE`，鼠标 / 键盘仍落到下面的控件。它在 文本宿主之上，
  `paint` 里 `sync_text_edits` 之后 `sync_mask` 再抬一次；**蒙版开启时** `sync_text_edits` 跳过
  `host.raise()`、`set_bounds` 用 `SWP_NOZORDER`，避免每帧 z-order 抖动让编辑框背景闪。
  `WM_MOUSEMOVE` 对同一坐标去重，避免贴图与重绘互相触发形成持续重绘。
  窗口隐藏 / 最小化时 `hide_owned` 把蒙版和顶层编辑框宿主一起藏掉。只盖客户区，系统标题栏不在内。
- **无 Lua 的 view 层**（2026-10-28）：`view` 模块的 `View` 用 `column` / `row` / `panel` /
  `scrollable_page` / `title_bar` / `label` / `button` / `radio_button` / `check_box` / `switch` /
  `numeric_slide_rail` / `drop_down_button` / `icon_button` / `self_drawing_panel` /
  `spacer` / `flex_spacer` / `background` / `list_box` / `text_edit` / `text_box` 搭页面，
  `build` 走 `cloud-ui-core` 的 measure-arrange（文字宽度由 `Painter::measure_text` 提供）再生成 `Document`；
  按钮同时写 `Document.regions`，`AppEvent::RegionClicked(name)` 把左键点击交回应用。
  `list_box` 是已实现的**子页面容器**，生成 `Element::ListBox`，行样式 / 选中 / 悬停由
  `view::ListItem` 与 `ListBoxState` 决定，可点击行按 `action` 写 region；`View::pointer` 提供行悬停。
  列表盒收到的 `pointer` 已经减过列表盒原点，`build` 直接和 `0..width` / `0..height` 比，
  `row_at` 也吃局部 y；不要再减 `rect.x` / `rect.y`，否则鼠标在列表外时反而会误高亮。
  `ListBoxStyle::auto_item_gap_averaging` 缺省 true，渲染器把剩余高度平均进行间隙、只画完整行；
  `build` 按标题 / 右侧说明量出内容宽度，超出视口时底部出现水平滚动条（可拖拽）。
  行列表要用 `list_box`，`scrollable_page`（可滚动页面，控件容器）只负责任意内容的裁剪。
- **内建滚动**（2026-11-16）：`ListBoxState` / `TextListState` / `ScrollablePageState` 的偏移字段
  都是 `ScrollHandle`，应用建一次、每帧 `clone()` 传入。`View::build` 把列表盒 / 文本列表 /
  可滚动页面的滚动条登记到 `Document.scroll_targets`（几何用 `drawn + local` 的绝对坐标）；
  `sync_text_edits` 再把多行编辑框的两条滚动条按 `TextBoxScroll` 登记进来，几何来自
  `EditSpec` 的绝对位置，偏移经 `EditScrollOwner` 写回文本宿主。
  `cloudime_ui::app` 保存上一帧的 `scroll_targets`，`WM_LBUTTONDOWN` 命中轨道就 `SetCapture` 开始拖、
  `WM_MOUSEMOVE` 直接写偏移并重绘、`WM_LBUTTONUP` / `WM_CAPTURECHANGED` 结束；拖拽期间不向应用派
  `MouseButton` / `RegionClicked`。`WM_MOUSEWHEEL` 先换算屏幕坐标，**只命中竖向滚动条**并按 `step`
  滚、消费掉，应用收不到 `MouseWheel`；横向只能拖拽。夹紧后的偏移由 `build` 回写句柄。
  多行编辑框的文本区不在主窗口里：宿主收到滚轮后转 `WM_TEXT_WHEEL`，主窗口的 `text_wheel` 滚
  文本宿主的竖向位置；文本区外的滚动条由主窗口直接处理。
- **行底色**（2026-11-17）：`ListBoxRow` 新增 `background` / `selected_background` /
  `hovered_background`（`RowBackground { color, radius }`）。渲染器按内容区**可视宽度**画圆角矩形，
  不随 `h_scroll_offset` 平移，所以横向滚动时左右圆角始终完整；行里的文字仍按偏移移动。
  脚本列表行不填这三个字段，仍按行内元素原样绘制。
- **双击**（2026-11-17）：独立窗口的窗口类加 `CS_DBLCLKS`，`WM_LBUTTONDBLCLK` 命中区域时派
  `AppEvent::RegionDoubleClicked(name)`，随后照常派按下 / 松开（松开会再派一次 `RegionClicked`）。
  文本列表行名与单击一致，是 `名字#原下标`。脚本窗口本来就有 `double_clicked`。
- `sync_text_edits` 比较文本时要把 `\r\n` 与 `\n` 归一化（`same_text`）：脚本传入的文本可能带
  `\r\n`，直接比较会每帧 `set_text`，把滚动位置和插入点重置掉。
  `scrollable_page`（可滚动页面）是通用控件容器，生成 `Element::SelfDrawingPanel`（`clip = true`）：
  外层面板画整页背景；子内容放进**客户区面板**，客户区从控件矩形四边内缩 `client_gap`
  （缺省 4，与列表盒 `content_gap` 共用 `list_box::DEFAULT_CONTENT_GAP`），右侧再让出滚动条宽度，
  子控件按 `(客户区原点 + offset)` 换算坐标，滚动时也只裁在客户区里，不会画进间隙。
  滚动条轨道 / 滑块作为外层面板 children 追加在客户区之后。
  滚轮一格按最大滚动范围的 10% 移动（`WHEEL_STEP_RATIO`），不按可见行 / 控件数；
  移动由窗口壳做 140 ms ease-out 平滑动画（`SCROLL_ANIMATION` 与 16ms 动画计时器），
  `list_box` / `text_list` 按行 stride、多行 `text_box` 按 `page/4` 也走同一套动画；拖动仍然即时。
  启用滚动条时内容右侧预留 `scrollbar_width`，不重叠。
  `build` 记录 `ScrollablePageMetrics { rect, content_height, viewport_height }`（`rect` 是客户区矩形），
  `scrollable_page_metrics(name)` 取；
  区域命中框按 `drawn + local` 平移、按客户区裁剪，滚出视口的按钮 / 行不可点。
  `title_bar` 是一行普通控件：标题 + 三个图标按钮；默认最小化 / 最大化 / 还原生成
  `Element::WindowIcon`（`WindowGlyph`），renderer 按 `round(1.2 × scale)` 取设备像素线宽、
  把图标盒和所有矩形取整后绘制，三个字形同一线宽，不经过 SVG 缩放；关闭走 `Element::Svg`
  （`打叉.svg` + 根节点 `color` + 抗锯齿）。`TitleBarStyle::pixel_icons = false` 时三个按钮回到 SVG：
  `include_str!` 的四个资产、形状 `fill="currentColor"`、主题 icon / hover 色写进根节点 `color`、
  `tint` 留空；最小化 / 最大化 / 还原的 SVG 再加 `shape-rendering="crispEdges"`。
  按钮名是 `MINIMIZE_ACTION` / `MAXIMIZE_ACTION` / `CLOSE_ACTION`。
  `window_icon_rects` 的单测覆盖 12/15/18/24/30px 图标盒，保证同 DPI 下三个字形线宽一致。
  `text_edit` / `text_box` 分别生成 `Element::TextEdit` / `TextBox`，元素只负责背景 / 边框 / 滚动条；
  编辑状态由 `text_edit::SelfDrawnTextHost` 承载。
  不换行 flex 只有在容器交叉轴为 `Fixed` / `Percent` 时才按容器交叉轴对齐；`Auto` 行高 / 列宽仍取内容，
  否则 Row 里的 `flex_spacer` 会把整行撑到父容器高度。
  `TextEditStyle.numeric_mode`（只对单行）只允许数字、最左侧 `-` 与最多一个且左侧有数字的 `.`；
  宿主用 `Editor::text_type(NumericText)` 做整段校验，并 `ImmAssociateContext(hwnd, NULL)` / 不建 TSF；
  粘贴 / `set_text` 先 `trim()` 再整段校验，非法保持原文本；删除产生的 `.2` / `-.2` 中间态允许提交时修正。
  自绘宿主在自己的窗口过程里处理键鼠 / IME，不依赖 `EN_MSGFILTER`。
  `view::Theme` 是独立应用的一套颜色 / 字号 / 圆角，派生出 label / button / radio_button / check_box / switch /
  numeric_slide_rail / drop_down_button / panel / list_box / text_edit / text_box / scroll / title_bar 样式；
  `Theme::dark()` / `light()` 是两套缺省值，
  和 IME 的 `ThemeFile` 互不影响。
  `radio_button` / `check_box` 的直径 / 边长 / 圆角 / 边框都按**物理像素**写死在样式里，`View::set_dpi`
  换算成点（边框 1 px、单选框填充差 6 px）。复选框的连续曲率圆角不用 `Element::Rect`（圆弧），
  而是把每个角的超椭圆象限采样成 `Element::Path`；对勾也是一条两段折线的描边路径，保证斜接处没有缺口，
  线宽 `check_thickness` 缺省 1 px；两段长度是 `0.275 × size` / `0.425 × size`（18px 时约 4.95px / 7.65px）。
  颜色分工：`fore_color` 管边框和填充，`back_color` 管未选中时的内部空白，`line_color` 管两条直线；
  复选框没有单选按钮的 `group` / `index`，也没有 `radio_group_get_value` / `radio_group_set_value`。
  单选按钮 / 复选框 / 开关都在 `WM_LBUTTONDOWN` 就派各自的 Changed 事件（复选框为
  `RegionClicked` + `CheckBoxChanged`），普通按钮仍是 `WM_LBUTTONUP` 且仍在同一区域才触发。
  单选按钮的填充圆和复选框的填充块共用 `fill_progress` / `FILL_ANIMATION`（80ms，两张按控件名
  分开的线程本地表），进度同时驱动尺寸与不透明度；复选框的对勾也按同一进度淡入淡出。
  动画结束、真正选中时整块只画一次 `fore_color`；如果先铺 `back_color` 再用同形路径盖 fill，
  两条抗锯齿边会在交界处混出一圈暗缝，看起来填充没有铺满。
  `CheckBoxStyle::radius`（缺省 8px）是视觉圆角：超椭圆角区按 `1.84 × radius` 铺开（最多到边长一半），
  使 45° 切角与同半径圆弧一致，否则 n=4 的超椭圆在小角区里比圆弧“鼓”得多，看起来是方块。
  绘制前按 `drawn + local` 把位置和边长吸附到设备像素：布局给出半个像素时，1px 边框会被抗锯齿
  摊到两列，加上 8px 圆角把整条边变成超椭圆曲线，看起来会像左/右边弯掉（demo 里第二个复选框踩过）。
  开关（`SwitchStyle`）用 `Element::Rect` 画胶囊轨道（圆角半径 = 高度 / 2）：外圈 `border_color`，
  关闭时内圈铺 `back_color`，打开时内圈铺 `fill_color`（两色相同就不叠内圈，避免交界暗缝）；
  滑块是 `Element::Circle`，直径 = 高度 - 6px，圆心落在胶囊圆头的中心，打开用 `on_slider_color`、
  关闭用 `off_slider_color`。`SwitchStyle::new(border, back)` 和 `sync_colors()` 让 `fill_color` / 滑块色
  按缺省规则跟随（填充 = 边框，打开滑块 = 背景，关闭滑块 = 边框）。
  开关动画 `SWITCH_ANIMATION` 是 240ms：`progress` 线性驱动填充 alpha，`position` 用三次 ease-out
  驱动滑块（两个方向都从初速减速到 0），中断时从当前 `progress` / `position` 重新起动画；滑块颜色
  按 R / G / B / A 分量分别插值（false → true 是 off → on，true → false 反向）。
  宽高同样先吸附设备像素；按下（`WM_LBUTTONDOWN`）就派 `RegionClicked` + `SwitchChanged`。
  `RadioButtonStyle` / `CheckBoxStyle` / `SwitchStyle` 都有 `enabled`（缺省 true）：false 时所有颜色走
  `disabled_color`（按亮度转灰、alpha × 0.5），region 额外带 `("disabled", "")`；`app` 命中到带这个
  处理器的区域时清掉 `pressed_region` 并直接吞掉点击，不派 `RegionClicked` / `*Changed`，也不会透传给下层。
  数值滑轨 `numeric_slide_rail` 用 `Element::Rect`（6px 高胶囊）画滑槽、`Element::Circle`（18px）画滑块；
  `value` / `minimum` / `maximum` 是 `i64`，滑块位置按归一化比例算。只有滑块写 region，并在 handler 里
  塞一段 `"left,right,center,minimum,maximum"` 的绝对 x 几何与整数范围。`cloudime_ui::app` 命中
  `slide_rail_track` 后 `SetCapture` 开始 `SlideDrag`，`WM_MOUSEMOVE` 用 `x - grab` 换算比例再映射回
  整数并派 `SlideRailChanged`，松开时补最后一帧。滑槽本身不设 region，点它不会动。
  数值滑轨也带 `enabled`：false 时滑槽走 `disabled_color`（灰阶 + alpha × 0.5），圆形滑块固定为
  `0xff888888`（`DISABLED_SLIDE_RAIL_THUMB`），thumb region 额外带 `("disabled", "")`，
  命中后由窗口壳吞掉，不会进入 `SlideDrag`。
  下拉式按钮 `drop_down_button` 生成圆角矩形 +（标签或 `Element::TextEdit`）+ 两条等长垂直的
  `Element::Line`；宽高、圆角、文字内边距与箭头尺寸按**点**写（`DropDownButtonStyle` 的 width/height/radius
  也是点），随 `View::set_dpi` 自动缩放，只有箭头描边固定 1 物理像素；
  `editable == true` 时 edit 名字是 `name/edit`，标签不生成。整块圆角矩形写 region，
  但 `pruned` 里剪掉 edit 宿主区域，所以点编辑文字不会切换展开；窗口壳命中 `drop_down_toggle` 后派
  `RegionClicked` + `DropDownButtonChanged`。edit 文本变化仍走 `TextChanged`，应用写回 `text`。
  标签文本超宽时用 `ellipsize` 按字符截断补 `…`；windowless edit 保留完整文本。
  `Context::region_screen_rect(name)` / `shadow_margin()` 把上一帧区域换算成屏幕矩形（`Context` 里存了一份
  区域快照，避免 `update` 期间再借用 `AppWindow`）。demo 的文本列表辅助窗口只有列表、无标题栏、
  列表 `show_border = false`，打开时锚定到下拉按钮下方并留 8 物理像素间隔；`DropDownButtonChanged` 收到 false 时用
  保存的 `WindowId::close()` 销毁它；点行后通过共享选择 + `InvalidateRect` 回填。
  主窗口替列表收滚轮时调用 `WindowId::scroll_by(delta * 3.0)`，由列表窗口自己的滚动条做 140 ms
  平滑动画；辅助窗口没有输入焦点，不能依赖它自己的 `WM_MOUSEWHEEL`。
  `WM_MOVE` 现在派 `AppEvent::Moved`，demo 收到后重新按 `region_screen_rect` 摆放辅助窗口；
  `WindowOptions::movable = false` 让 `WM_NCHITTEST` 不走 HTCAPTION，并吞掉 `SC_MOVE` / `SC_SIZE`，
  用户拖不动这个列表窗口。`ListPopup` 记自己的 `pointer` 并传给 `View::pointer`，文本列表行因此有悬停高亮；
  主窗口的 `light` 通过共享 `Rc<Cell<bool>>` 传进列表窗口，主窗口切换主题时 `InvalidateRect` 它，
  `ListPopup::view` 按当前标记重建 `Theme::light()` / `dark()`。
  复合控件“下拉式列表”（按钮 + 列表窗口）的完整原理和复用步骤见
  `docs/design/cloud-ui-app.md` 的 `drop_down_list` 一节；这里只记实现落点。
- **辅助弹窗焦点与定位**（2026-11-30）：`ComboBox` / `CalendarBox` 的 `Focused(false)` 只在
  `GetForegroundWindow()` 既不是 owner、也不是辅助窗口时收起，避免 `no_activate` 窗口刚显示就被伪失焦关掉。
  同一宿主有多个下拉式辅助窗口时，应用在打开一个前先 `close()` 另一个。辅助窗口位置用**辅助窗口自己的**
  阴影留白（`WindowId::shadow_margin()`）和主窗口按钮的屏幕矩形计算：Combo 左对齐、宽度等于按钮；
  Calendar 右对齐、宽度取 `CalendarStyle::width()`；下方放不下翻到上方，间隔 8 物理像素。
- **自绘面板与日期选择**（2026-11-30）：`View::self_drawing_panel(name, SelfDrawingPanelStyle, |panel| …)` 把应用闭包包成
  `Widget::SelfDrawingPanel`；每次 `build` 按面板实际尺寸调用闭包，`SelfDrawingPanelContext` 提供 `rect` / `line` / `circle` /
  `text` / `text_centered` / `measure`，`region` 登记的局部命中区域在 `emit` 里平移到文档坐标并按裁剪区裁剪。
  面板本身是 `Element::SelfDrawingPanel`（`clip = true`），底板由 `SelfDrawingPanelStyle` 画。
  `view::CalendarBox` = `drop_down_button`（强制 `editable = false`）+ `no_activate` 辅助窗口；
  窗口内容就是一块 `self_drawing_panel`，画月份标题、上一月 / 下一月、星期行与固定 6 行日期，区域名是
  `名字/prev`、`名字/next`、`名字/day/YYYY-MM-DD`。日期运算在 `view::calendar` 内实现
  （`CalendarDate` 的 civil / 星期 / 加月夹月末，`Weekday` 周一为 0）；`CalendarStyle` 只存尺寸、
  字体槽与格式函数，颜色全部取自 `Theme`；选中日期是强调色实心圆，今天是与选中圆同尺寸的 2 物理像素圆环。日历窗口尺寸固定，`Resized` 只重新摆位，不做动态高度。
  滚轮向上切上一月、向下切下一月（事件 delta 1.0 = 一格）；鼠标移到 `<` / `>` 上画与选中圆同尺寸的
  `surface_alt` 圆形高亮。
  位置：窗口内容区右侧与按钮右侧对齐，宽度取 `CalendarStyle::width()`；下方放不下时翻到按钮上方，
  上下间隔都是 8 物理像素；按按钮屏幕矩形和辅助窗口实际尺寸/自身阴影留白计算。
  布局核心有一个配套修正：带 `padding` 的容器在固有尺寸阶段要给子节点减去内边距
  （`intrinsic_size` 的 `content_width` / `content_height`），否则 `Auto` 宽的子节点会按整页宽测量、溢出右边界。
  `apps/cloud-ui-demo` 已改用这条路径，不再手写 `Element`。
- **文本宿主与 topmost**：脚本主窗口和它名下的 `text_edit` 宿主窗都是 topmost（独立应用不置顶时宿主也不置顶）；点击主窗口后它可能浮到旧宿主上方，
  表现为编辑框背景还在、文字被盖住。`sync_text_edits` 每次都要把可见宿主重新
  `SetWindowPos(HWND_TOPMOST, SWP_NOMOVE | SWP_NOSIZE)`；位置 / 显隐刚变化时直接重画一帧
  （`refresh` → `paint` + `layered::present`），避免大跨度滚动后新宿主先露出空背景、下一轮消息才画出文字。
  列表行内宿主按当前 `ListBox.rows` 全窗口创建（不只完整可见行），用 `TextEditPlacement.visible` 控制显隐；
  主窗口贴图前先同步宿主，避免滚动动画帧里标签已到新位置、编辑框文字还停在上一帧。
  宿主注册表 `HOSTS` 只存 `Weak`（宿主由 `ScriptWindow` / `AppWindow` 的 `edits` 持有）：强引用会让
  注册表把宿主续命到 TLS 析构，析构里再访问 `HOSTS` 就会报 AccessError。
- **平台约束**：除 `RenderSettings` 外，模块都只在 Windows 编译（`lib.rs` 按 `cfg(windows)` 导出）；窗口创建、窗口过程、
  `ScriptWindows::apply` 必须在同一个 UI 线程上，类型是 `Rc` / `RefCell` / `thread_local!`，不是 `Send`。
  字体枚举走 DirectWrite，i686 也能编；`SetProcessDpiAwarenessContext` 仍由 Server 在创建任何窗口之前调用。

## crates/cloudime-update

检查更新（设计见 `docs/design/update.md`）：`index/` 是索引的类型、下载（`fetch.rs`，复用 workspace 的 reqwest + 单线程 tokio，20 秒超时、2 MB 上限）与验签
（`signature.rs`，`PUBLIC_KEYS` 列表，`verify_strict`）；`checker/` 是调度（`Checker::poll` 由壳的每秒定时器调，到点起一次性线程）、落盘状态 `UpdateState`（`update.json`，先写临时文件再改名）
与查到的结果 `Available`。`Version` 自己实现语义化版本比较，不引 semver。`[update]` 配置与 `UpdateChannel` 在 `cloudime-platform`。
`examples/check.rs` 手动走一遍；`tools/release-sign` 是发版侧的 keygen / sign / verify。

## crates/cloudime-script-store

在线脚本仓库（设计见 `docs/design/script.md`“在线获取脚本”）：`fetch_catalog()` 用 reqwest `blocking` +
`native-tls` + 系统代理拉 `index.json`（默认 `raw.githubusercontent.com/WhiteCloud-OuO/CloudIME_ScriptWarehouse/main/index.json`，
`CLOUDIME_SCRIPT_INDEX` 可覆盖），15 秒超时、1 MB 上限；解析时查 `version == 2`、id 唯一且能当文件夹名
（无路径分隔符 / 不是 Windows 保留名）、名字非空、文件列表非空、路径相对且无 `..`、正好一个
`target = script` 的入口 `.lua`。
`Catalog::install(script, Scripts根)` 先把所有文件下载进内存（单文件 4 MB、单脚本合计 16 MB），
再查冲突：内容相同记 `skipped`、内容不同整份报错不写；然后逐个写 `*.part` 再 rename。
`target` → `Scripts\<id>\` 根部 / `shared\` / `layouts\` / `dlls\`，只取源路径的文件名。
设置页在后台任务里调它（`context.spawn_background`），界面状态是 `scripts::RemoteState`
（`Idle` / `Loading` / `Loaded(Catalog)` / `Failed`）；装完只提示重启（文件默认启用，由 `[script] disabled` 管）。

## crates/cloudime-script

用户脚本的运行时：`mlua` + LuaJIT（版本在根 `[workspace.dependencies]` 里定，特性 `luajit` + `vendored`）——
LuaJIT 源码随 crate 编译进二进制，装机包不依赖机器上装的 Lua，与 `rusqlite` 的 `bundled` 一个路子；
`mlua` 只在这个 crate 声明一次，别处用 `cloudime_script::mlua` 这个再导出。LuaJIT 在 x64 与 i686 都编得出来
（TSF DLL 有 32 位那份），2026-10-07 起。

`runtime.rs` 是全部：`Runtime::load(dir)` 只扫 `dir` 下的一级脚本文件夹（按文件夹名排序），每个文件夹根部
必须正好一个 `.lua`，执行它；`Runtime::none()`
是不读盘的空运行时（`RouterConfig::scripts_dir` 为 `None` 时用它）；脚本用全局表 `cloudime` 的
`on(事件名, 处理函数)` 登记、`log(文本)` 写日志，另读 `cloudime.context`（光标前文，派发前由 `set_context` 刷新）。
规则（没脚本走老路 / 有脚本在固定四处跑、风险自担）见 `docs/design/script.md`，这里只记实现。
**清单**：每个脚本必须最先声明 `cloudime.script{…}`（字段见上面那份文档），`runtime.rs::parse_manifest`
校验；缺 / 不合法 → 那个脚本不加载，注册过一半的处理函数也撤掉（`retract_handlers`）。
`TriggerCondition::CloudInput`（`trigger_condition = "cloud_input"`）是自动触发（进后台脚本池）：清单照
`combination_key` 那样要求 `combination_modifiers` + `keys`（快捷键完全由脚本定义，文档 / 示例建议 Alt+Enter），
`accepts("candidates")` 不筛拼音，`accepts("key")` 要求载荷 `cloud_commit = true` 且修饰键 + 键对上清单；
`Runtime::cloud_hotkeys()` 汇总带修饰键的云输入键给 DLL（`InputSettings.cloud_hotkeys`），`key_payload` 多带
`cloud_commit` 布尔字段。`apps` 进 `dispatch`
过滤（`None` = 不过滤，`startup` / HTTP 回调就是）、`priority` 决定派发顺序（大的在后，合并时盖住前面的）、
`budget` / `timeout` 由 `Runtime::arm` 在**每次调用前**按该脚本的清单上紧；运行期出错 / 超预算 / 超时先调清单里的 `on_error`，
随后登记 `ScriptFailure` 并由 `Runtime::remove_script` 销毁该实例（撤回它的处理函数 / 定时器 / 挂起请求 / V 模式候选，其他脚本继续）；
`cloudime` 表锁成**只读代理**（`__index` 指向本体、`__newindex` 报错），本体留在 `Runtime::host` 里
给运行时自己写 `context`；`rawset` 能绕过这道锁，但只改到脚本自己看到的那份（运行时的函数本体不受影响）。
`cloudime.on` 只在加载期允许（`loading` 标记）；`http_get` / `http_post` / `http_request` 的响应时间限制不能超过清单里的 `timeout`。
`cloudime.every(毫秒, 回调)` 也在加载期登记到 `Runtime::timers`，主脚本线程 / 后台 worker 循环先问 `timers_due()`，
再调 `run_due_timers()`；worker 循环还会问 `time_due()` 派 `time`；回调按登记它的清单 `arm` 限额，返回值走
“没有按键的那一拍”那套合并。
`Runtime::load(dir, disabled)` 读**安装目录**的 `Scripts\`（Server 里 `RouterConfig::from(&config).with_bundled_scripts()`
指过去）：只扫**一级脚本文件夹**，按文件夹名排序，每个文件夹根部必须**正好一个** `.lua`（入口）才执行；
**跳过 `template.lua`**（随包的清单骨架）与 `[script] disabled` 里列到的**文件夹名**（大小写不敏感）；
根部其它旧版平铺 `.lua` 不加载（记一条警告）。`shared\` / `layouts\` / `dlls\` / `saved\` 子目录不参与启动加载；
子页面 JSON 的 `script` 实例脚本机制已随旧 v2 页面树删除。
清单记下文件夹 `id` 与入口文件名：i 模式与 `[script] disabled` 用 `id`，日志用入口名。
清单的 `description` 只是记下来进日志（设置页自己扫文件取它，见 `docs/design/script.md`）。
**脚本运行实例**：`ScriptInstanceId(u64)` 由进程内 `AtomicU64` 单调递增分配、不复用；每个脚本在运行时最多 1 个存活实例：
`Runtime::manifests` 按加载顺序持有存活清单（`ScriptInfo` / V 模式 / 热键 / 上下文需求都从它动态派生），
`Runtime::remove_script` 只摘掉出错的那个实例；`ScriptFailure { instance_id, id, name, event, message }` 由 `Runtime::take_failures()`
交给 Server 弹提示。`Runtime::current_instance_id()` 可查当前处理函数 / 定时器 / 回调所属实例，`dispatch_to_instance` 只派给指定实例。
主运行时的 Lua `Runtime` 跑在独立线程 `cloudime-script-main`（`apps/windows/server/src/dispatch/script_host.rs`）上：
Router 只持 `MainScriptHost`（命令发送端 + 异步结果接收端 + 脚本静态元数据 + `pending_requests` / `queued` /
`pending_outputs` 计数），不再直接持有 `Runtime` 或操作 `mlua::Table`。`MainScriptHost::spawn(scripts_dir, disabled,
install_dir, shared) -> (Self, Vec<ScriptEntry>)` 先在调用线程用 `cloudime_script::has_scripts` 做纯文件系统扫描（不建 Lua
状态），有可加载脚本才起 `cloudime-script-main` 线程；线程里再执行 `probe_scripts` 清单探针（只到 `cloudime.script{…}`），
把自动触发清单 `Vec<ScriptEntry>` 随 ready 回信交回 Router，随后用 `has_scripts_excluding` 检查是否还剩手动触发脚本：
只有自动触发脚本时 `active` 为 `None`、探完即退出线程（不保留主运行时线程或空 Lua 状态）；有手动触发脚本时才在同一线程用
`Runtime::load_excluding` 加载它们。Router / 输入线程只收静态元数据与纯 Rust 动作，不执行任何 Lua。事件在脚本线程里拼载荷、
派发并解析成可跨线程的 `ScriptActions` / `WindowRequest` / `MainScriptReply` / `MainScriptOutput`：
`key`、`candidates`、i 模式 `manual`、`startup` 走同步请求-回信（`Router::script_sync_timeout`，缺省 2 秒；超时丢弃这一拍，
迟到回信直接丢弃）；`focus`、`caret`、`window`、`time`、`cloudime.every`、HTTP / MCP 回调走异步队列，结果由
`Router::tick` 的 `poll_main_script_outputs` 落地。`MainScriptReply` / `MainScriptOutput` 还带 `failures` 与（有异常时重算的）
`metadata`，Router 用 `settle_main_failures` 替换元数据、过滤出错脚本的新建窗请求并调 `fail_script`。`has_work()`（排队命令 / 挂起请求 / 未取结果）让 `next_tick` 在忙时保持 20ms。
主脚本线程和后台 worker 共用 `ScriptRuntimeShared` 快照与服务（配置 / 主题 / 前台应用 / 文本 / 候选 / 量尺 / MCP / 剪贴板 /
键盘 / 同步对话框 / 窗口 sink）；`set_script_window_sink` 原地替换同一份 `Arc<Mutex<…>>` 里的 sink。
**自动触发脚本进池**：`cloudime-script` 新增 `probe_scripts(dir, disabled) -> Vec<ScriptEntry>`：在一次性 Lua 状态里
只执行到 `cloudime.script{…}`（解析清单后立刻报错中止），不跑清单之后的脚本体；`ScriptInfo` 新增 `priority` 与
`is_auto_trigger()`（`time_range` / `candidate_context` / `cloud_input` / `focus_app` / `modifiers == 0` 的单键组合）。Router 启动 /
测试替换脚本时由 `MainScriptHost::spawn` 在脚本线程里探针把自动触发脚本挑出来（返回 `auto_entries`）：主运行时用
`Runtime::load_excluding` 跳过它们，自动触发脚本交给
`dispatch/script_auto.rs::AutoScriptManager`，各自在后台脚本池起一个 `WorkerTrigger::Resident` 常驻 worker（独立 Lua 状态，
`Runtime::load_file_instance`）；`ScriptPool` 新增 `ScriptSource::Auto` 与 `start_auto`，窗口归属 / `window` / `caret` /
`send_command` 都把 Auto 当后台实例。常驻 worker 加载后先跑 `startup`，经 `WorkerStart.ready` 专用通道回
`WorkerReady { instance, metadata, startup_actions, startup_windows }`（Router::new 同步等握手，把 V 模式 / 热键 /
`needs_context` 和 startup 窗口 / 光标请求并回主状态；超时用探针清单兜底）；`WorkerTrigger::Resident` 不按窗口 / 定时器 /
挂起请求退出，只在 `Shutdown` / 通道断开时结束。worker 循环自己轮询 `time_due()`（`time` 事件）、`timers_due()`、
`has_pending_requests()`；新增 `ScriptWorkerCommand::Candidates`（同步回信）与 `Focus`（异步输出），
`ScriptWorkerCommand::KeyEvent` / `Candidates` 的回信统一为 `WorkerReply`，超时或接收端断开时 worker 丢弃这一拍并回滚
`open_windows` / `had_windows`。`AutoScriptManager` 按 `(priority, 加载顺序)` 合并各实例回信（`key` 只发给匹配的
`modifiers == 0` + `wanted_keys` 实例，`candidates` 发给候选触发实例），`caret_instances` 并进
`background_caret_waiters`；`Finished` 只标记该实例失活并继续跳过后续派发，`Router::poll_background_scripts` 统一走
`forward_script_windows`。运行期异常由 worker 回 `WorkerReply.failures` 或 `ScriptWorkerOutput::Failed`；`AutoScriptManager::remove_failed`
摘掉实例并 `rebuild_metadata`，`ScriptPool::remove_instance` 回收窗口归属（窗口统一发 `Close`），Router 经 `script_failed` 异步弹提示。
`ScriptWorkerPool` 增加 `resident` 计数：`desired = worker_threads + resident`，
`set_resident_count` / `reconfigure` 都按这个预算增 / 缩线程，自动触发常驻实例不挤占 `worker_threads` 的槽位。
后台 / 手动实例跑在可伸缩 worker 线程池（`[script] worker_threads`，1–16、缺省 4，
配置热加载会调 `ScriptWorkerPool::reconfigure` 增 / 缩线程）上、
各自有独立 Lua 状态，`Runtime::load_file_instance(path, id)` 供 worker 使用工人线程预分配的实例编号加载。`Runtime::has_timers` /
`next_timer_deadline` 给 worker 自己计算等待时长。
`ScriptWorker`（`apps/windows/server/src/dispatch/script_worker.rs`）负责后台实例循环：每次加载独立 Lua 状态后先
`dispatch_to_instance(instance, "startup", …)`（主运行时的 startup 规则一致：窗口请求照常回传，返回表忽略），
再跑初始 `manual` / `key`（常驻自动触发实例无初始事件，改为把 startup 结果发给 `WorkerReady` 握手）；
随后消费窗口事件 / caret / 按键 / 候选 / 焦点命令（收到每个命令前都刷新 `context` / 候选窗尺寸快照）、
每轮刷新快照并轮询 `time_due` / `timers_due` / `has_pending_requests` / `poll_requests`，把动作和窗口请求
经 `ScriptWorkerOutput::{Actions, Failed, Finished}` 回工人线程（`Failed` 携带 `ScriptFailure`；Rust panic 也会转成一条 `panic` 异常）；
动作里的 `ScriptActions` 装箱以压小结果枚举。
`ScriptWorkerPool` 是懒启动、可伸缩的线程池（`worker_threads` 来自 `[script] worker_threads`，`ScriptConfig::worker_count`
夹到 1–16，缺省 4；线程名 `cloudime-script-pool-*`，共享 job 通道）：一条线程结束
一个持久实例后继续领下一个，超出并发上限的 `WorkerStart` 在通道里排队；线程预算是
`worker_threads + resident`（`resident` = 自动触发脚本常驻实例数，各占一个额外池线程）；
`ScriptWorkerPool::reconfigure` 由配置热加载调用、`set_resident_count` 由自动实例管理调用，增加线程立即生效，
缩容靠 `PoolShared { desired, live, resize_lock, next_index }` 让空闲线程在 `recv_timeout(50ms)` 后
自行退出（正忙的实例做完当前 job 再退出）；`Router` 析构时先由 `AutoScriptManager` / `ScriptPool::drop` 发 `Shutdown`，
再让 `ScriptWorkerPool::drop` 丢掉 job 发送端并 join 线程。排队期间已收到
`Shutdown` 的实例在 `run_worker` 开头直接退出，不执行初始事件。
worker 的通用能力通过 `ScriptRuntimeShared`（`Arc<Mutex<…>>` 快照 + `Document` 文本快照 + 窗口 sink）注入；
`Document` 改为 `Arc<Mutex<…>>`，同步对话框 / 文本输入框共用 `Arc<Mutex<Box<dyn ScriptWindowSink>>>`。
当前一屏候选也进 `script_candidates_snapshot`（`ScriptCandidatesSnapshot { pinyin, candidates, weights }`）：
`Router::script_candidates_dirty` 在重算候选（含 i 模式 / u 模式符号）、校正重排、脚本 `order` / `display` 落地、
清组句时置脏；`sync_script_snapshot` 只在脏时复制 `layout.local()` 与权重，并清脏，避免每次 tick / 事件都克隆一屏候选
（没有主脚本线程也没有后台 worker 时连视图 / 量尺 / 候选快照都不碰）。主脚本线程和 worker 的
`callback_candidates_payload` 在 HTTP / MCP 回调里用同一份 `candidates_payload` 拼 Lua 表（没候选时只带 `app`）；
有 `candidates` 处理函数、主运行时挂起请求或后台 worker 跑时 `recompose` 的 `wants_weights` 也为真，保证回调里的
`weight` 字段不丢。
量尺 `cloudime.ui.measure` 由 `ui/measure.rs::MeasureService` 提供：唯一的 `SharedMeasurer`（内含不能跨线程搬的
`Renderer`）住在线程名为 `cloudime-script-measure` 的服务线程里，主运行时和所有后台 worker 通过请求 / 回信量字，
字体设置从 `script_render_settings` 快照传入，避免每个 worker 实例各自加载一套系统字体。
`mcp::McpService` 是所有运行时共享的 MCP 代理：只起一份 `cloudime-mcp-proxy` 线程和一份 sidecar `Link`/子进程，
每个 `Runtime` 排一条轻量 `cloudime-mcp-bridge` 线程把请求和结果通道接进来；代理线程按请求携带的结果发送端
把 `(id, ResponseBody)` 送回各自运行时，避免后台 worker 每实例重复连 sidecar / 重复拉起子进程。
有后台 worker 或主脚本线程有未完成的活时 `Router::next_tick` 保持 20ms，`tick` 里 `sync_script_snapshot` 刷新量尺设置、候选窗尺寸快照（候选快照只在脏时重建），`poll_main_script_outputs` 收主脚本线程的异步结果。
`dispatch` 把处理函数**返回的表**按登记顺序递回调用方
（返回 `nil` / 别的类型的跳过）—— 返回值是什么意思本 crate 不管，由派发方（Server）定；`has_handlers(事件名)`
让派发方在没人关心时连载荷都不拼。`wanted_keys()` 汇总清单里 `keys` 声明的那几个虚拟键码、
`wants_surrounding_text()` 从“有没有 `key` 脚本”推出真 —— Server 把它们折进 `InputSettings.script_keys` /
`script_wants_text`（见 apps/windows server 一节的触发条件）。

**脚本窗口**（`window.rs`，`cloudime.window.*`）：脚本能建独立窗口 / 辅助窗口（规则见 `docs/design/script.md`
“脚本窗口”）。窗口内容统一走 CloudUI AppLayout：`create{ layout, data }` 只产出 `Request::Create` +
`Request::LoadLayout(LayoutSpec { path, data })`；`create` 显式给的 `width` / `height` 覆盖布局 `window.size`
（不写才取布局尺寸，用来恢复上次窗口大小）。后续 `load_layout` / `set_data` / `set_scroll` /
`set_text` / `set_list_items` / `set_selected_index` / `show` / `hide` / `close` / `focus` 等排进
`Runtime::window_requests`，Server 每次派发后 `take_window_requests` 取走；窗口句柄是普通表 + 闭包，
`id` 由可替换的窗口编号分配器（`window_ids`；主运行时从 1 递增，后台 worker 共用 `0x4000_0000` 起的高号段计数器）
分配；`window` 事件载荷在 `event_payload` 里拼。`WindowSpec` / `AuxiliarySpec` 与
`ScriptWindowEvent` 都带 `script_instance`（建窗脚本实例），`window` 事件载荷带 `script_instance` 字段。辅助窗口 `create_auxiliary` 支持 `modal` / `center`：`modal = true` 在显示时用
`EnableWindow(host, FALSE)` 禁用宿主窗口、隐藏 / 关闭后恢复（同一宿主有可见模态辅助窗口时保持禁用）；`center = true`
每次显示都按宿主**内容区**（窗口外框扣掉阴影留白）居中计算物理坐标并经 `WindowRequest::Show` 定位，覆盖自动贴边与 `gap`。
脚本窗口宿主在 `AppEvent::Moved` / `Resized`（非最大化）时派 `WindowAction::Moved` / `Resized`，载荷多
`window_x` / `window_y`（内容区左上角屏幕坐标，点）与 `width` / `height`（内容区尺寸，点），供脚本
持久化窗口几何（云朵记事本的 `saved/window.json` 就靠这两个事件记位置和尺寸）。
`layout_file::app_size` 只读 AppLayout
顶层 `window.size`，非 AppLayout 布局（旧 v1 / v2）明确报错。2026-12-14 兼容残留清理后，旧 v1 元素表 /
`set_content` / `Document` 解析 / `cloudime.image.load`、旧 `text_list` / 区域编辑 / 按钮底色 / `create_dialog` /
`set_modal` 请求、`LayoutMeasureHook` 与 `ImageCache` 已全部删除；`cloud-ui-render` 里对应的旧 `Element::TextEdit` /
`TextBox` 标记也已删除，Lua 侧文本 / 列表状态只通过 AppLayout 控件 API 读写。

**HTTP**（`http/` 子模块）：`cloudime.http_get(url, timeout_ms, callback)`、
`cloudime.http_post(url, body, { timeout_ms, headers }, callback)` 与
`cloudime.http_request(url, { method, timeout_ms, headers, body, redirect, auth }, callback)` 共用同一条管线
（`Pending { url, deadline, callback, manifest }` + 一个 `mpsc` 回信通道）。请求在**一次性线程**里跑
（与 `cloudime-update` 同一套 reqwest + 单线程 tokio），派发线程只做“收结果 → 调回调”——不阻塞输入；
方法 / 表头 / `redirect` / `auth` 在 Lua 那层先验一遍（不合法当场报 Lua 错），免得后台线程 panic。
**`timeout_ms` 都是必给参数**（给 0 / 不给直接报错、请求不发，且不能超过清单里的 `timeout`），
`Runtime::poll_requests(候选表)` 交付结果时还会再比一次时限：**超过时限才回来的收信直接丢掉**（记一条日志）。
结果表成功是 `{url, status, headers, body}`、失败是 `{url, error}`；`headers` 名字统一小写、同名多值按出现顺序用 `, ` 连接，
`body` 是原始响应字节（Lua 字符串，不保证 UTF-8）；旧 `http_get` / `http_post` 的调用签名保持不变。
`poll_requests` 返回回调**返回的表**（同事件那套语义），另给 `has_pending_requests()` 让调用方在没挂着请求时跳过整段。

`http/` 按职责拆文件：`mod.rs` 建 reqwest 客户端、选 `follow`（默认限 10 次，跨源时 reqwest 丢掉 Authorization 等敏感头）
或 `manual`（`Policy::none()`），并提供 `send_once` / 参数校验；`request.rs` / `outcome.rs` / `redirect.rs` /
`response.rs` 只放数据结构与响应读取。`response.rs` 读响应体时必须把 `bytes()` 读完，连接才会回到连接池；
同名响应头用 `HeaderMap::keys()` + `get_all()` 分组，避免漏值。
认证在 `http/auth/`：`basic` / `bearer` 直接生成 `Authorization` 头；`digest` 用 `digest_auth` 解析 401 的
`WWW-Authenticate`（支持一个头里挤多个挑战与参数里的引号逗号）并重发一次，第二次仍 401 就原样返回；`ntlm` 用
`negotiate-auth`（sans-io NTLMv2，无 FFI）生成 Type1 / Type3，客户端随机挑战由 `getrandom` 提供，NTLM 客户端固定
`http1_only()`，同一请求内 Type1 响应体读完后再发 Type3 以复用同一 TCP 连接并重放请求体；Digest / NTLM 都只对
同源 challenge 回发凭据，跨源重定向后不重试。认证凭据不实现 `Debug`、不写日志、不拼进错误文本。NTLM 目前只发
unbound 的 channel binding 对（`negotiate-auth` 默认），没有把 reqwest 的 TLS 证书接进认证层，启用强制 Extended
Protection 的服务器可能拒绝。依赖版本在根 `[workspace.dependencies]`：`base64` / `digest_auth` / `negotiate-auth` / `getrandom`。

WebDAV 协议本身不在运行时内建：脚本按需在自己的 `shared\webdav.lua` 用 `cloudime.http_request` 实现（`redirect = "manual"`、
XML / URL 编码、`If-None-Match: *` / `If-Match` 条件写入与 `412` 冲突检查）；不做全局公共模块，仓库 `index.json`
只给需要的脚本登记 `shared` 文件。当前试点是脚本仓库 `src\云朵记事本\shared\` 的三个私有文件：
`xml.lua`（无 DTD / 外部实体的轻量 XML，兼容默认命名空间与任意前缀、XML 实体和数字字符引用）、
`webdav.lua`（异步客户端：`options` / `propfind` / `list` / `stat` / `mkdir` / `mkdir_p` / `get` / `put` / `delete` /
`move` / `copy`；路径逐段百分号编码、`href` 百分号解码并去掉 `base_url` 路径；响应 2xx 检查与
`network` / `timeout` / `auth` / `not_found` / `conflict` / `server` / `xml_parse` / `invalid` 错误分类；
`GET` / `PUT` 等回调把最终用户回调的返回值原样透传，动作表可以回到运行时）、`webdav_state.lua`（状态与手动同步）。
状态文件是脚本 `saved\webdav-state.json`：`{ version, files = { [远端相对路径] = { etag, last_modified,
content_length, local_hash, synced_at } } }`；`local_hash` 用两路 32 位滚动指纹 + 长度做变更检测（非加密哈希）。
新建上传带 `If-None-Match: *`，更新带上次 ETag 的 `If-Match`；`412` 补一次 `PROPFIND` 取远端当前 ETag 后返回
`error.kind = "conflict"`、`status = 412`、`expected_etag`、`remote_etag`，不重试、不写文件、不改状态；拉取 / 同步时
若本地自上次同步后改过且远端也变化，返回 `conflict`（`reason = local_changed / both_changed / no_base`）且不覆盖本地。
`pull` / `push` / `sync` 都按原始字节 `rb` / `wb` 读写，状态只在成功后落盘；云朵记事本在 `saved\webdav.json` 配置
WebDAV 地址与认证（窗口“配置”按钮打开固定尺寸、无关闭按钮的 `layouts\webdav-config.json` 表单：认证方式用 combo_box，
各设置项提示用 hint_box，支持可选 `port` 覆盖 URL 端口、`webdav.new` 接受 1–65535 的 `port` 并重写 base_url 端口；
保存时保留原有 `headers` 与 NTLM 的 `domain` / `workstation`；凭据只写本机文件），窗口按钮手动触发，操作结果 / 冲突 / 错误
改用 `cloudime.window.message_dialog` 提示（不再在按钮旁用 `text_block` 显示），不默认后台自动同步。
测试用本地 mock WebDAV 服务覆盖命名空间 / 实体、目录创建、
二进制往返、条件写入 412、COPY / MOVE / DELETE、XML 损坏、403 / 507 和状态冲突不前进；测试夹具不随脚本分发。

**脚本拿到的是 mlua 的“安全子集”标准库**（`io` / `os` / `package` 都在，`debug` 没有）加上几处刻意改动
（`os.exit` / `os.execute` / `io.popen` / `io.stdin` / `coroutine`，见 `docs/design/script.md`）—— 定调是
“脚本就是用户自己写的本机程序，风险自担”，但**先把能卡住工人线程的入口堵掉**。
加载期与派发期的 Lua 错误都只记日志、跳过那一个
脚本 / 处理函数，绝不让脚本错误影响输入法；派发时先把处理函数 clone 出来再放开 `handlers` 借用，处理函数里
再 `cloudime.on` 不会重入 panic。

**引擎挂在 Server，不挂 DLL**（2026-10-07 定）：DLL 被加载进每个应用、脚本的 JIT 在开了 ACG 的宿主里会失败、
脚本一崩还会连累宿主应用；而 Server 正对着协议两头（DLL 送来的按键 / 前景 / 光标矩形，DLL 要照做的上屏 /
帧 / 状态条），“脚本操作输入法”在 Server 侧就够。DLL 侧真要 TSF 直通再单独评估。见 `apps/windows` 那节的
“用户脚本”。

## apps/cli

测试工具，`cargo run -p cloudime-cli -- kaifa`。

- `--typing` 逐键计时（性能测试用 release 构建跑，目标每键 10 ms 以内）。
- `--replay <input-log.jsonl>` 回放评测：把日志里每次上屏的键重新喂给引擎，按来源算首选 / 前五命中率、平均名次、不在候选的条数，打印没命中的例子（`--misses N`）；
  只在内存里学习不写文件，加 `--user-dict` 可带上现有学习数据。
- `--tune 名=值`（逗号分隔）覆盖个人 n-gram 插值与敲错代价的常数扫网格（名字见 `apps/cli/src/tuning.rs`，Core 侧是 `Engine::set_interpolation` / `set_typo_costs`，壳只用缺省值）；
  音节级敲错边（多敲 / 少敲）回来之后 `TypoCosts::extra` / `missing` / `typo-cap` 又参与整句打分；`transpose` / `substitute`（只走整段一处编辑，
  用固定折扣 0.75 / 0.70）与 `correction` / `correction-transpose` 仍是惰性旋钮（后两个键已从 CLI 移除）。
- `--eval-text <文本>...` 整句评测：把用户自己写的中文文本按标点切句、按词库读音转成全拼，冷启动喂给引擎看整句能不能还原原句
  （首选命中率 / 字准确率 / 查询耗时；不依赖日志里当时选了什么，给整句排序与语言模型的改动当尺子），`--eval-save` 冻结成 `句子\t拼音\t上文` 三列文件，
  之后直接 `--eval-text` 它保证比的是同一份句子（本机的在 `data/eval/sentences.tsv`）。排序、整句、纠错的改动先跑它们再合。

## crates/cloudime-backup

配置备份 zip 的共享实现（2026-12-27 从设置页 `config_backup.rs` 抽出，设置页与 MCP Server 共用）。
`Paths { root, user_dir, local_dictionary_dir }`（`Paths::current` 用环境变量约定，MCP 按命令行目录构造）+
`export_to` / `import_from`（`export` / `import` 走当前用户目录）。包内固定布局 `manifest.json`
（`app = CloudIME`、`version = 1`、`exported_at`、`files`）+ `user-words/UserWordBank.db`、`phrases/user-phrases.db`
（只含 `user` 表）、`scripts/…`、`word-banks/…`、`settings/{config.toml,intelligent-symbol.json,ids.toml}`（存在才带）、
`themes/…`、`dictionaries/…`。导入校验清单与主题 / 词库 / 短语 / 用户自造词 / `config.toml` 后才覆盖文件，
单文件 512 MB、解压总计 2 GB 上限，路径走 `enclosed_name` 拒绝越界。依赖 `cloudime-platform` / `cloudime-learning` /
`zip` / `jiff` / `sha2`；单独编这个 crate 时同时带 `flate2.workspace = true` 打开默认压缩后端（`zip` 的 `deflate-flate2` 自己不带后端）。
在线配置同步另用 `fingerprint_local(paths)` 与 `fingerprint_archive(path)` / `fingerprint_archive_bytes(bytes)` 算内容指纹：
两者都按 `is_recognized` 的数据文件排序后做 SHA-256（`路径 + \0 + 长度 + 内容`），**跳过 `manifest.json` 的导出时间**，所以重复导出同一份配置指纹不变。

## crates/cloudime-webdav

设置页“管理在线配置”用的同步 WebDAV 客户端（2026-12-27）：`Client` 只做 `list`（PROPFIND depth 1）/ `stat`（depth 0）/
`get` / `put` / `mkdir_p`，重定向固定 manual、请求与响应原始字节透传；认证支持 none / Basic / Bearer / Digest / NTLM，
Digest 与 NTLM 的挑战拆分 / 重发沿用脚本 HTTP 层同一套做法（`digest_auth` / `negotiate-auth`，`Worker` 每次请求一个单线程 tokio 运行时）。
`base_url` 走 `reqwest::Url` 解析并可按 `port` 覆盖端口，远端目录 / 文件名用 `/` 相对路径、逐段拒绝 `.` / `..` / 反斜杠 / 控制字符；
PROPFIND 的 `multistatus` 由 `xml.rs` 极简解析器读（元素名、子元素、文本、实体解码），`href` 解码后相对 `base_url` 路径；
401/403/407 归 Auth、404/410 归 NotFound、405/409/412/423 归 Conflict，给设置页区分列表 404 自动建目录和条件写入冲突。

## apps/mcp

stdio MCP Server（`cloudime-mcp-server`），给外部 AI 客户端查询词库并管理输入法数据；不依赖 TSF DLL，
也不碰当前输入会话。用 `rmcp` 的 server + stdio transport；stdout 只能有 JSON-RPC，日志走 stderr。

数据与目录：`Workspace`（`workspace/mod.rs`）统一解析安装根 / 用户目录 / 本地词典目录 / 第三方词库目录与管道名；
`--root` / `--user-dir` / `--local-dictionary-dir` / `--pipe-name` 可覆盖，另保留 `--dict` / `--word-bank` /
`--include-rare` / `--no-extras`。默认按安装根定位 `WordBank\`，主词库用 `DictDb::from_path_without_rare`，
第三方词库用 `WordBank::load_except(Some(main))`；`UserWordBank.db` 不在查询里加载（原有测试守住）。
Engine 不注入 Learner、LM 或神经模型；查询在 blocking 线程执行，导入词库 / 移除词库 / 导入配置备份后
在 blocking 线程重载 Engine 与 `dictionary_info`。

工具（`server.rs`）：原有三个查询工具 `cloudime_segment_pinyin` / `cloudime_lookup_pinyin` / `cloudime_dictionary_info`；
管理工具 `cloudime_config_get` / `cloudime_config_set`、`cloudime_word_bank`、`cloudime_phrase`、
`cloudime_translate_dictionary`、`cloudime_shape_code`、`cloudime_double_pinyin`、`cloudime_backup_export` /
`cloudime_backup_import`，后几种用请求里的 `action` 选择动作（请求 DTO 在 `tools/`，实现与单元测试在 `admin/`）。

实现要点：
- 配置写入先按 `Config` 缺省序列化结构检查节 / 键存在与类型，再在同目录临时文件上 `Config::set_value` + `Config::load`
  校验通过后才覆盖原文件；
- 用户自造词改权重 / 删除优先发 `ClientMessage::UserWord`（与设置页同款，连不上才改文件）；新增 / 改拼音或语言
  先 flush Server 学习数据再写文件并请求重启；
- 双键方案改完 / 形码码表改完都把 `[input] input_schemes` 原样再写一次触发 Server 配置热加载；
  双键方案选择 / 保存 / 删除且当前输入方案是双键时再请求 Server 重启（方案 `WordBank` 要重新装配）；
- 翻译词典管理操作 `LocalDictionary` 分层清单与用户目录文件，词条编辑只支持 `.db`（调 `cloudime-translate`
  的 `glossary/edit.rs`）；
- `workspace/ipc.rs` 复用 `cloudime_platform::protocol` 的管道帧；测试用不存在的 `--pipe-name` 走“服务没在跑”分支；
- 配置备份走 `cloudime_backup::export_to` / `import_from`，导入前 flush 学习数据、导入后重载本进程查询引擎并默认请求重启。

`rmcp` 需要 `AuxiliaryTable: Send` 才能让 `Engine` 跨 blocking 线程；辅助码表本来都是内存数据，加这个约束。
安装包把 `cloudime-mcp-server.exe` 放在 `{app}`，不注册服务、不开机启动。

## crates/cloudime-mcp-client + apps/mcp-client

MCP Client 的共享协议与 sidecar。`crates/cloudime-mcp-client` 只放 `mcp.toml` 解析、
命名管道帧（4 字节小端长度 + UTF-8 JSON）和 IPC 消息；不依赖 rmcp，所以 `cloudime-script` 可以只拿协议。
`apps/mcp-client` 是 `cloudime-mcp-client.exe`：命名管道服务端 + `rmcp` client + `TokioChildProcess`。

`mcp.toml` 在 `%APPDATA%\CloudIME\`，字段 `name` / `command` / `args` / `env` / `timeout_ms` / `allowed_tools`；
`allowed_tools` 为空表示不允许任何工具。第一版不热加载。

链路：Lua `cloudime.mcp.*` → `cloudime-script` 的异步请求管线 → `apps/windows/server/src/mcp`
（`\\.\pipe\cloudime-mcp-client`）→ sidecar → 外部 MCP Server。
**不自动启动**：sidecar 只在脚本 `cloudime.mcp.start`（或用户手动运行）时存在；`tools` / `call`
不会拉起进程，外部 Server 的 session 也只由 `StartServer` 建立，`StopServer` 关闭。

IPC 动作：`StartServer` / `StopServer` / `ListTools` / `Call` / `ListServers` / `Shutdown`。
`Started` / `Error` 带 `client_owned`：Server 本次是否为这条 start 拉起了 sidecar；运行时据此在链尾
发 `Shutdown`。`Shutdown` 先让 sidecar 关掉所有外部 session（`RunningService::close`，连同子进程），
响应写回后再退出；Server 最多等 2 秒，超时才强杀。

链尾规则：脚本从 `start` 到“没有挂起的 MCP 请求”为一轮任务链；`Runtime::finish_mcp_scopes` 在
事件处理函数、每个异步回调、`tick` 后调用。链结束时 `stop` 该脚本启动的 Server；若 sidecar 是 Lua
拉起的且没有其他脚本的 MCP scope，再 `Shutdown`。用户手动启动的 sidecar（`client_owned=false`）不会被关。

sidecar 里每个 Server 一个 session（`tokio::sync::Mutex` 串行），不同 Server 可并行；
调用受请求时限与 `timeout_ms` 中较小者约束，结果序列化上限 256 KB。外部 Server 的 stderr 逐行写进日志。

Lua 结果：`start` 回 `{ server, started, client_owned }`，`stop` 回 `{ server, stopped }`；
`tools` 回 `{ server, tools = { { name, description } } }`；
`call` 回 `{ server, tool, content, structured, is_error, error }`。JSON `null` 在 Lua 里是 `nil`（键消失）。
脚本只能调用配置里的 Server 与白名单工具；参数表转 JSON 时数组下标必须从 1 连续、不能和字符串键混用。

脚本有挂着的 HTTP / MCP 请求时，Server 的 `next_tick` 从一秒缩到 20 毫秒，结果到了就回调，不必等配置热加载那一拍。

第一版只做 `tools`，不做 resources / prompts / sampling / roots / elicitation / Streamable HTTP。
`cloudime-mcp-client.exe` 与 `cloudime-mcp-server.exe` 一起放 `{app}`，都不注册服务、不开机启动。

## apps/windows

一个产品两个 package：`server`（Server 进程：IPC 分派 + Engine + 命名管道 + 自绘候选窗与悬浮状态条）与 `tsf`（TSF 文本服务 DLL，lib 名固定 `cloudime_tsf`），
外加 `settings`（设置程序：Cloud UI 自绘窗口）与 `installer`（Inno Setup）。

**设置程序已迁到 CloudUI（2026-12-09 起，0.2.0 起 8 页全部完成）**：入口是 `cloud_ui::run_native` + `app.json` / `pages/*.json`，
顶部横向 `button_slide_rail` 导航（文字 + emoji），页面行为在 `src/*.rs` 里按 JSON 控件状态读写配置；不再依赖
`windows-reactor` / WinUI 3，也不再部署 Windows App Runtime。下面关于旧面板 / WinUI 的段落仅作历史记录保留。

- 窗口图标：`build.rs` 把 `tsf/resources/cloudime.ico` 嵌成资源 ID 1，`WindowOptions::icon = Resource(1)`；
  不再部署 Windows App Runtime，也不再往 manifest 补 comctl32 v6（启动失败提示 `MessageBoxW` 用系统默认外观）。
- 窗口几何：`%LOCALAPPDATA%\CloudIME\settings-window.json`，`x` / `y` 是客户区（不含阴影白边）左上角物理像素、
  `width` / `height` 是客户区 DIP；旧 `settings-window.toml` 不再读取。启动用 `WindowOptions::size` / `position`，
  关闭时在 `Drop` 里写回（最大化 / 最小化期间不覆盖正常几何）。位置恢复走 `cloud_ui::placement::restore`。
- 文件对话框：`src/file_dialog.rs` 封装 `IFileOpenDialog` / `IFileSaveDialog`，owner 是 `Context::hwnd()`；
  `Outcome::{Selected, Cancelled, Failed}` 把取消与失败分开，过滤器按扩展名生成。
- 界面字号：`src/ui_theme.rs` 在 `Theme::default()` 上只覆盖 `font_size` / `muted_size` / `title_size`
  （当前 14 / 11 / 14）、`row_height`（30）、`accent`（#3399FF）与文本按钮的
  `button_background_color`（#F5F5F7）/ `button_border`（#3399FF）/ `button_text_color`（#000000）/
  `button_text_color_hovered`（#FFFFFF，悬停填充用 `accent`），其余颜色、圆角仍用共享主题；
  调设置页字号 / 行高 / 按钮只改这个文件，单个控件仍可用页面 JSON 的 `size` 覆盖。
  脚本删除确认框用同一套按钮色（`MessageDialog` 的 `DialogStyle` 支持 `button_border`）。
- 词库页（`src/bank.rs`）：`[word_bank] rare_items` 用 `Config::set_value` 写回（保留注释）；页面分用户自造词表
  （`UserWordBank.db`，支持分页、刷新列表、逐行修改权重并保存、删除）与第三方导入词库表（来自 `WordBank::imported()`，
  可移除：挪进 `WordBank\removed\`）。导入 `.db` 直接校验导入，非 `.db`（`.qj` / `.tsv` / `.txt` / Rime `.dict.yaml` /
  搜狗 `.scel` / 百度 `.bcd`）先调随包 `cloudime-dict-convert import` 转临时 `.db`；内置 `Dict.db` / `UserWordBank.db`
  不列在第三方列表。
- 翻译页（`src/translate.rs`）：开关 / 词典 / 学习次数写 `[translate]`；词典下拉来自
  `Manifest::load_layered`（用户 `%LOCALAPPDATA%\CloudIME\LocalDictionary` 优先，其次 `<root>/LocalDictionary`；显示名 → 文件名）；
  “重置学习内容”只把 `reset_counter` 加 1，Server 看到值变了才清学习记录。`combo_box.selected` 只能写常量，
  首帧构建后用 `set_combo_selected` 同步配置值。下载窗口关闭后只 `reload_keep_selection()`：刷新名单、保留当前选择，
  只有当前词典被删了才回退到第一本并写回配置。
- 设置页控件高度统一在 `src/ui_theme.rs` 的 `CONTROL_HEIGHT = 30`：单行 `text_edit`（`Theme::input_height`）、
  `combo_box` / `drop_down_button`（`Theme::drop_down_height`）、`text_button`（`Theme::button_height`）都是 30 点；
  `text_box` 多行高度仍按页面里的 `height`。
- “下载其他词典”辅助窗口（`src/glossary_download.rs` + `pages/glossary-download.json`）：标题栏只留关闭按钮，
  设置窗口遮罩 `dim(0.35)` 并 `EnableWindow(false)`；窗口出现时用 `ctx.set_opacity` 做 220 ms 透明淡入，
  关闭时 `ctx.set_close_fade(true)` 让窗口壳做同长度的透明淡出（标题栏 × / Esc / Alt+F4 同一条路），
  不用高度动画；关闭后设置页把遮罩 0.35→0 淡出再恢复窗口。列表来自 `cloudime-glossary-store`，下载成功只写文件、边车与用户
  `dictionaries.list`，**不自动切换**；关闭时若有变化才刷新翻译页下拉。关闭窗口会置取消标记，下载线程清理 `.part`。
- 调试页（`src/debug.rs`）：统计读数据目录的 `usage.tsv` / `user-vocab.tsv`；“重置学习数据”弹确认框后经 `ClientMessage::ResetLearning` 同步让 Server 清空内存与磁盘个人学习数据并立即落盘（`Engine::reset_learning` 清 learner / 输入统计 / 生词本 / 会话链 / 格子缓存，Server 另外清掉各形码方案的用户词文件），成功后重载本页统计；7 个开关分别写
  `[debugging]` / `[status_bar]` / `[general]`（含“记录生词本”→ `[general] vocabulary`）；日志打包写临时
  PowerShell 脚本调 `Compress-Archive`，zip 放桌面并在资源管理器里选中；帮助 / 致谢用 `AssocQueryStringW`
  判断默认打开方式，没有就退回记事本。数据目录按钮右侧有“导入配置”“导出配置”（走共享 `cloudime-backup`）：
  走 `IFileOpenDialog` / `IFileSaveDialog`（`file_dialog.rs`）选无密码 `.zip`；包内有 `manifest.json`
  （`app = CloudIME`、`version = 1`），以及 `user-words/UserWordBank.db`、`phrases/user-phrases.db`
  （只含 `user` 表）、`scripts/…`、`word-banks/…`、`settings/{config.toml,intelligent-symbol.json,ids.toml}`、
  `themes/…`、`dictionaries/…`；导出用 `zip` crate deflate 压缩写临时文件再改名，导入先解到临时目录校验
  manifest、短语库、自造词库、`config.toml` 和主题 JSON（拒绝带密码条目、不安全路径及与内置词库同名的文件）
  再覆盖写入，导入前先 `flush_learning` 让 Server 落盘旧自造词，成功后重启输入法服务并重读设置页缓存；导出 / 导入成功都用带 `success` 图标的 `MessageDialog` 提示（导出显示文件数与保存位置，导入显示文件数与服务重启结果）。调试页不再有底部状态提示行，打开数据 / 日志目录、帮助手册、致谢清单等按钮只执行动作不显示提示。
  “导出配置”右侧还有“管理在线配置”（`src/online_config/` + `pages/online-config.json` / `online-webdav.json` / `online-prompt.json`）：
  独立窗口（不置顶、不阻塞设置页；点击按钮后设置窗口 `ctx.hide()` 暂时隐藏，在线配置窗口析构时用 `ShowWindowAsync(SW_SHOW)` 先显示设置窗口再投递 `Closed` 收尾），
  列出 WebDAV `remote_dir` 下直接一层的 `.zip`（按修改时间倒序，行内“选择 / 已选”+ 文件名 / 修改时间 / 大小）；
  底部四个文本按钮 `WebDAV参数 / 同步配置 / 推送配置 / 拉取配置`。“WebDAV参数”与推送文件名输入是它上面的模态子窗口
  （禁用并遮住本窗口，淡入期间显式 `set_top_most` + `SetForegroundWindow`），其它结果全部用 `MessageDialog`，窗口里不留状态文字；列表打开、保存参数、推送 / 拉取 / 同步完成后自动刷新。
  WebDAV 参数窗口高度不写死：打开时用真实字体按当前 DPI 量一遍布局，取最后一行按钮底部再留 12 点。
  WebDAV 参数存数据目录 `webdav.toml`（与脚本记事本的 `saved\webdav.json` 完全隔离），字段 `base_url` / `remote_dir` /
  `port` / `timeout_ms` / `[auth]`（scheme / username / password / token / domain / workstation）/ `[headers]`（自定义请求头，
  UI 只改表单字段，保存时保留 `[headers]` 与未知字段 / 注释）；同步状态存数据目录 `webdav-state.json`，按远端相对路径记
  ETag（无 ETag 时退回 `last_modified|length` 作为 revision）、大小、本机内容指纹与时间。推送导出当前配置 zip 后 PUT 到
  `remote_dir/文件名`（默认时间戳名，同名先确认覆盖；带 `If-Match` / `If-None-Match` 防误覆盖）；拉取先确认覆盖，GET 后
  写临时 zip，走与“导入配置”同一套 `flush_learning` → `cloudime_backup::import` → `server::restart`，成功后置 `changed`
  让设置窗口关闭本窗口后重读各页；同步比较本机 `fingerprint_local` 与选中远端文件的基线：只本地变了推送、只远端变了拉取、
  两边都变或没有基线且内容不同弹“覆盖 / 取消”（覆盖 = 用远端覆盖本地），没有基线但内容一致只补记基线；`remote_dir`
  不存在时列表 / 推送用 `mkdir_p` 自动创建。
- 短语页（`src/phrase.rs`）：读 / 写 `PhraseStore`（`Phrases\Phrase.db` 的 `user` 表），每页 50 条；
  列表上方有查找编辑框（`phrase-query`）、“查找短语”“重置查找”与“添加短语”：查找按短语内容或候选显示内容做不区分大小写的子串匹配，`visible` 缓存命中的原始下标，分页、编辑、删除都经它映射回 `phrases`；增删改都调 `save_user`，失败在页面状态栏显示；列表下方“导入短语”“导出短语”走 `.db` 交换文件（结构同 `Phrases\Phrase.db`：导出写全部用户短语到 `user` 表、`cloudime_default` 为空；导入优先读非空 `user`、否则读 `cloudime_default`，按 `(code, text)` 去重后合并进用户短语）；`启用软件自带短语` 写 `[phrase] use_default_phrases`；
  “添加短语”与每行“编辑”都打开 `src/phrase_editor.rs` 的独立辅助窗口（`Context::open_window` + `AppLayout`，
  标题栏只留标题、不显示最小化 / 最大化 / 关闭）：设置窗口 `Context::set_mask(dim)` 变暗并用 `EnableWindow` 禁用，
  窗口里的 ✕ / ✓ 是 `Images/SVG/打叉|打勾.svg` 图标按钮；确认后把 `PhraseForm` 放进 `Arc<Mutex<..>>`，
  编辑窗口析构时（✓ / ✕ / Alt+F4 都会）通过设置窗口的 `Dispatcher` 发一条 `PhraseEditorClosed`，
  设置页收到后解遮罩、恢复窗口并取回结果；**不用定时轮询**——设置窗口被禁用期间重绘会把它的箭头光标
  盖到编辑窗口上，表现为编辑框上指针闪成“箭头 / I 型”。
  出现 / 消失是 220ms 不透明度动画（`WindowOptions.opacity = 0` 起、`Context::set_opacity` 每帧推进，
  与 `hint_box` 的提示辅助窗口同一节奏）；淡出期间不响应点击，结束才真正关窗。
  窗口第一帧建好控件后把焦点交给“短语内容”，编辑已有的短语时 `AppLayout::select_all_text` 全选内容。
  编辑窗口彻底消失后，设置页遮罩再花 220ms 从 0.35 淡到 0（`advance_phrase_mask`），
  否则背景会从暗一下跳到亮，看起来像闪一下。
  测试用临时目录跑完整的保存 / 删除回环与非法输入码拒绝，并校验编辑窗口底部图标画在可视区内。
- 候选页（`src/candidate.rs`）：主字体写 `[candidate] pinyin_font` / `candidate_font` /
  `item_number_font` / `translate_font` 的 `family` + `size`（缺省更纱黑体 UI SC），补充字体只写 `symbol_font` / `japanese_font`；
- 安装包：可选任务「安装更纱黑体 UI SC 字体」（缺省不勾选；源码 `assets/fonts/sarasa-ui-sc/`，许可证装到 `{app}\assets\documents\SarasaGothic-LICENSE.txt`）；勾选后复制四种字重到 `{win}\Fonts` 并写 HKLM/HKLM32 字体注册，已存在则跳过；卸载时只清理本次安装的字体；
  程序名单写 `program_list_of_hiding_candidate`（不区分大小写去重）；本地模型模式与文件缺失提示沿用旧逻辑；
  知意模型最大允许线程数写 `[candidate] zhiyi_threads`（选项 2 / 4 / 8 / 16）。
  非全键拼音时“展示更多候选项 / 鼠标选词 / 展开宽度”由 `candidate_full_pinyin` 置灰。
- 输入页（`src/input.rs`）：全键拼音与公共项写 `[input]`；模糊音 / 符号映射 / 成对补全按位掩码读写；
  双键的方案、辅助码、键位映射写 `InputSchemes\DoubleKeysPinyin\use_input_scheme.cfg`；
  形码根 `use_input_scheme.cfg` 只记顶层方案（`wubi` / `shengbi` / `cangjie`），`ShapeState` 的选项、键位映射与
  “声笔方案”写各自顶层目录的 `config.toml`（`wubi/config.toml`、`shengbi/config.toml`）。
  每次改完把 `input_schemes` 原样再写一次触发 Server 重读；“应用方案”双键会重启服务。
  输入页的下拉分散在按方案出现的面板里，用 `input_seeded` 记录已同步过的控件名；
  形码顶层改成 `shengbi` 时清掉 `shape-sub-scheme` 的种子，让新出现的“声笔方案”下拉同步骤选。
- 主题页（`src/theme/`）：21 个槽位与 `ThemeFile` 一一对应，颜色框改动只进草稿并重渲染预览；
  选中的主题会立即写回 `%APPDATA%\CloudIME\Themes\<名字>.json`，“应用主题”写 `[theme] curr_theme` 并重启服务；
  “删除主题”只删用户目录里的自定义主题（Default / Panic 禁用），删到正在应用的主题时配置切回 `Default.json`；
  预览复用 `cloud-ui-render` 的 `Renderer`，字体取 `[candidate]` 四项配置，渲染器与字体库缓存复用；
  预览卡片是纯白底，三个窗口本身按主题背景色渲染（不要强制白色，否则 Panic 这类深色主题会丢背景）。
  预览的工具栏 / 提示图标直接 `include_str!` 自 `apps/windows/server/src/ui/status/icons/`。
- 脚本页（`src/scripts.rs`）：列 `Scripts\<id>\`（根部正好一个 .lua，扫 `name` / `description`）；每页
  `PAGE_SIZE = 10` 条，页面用 `numeric_slide_rail` + 两个 SVG 图标按钮翻页，行内按钮的局部下标要再加
  `current_page * PAGE_SIZE`。开关写 `[script] disabled`，删除先 `MessageDialog` 确认再删目录并从名单里清掉，
  编辑用记事本打开入口。全局热键写 `[script] global_hotkeys`。
- “在线脚本”辅助窗口（`src/scripts_online.rs` + `pages/scripts-online.json`）：标题栏只留关闭按钮，
  设置窗口遮罩 `dim(0.35)` 并 `EnableWindow(false)`；打开后自动 `fetch_catalog`，右上角“刷新”重新拉取，
  每行“获取”走 `Catalog::install`；若 `Scripts\<id>\` 已存在（重名脚本），先弹 `MessageDialog`
  询问是否覆盖，确认后改走 `Catalog::install_overwriting`（只替换索引文件、保留 `saved\`）。`fetch_catalog` / `Catalog::install*` 都在后台线程，结果用 `Dispatcher`
  投回窗口的 `Context::take_user_events`；窗口关闭时 `Drop` 发 `Closed`，设置页收到后解遮罩、恢复窗口，
  装过脚本才刷新本地列表。出现 / 消失与“下载其他词典”窗口同一套：`WindowOptions.opacity = 0` 起、
  `ctx.set_opacity` 做 220 ms 淡入，`ctx.set_close_fade(true)` 交给窗口壳淡出，不用高度动画。
- 单实例仍按窗口标题“云朵输入法 设置”找已开窗口。

配置是这些页面背后的唯一通路：设置程序与 Server 都只读写 `config.toml`，Server 激活期间每秒看一次 mtime，变了就 `apply_config` 热加载。
词库在随包根的 `WordBank\` 下，主词库是 `Dict.db`（8 张表：中文普通组（含 `words_mixed`）/ 稀有组 + 英文，`DictDb` 按语言与稀有度分流；稀有组由 `[word_bank] rare_items` 控制、缺省关闭），用户导入的附加词库也在同目录、都加载。

**输入方案**（`[input] input_schemes`）：Server 启动与配置热加载时按当前双键拼音方案挂 `Engine::set_shuangpin` / `set_auxiliary_codes`
（`input_schemes::current_table()` / `current_auxiliary_boxed()`），并挂 `.cfg` 里那份中英混合输入
（`input_schemes::mixture_input()` → `Engine::set_shuangpin_mixture_input`；`config.toml` 里那份只管全键拼音）。
形码方案同样在启动与热加载时挂 `Engine::set_shape`（`input_schemes::current_shape_table()`；
`InputSchemes\ShapeCode\` 的当前叶子方案码表，声笔先按 `shengbi/config.toml` 选飞单 / 飞天，读不出来就是 `None`、退回全键拼音），与双键拼音互斥。
“在候选项显示辅助码”也读 `.cfg`（`input_schemes::candidate_auxiliary()` → `RouterConfig::candidate_auxiliary`，
只有双键拼音认它）→ `RenderSettings::candidate_auxiliary` → 候选窗口 `configure` 存进 `Cell` → 组行时
（`ui/candidates/row.rs::from_candidate`）把 `Candidate::auxiliary` 套成 `[XH]` 填进 `Row::auxiliary`。
方案里 `WordBank` 指了词库（相对方案目录）就用它**顶掉随包主词库**
（`main.rs` 的 `scheme_word_bank`，第三方词库与用户自造词库照旧）；热加载不重装配词库，所以设置页“应用方案”会**重启输入法服务**让它接上。
`;` 进不进组句看当前方案的 `Remapping` 里有没有 `;`（`Table::uses_semicolon`；`dispatch/key/input.rs` 的 `semicolon_is_a_key`
把它从标点里放行，落进 `engine.push`）。辅助码筛到一个候选都不剩时 `composed::auxiliary_filter_notice` 往 `Frame.notice` 写一行提示。

启动装配（`server/src/assembly/`）里语言模型读不出来就**就地降级**——退化成一元词频整句——而不是让 Server 起不来；
只有主词库坏了才回落 `assets/sample/dict.tsv`，连样例都装不起来才 `exit(1)`。数据坏了只该掉效果：曾因为随包 `.qj` 还是改名前的魔数，
Server 装配直接退出，表现成“装完打不出候选、按键没反应、状态条也不显示”。

**用户脚本**（0.1.0 起，运行时见 `crates/cloudime-script`）：脚本放安装目录 `Scripts\<脚本名>\`，
每个文件夹一个脚本、根部正好一个入口 `.lua`，
`RouterConfig::scripts_dir` 由 `main.rs` 的 `RouterConfig::from(&config).with_bundled_scripts()` 指过去
（`RouterConfig::default()` 不带它 —— 测试不该去读开发机上真实的脚本目录）。`Router::new` 里 `Runtime::load`
加载，之后每次按键在 `handle_key` **最前面**派 `key`（脚本看到的是这一键**处理之前**的状态），
`recompose()` 把引擎排好的候选交出去派 `candidates`，全部加载完再派一次 `startup`。
事件名与载荷在 `server/src/dispatch/script.rs`：

- `startup`：空表。
- `key`：`app`（宿主 exe 名）/ `vk` / `char` / `ctrl` / `alt` / `shift` / `caps` / `english_mode` / `composing` / `mode`
  （`chinese` / `english` / `disabled`）/ `cloud_commit`（这一键是不是云输入上屏快捷键）。
- `candidates`：1 起的数组（另有 `app` 字段说明这是哪个应用），每项 `{ text, display, pinyin, weight, kind }` —— `pinyin` 是词库读音、
  `weight` 是 **Core 的排名权重**（`Query::weights`，词频 × 用户权重 × 选择次数 × 上下文 × 纠错 × 联想；
  快捷候选不在表里，没有这一项），`kind` 是 `chinese` / `english` / `shortcut` / `custom` / `sentence`。
  脚本据此自己定序（见 `order` 与 `adjust`）。

脚本还能读 `cloudime.context`：光标前文 —— 应用里已经输入、不在候选窗口里的那段文本。它本来就是 DLL 送来的
`ClientMessage::Surrounding`（DLL 在组句起始时读 TSF 的光标前文，见日志里的“送光标前文 N 字”），Router 在
`set_surrounding` 里留一份、`stop_rescoring` 里清掉，**不需要 Core 侧接口，也不需要 `WM_GETTEXT`**。

处理函数**返回一张表**就是“这一拍要改什么”：多个脚本按登记顺序合并，后面的盖前面的（表里缺的项不动），
读的时候按类型严格匹配（**不让 Lua 把数字悄悄转成字符串**，`commit = 42` 当写错了记一条日志），认得的键：

| 键 | 类型 | 意思 |
|---|---|---|
| `passthrough` | `true` | 这一键不吃、原样交给应用（游戏里抢键就靠它） |
| `commit` | 字符串 | 吃掉这一键、直接上屏这段文本（`reset_composition` 清掉当前组句） |
| `commit_with_selected` | 字符串 | 吃掉这一键、上屏 `engine.composition().selected_text() + 文本`（保留已选文本，未选拼音丢掉） |
| `notice` | 字符串 | 候选窗里显示一行提示（`Frame::notice`，随这一帧下发、下一次按键清） |
| `extra` | 字符串 / 表 / `false` | 候选窗「额外内容」区逐行写 / 清（`Frame.hints` + `Frame.hint_badges`；每行可选角标，由脚本定义） |
| `order` | `{2, 1}` | 候选排序：1 起下标按这个顺序排到前面，没列到的按原顺序接在后面 |
| `display` | `{[1] = "译①"}` | 候选显示：原下标（1 起）→ 显示的文本（上屏的仍是 `text`） |
| `adjust` | `{["云朵"] = 2.0}` | 加权 / 降权：词文本 → 系数（>1 加权、<1 降权、0 沉底）；整份替换，空表全清 |
| `theme` | 字符串 / `false` | 换主题（写进配置并重启输入法服务；`false` 回本进程启动时那份），见下 |

`order` / `display` **不绕开引擎**（2026-10-07 定）：`apply_candidate_actions` 把重排 / 改显示落到
`Composed::Candidates` 的 `CandidateLayout` 上（`CandidateLayout::new` 重建），之后的方向键、数字键、鼠标
点选都按新顺序走，选中第几个仍由 `Engine::commit` 去上屏 / 并进组句；高亮按“原下标 → 新下标”跟着原来那个
候选走。越界 / 重复的项记日志跳过，脚本写错不会把候选搞没。`key` 处理函数返回的 `order` / `display` 在
`handle_key_inner` 里 `apply_key`（含 `recompose`）之后立刻调用 `apply_candidate_actions`；`candidates`、`focus`、`caret`、
`window`、HTTP 回调、定时器和后台 worker 回调统一走 `apply_no_key_script_actions`：按 `redraw` / `size` / `theme` /
动作表 / `apply_candidate_layout_actions` 的顺序落地并 `reconcile_candidates`。

`adjust` **排序环节仍在 Core**（2026-10-07 定）：`handle_key` 里把它递给 `Engine::set_word_adjustments`
（内容没变时 Core 自己跳过），Core 在 `engine/query` 里把它乘进每条命中的**用户权重因子**那一层 ——
结构键（覆盖字母数、末音节、`exact`）、读法层级、纠错与联想折扣都不动，所以系数只改“同一档里谁更靠前”，
覆盖少的词再重也不会跑到覆盖满的词前面。脚本调参前想知道 Core 怎么排的，看 `candidates` 载荷里的 `weight`。

`notice` / `extra` / `adjust` 在**没有按键的那两拍**（`candidates` 事件、HTTP 回调）也认（`apply_common_actions`）；
`passthrough` / `commit` / `commit_with_selected` 要有按键才谈得上，那两拍给了就记一条日志忽略。
`extra` 只活在当前这一屏：`recompose` 开头、`reset_composition` 与组句结束都会清，脚本在 `candidates` 事件或
异步回调里重写；`decorate_frame` 非以词定字时把它写进 `Frame.hints` / `hint_badges`（以词定字仍用自带提示）。
`cloud_input` 的 `key` 只在 `script_actions_for` 的 `cloud_commit_event` 为真时派：正在组句、额外内容非空、
恰好只有一个云脚本清单的 `combination_modifiers` + `keys` 对上，且不与保留键 / 键位映射参考 / 其他 `combination_key`
脚本冲突；自动池里同时派给匹配的 `cloud_input` 与 `combination_key` 实例，主 / 自动元数据合并由
`all_script_infos` 查冲突，`input_settings` 把 `cloud_input_hotkeys()` 折进 `InputSettings.cloud_hotkeys`。
`extra.badge` 在 Server 自绘窗转成 `TipSegment::badge`（CloudUI 渲染器用角标字体 / 角标色并在宽度里留间距），
TSF 进程内窗的 `Layout.hints` 改成 `HintLine { text, badge }`，两种窗口都先按角标留宽再截断正文。

**`cloudime.candidate.redraw()`**：脚本请 Server 把当前这一屏重算一遍再重画。Runtime 里就是一个
`Cell<bool>` 脏标记（`take_redraw_request`），Server 在两处兑现：按键那一拍（`handle_key` 末尾）与
收异步回调那一拍（主脚本线程回传后 `poll_main_script_outputs`，**即使回调没返回动作表**也照样重画 —— 这正是它存在的理由）；
`candidates` 那一拍里调会被忽略（那一拍本来就在重算，免得自己套自己）。

**量文字**（`cloudime.ui.measure` / `measure_tip`）：`ui/measure.rs` 里的 `SharedMeasurer` 自己建一个
`Renderer`（**懒加载**，读系统字体一次几百毫秒）+ 一份与候选窗同源的 `Theme`（字族 / 字号从同一份
`RenderSettings` 算），用 `Renderer::measure_font`（`cloud-ui-render` 新加的公开接口，走同一套整形 /
回退链）量出**点**宽高。**不借候选窗那个渲染器**：`SharedPainter` 是 `Rc<RefCell<…>>` 只有 UI 线程能用，
从工人线程去借要么卡输入要么抢锁。Server 在 `Router::new` 里把这个量尺装进脚本运行时
（`Runtime::set_measure`），字体设置变了由 `apply_config` 刷新（量尺自己比对后重建）。

**截断 / 折行**（`cloudime.ui.truncate`）：就用上面那个量尺，`"ellipsis"` 从尾部去字补“…”；
`"wrap"` 贪心按行宽折（优先在空白处断、空白甩掉不带进下一行，没有空白的中文从任意处断），
最多 `max_lines` 行、剩下的在末行补“…”（与渲染器同一个省略号），返回
`{ text, lines, truncated, width }`。

**问窗口多大**（`cloudime.candidate.width()`）：UI 线程每画一帧把内容区尺寸（点）写进 `ui/viewport.rs` 的
`Viewport`（两个 `AtomicU32` 存 f32 位模式：`0` = 还没画过 / 收起时 `clear`），`UiHandle`（也就是
`CandidateSink` 的实现）把它报给 Router（`CandidateSink::viewport`）；Router 在每次派发脚本事件 /
收回调之前 `scripts.set_viewport(...)`（与 `set_context` 同一时机），Lua 那边读一个 `RefCell`。
工人线程读、UI 线程写，所以用原子量而不是 `Rc<Cell>`。

**候选窗可见 / 高亮候选显示文本**（`cloudime.candidate.is_showing()` / `highlight.get_text()` /
`highlight.set_text()`）：`Viewport` 另存一个 `showing: AtomicBool`，UI 线程在候选窗
`redraw`/`keep_top_most` 真正显示后、`hide`/`suppress` 收起时写；`CandidateSink::is_showing` 读它，
Router 在 `sync_script_snapshot` 写进 `ScriptRuntimeShared.candidate_showing`（`Arc<AtomicBool>`），
`install_shared_hooks` 把它装成 `Runtime::set_candidate_showing_hook`。`ScriptCandidatesSnapshot.highlight`
存当前高亮候选的 `display_text()`（没有候选为 `None`），每次 `sync_script_snapshot` 都刷新（候选列表仍只在
脏时克隆）；`highlight.get_text()` 走 `Runtime::set_candidate_highlight_hook` 读它。`highlight.set_text` 在
Runtime 里记 `Option<Option<String>>`（`None` 没请求 / `Some(None)` 恢复默认显示 / `Some(Some(text))` 改显示），
`take_highlight_text_request` 由 `script_host::collect_actions` 与 `script_worker::collect_responses` 收进
`ScriptActions.highlight_text`，`apply_candidate_actions` 在 `display` 之后、`order` 之前改当前高亮候选的
`Candidate.display`（只改显示，上屏仍是 `text`），并置候选快照脏；`apply_candidate_layout_actions` 覆盖按键、
无按键回调、后台 worker 与系统热键路径。`sync_script_snapshot` 现在在 `script_actions_for` 开头无条件调一次，
保证只有自动触发脚本处理按键时 `get_text()` 也拿到最新高亮。

**取消 / 打断候选窗**（`cloudime.candidate.cancel(keep_input)`）：Runtime 记 `Option<bool>` 请求
（`take_cancel_request`），由两处 collect 收进 `ScriptActions.cancel`。`Router::cancel_composition(keep_input)`
先判 `composing()`；`true` 且 `insert_supported()`（非以词定字 / 多释义选择 / `u` 模式非字母态 / `i` 模式脚本列表）
时 `engine.take_selected()` 取已选文本，然后 `reset_composition()` 清组句、模式、候选窗；否则直接 reset 回退取消。
按键路径在 `handle_key_inner` 里优先于 `apply_key` 接管并走 `KeyResult.commit`；无按键回调 / 后台 worker /
`candidates` 事件在 `apply_no_key_script_actions` / `let_scripts_reorder_candidates` 里把已选文本放进
`pending_commit`（下一次 `Poll` 带走）；系统热键在 `handle_system_hotkey` 里同走 `pending_commit` 或无会话时
`type_text`，且不再把热键重放回应用，取消后仍调 `apply_system_hotkey_actions` 让同一拍里的 `caret` 用
`last_caret` 回派（窗口脚本先 `cancel(false)` 再 `caret()` 靠它）；`run_manual_script` 也认。

**在线那一行支持多行**：`Frame.online` 还是 `Vec<TipSegment>`，渲染器在 `info_height` / `draw_info`
里用 `online_lines` 按 `\n` 拆成几行（每行各自左对齐、各自按宽度截断），窗口高度 = 底部那行 +
行数 × 翻译行高 + 行间距 —— 所以脚本把折好的多行文本写进 `online`，窗口自己变高，不用 `set_page_size`。
一行都不写换行时与以前完全一样。

**读输入框文本**（`cloudime.text.all` / `before` / `after`）：只有 TSF DLL 读得到 ——
`com/edit/surrounding.rs::document_text` 在起组句的那次编辑会话里读：光标前后各读一半（各 10 万 UTF-16 单元
上限）拼成“以光标为中心”的 `DocumentText { text, caret }`，私密框不读。两半各用 COM 的
`ITfRange::Clone`（`surrounding.rs::clone_range`）拿一份**独立** range 再挪 —— COM 接口的 Rust `.clone()`
只是 `AddRef`、仍指向同一个对象，挪前一半会把后一半也带偏（真机表现为整篇翻倍，如“测试文本”变两遍）；
同一坑在 `composition/mod.rs` 各处（`move_selection` / `shift_caret` / `delete_before_caret`）早就是用
`unsafe { range.Clone()? }` 避开的。Server 侧 `dispatch/document.rs`
把它当快照、按显示宽度切片（`weight`：中文 / 全角 2、西文 1）：`before` 从头部丢、`after` 从尾部丢、
`all` 走 `keep_around`（前一半 + 后一半）。**快照组句结束不清** —— 清了的话每段组句的第一键都是 `nil`
（DLL 那份要到组句起始的编辑会话才读得到，晚于第一键）；只在**换焦点 / 会话**（`ensure_focus` /
`OpenSession` 重连 / `CloseSession`）或**转私密**时清。读取时机由 `ServerMessage::ModeSync.want_document`
请：**有脚本就一直请**（每段组句起始读一份新的，快照跟着文档走；没脚本 `false`、零读取），DLL 下一次
`ClientMessage::Surrounding.document` 带来 —— 两个方向都是**加字段**（serde default），老 DLL / 老 Server
各自忽略，**不升协议版本**。`Document::store` **只认 `Some`**：没请 DLL 读的那段组句送的是 `None`，照单
覆盖会让快照在“读到”与“抹掉”之间来回抖、脚本时灵时不灵，`None` 一律当“这次没有”忽略。
`document_text` 光标前后两半各自 `unwrap_or_default`：光标在文档最开头时前一半为空，不算失败（两侧都空
才是没有文本）。

**已知坑：有的宿主只给“局部上下文”**（2026-10-08 真机排查）。Windows 11 记事本实测：起组句那一拍
`GetSelection` / `GetStart` / `GetEnd` 都是 `0..0`（空），上屏之后又只剩刚上屏那一段（真机文档 6 个字、
`GetText` 只回最后 2 个）——宿主把 TSF 上下文按选区 / 组句圈成了局部。这类宿主里 `cloudime.text.*`
**读不到整篇**（给 `nil`）；Firefox / Word / 多数 Electron 应用给的是整篇，正常。曾试过“绕开 TSF
从窗口层读”（`WM_GETTEXT` + UI Automation）：`WM_GETTEXT` 对记事本的 RichEdit 只回 1 个字；UIA 从
**焦点元素**取到的是那段行内拼音（marked text）、从**前台窗口元素**再 `FindFirst(IsTextPatternAvailable)`
在记事本里也没找到 Provider。**这条路暂时打住**，要通吃最省事的是注入 `Ctrl+A` + `Ctrl+C` 读剪贴板
（注入前必须先收掉组句，否则 `Ctrl+A` 会被自家 DLL 吃掉、又派发回脚本成环）。另记一条硬教训：读窗口是
**跨进程**调用，**绝不能**放在服务所有应用的那条工人线程上——工人线程一卡，所有应用等它回包就一起没响应
（真机踩过）；要单独线程 + 超时。

**剪贴板**（`cloudime.clipboard.settext` / `gettext` / `clear`）：Lua 标准库没有剪贴板，实现在 Server 侧
`dispatch/clipboard.rs`：写走 `EmptyClipboard` + `GlobalAlloc(GMEM_MOVEABLE)` + `SetClipboardData(CF_UNICODETEXT)`
（UTF-16 + 结尾 0），读走 `GetClipboardData` + `GlobalLock` + 逐 UTF-16 单元转字符串，`clear` 直接
`EmptyClipboard` 清掉所有格式；`OpenClipboard` 短等重试 5 × 10ms，`Drop` 里 `CloseClipboard`。
Server 就在用户会话里，所以不必经 DLL；接口由 `Runtime::set_clipboard(set, get, clear)` 装进去。
剪贴板是全局资源：打不开报错、里面没有文本给 `nil`。
（`apps/windows/server/Cargo.toml` 因此加了 `Win32_System_DataExchange` / `Win32_System_Memory` /
`Win32_System_Ole` 三个 windows feature。）

**另存为文件对话框**（`cloudime.window.save_file_dialog{…}:show()`）：请求类型
`SaveFileDialogRequest`（`owner: Option<WindowId>` / `title` / `default_name` / `default_dir` /
`default_extension` / `filters: Vec<FileDialogFilter>`）由 `Runtime::set_save_file_dialog_hook` 交给 Server；
`ScriptWindowSink::save_file_dialog` → `ScriptHostHandle` 的 `HostCommand::SaveFileDialog` → 脚本窗口宿主线程
`ui/script_host/file_dialog.rs` 调系统 `IFileSaveDialog`（`SetFolder` 落 `default_dir`，`SetFileName` /
`SetDefaultExtension` / `SetFileTypes`；取消 `Ok(None)`，错误返回原因）。需要 Server Cargo 的
`Win32_UI_Shell_Common`（`COMDLG_FILTERSPEC`）；同步阻塞脚本线程，受清单 `timeout` 约束，不依赖 owner 窗口。

**模拟按键**（`cloudime.keyboard.press`）：Server 的 `dispatch/keyboard.rs` 用 `SendInput` 发一组
`KEYBDINPUT`（修饰键按下 → 普通键按下 / 抬起 → 修饰键抬起）。脚本触发时 Win / Alt / Ctrl 等往往还按着，
发送前最多等 450 ms 让**所有物理修饰键**（左 / 右 Ctrl、Alt、Shift、Win）松开，避免 `Win+Alt+F11` /
`Ctrl+Alt+Y` 里的 Win / Alt 混进 `Ctrl+C`；发送完再等 400 ms，让前台应用完成复制 / 提交，脚本随后读剪贴板。
它只支持简单组合键，且注入发生在脚本 worker 线程：
**不要在一个会阻塞 DLL 等回包的 key 处理里同步调用它**——翻译窗口脚本把复制放到 `caret` 回调里，
就是让 key 处理先返回、目标应用恢复输入后再注入；系统热键脚本可用 `cloudime.every` 周期回调把复制 / 弹窗
挪出按键处理。`Runtime::set_keyboard` 装接口。

**当前时间**（`cloudime.get_time`）：`jiff::Zoned::now()`（`cloudime-script` 因此加了 `jiff`）拼一张**本地时间**的表
—— `year` / `month` / `day` / `hour` / `minute` / `second` / `weekday`（1 = 周一 … 7 = 周日）/ `unix`（Unix 秒）。
脚本本来也能用标准库的 `os.date` / `os.time`（`os` 表只换了 `exit` / `execute`），这一份是不依赖标准库的稳定形状。

**换主题**（`cloudime.apply_theme(名字)` 与动作表的 `theme`）：两条路都落到 `apply_script_theme` →
**候选窗开着时先存进 `Router.pending_theme`**（换主题要重建 painter、整屏重画），组句结束、候选窗关掉那两处
（`handle_key` 的“不在组句了”与 `reset_composition`）调 `flush_pending_theme` 补上；真换在
`switch_script_theme`：先改 `RouterConfig.script_theme`（`render_settings` 里它盖过 `curr_theme`）即时换上、
`candidates.configure` 重建 painter、状态条重画一帧；要落到配置的主题名和 `curr_theme` 不一样时再
`persist("theme", "curr_theme", …)` 写配置 + `spawn_replacement_server()` + `restart_pending = true` **重启输入法服务**
（与设置页“应用主题”同一套 —— 重启才一定换上、选择也留了下来）。方法走请求通道（`Runtime::take_theme_request` →
`Option<Option<String>>`：没提 / 回本进程启动时那份 `/ 换到某份`），Server 在按键、`candidates`、回调三处取；
动作表那条由 `apply_common_actions` 落地，一拍里两个都给时**返回值优先**。`false` 回 `Router.theme_at_startup`
（建 Router 时记下的 `curr_theme`）；名字找不到时记一条日志、按缺省主题画，**不写配置也不重启**。
`apply_config` 仍保留 `script_theme`（热加载不打断脚本设的那份）。

**候选窗尺寸**（`cloudime.candidate.set_min_width` / `set_page_size` / `set_scale`）：Runtime 里收成一个
`SizeRequest`（三项都是 `Option<Option<T>>`：没提 / 恢复默认 / 设成某值，`take_size_request` 取一次就清），
Server 用 `apply_size_request` 落到 `RouterConfig` 的 `script_min_width` / `script_page_size` / `script_scale`
上 —— 最小宽度与缩放折进 `RenderSettings`（`min_width_pixels` 与新增的 `scale`，变了才重新下发给候选窗；
窗口 `effective_dpi` 用它覆盖 `Ctrl + 滚轮` 的级数，用户一滚就清掉自己那份让滚轮接管），一页候选数进
`Router::page_size()` 所以要 `recompose` 才看得见。三项**只在本次组句内有效**：`handle_key` 末尾的
“不在组句了”那一处与 `reset_composition` 都调 `clear_script_size()` 回配置值；配置热加载时也特意保留
（与三个全角 / 半角字段同样处理）。其中 `RouterConfig.punctuation_mode` 记住 `[input] chinese_western_punctuation_marks_toggle`：
热加载时若设置页改了这项，`apply_config` 按新选项重置 `full_width_punctuation` / `english_full_width_punctuation` 两份会话内状态，
`reconcile_status()` 刷新悬浮状态条图标，并调 `check_status_tip()`（开着状态切换提示时照常弹出标点那一格）；
没改这项时仍保留状态条切过的会话内值、也不额外弹提示。

**主题**（三个窗口换配色）：`RouterConfig.curr_theme`（`[theme] curr_theme` 的文件名）折进 `RenderSettings.theme`（一个 `cloudime_platform::ThemeFile`），
`RouterConfig::render_settings()` 里由 `load_theme(name)` 读出来 —— 先 `find_theme` 定文件（用户目录优先），再按“路径 + mtime”缓存内容，命中就跳过读盘 + JSON 解析
（目录扫描每次照做，它决定优先级）；读不到 / 读不动就用缺省主题。`Painter::configure` 比 `RenderSettings` 不等就整体重建：`apply_theme_colors` 把 21 项套到 `Theme.colors`，
候选窗 / 工具栏 / 提示三份 `Shadow` 也按主题里的阴影色重新构建。画的时候候选窗走 `candidate_shadow`，状态条与状态切换提示经
`Painter::render_status(.., StatusKind::Bar / StatusKind::Tip)` 先按页面树（20 pt 按钮 + 6 pt 间距 / 内边距）
排好，再展开成 `Document` 走 `render_document`；背景 / 图标 / 阴影色仍按 `StatusKind` 取。
`apply_config` **不再**用 `settings != previous` 当门：那种 `previous` 是拿**磁盘上刚改过的**主题文件读出来的，两边会相等，
“重新应用同一个主题”就被吞掉（只有换主题名才生效）——现在每次热加载都推给 `Painter::configure`，由它跟**当前真正生效的**设置比对。

**输入法自己的组合键优先**：`Ctrl+数字`（主键盘 / 小键盘）、`Ctrl+Enter`、`Ctrl+反引号`、`Shift+反引号`、
`Ctrl+主键盘 /`（以词定字模式），以及候选窗口显示时只按 Menu 的组合键（快速定位 / 快速以词定字，
`event.modifiers.menu` 在 `handle_key_inner` 开头直接跳过脚本派发）
这些**不派发给脚本**（`handle_key` 开头用 `input::reserved_combo` 判一下，命中的那几拍脚本完全看不到），
Server 只按自己的语义处理 —— 谁先定义谁优先，脚本抢不走输入法的核心操作。别的 `Ctrl` 组合与不带修饰键的键
照旧派发（脚本能 `passthrough` / `commit`）。Menu 快捷键在 `dispatch/menu_shortcut.rs`：快速定位（数字移高亮 /
字母调 `move_cursor_after_letter`，未展开且不在 u/v/i/逐字输入/以词定字/释义选择时）、快速以词定字
（`Menu+[` / `Menu+]` 调 `commit_excerpt` 上屏高亮纯中文候选首 / 尾字，跳过 `Custom` 与非纯中文候选）；不适用模式
也返回 `Navigated` 吃掉按键。TSF 侧 `would_eat` / `eats_key` 对组句里的 `is_menu_only` 键一律吃；
`OnTestKeyDown` / `OnKeyDown` 在候选窗显示时吞掉 `VK_APPS` 并记 `menu_key_swallowed`，`OnTestKeyUp` / `OnKeyUp`
吞掉它的松开，失焦时复位；非组句不动 Menu，应用照常弹右键菜单。

**异步请求**：`cloudime.http_get(url, timeout_ms, callback)`、
`cloudime.http_post(url, body, options, callback)` 与 `cloudime.http_request(url, options, callback)`
（见 `crates/cloudime-script`）的结果在**以后某一拍**由
脚本线程自己的循环里轮询，结果由 `tick()` 里的 `poll_main_script_outputs` 收：调
`Runtime::poll_requests`（第二个参数是**那一刻**的候选，回调不必依赖请求发出时的旧下标），回调返回的表按同一套
动作语义合并后落到当前这一屏，再 `reconcile_candidates` 重画。这一拍**没有按键**，所以 `passthrough` / `commit`
从语义上无从谈起：给了就记一条日志忽略；`order` / `display` / `notice` / `adjust` / `online` 照常生效。

**触发条件**（清单必填，2026-10-17 起 `api = 2` 只有五种）：
`combination_key`（`combination_modifiers` + `keys`，修饰键可以 `none` = 单键）、
`time_range`（`{ from = "20:00", to = "06:00" }`，本地时间、左闭右开、跨夜也行，**每个时间段窗口每个脚本只触发一次**）、
`candidate_context`（`candidate_pinyin`，比较前去掉 `'` / 空白并转小写）、
`focus_app`（`apps` 必填）、`manual`（i 模式选中脚本时运行，事件只派给选中的那一个脚本）。
`show_in_i_mode`（可选，缺省 false）只对手动触发脚本生效：`manual` 恒进 i 模式；带修饰键的
`combination_key` 看它；`time_range` / `candidate_context` / `focus_app` / 单键组合是**自动触发**，
写了也忽略并 `warn!`。i 模式运行组合键脚本时按清单第一个 key + 修饰键合成 `key` 事件（`highlight` 为空），
交给原来的键处理函数。
`runtime.rs::parse_manifest` 解析（`combination_modifiers` 接受 `none` 或 `ctrl` / `alt` / `shift` / `win` 的任意非空组合，共 16 种位图：`ctrl` 1、`alt` 2、`shift` 4、`win` 8，`+` 顺序随意、大小写不敏感；其余字段与键名见 `parse_key_name`：`KEY_NAMES` 里的功能键 + 单个字母 / 数字 / 标点），
`Manifest::accepts(event, key, pinyin)` 过滤：`startup` / `window` 谁都收；`key` 要 `(虚拟键码, 修饰键位图)`
与清单**精确**对上（组句里 Server 会把所有按键派出去，运行时只转对得上的）；`candidates` 要规范化后的
拼音串相等（载荷里的 `pinyin` 由 `engine.raw_preedit().text` 来）；`time` 要落在时间段里；`focus` 只给 `focus_app`。
`Runtime::wanted_keys()` 汇总所有组合键（`InputSettings.script_keys` 位图），
`combination_key_masks()` 折出带修饰键的那几套（`InputSettings.script_key_modifiers`；`none` 不占位），
`wants_surrounding_text()` 改看清单的 `needs_context`（不再由触发条件推）。
清单可选 `system_hotkey`（布尔，缺省 false，严格只认布尔值）：为 true 时必须 `trigger_condition = "combination_key"`
且 `combination_modifiers` 不能是 `"none"`（裸键不全局抢占），否则脚本判无效；`ScriptInfo.system_hotkey`
带出这项，`Runtime::system_hotkeys()` 汇总（修饰键位图, 虚拟键码）。这类脚本**不进** TSF 那三条
（`wanted_keys` / `combination_hotkeys` / `combination_key_masks` 都跳过 `system_hotkey`），改走 Windows
`RegisterHotKey`：`RuntimeMetadata.system_hotkeys` 随主运行时 / 自动实例元数据合并，Worker 的
`Router::sync_system_hotkeys()` 在 `install_scripts`、`settle_main_failures` / `fail_script` 后比对列表，
变了才发 `UiCommand::SyncSystemHotkeys` 给 UI 线程；`set_system_hotkey_sink` 装上时强制同步一次。
UI 线程（`ui/system_hotkey.rs`）：`SystemHotkeys::sync` 先注销旧的再用 `RegisterHotKey(None, id, MOD_NOREPEAT | 修饰键, vk)`
逐个注册（id 1–0xBFFF 自增；冲突只 warn 并跳过该键），`WM_HOTKEY` 按 wParam id 找回组合键回调
`Work::SystemHotkey` 回工人线程；`Router::handle_system_hotkey` 合成 `KeyEvent` 交给 `script_actions_for`
（`app` 取 `dispatch::foreground::foreground_app()`，自己进程的窗口返回 `None`，再退回聚焦会话；
`composing` / `highlight` 按当前状态）。系统热键脚本调 `cloudime.caret()` 时没有 DLL 的 `KeyResult`
可捎 `want_caret`：`apply_system_hotkey_actions` 有 `last_rect.or(last_caret)`（组句时是候选窗口锚点）就调
`post_caret_to_main_scripts` 直接回派主运行时的 `caret` 事件，没有缓存才设 `main_caret_wanted` 等下一次按键。
有 `commit` 时：正在组句（`composed` 与 `focused` 都在）走 `reset_composition` + `pending_commit`
（组句期间 DLL 每 80ms `Poll` 一次，会把它写进文档）；未组句时走 `SystemHotkeySink::type_text`
（默认 `dispatch::keyboard::type_unicode` 用 `SendInput` Unicode 直接写前台窗口；`Noop` 空实现，测试可记录）。
没 `commit` 时走 `SystemHotkeySink::replay_system_hotkey`，UI 线程先临时
`UnregisterHotKey` 该热键再 `keyboard::replay_hotkey`（没按着的修饰键补按，避免用户已松手），120ms
`WM_TIMER`（`RESTORE_TIMER_ID`）到点 `restore()` 补登记。测试用 `RecordingSink` 记录同步 / 重放；没 UI 时
`NoopSystemHotkeySink` 空实现。协议不变（没有新字段 / 枚举）。
主脚本线程循环用 `Runtime::time_due()`（结果异步回 Router）：遍历 `time` 处理函数、按
`Manifest::mark_time_due`（本地时间 → 窗口开始那天，`Cell` 记住触发过没有）―― 一个窗口只派一次。
`focus` 事件由 `ensure_focus` 里 `dispatch_focus_scripts` 派：前台程序**变了**才派（同一程序里换输入框不算），
载荷 `{ app }`，落地同“没有按键的那一拍”。`ensure_focus` 现在也在 `SyncMode` 里调，但**只在应用真的变了时**
（`focused_app()` 与 `session_app(session)` 不同 / 一边有一边没有）—— 同一个应用里可以有多个会话
（资源管理器每个窗口 / UI 线程一条连接），它们各自发 `SyncMode`，无条件切会话会把正在进行的组句清掉
（真机：资源管理器里重命名文件夹，每按一键候选窗闪一下就没）。切程序之后不用等按键就能派 `focus`。
`cloudime.foreground_app()` 与载荷里的 `app` 读的都是
`Router::sync_focused_app` 维护的快照。**输入法自己占用的组合键**（`Ctrl+Enter` / `Ctrl+反引号` /
`Ctrl+主键盘 /` / `Ctrl+数字` / `Shift+反引号` / `Ctrl+Alt+空格` / `Ctrl+Alt+,` `.`，以及预留给 v/u/i 模式的
`Ctrl+Alt+V/U/I`）由 `cloudime_script::is_reserved_combination` 一处定义：清单解析时直接把绑定它们的脚本
判无效（带 `combination_name` 的人话错误），Server 的 `reserved_combo` 也调它；“键位映射参考”那套
组合键（按配置）由 `is_key_map_hotkey` 在 `handle_key` 派发脚本之前挡掉。DLL 那边：`would_eat` 命中声明的修饰键集合（`wants_script_key`；
命中后 Server 再按**具体键**过滤）或声明的键本身（`wants_declared_key`，只认**不带**修饰键的按下）就答“吃”，
Server 回 Passthrough 时用 `SendInput` `replay_to_app` 把键还回应用（只注键本身，修饰键按用户手上还按着的算），
并给 `replaying` 打标记让下一次 `OnTestKeyDown` 别重复吃（`is_replay`，别的键先到就作废）。
**为什么要排除带修饰键的键**（2026-10-10 真机：OpenCode 里 `Shift+Enter` 不换行）：
`keys = { "enter" }` 连 `Shift+Enter` 一起吃掉，Server 没接管后重放，而带修饰键走的是下面的**立刻注入** ——
Chromium 把“物理键还按着时注入的同名键”当自动重复，宿主一个 `event.repeat` 就把这一键丢了。
**重放延后**：**不带修饰键的键**（`Enter` / `Tab` 这类）延后 ~150ms（`event.rs::send_key_deferred` 起个小线程）——
物理键还按着那一刻注入同名键会被系统标成“自动重复”（`lParam` previous-state 位），Chromium 系（Electron）
直接丢掉这个键（真机：OpenCode 里回车失效）；等物理键松开再注入就不是重复键了。**带修饰键的组合**
（`Ctrl+C` 这类）**立刻注入**：延后的话用户多半已经松开修饰键，应用只看到光秃秃的那个键、复制粘贴失效
（组合键在 Chromium 里也不受自动重复影响）。注入带**扫描码**（`MapVirtualKeyW`），有的宿主按它映射按键。
⚠️ 脚本自己上屏的文本里带 `\r\n` 时，**紧接着读回的前文可能少最后一个字符**（Firefox 实测：宿主把光标停在
最后一个字符之前，不是读取的锅，`ShiftStart` 与 ACP 两种读法都如此）—— `key` 脚本自己上屏后下一键读前文
得自己做点容错（自动序号示例记着刚写的序号补全）。
`script_wants_text` 为真时 DLL 还在**没组句时每个按键之前**请一个**异步只读编辑会话**（`com/edit/surrounding.rs::request_surrounding_now`
→ `SurroundingSession`），现读一份光标前文发 `ClientMessage::Surrounding` —— 读发生在按键之后，所以那一份反映的是
**上一键之后**的文档（自动序号按 `Enter` 时能读到刚敲的 `1.`）。这份前文经 `set_surrounding` 落进脚本的
**`cloudime.context`**（`document` 仍是 `None`，整篇快照只随组句起始更新；`set_surrounding` 现在没组句也收，
只喂脚本、不喂引擎）。**只能异步**：同步编辑会话会把沉浸式应用的宿主搞崩
（见 `com/edit/update.rs` 文件头）。
**修饰键本身**（Ctrl / Alt / Shift / Win，含左右键）在 `would_eat` / `eats_key` 里一律放行
（`is_modifier_key`）—— 吃了 `Ctrl` 的 key-down，后面那个键在 TSF 与应用眼里就没有修饰键了
（`Ctrl+A` 变成打出一个 `a`、全选失效）。

**还没接的**（目标清单）：改“组句里已经选中的那一段”（Engine 没有“改组句内容”的入口，要 Core 侧新接口）、
把 Core 的排序数据（词频 / 出处）交给脚本（`candidates` 载荷现在只有文本与来源，脚本改权重时不看 Core 的数字）。
**启动可执行文件**不用接：完整标准库的 `os.execute('start notepad.exe')` 已经能做。

**脚本清单 / 配置热加载**：`reload::poll_config_reload` 每秒除了看 `config.toml`，还看 `ConfigReload.script_files`
（`script_files_snapshot`：一级脚本文件夹根部的 `.lua` 与 `shared\*.lua` 的路径 / mtime / 长度，`saved\` 不算）。
任一变化（包括 `[script] disabled` 改变）都走 `Router::reload_scripts_from_disk` → `Router::install_scripts(dir, disabled)`：
停掉旧 `AutoScriptManager` 与 `MainScriptHost`（等主线程收尾）、用 `ScriptPool::take_script_windows` 取走主运行时 / 自动
实例名下的旧窗口并发 `WindowRequest::Close`，重新走 `MainScriptHost::spawn`（在脚本线程里
探针 / 加载并交回 `auto_entries`）/ `register_main` / `AutoScriptManager::start`，刷新 `engine.set_script_v_mode`、
`main_caret_wanted` / `background_caret_waiters`（只留仍在跑的
后台实例）、`last_script_focus_app` 并重新 `dispatch_focus_scripts`、`apply_auto_startup`、`dispatch_startup_to_scripts`；
`poll_background_scripts` 跳过已不在 `ScriptPool` 登记表里的旧 worker 迟到结果。`RouterConfig::from` 不解析
`scripts_dir`，`apply_config` 显式保留启动时的 `RouterConfig::scripts_dir`；配置热加载更新 `worker_threads` 后若禁用名单
变了就立即重装脚本。设置页的启用开关即改即生效（约 1 秒），`[script] global_hotkeys` 也随下一次 `SyncMode` 生效。
本地模型：`dispatch/rescore/` 按 `[candidate] local_model` 在后台线程加载预热、停键后重排；`basic` 接含章·知微 `SentenceScorer`，`enhanced` 接知意 `ChoiceModel`（候选页重排 + 按音节出字），`hybrid` 启动只装知意：≤8 音节只走知意，输入到 6 音节后台补装含章（`HYBRID_PREFETCH_SYLLABLES`），≥9 音节含章先重排整句路径、知意再出字和重排候选（`Engine::set_sentence_scorer_min_syllables`）。缺模型按 `start_plan` 降级（混合 → 增强 / 基本 → 关闭），加载失败同样回退；知意 ORT 线程数取 `[candidate] zhiyi_threads`（缺省 4，热加载改了会重载），知意 ONNX 优化图缓存在 `%LOCALAPPDATA%\CloudIME\cache\onnx\`（`ChoiceScorer::load_onnx` 的 `cache_dir`），模型或 `onnxruntime.dll` 一变就重建；两个后台线程可能先后回来，`Engine::rescoring_in_flight` 让 Server 轮询到两边都收完再重画，见 `docs/design/architecture.md`“本地模型”。
启动装配语言模型时 `LanguageModelFiles::warm_cache_in_background` 会起最低优先级线程把 `lm.qj` 顺序读一遍，只填系统文件缓存、不留在进程工作集，避免 `lm.qj` 懒触页在冷盘上的第一次整句查询卡在缺页；TSV 模式不预热。
**本地模型与形码**：不再按输入方案屏蔽。纯五笔查询（`query_shape` 的码表分支）自己拼候选，不调
`rerank_choices`，也不做整句转换，所以模型对它是死配置（码表顺序固定，便于盲打）；z 模式下 `query_shape_z`
把字母交给 `query_phonetic`，选词模型与整句打分器都与拼音方案同一套路径，启用了本地模型时照常参与。
热加载的 `WordBank\` 目录与启动同款（按 `WordBank\Dict.db` 与附加词库的 mtime / 长度快照重装）；
短语库（安装目录 `Phrases\Phrase.db`）也按文件 mtime 单独热重读；`[phrase] use_default_phrases` 变了也重读一遍。不合成一个 crate，因为 DLL 不能带 Engine 的依赖树，见 `apps/windows/README.md`；
协议类型在 `cloudime-platform::protocol`，设计见 `docs/design/architecture.md`“Windows：TSF”。
中英模式的切换键与内置英文模式开关（`InputSettings::switch_mode`、`InputSettings::english_mode`）
由 Server 经协议下发给 DLL（`InputSettings`，见本节末尾），**恒为固定值**（`SwitchKeys::default()` 单击 Shift 与 `true`）；
Shift 左右侧别由 `[input] switch_shift_side` 经 `InputSettings::switch_shift_side` 下发（`left` / `right` / `both`，缺省 `both`，
带 `serde(default)`，老 DLL 忽略该字段仍按两侧切换）；
`ctrl+alt+space` 协议仍支持，走 TSF 保留键登记（`com/key/preserved.rs` 的 `GUID_SWITCH_MODE`），缺省不启用。
输入法状态是三态（`protocol::InputMode`：中文 / 英文 / 禁用）：中 / 英由单击选中侧 Shift（`KeyTap`）与语言栏 / 状态条按钮切；
`KeyTap` 在“别的键还按着”或“按下超过 800 ms”时不认单击——真机上敲 `Shift + 标点` 手滑（标点先按下、Shift 晚一拍）
会把 Shift 抬起误判成单击，输入法莫名切到英文，日志里只看得到隔几十毫秒到几秒的 `切到英文模式`；
2026-10-06 又从 DLL 日志抓到第二种漏网：`Shift + "` **快速**敲（双引号先到、Shift 的按下通知晚到）也会误切，
而慢敲不会——TSF 对修饰键的投递顺序不保证，“别的键按下就作废”早了一步。兜法是 `KeyTap::key_down` 多收一个
`switch_held`（调用方查 `GetKeyState`：认着的切换键此刻**物理按着**没有），别的键按下时若为真就记下这次切换键
是被当修饰键用的（`held_as_modifier`），抬起不算单击；下一次切换键抬起时清掉这个标记；
左右侧别：TSF 里 Shift 的 `wParam` 常是通用 `VK_SHIFT`，`KeyTap` 从 `OnTestKeyDown/Up` 的 `lParam` 扫描码（左 `0x2A` / 右 `0x36`；
`key_up` 也传 `lParam`）区分左右（`VK_LSHIFT` / `VK_RSHIFT` 与 `GetKeyState` 兜底），内部用 `TapKey::ShiftLeft/ShiftRight` 记录，
两侧同时按作废。未选中侧不进 `KeyTap`，仍由通用 Shift 状态作修饰键、单击不响应；`switch_held` 按配置侧查 `VK_LSHIFT` / `VK_RSHIFT`
（`both` 查 `VK_SHIFT`）。`OnPreservedKey` 命中时也调 `KeyTap::cancel()`，防止保留键吞掉第二键后把切换键抬起误判成单击；
设置变化（`apply_input_settings`）同样取消未完成的 tap。
系统 Ctrl + Space（“输入法/非输入法切换”）翻的“输入法开 / 关”compartment（`com/mode/sink.rs`）关 = **禁用**、开 = 回到禁用前的中 / 英，
我们切状态时把开关写成一致（`refresh_mode_indicator`：`open = !disabled`）；开关一变也作废被截走 Space 的那次“单击 Ctrl”。
转换模式 compartment 只写不跟：`com/mode/sink.rs` 只监听“输入法开 / 关”；`mode::indicator` 只读，非组句、前台的轮询拍调
`restore_indicator`，发现与全局模式不一致就写回（msctf 恢复 profile 的值或别的程序改了它都会被覆盖回来），不再用监听转换模式反改全局模式。
**“不处于输入状态时自动禁用输入法”**（`[debugging] auto_disable_without_text_input`，缺省关）：Server 把开关随
`InputSettings` 下发给 DLL，判断与动作都在 DLL（只有它拿得到 TSF 的焦点）。`com/context.rs::in_text_input` 看本线程
有没有文本焦点（`ITfThreadMgr::GetFocus`）以及那个上下文有没有被标成 `EMPTYCONTEXT` / `KEYBOARD_DISABLED`
（只读视图、密码框），不在就按“禁用”走、回到文本区域再回到原来的中 / 英（`ModeState::resume_mode` 记着）——
走的是与系统 Ctrl + Space **同一条路**（`follow_system_disabled`：落定拼音、改模式、报给 Server），
所以按键放行、语言栏图标“禁”、Server 收起状态条都自动对上。

**但它刻意不写系统那条“输入法开 / 关”compartment**（`refresh_mode_indicator` 里用 `auto_disabled` 拦掉）：
2026-10-07 真机上先按“写 compartment”实现，结果**禁用之后回不来**——写关之后系统不再把文档焦点给文本服务，
`ITfThreadMgr::GetFocus` 也拿不到东西，焦点回到文本区域时我们收不到任何恢复的依据。只在本进程里按禁用走就没这个问题，
系统状态（别的输入法、Ctrl + Space）也不受影响。判定挂在轮询定时器那一拍（约 320 ms，见 `com/poll/mod.rs`），
改设置同样在下一拍生效。
禁用 = 完全不接管（`would_eat` 直接放行）、悬浮状态栏收起（Server `reconcile_status` 只在 `ime_active && !disabled` 时显示）、
任务栏图标用 `mode/off-*.alpha`（`icon.rs` 的 `Glyph::Off`）。Caps Lock 亮着时单击选中侧 Shift 会先 `SendInput` 补一次 Caps Lock 清掉锁定、再切英文（未选中侧单击不响应）。
内置热键（固定，不落配置）：`Shift + Space` 翻全角 / 半角（DLL 在 `OnTestKeyDown` / `OnKeyDown` 里拦，发 `IndicatorCommand::ToggleCharWidthType`）、
`Ctrl + Alt + .` 简繁与 `Ctrl + Alt + ,` 标点（两个 TSF 保留键，发 `ToggleSimpTrad` / `TogglePunctuation`，Server 都走 `handle_status_event` 那条路）。
这两个固定保留键现在在 `Activate` 里**明确登记一次**（`sync_preserved_hotkeys`，停用时撤销），不再等按键设置下发。
“为脚本提供全局热键”（`[script] global_hotkeys`，缺省关）打开后，Server 把脚本清单里的“修饰键 + 键”
配成 `InputSettings::script_hotkeys`（最多 32 个）下发；`system_hotkey = true` 的脚本不进这份列表，
由 Server UI 线程的 Windows `RegisterHotKey` 接管（见上面“用户脚本”一节）。DLL 在 `sync_script_hotkeys` 里用
`ITfKeystrokeMgr::PreserveKey` 逐个登记（每个槽位一个 GUID）。`OnPreservedKey` 命中脚本 GUID 时，
只在中文状态调用 `handle_key` 把键送 Server；英文 / 禁用 / 键盘禁用时返回 `FALSE` 放行。
`combination_modifiers = "none"` 的单键不注册，仍走原来的 `script_keys` 按键 sink。
`apply_input_settings` 对下发值的去重**不能连脚本热键登记一起跳过**：实例刚建、`thread_mgr` 还没就绪时
可能先应用过一次相同设置，`sync_script_hotkeys` 那次什么都没登记；`script_hotkeys_synced` 单独记登记状态，
设置没变时也会补登记。停用时清掉这个标记，重新激活后再登记。
`Ctrl+Alt+U` / `V` 另登记为固定保留键 `GUID_MODE_U` / `GUID_MODE_V`，全拼与非全拼都可用。
`OnPreservedKey` 命中时直接 `forward_key` 送 Server，不走 `OnTestKeyDown` 的 `would_eat`，免得同一个键
被 test / preserved 两条路各送一次；英文 / 禁用 / 键盘禁用时返回 `FALSE`，Server 再从空组句进入对应模式。
状态全局一份、存在 Server（`Router.mode: InputMode`），DLL 激活 / 得到焦点 / 轮询时 `SyncMode` 取回，用户切了 `ModeChanged` 报上去。会话号用线程 id（`com::session_id`）——TSF 的 client id
各进程都是同样那几个值，拿它当会话号会在 Server 那边撞号。四条切换入口都汇到
`service/mode.rs::switch_mode` 一处拦住（内置英文模式下发为关时才拦英文，协议值现在恒开）；状态条点击在 Server 侧（`dispatch/status/mod.rs`）走同一条路。

**数字 / 标点预检与光标变化**：`OnTestKeyDown` 对没组句的数字 / 半角标点（`is_direct_key`，且不是名单程序 / 禁用）先走
`query_key` 问 Server；回纯 Passthrough（无 commit / preedit / 挪光标 / 删字）时直接返回 FALSE，让键原生进应用
（避开 Tk 把 `.` 当 `VK_DELETE`、数字密码框里 `InsertTextAtSelection` 倒序）；回 Consumed（转全角、成对补全等）时把
`QueryOutcome` 缓存在 `pending_preflight`，`OnKeyDown` 再走 `apply_key_outcome`，同一条消息重复 Test 用 `message_stamp`
去重。`CaretChanged` 带上 `virtual_key`（`serde(default)`，不升协议版本）：退格只让标点数字计数递减，其余未吃掉的
编辑 / 导航键让 Server `note_caret_moved` 清空数字上下文与本地前文。

**系统界面宿主锚点与圆角描边**：`edit/host_anchor.rs` 对开始菜单 / 任务栏搜索这类 `immersive_host`：
量到的锚点必须落在宿主窗口里（`inside_host`），空搜索框 `GetTextExt` 给滑动前旧坐标时不采信，按“搜索框贴着窗口顶部”
用窗口 / 输入框 / 文字矩形估一个锚点（`estimated_rect`）并置补报标记，字打进去排好版后异步补量再挪；段首种子与
`CandidateAnchorSession` 也过同一道宿主窗口校验。`candidate_window/canvas.rs` 的 GDI 铺底先整张填描边色再画圆角背景，
`fill_round_rect` 对方角直接 `FillRect`、圆角 `CreateRoundRectRgn` 右下各加一，圆角外沿不再露黑边、四边描边都是一像素。

### 旧 WinUI 设置面板（历史记录，2026-12-09 前）

> 0.2.0 起设置程序已全部改用 Cloud UI；下面保留的是迁移前 WinUI 面板的实现记录，目录 `panel/` 与 `windows-reactor` 依赖已删除。

“输入”页在 `settings/src/panel/pages/input.rs`，
对应 `[input]` 那九项（最前面是“输入方案”下拉 `ComboBox`（**全键拼音**（缺省；界面名，配置值仍是 `full_pinyin`）/ 双键拼音 / 形码输入，落 `input_schemes`；形码输入那块是顶层方案下拉（`shape-scheme`，五笔86 / 声笔输入）+ 选中声笔输入才出现的“声笔方案”下拉（`shape-sub-scheme`，列 `shengbi` 的子方案并写 `shengbi/config.toml`）+ 按叶子方案能力显示的“英文混输”“四码唯一时自动上屏”“第五码顶字上屏”“剩余编码”“Z 自动造词”“包括扩展区字符（仓颉）”“键位映射参考”等开关与 `[刷新方案] [应用方案] [打开方案目录]`（`select_shape` / `select_shape_sub` / `set_shape_option` / `apply_shape` / `open_shape_dir`，方案选项都写顶层目录的 `config.toml`；英文混输开着时第五码顶字置灰））；选中的方案会在下拉**紧跟后面**生成它自己的那块面板（`scheme_body`：粗体标题 + 若干行，套 `scheme_card` 的卡片外观 —— `Border` 的卡片底色 / 圆角 / 1 DIP 边框 / 内边距）—— 使用简拼、模糊音、中英文混合输入、英文单词之间智能插入空格就放在“全键拼音”那一块里，双键拼音那块是方案下拉 + “使用简拼”开关（`dual-use-jian-pin`，写 `[input] use_jian_pin`，与全键拼音开关同一项）+ “显示原始输入按键”开关（`show_raw_input`，配置项）+ “中英文混合输入”开关（`set_scheme_mixture_input` 写 `use_input_scheme.cfg` 的 `mixture_input`，`[input] mixture_input` 那份只管全键拼音）+ “英文单词之间智能插入空格”开关（`dual-smart-english-space`，写 `[input] smart_space_between_english_words`，与全键拼音开关同一项）+ “使用辅助码”开关（`set_auxiliary_codes` 改写方案文件的 `[Auxiliary] UsingAuxiliaryCodes`）+“辅助码方案”下拉 + “在候选项显示辅助码”开关（`set_candidate_auxiliary` 写 `candidate_auxiliary`，开了辅助码且表读得出来时才可点）（`pick_auxiliary_scheme` 写 `use_input_scheme.cfg` 的 `auxiliary` 行；下拉只列辅助码表，是否使用由“使用辅助码”开关控制，打开开关但还没选表时自动选第一份）**紧挨着右边再加一个下拉**选“辅助码怎么对”（`AuxiliaryMode` 四种，`panel::pick_auxiliary_mode` 写 `auxiliary_mode` 行；两个下拉都在“使用辅助码”开着、且表读得出来时可点）+“启用键位映射参考”下拉（`set_key_map_reference` 写 `key_map_reference`：关闭 / 按下组合键时 / 始终跟随候选窗口）+“键位映射参考组合键”两个下拉夹一个 `+` 的 `TextBlock`（`set_key_map_hotkey` 写 `key_map_hotkey`，`ctrl+f1` 这样；下面那行注说明组合键可能被系统 / 应用占用）+ `[刷新方案] [应用方案] [打开方案目录]`（`apply_dual_key_scheme` 写 `input_schemes` 并 `crate::server::restart`，让方案 `WordBank` 的词库重新装配；无效方案红字列原因），别的方案下**压根不生成**，所以不用 `is_enabled` 置灰（早先那版置灰的写法已删）；框架**没导出 `Visibility`**（整个 crate 搜 `visibility` 一处都没有，也没有 `Popup` / `Flyout` 元素、没有“拿到底层 XAML 对象”的公开口子；`LayoutControl` 只给 `opacity` / 对齐 / `margin` / `exit_transition`，`CanvasChildExt` 给 `canvas_left` / `canvas_top`），所以“隐藏”就是不把它放进 children（`controls::feedback` 同一条路）。面板会改变子项个数，而 `children` 是**按位置认身份**的，插进来会让后面每一项换身份被重建（丢焦点 / 选中态）—— 所以这一页改用 `keyed_children` 并给每项一个 key。模糊音、符号映射、符号成对补全三组勾选都用 `ListView`，每项是一份 `ListViewItem`、内容就是一个自带文本的 `CheckBox`（`CheckBox` 是 `ContentControl`，文本直接 `.content(label)`，不用再套 `TextBlock`）；列表共用 `controls::scroll_list`——`selection_mode(None)` 不要选中高亮，`max_height` 卡在 5 行（`LIST_ROW_HEIGHT × LIST_VISIBLE_ROWS`），超出的组（符号成对补全 10 项）由列表自己出滚动条；简繁单选与候选页的排布单选走 `controls::radio_row`——**独立 `RadioButton`** 横排（同一个 `group_name` 互斥），**不用框架的 `RadioButtons` 容器**：容器一行内容的“期望高度”比实际渲染矮（渲染 32、期望 25），渲染出来的选项比自己盒子低 3.5px，左边的标签按盒子居中后看着总差一点，从外面（`min_height` / 套一层面板）也调不动；独立控件和开关 / 下拉一样是单控件，居中对得上；标点全半角下拉等）；标签与控件默认**垂直居中**（`controls::labeled`，标签不设对齐会被拉伸到整行高、文字却画在自己顶部，40 高的开关行里就偏上约 10px）；一行很高的控件（`ListView`、单选）改用 `controls::labeled_top` / `field_top`，标签顶对齐、与第一行内容对齐；“候选”页在 `pages/candidates.rs`，
对应 `[candidate]`（本地模型下拉四档：关闭 / 基本（含章）/ 增强（知意）/ 混合（含章+知意），写 `local_model` 并同步旧布尔键、排布单选、个数滑轨（右侧跟一个当前值数字）、联想候选项目上限滑轨 0–4、四个“字体…”按钮弹系统字体对话框 `font_dialog.rs`、
符号补充字体 / 日文补充字体两个按钮只取 `pick_family` 的字族名（落 `symbol_font` / `japanese_font`）、序号样式下拉、最小宽度、展示更多候选项（`ToggleSwitch`：**非全键拼音方案下置灰**，`is_enabled(false)` —— 它下面的“使用鼠标选词”下拉（`mode_combo` 返回的是 `ComboBox`，能直接接 `.is_enabled()`）与“展开后每个候选项的最大宽度”（`NumberBox`）跟着一起置灰；它的 U / I / V 三种模式也只在“全键拼音”下有效，写在说明里）、按程序隐藏的名单（下面每行一个 2 列 `Grid`——`Star` 列放程序名、“删除”按钮放第二列，外壳用 `controls::scroll_list` 卡 5 行，多了自己滚动））；“短语”页在 `pages/phrase.rs`（顶部“启用软件自带短语”开关；列表每行是一个 5 列 `Grid`——短语内容（`Star` 列，`Wrap` + `max_lines(3)` + 省略号）/ 候选内容 / 触发字母串 / 位置 / 编辑·删除两个按钮，列宽全部钉死（含操作列，否则表头那行没有按钮、`Star` 列会多占一截导致表头与数据行错位）；表单 + 列表读写安装目录 `Phrases\Phrase.db` 的 `user` 表）；
“主题”页在 `pages/theme/`：`mod.rs` 是页面（`Slot` 是那 21 个颜色槽，`ALL` / `label()` / `get()` / `set()`，顺序与页面一致；高亮 / 普通候选序号各一项；“新建主题”按钮 + 名字 `TextBox` + “确认保存”按钮、“选择主题”`ComboBox` + “刷新主题”/“应用主题”两个按钮、21 行“名称 + 可点的 `#aarrggbb`”，末尾挂 `color_dialog::ColorDialog`）；
`preview.rs` 是页顶那块预览，**走真渲染器**：按草稿 + 配置里的四项字体拼一份 `cloud_ui_render::Theme`（`min_width_pixels` 固定 200），拼一帧样例（拼音行、两条候选、角标“句”/“造”、页码、译文 Tip、在线那一行），用 `Renderer::render` 画候选窗、`render_status` 画悬浮工具栏（7 个图标）与状态切换提示（前 4 个），三份各自带主题阴影色的 `Shadow`；
图标用 `include_str!` 把 `server/src/ui/status/icons/*.svg` 编进来（那几个文件是 cargo 的编译依赖，改了会重编）；位图 `encode_png()` 后交给 `Image::source_data(EncodedImage)`、`Stretch::None` 1:1 贴出来——所以预览与真实窗口像素一致（真阴影 / 真尺寸 / 真图标并按主题色染色）。
`theme/preview.rs` 里的 `apply_colors` 与 Server 的 `apply_theme_colors` 是同一份映射（两边依赖的东西不同，谁也不能反过来依赖谁，所以各留一份，**改键名 / 加颜色时两处一起改**）。
“导入主题”挑 `.json` → 先 `ThemeFile::load` 验一遍 → `save` 进用户目录 → `refresh_theme_names()` + `select_theme()`（自动刷新列表，但不自动应用）；“导出当前主题”把草稿 `save` 到用户挑的位置。
两行控件的首列固定 120（`PICKER_LABEL_WIDTH`，WinUI 的 `Button` 最小宽度本来就是 120），让“选择主题”的下拉与上面一行的名字框左边对齐。
状态在 `panel/mod.rs`（`theme_names` / `theme_selected` / `theme_draft` / `theme_new_name` / `theme_status` / `color_dialog` / `color_slot`），消息 `Theme*` 在 `message.rs`，处理在 `component.rs`：**改色只动草稿** —— 点颜色（`ThemeColorOpen(slot)`）开对话框，`ColorDialog`“确定”后 `slot.set(&mut theme_draft, ..)`，预览与那一行跟着变。“确认保存”只 `ThemeFile::save` 到 `%APPDATA%\CloudIME\Themes\<名字>.json`（**存下来但不换**）；“应用主题”才把选中的名字写进 `[theme] curr_theme`（同值也写）并**立刻重启输入法服务**（`crate::server::restart`，与托盘右键 / 脚本页那条同一条路）—— 重启才盖得过脚本临时换过的主题（没选中就提示先选一份，也不走保留名校验）。“新建主题”从内置的 `Themes\Default.json` 复制（`find_theme` 找不到就 `ThemeFile::default()`）；名字由纯函数 `theme_stem` 定（名字框空则沿用当前选中的那份；与随包两份内置主题 `Default` / `Panic` 同名的一律拒 —— 大小写不敏感，带 `.json` 后缀也认）。“刷新主题”重扫 `list_themes`。
“脚本”页在 `pages/scripts.rs`：顶部一行加粗红字的声明、三列 `Grid` 列表（脚本名称 / 介绍 / 启用开关 + “删除此脚本”“编辑此脚本”），下面一行“在线获取脚本”“打开脚本目录”“重启输入法服务”；列宽与单元格抽成通用的 `controls::grid_row` / `controls::text_cell`（上面短语页那个 5 列 `Grid` 也改用它俩）；表格整体另有 `controls::table`（外面一圈 1 DIP `ThemeBrush::CardStroke` 边框 + 6 DIP 圆角 + 12 DIP 内边距）与 `controls::header_row`（表头那行整行铺 `CardBackground`）——
**`windows-reactor 0.100` 的 `Grid` 没有 `border_brush` / `border_thickness`**（只有 `rows` / `columns` / `row_spacing` / `column_spacing` / `background` / `children`；整个框架里带 `border_brush` 的只有 `Border` 与 `TextBox`），所以“表格的边”是外面套的那层 `Border`；
行与行之间那条线由 `grid_row` 自己在 `Grid` 下面压一个 1 DIP 的 `Border`（`background(CardStroke)` + `opacity(0.5)` + `height(1.0)`）画出来。表头那行的底色**不带内边距**（`header_row` 只包一层），表头与数据行才都从 `table` 那 12 DIP 内边距起算、列不会错开；操作列宽 300 DIP，开关与两个按钮都放开最小宽度（`min_width(0)`，WinUI 的 `Button` 默认最小宽度是 120）、开关用 `ToggleSwitchSlot::OnContent` / `OffContent` 置空自带的“开 / 关”文字 —— 否则三个控件按默认宽度加起来顶出列外，最后那个按钮会被右边缘切掉一截。脚本目录 = 安装目录 `Scripts\`（与 `cloudime-script` 的 `DIRECTORY`、Server 读的同一处），列表按一级脚本文件夹列出、只显示根部正好一个 `.lua` 的文件夹（0 个的不显示，多个的标红说明），跳过 `template.lua`；第一列的名称与第二列的介绍都是从入口文件里**文本扫**出来的（`field_in` 认 `name = "…"` / `description = "…"` / `'…'`、跳过 `--` 注释）——设置程序里不执行脚本，Lua 运行时只在 Server；开关写 `[script] disabled`（文件夹名，`Config::set_array`，缺分节会补出来），删除先用 `rfd` 确认、再删整个文件夹并把它从名单里摘掉；“打开脚本目录”用 `open_with_explorer` 打开安装目录的 `Scripts\`（不存在先建）。这一页的改动（含开关）由 Server 的脚本热加载自动生效（约 1 秒）—— “在线获取脚本”同一行的“重启输入法服务”按钮仍走 `crate::server::restart()`：连 `\\.\pipe\cloudime` 发一条 `ClientMessage::Indicator { RestartServer }`（设置程序不常驻连接，开一次用完即走），与托盘那条路完全一样（这条消息 Server 不回包，所以发完不等；连不上就把原因写在页面状态里）。
“调试”页在 `pages/debugging.rs`：**原“统计”页整页搬来的输入统计面板**（末尾是“数据与组件”说明）与紧随其后的 `[debugging]` 自动隐藏开关、
原来“高级”页的数据 / 日志入口（打开数据目录 / 打开日志目录 / 打包日志到桌面 / 清空输入日志四个按钮一行）与项目 GitHub 页面 / 帮助手册 / 致谢清单三个按钮一行、详细日志、学习输入习惯、记录输入日志。
“帮助手册”（`Message::OpenTutorial`）与“致谢清单”（`Message::OpenThanks`）用系统默认程序打开随包的 `assets/documents/tutorial.md` / `assets/documents/thanks.md`
（`component.rs::document_path(name)` = `bundled_root()/assets/documents/name`，走 `controls::open_document`；文件不在只记一条日志）。`open_document` 先用 `AssocQueryStringW` 问这个扩展名有没有默认打开方式（只问长度：`pszout` 给 null 时它把需要的大小写回 `size`，
没关联为 0），**没有就用 `notepad.exe` 打开**——`.md` 在很多机器上没关联，不这样会先弹“你要如何打开这个文件？”。
“通用”页已删（`Shift` + 字母固定进组句，见 `dispatch/key/input.rs::apply_chinese`：字母进缓冲区、`Caps Lock` 亮着的仍直通），
“统计”与“高级”两页并进“调试”；“关于”页已整体删除（版本在“数据与组件”里仍有一份，检查更新只剩 Server 侧（查并写 `update.json`，界面上不再提示），许可与数据署名看 `LICENSE` 与 `docs/design/landscape.md`）。
设置窗口的标题栏图标走 `ViewContext::window_visuals(WindowVisuals::new().icon(path))`（`component.rs::window_icon`）——WinUI 3 不会自动取 exe 里的图标资源，必须显式 `AppWindow.SetIcon`，而那个接口只收 `&'static str`，所以算一次“exe 旁 `cloudime.ico`”的绝对路径再 `Box::leak`；装机包由 `cloudime.iss` 装这份 ico，开发时 `settings/build.rs` 往 exe 旁拷一份。
设置窗口打开时的客户区写死 `DEFAULT_CLIENT_SIZE`（`panel/window.rs`：本机系统默认 1912×1028 的“宽取 2/3、高不变”= 1275×1028），再用 `clamp_to_work_area` 夹进主显示器工作区，小屏不顶出屏幕。**这个尺寸必须在第一次 publication 里就给具体值**：框架是“建窗 → 应用 `WindowVisuals` → `Activate`（显示）”三步，晚一步（让窗口先按系统默认显示、再靠 `on_window_size` 缩）用户就会看到“先宽后窄”闪一下；而那一刻窗口还没建出来（第一次 `view` 时枚举本进程窗口，一个都没有），量不到系统默认值，所以只能写死。`client_size` 收 DIP，框架自己按窗口 DPI 换算成像素。
窗口的**位置与尺寸记忆**同在 `panel/window.rs`：上次的几何存 `%LOCALAPPDATA%\CloudIME\settings-window.toml`（`dirs::settings_window_path`，本机状态、不跟账户漫游；`x` / `y` 是窗口外框左上角的物理像素，`width` / `height` 是客户区 DIP —— 尺寸跟框架同一套单位，位置只能按 Win32 的物理像素记），下次打开照原样摆回去；文件不在（新用户）、读不动、数值离奇（非有限 / 超上下限 / 位置离谱，`Geometry::sane`）一律退回 `DEFAULT_CLIENT_SIZE` + 居中，与加这个功能之前一模一样。落盘两处：`view` 里把恢复值交给 `client_size`（先夹工作区）；`create` 里装一个**本线程的 CBT 钩子**（`SetWindowsHookExW(WH_CBT, …, GetCurrentThreadId())`，本进程自己的窗口、钩子过程不必进 DLL）—— `HCBT_ACTIVATE` 在窗口真正显示**之前**同步回调，在那里 `SetWindowPos`（`WindowVisuals` 没有位置；等下一次 `view` 再挪会看到“先左后中”闪一下，实测约 2 帧），`HCBT_SETFOCUS`（焦点换到别的窗口）与 `HCBT_DESTROYWND`（关窗、`WM_DESTROY` 之前）各存一次，所以拖完 / 缩放过、只要点了别处或正常关掉就记住了（几何没变不重复写盘；同一窗口里换控件焦点也走 `HCBT_SETFOCUS`）。恢复的位置先 `MonitorFromPoint` 探一下标题栏那点还在不在屏幕上，不在（换过显示器）就居中；`view` 里另留一条“按 pid 找窗口再摆”的兜底（`place_once`，`PLACED` 一次性开关）。
设置程序的 exe 清单由 `windows_reactor_setup::as_self_contained()` 生成（里面插着自包含标记 `<description>windows-reactor-self-contained</description>`，`build.rs` 在这一步之后**直接改 `OUT_DIR\app.manifest` 那一份**，往 `</assembly>` 前补一条 `Microsoft.Windows.Common-Controls 6.0.0.0` 依赖）：`rfd` 的确认框（`MessageBox`）、启动失败提示与系统字体对话框 `ChooseFontW` 这类**系统对话框**只有清单里有这个依赖才用主题控件，否则退回 comctl32 v5、按钮是老式 3D 外观 —— 框架自己的控件是自绘的，不受影响。**别另加一个 `/MANIFESTINPUT`**：两份清单交给链接器合并有丢掉自包含标记的风险（那标记是自包含部署的判据）。

托盘“中 / 英”图标的右键菜单（`tsf/src/com/mode/menu/`）固定几项、不再切中英：灰显的“云朵输入法”标题、“设置”（`IndicatorCommand::OpenSettings`）、“查看帮助手册”（就地 `ShellExecuteW` 打开安装目录 `assets\documents\tutorial.md`，完整安装的 DLL 在系统目录时先按安装器写的 `InstallDir` 找根，不走 Server——那要给协议加枚举变体、还要升版本重装 DLL；`AssocQueryStringW` 问到这个扩展名没有默认打开方式时改用
`notepad.exe`）、“重启输入法服务”（`IndicatorCommand::RestartServer`）。
菜单不再是系统弹出菜单，样式与悬浮工具栏的工具弹出菜单一致：TSF DLL 在宿主进程里用 GDI 自绘一扇不抢焦点的
置顶分层弹出窗（`menu/window.rs`，嵌套消息循环同步返回选中项；`WH_MOUSE_LL` / `WH_KEYBOARD_LL` 钩子处理点外部、
Esc、上下方向键与回车），`menu/paint.rs` 用 GDI 画圆角白面板、柔和高斯阴影、候选项字体 / 字号与主题色
（取 Server 经 `InputSettings.candidate_style` 下发的 `CandidateStyle`，圆角 / 内边距 / 行距与竖排候选窗口一致），
悬停高亮条按 150ms cubic ease-out 滑动（与工具菜单 / 候选窗口鼠标选词同节奏）。DLL 不链 Cloud UI 渲染库
（会进每个应用进程），所以这一块是 DLL 自己的 GDI 画法。
DLL 只把选中的命令发给 Server（`com/service/menu.rs::show_indicator_menu`），原菜单上的中 / 英、全角标点与“有新版本”入口一并去掉；
协议里 `IndicatorState` / `ModeSync.indicator` / `IndicatorCommand::OpenDownload` 都保留，Server 仍算 `update_available`，只是界面上没有入口。
“重启输入法服务”在 Server（`dispatch/status/mod.rs::handle_indicator`）：起一个新实例（`current_exe()` + `--wait-pid <本进程 pid>` +
`CREATE_NO_WINDOW`、工作目录设为 exe 所在目录），置 `Router.restart_pending`；`ipc/pipe.rs::serve_pipe` 把这次回包写出后 `break`、
进程正常返回（日志刷盘，比 `process::exit` 干净）。新实例在 `main.rs` 装好日志后按 `--wait-pid`（纯函数 `restart_wait_pid`）用
`OpenProcess` + `WaitForSingleObject` 最多等旧进程 15 秒再占管道，避开 `FILE_FLAG_FIRST_PIPE_INSTANCE` 的抢管道失败。

“不显示候选框”名单（`[candidate] program_list_of_hiding_candidate`）：Server 按会话的 exe 名（`SessionInfo.app`）算出
`InputSettings.raw_input` 下发给 DLL，DLL 彻底不吃键（`would_eat` / 断连时的兜底都放行），按键原样交给应用 —— 编辑器里
用它自己的补全列表、游戏里不挡画面。

`[input]` 的四项新能力：简拼（`Engine::set_use_jian_pin`，关掉只认完整音节与前缀——`parser::segment_with` 不产生声母缩写，
`segment_longest_prefix` 也不让“截出来的那头以残缺音节结尾”的退让；纠错那边仍按能切到什么看）、中英混输
（`set_mixture_input` 关掉 `insert_english` 与 `split_english_tail`）、中文模式符号映射（`Punctuation::symbol`，两键规则返回
`MappedSymbol { text, delete_before }`，壳把它变成协议里的 `delete_before` 让 DLL 删掉上一个键的输出）、成对补全
（`dispatch/key/input.rs::complete_pair` 按**转换后**的字符查位图，补上右半边并置 `caret_shift = -1`；右半边又敲一次就置 `+1` 跳过，
靠 `Router.pending_close`。没转换的左半边（半角标点、`{` 这类不在全角表里的键）也在这条路上补 ASCII 的一对；
中英一致——只要开了成对补全、键没被全角表转换就补，英文 + 西文符号就是这条路）。成对补全位图按界面顺序连续排（`()` 1、`[]` 2、`{}` 4、`""` 8、`（）` 16、`【】` 32、`｛｝` 64、`《》` 128、`“”` 256、`‘’` 512）。
组句里敲标点（`,` `.` `?` 等可打印 ASCII 标点）先选上当前高亮候选、把剩余拼音原样补完整体上屏，再按“没在组句”处理这一键（走符号映射 / 全角标点 / 成对补全），
见 `dispatch/key/input.rs::{is_commit_punctuation, finish_composition}`：`-` `=` 缺省是翻页键（`[candidate] candidate_brackets_page = true` 时改成移拼音光标，`[` `]` 改成翻页），它们上档的 `_` `+`（标识符里常见）与拼音分隔符 `'` 排除在外、仍进英文直输段。
候选与标点由 `with_prefix` 合成一次 `Changed`，否则应用会先插标点再插词（Windows 放行是同步的、上屏走异步编辑会话）。
组句里按 `Insert`（`codes::INSERT`）或 `Shift+Enter`（`codes::RETURN` + `shift`，DLL 的 `is_edit` 把 Enter 算进“组句中要吃的功能键”，TSF 在组句中会把 Shift+Enter 送来 Server）：两者都走 `Engine::take_selected`，只把**已选**的中文交出去、未选的拼音直接丢掉（`云朵shurufa` → 上屏 `云朵`），一段都没选时就只是丢拼音、不往文档里写东西；已选段在选中时已各自记过上屏记录，这里不再补记。没组句时 Shift+Enter 仍归应用换行。
组句中的 `Ctrl + 数字`：用户短语直接上屏、整句候选记录一次再上屏（同一整句记够两次由 `Engine::remember_sentence` 收进
`UserWordBank.db`，与逐词拼共用阈值 2 与初始权重）、其余中文 / 英文候选是**杀词**——
DLL 的 `eats_key` 只为这一种命令键组合放行（其余 Ctrl / Alt / Win 一律归应用），
Server `dispatch/key/input.rs::ctrl_digit` 按键码认数字（按住 Ctrl 时 `character` 是控制字符）、取当前页那一格的候选：
短语 / 整句直接 `commit`（整句先记一次），其余调 `Engine::forget`（自造词从 `UserWordBank.db` 整个删掉、本地不再出；词库已有的词清掉选择次数 /
同输入串选择 / 相关 n-gram，权重回到词库原始词频），写一条候选窗提示并返回 `Changed(None)` 触发重排；
没这一格、或这一格既不是短语 / 整句也不是中文 / 英文候选时回 `Passthrough`，应用照常收到这一键。
声笔输入（`Table::digits_as_code() == true`，固定码表无杀词）是例外：`Ctrl+数字` 直接走 `commit_index` 选择和上屏对应候选，不调用 `Engine::forget`。
组句中的 `Ctrl + 回车`（同样由 DLL `eats_key` 放行）：原样上屏当前字母串（去掉手敲的 `'`，见 `Engine::take_raw`），并先把这一串记一次；
同一串（大小写不敏感）记够两次由 `Engine::take_raw_english` → `learn_english_word` 收进自造词库（`language` = 英文、权重 1000）。
组句中的 `` ` ``：候选里有英文词时由 `dispatch/key/input.rs` 调 `Engine::cycle_english_case` 轮换英文候选大小写
（`EnglishCase` 全小写 / 全大写 / 首字母大写，套在 `push_english` 的展示与上屏文本上，开一段新拼音回到全小写），
所以它从 `is_commit_punctuation` 的“上屏候选 + 上屏标点”里排除；没英文候选时仍进英文直输段。
光标落点与删字都在 DLL 侧（`composition/mod.rs`）：
删字走 `Collapse(TF_ANCHOR_START)` + `ShiftStart(-count)`——这正是 `surrounding.rs` 往左读前文的写法，
判据用 `ShiftStart` 回报的 `pchSkipped`（**不要**用 `IsEmpty`：它在部分宿主上会直接失败，把已经挪动的
范围误判成没挪动，真机踩过），并且要用 `GetSelection` 给的**原始范围**、不能先 `Clone`（真机上 `Clone` 出来的
范围 `ShiftStart` 报告“挪了 0”，怎么都不动），拉不开再按 `ITfRangeACP` 的位置圈；范围两条路都失败时补发一个退格键，
这时**替换文本也必须用 `SendInput` 的 Unicode 输入跟在退格后面**（`inject_text`）—— 不能在同一个编辑会话里先用 TSF 插新符号：
应用按顺序先处理退格，会删掉刚插的新符号，原来的旧标点反而留着（智能符号真机踩过）。
TSF 传空文本给 COM（`InsertTextAtSelection(TF_IAS_QUERYONLY)` 起组句、清空组句的 `SetText`、`ITfRangeACP::SetText`）不能用 `&[]`：Rust 空切片指针是 u16 的对齐悬空指针 `0x2`，有的宿主（三角洲行动实测）即使 `cch == 0` 也会先读 `pchText`，读地址 `0x2` 直接访问冲突崩溃；统一用 `empty_utf16()`（静态缓冲区的零长度切片）给出可读指针。
成对补全的光标落点分两条路（`composition/mod.rs::settle_caret`，宿主在 `edit/update.rs` 判定）：
- **Word**（视图类 `_WwG`，`is_word_class`）：在编辑会话里用 TSF `move_selection` 把选区设到两符号之间。
  Word 把异步会话的文本更新排到注入的输入后面，立刻注入方向键会排在文本前面 —— 真机表现是
  `()` 照常插入，但光标停在符号**左边**，接着输入的字落到括号外面。
- **其余宿主**：注入方向键（`SendInput` 左 / 右），让应用自己挪光标。Chromium / Electron
  （`Chrome_WidgetWin_*`、QQ 等）的 TSF 实现会接受 `SetSelection` 却不动 DOM 插入点 ——
  Edge / OpenCode 实测返回成功、光标仍停在末尾；Windows 11 记事本则会把选区改回去。
- Chromium / Electron 的成对补全仍用 `TF_ES_SYNC | TF_ES_READWRITE` 在**按键上下文**里同步提交
  （`Update.sync_pair`，跳过读前文 / 报光标）：异步会话只更新 TSF 选区、宿主的插入点不跟着走，
  下一次组句就会从符号左边插入（QQ 真机踩过，同步提交后正常）；同步请求失败再退回异步。
- 注入方向键前查修饰键：Shift / Ctrl / Alt 还按着就延后到抬起（`Shared::defer_caret_shift` /
  `flush_pending_caret_shift`），避免 `Shift + 9` 打 `(` 时变成 `Shift + Left` 选中。
- 注入被拒（AppContainer / UIPI）才退回 TSF `move_selection`，只记日志，不把这一键的上屏带崩。

全角字符（状态条“全角 / 半角”）：开关是 Server 的会话内状态（`RouterConfig.full_width_chars`），随 `InputSettings.full_width_chars`
下发给 DLL；DLL 开着时把字母与未组句的空格也吃掉送来（`key_sink.rs::eats_key`，英文模式本来送都不送；`Shift + Space` 是翻转热键不抢），
Server 在直通那条路上问 Core（`cloudime_core::char_width::full_width`，可打印 ASCII +0xFEE0、空格转 U+3000）再决定自己插
（`Effect::Changed`）还是放行；中文标点优先，标点表转了的不再走它。智能符号没命中时补的普通空格、以及组句英文直输段里的空格也走同一个全角转换。

悬浮状态条（`server/src/ui/status/`）是一排图标按钮，布局在 exe 旁的 `data\icons-arrangement.cfg`（`arrangement.rs` 解析）：
一行一个图标 `button=ch; icon=icons\ch.svg; pos=0`，同一个 `pos` 是同一按钮的几个状态，`pos=-1` 不显示，图标相对 cfg 目录。
`cargo build` 由 `server/build.rs` 把源码里的排布表与 `icons\` 拷到 `target\{profile}\data\`，装机包由 `cloudime.iss` 装到 `{app}\data\`，
Server 按 exe 位置读同一份；因为 `target\debug\data\` 会让 `resources::bundled_root()` 误以为那是装机根，
`has_resources` 现在要求 `data` 与 `assets` **都**在（装机包两者都有，开发时只剩仓库根命中）。点击按按钮换 `StatusEvent` 回 Router，
Caps Lock 不在 Server 手上（DLL 根本没送键过来），状态条自己每 250ms 读一次 `GetKeyState`，变了让 UI 线程重画。
拖动结束把内容左上角写回 `[status_bar] x / y`（物理像素）；重画时夹进所在显示器的工作区，夹的是**内容**，
窗口四周那圈透明阴影允许探出屏幕，所以能贴到屏幕边缘（拖到边上不会弹回一个阴影宽度）。
系统拖动不允许窗口**顶边**越过屏幕上边（左 / 右 / 下可以整窗出去），上边最多只能拖到“工作区上边 + 阴影宽度”，
所以离边缘不足一个阴影宽度时吸到边上，四边手感一致；首次出现按主显示器工作区右下角、离边缘留 `EDGE_GAP`。
鼠标是普通箭头（类光标 `IDC_ARROW`，不是手形）；悬停提示是自绘辅助小窗（`status/tooltip.rs`，独立窗口模板 + `layered::present`，`Document` 只放一块 `TextBlock`），
样式照 `hint_box` 辅助窗口：圆角面板 + 阴影、10 点内边距、13 点正文、行距 2、最大宽 360；宽度按最长一行文字 + 两侧内边距自适应（不设最小宽），高度按折行数算。
状态条每次重画按各按钮格子同步“功能 + 快捷键”文字；窗口过程用 `WM_MOUSEMOVE` / `WM_MOUSELEAVE` 跟踪指针落在哪颗图标上（切图标时旧的继续淡出、新的淡入），
窗口优先放图标下方、放不下翻到上方再夹进所在显示器工作区（间隙 6 物理像素）。淡入 / 淡出同 `hint_box`：220ms 线性、从当前不透明度过渡，
挂在状态条上的 16ms 定时器逐帧用整窗不透明度重贴，淡出到 0 后销毁窗口；点击 / 右键 / 收起 / 全屏隐藏时立即收起。
工具 / 输入方案弹出菜单展开期间（`PopupMenu::is_open`）暂时屏蔽悬停提示，菜单收起后鼠标再移动就恢复。
“工具”按钮弹的是 exe 旁 `tools\tools.list` 登记的工具菜单（`status/tools.rs`：一行 `短路径=名称`，短路径相对 `tools\`，文件不在的项跳过），
末尾固定跟“组字工具”与“查看帮助手册”（`open_composer` / `open_tutorial`：用 `bundled_root()` 找安装目录的 `assets\documents\tutorial.md`，有 `.md` 默认打开方式就 `ShellExecuteW`，没有就退回记事本）。
菜单不再是系统弹出菜单：`status/menu.rs` 用一块不抢焦点的置顶分层弹出窗（独立窗口模板，`WS_EX_NOACTIVATE`），
内部一份 `Document` 只放一块 `SelfDrawingPanel` 自绘面板（`draw` 先画圆角高亮条再画各项文字，局部 `regions` 按项列出）；
底色 / 圆角 / 阴影与候选窗同源，行高、文字字号 / 颜色、高亮条圆角照竖排候选窗口。鼠标停在菜单项上时高亮条按
`SLIDE_MS = 150` 的 cubic ease-out 滑动（与候选窗口鼠标选词同一套高亮动画，按住定时器 16ms 重贴），移出菜单项就清掉高亮。
菜单不激活、不抢当前应用焦点：外面点击 / Esc / 上下方向键 / 回车靠菜单打开期间临时安装的 `WH_MOUSE_LL` / `WH_KEYBOARD_LL`
钩子处理（钩子只吞键并 `PostMessageW` 给菜单窗口，渲染仍留在窗口过程里），收起时摘钩子；摆放优先贴在悬浮工具栏
内容矩形上方 / 下方，尽量不盖住工具栏，空间不够再按光标上下翻并夹进工作区。
菜单项可带左侧勾选列（`MenuEntry::checked`）：选中项画 `Images/SVG/打勾.svg`、其余项留空占位，整列
`ICON_SIZE + ICON_GAP` 从 `text_x` 里预留，保证文字左对齐。
第一颗「中 / 英」按钮的**右键**菜单复用这块弹窗（`status/scheme.rs`）：列 `InputScheme::ALL`
「全键拼音 / 双键拼音 / 形码输入」，当前方案打勾；左键仍是 `StatusEvent::ToggleLang`。`StatusView` 带
`input_scheme`，`StatusBar::render` 把它记到 `Placement`，右键打开时按它决定打勾项；选中后经
`StatusEvent::SetInputScheme` 由 `Router::switch_input_scheme` 写回 `[input] input_schemes` 并立即重读 `config.toml`
走 `apply_config`（不等 1 秒轮询）；设置 → 输入 → 输入方案改配置时热加载同样更新 `StatusView.input_scheme`，下次右键菜单的勾选跟着变。
启动时工作目录设成 `tools\`：**控制台程序**（PE 子系统 3 的 exe、`.bat` / `.cmd`）用 `cmd /k` 起——程序跑完控制台留着，看得见输出、还能接着敲命令（`cwt.exe` 不给参数只打用法，直接起会一闪而过）；窗口程序直接起。
“特殊字符”按钮起 exe 旁的 `SpecialSymbolsInserter.exe`（`ui/mod.rs::open_spec_chars`）：Rust 程序 `apps/windows/ssi`（`cloudime-windows-symbols`，`cloud-ui` 自绘窗口），装在 `{app}` 根目录；默认前 6 页不抢焦点（`WindowOptions.no_activate`），点字符用 `SendInput` + `KEYEVENTF_UNICODE` 注入当前输入框，右键复制到剪贴板；第 7 页“英文花体”要输入文字，切到该页时临时去掉 `WS_EX_NOACTIVATE` 并聚焦输入框。

**状态切换提示**（`server/src/ui/status_tip/`，`[input] show_status_change_tip` 缺省 `"off"`）：中 / 英、Caps Lock、
全 / 半角、简 / 繁、中文 / 西文标点任一变了，就在输入光标附近弹一个停留 1 秒的小条 —— 样式与悬浮状态条同一套图标，
只取排布表的前四个（`ui/status/mod.rs::StatusIcons`，`TIP_BUTTONS = 4`，`Arrangement` 只在本模块可见，提示窗经它拿图标）。
三档（`StatusTipMode`，老配置的 `true` / `false` 仍认：`true` = `all`、`false` = `off`）：
`off` 不弹；`switched`（“仅切换项”）只显示变了的那几项（`TipState::changed` → `StatusItems` 位掩码，
`status_cells` 按 `action_item` 过滤，例如按 Shift 只弹中 / 英那一颗）；`all`（“全部状态”）四项都显示。
`changed` 里有一条例外：中 / 英各记一份“标点全 / 半角”，切语言时标点那格几乎必然跟着翻（缺省“跟随”是
中文全角、英文半角），**语言变了就不再单独报标点**（`english` 不同则跳过 `PUNCTUATION`），否则“仅切换项”
会同时亮两颗；用户单独点标点那一格（`english` 没变）时照旧亮标点。
**过滤只作用于提示窗**：悬浮状态条调 `status_cells(..., None)`，画满 cfg 里全部按钮（含设置 / 小组件 / 符号）。
窗口由独立窗口模板建（`transparent = true`：`WS_EX_TRANSPARENT` 点不着、`WS_EX_NOACTIVATE` 不抢焦点），
位置优先贴光标下方、放不下放上方（`place`）；只有和悬浮工具栏重叠时才挪到工具栏上方，其他时候跟着光标走。触发在 Router（`dispatch/status/mod.rs::check_status_tip`）：与 `reconcile_status` 分开，
只在**用户切状态**的几条路（`handle_mode_changed`、`handle_status_event`（状态条三格与两个内置热键都汇到这里）、每拍 `SyncMode`）上调，
配置热加载**不**走它（改设置不该弹提示）；比较 `TipState`（中英 + Caps + 全半角 + 简繁 + 当前模式的标点），第一次观察只记不弹。
只在 `ime_active && !mode.disabled() && in_text_input` 且拿到过光标矩形时弹 —— “在不在输入状态”与 Caps 都由 DLL 每拍
`SyncMode` 带上来（`ClientMessage::SyncMode` 的 `in_text_input` / `caps`，v17 加；`in_text_input`：`ITfThreadMgr::GetFocus`
拿不到文档、或上下文被标成 `EMPTYCONTEXT` / `KEYBOARD_DISABLED` 都算不在），因为 Caps 的按键根本不经过 Server。
定位用最近一次的光标矩形（`Router::last_caret`，`position_candidates` 里记，组句结束后仍留着）。

候选窗（`server/src/ui/candidates/`）只在高亮移动时做动画：方向键页内挪高亮、且行内容与拼音行都没变时，`set_content` 按
`Rendered::highlight_rects` 从“上一段的当前视觉矩形”或“上一高亮行矩形”起滑（连按是连续续滑）；高亮没变的新帧（重排、
异步编辑会话补报的组句矩形）不打断正在跑的动画；翻页 / 新查询 / 隐藏直接画或取消。窗口过程按 16 ms 的 `WM_TIMER` 算进度原地重贴，
约 150 ms 的 cubic ease-out 后收尾。
窗口过程按 HWND 从 UI 线程的表里找回窗口（`attach`）。纯展示，不改窗口位置大小、不涉及协议。
**topmost 重压**（2026-12-26）：微信 / QQ 等开了“置顶”的窗口被激活后可能压到候选窗上面，Windows 11 上前台窗口
也可能把已置顶窗口盖住；`SetWindowPos(HWND_TOPMOST)` 对已经置顶的窗口同样会把 z-order 提到同带最前，所以
`CandidateWindow::show` 每来一帧都调 `keep_top_most()`（不只依赖 `redraw` 里“隐藏转显示”那一支），
UI 线程的 300ms 全屏检测定时器在候选窗显示时也调一次（未显示 / 被全屏压制时直接跳过）；被外部隐藏时顺手
`ShowWindow(SW_SHOWNA)` 恢复。Server 启动日志“云朵 Windows Server 就绪”增加 `ui_access`（当前进程令牌的
`TokenUIAccess`），用来核对签名 / 安装目录 / 启动方式是否真的让候选窗进了 UIAccess 高 z-band。

每键只画一次：DLL 在编辑会话里每键都会补报插入点（`ClientMessage::PositionCandidates` → `position_candidates`），
所以 `handle_key_inner` **不再**先用上一键的矩形 `reconcile_candidates` 一遍 —— `Router::caret_reported` 记着
“上一键之后有没有报过”，报过的宿主等那一拍到齐再画（空帧 / 组句结束仍立即收窗）；从不补报的宿主与老 DLL
保留原来的立即重画，第一键等一拍之后每键自己画（见 `docs/notes/performance.md` 第九轮）。

贴图（`cloud_ui::layered`）：`present` 用的 DIB 按 64 像素一档留容量、放 `thread_local` 里复用（预编辑行每键
多一个字母、窗口宽度几乎每键都变，`CreateDIBSection` 一次 2–5 ms），像素逐行换色写进容量行距（`swap_rb_rows`），
`UpdateLayeredWindow` 只贴左上角这一帧的大小；窗口已经可见时不再每帧 `ShowWindow`（见第十轮）。

候选窗显示期间 **Caps Lock 临时当退格**（`server/src/ui/caps_lock.rs`，`[input] caps_lock_as_backspace`，缺省关）：
`WH_KEYBOARD_LL` 装在跑消息循环的 UI 线程上，`UiCommand::Show` / `Hide` 时装 / 卸钩子（只在候选窗开着且设置打开时存在，
不组句时完全不拦系统按键）。
系统在按键消息送到 TSF 之前就翻了大写状态，TSF 的 `OnTestKeyDown` 里吃掉 `VK_CAPITAL` 也拦不住，
所以低级钩子返回 1 才不会切换；命中后 `SendInput` 注入 `VK_BACK`，退格仍走 TSF → Server 那条链路
（行内拼音与候选一起更新）。钩子还要求前台窗口与候选窗弹出时一致，切到别的程序后不误吞。
TSF 的 `clear_caps_lock` 补发的是**扫描码 0 的注入 Caps Lock**，钩子放行，避免“Caps 亮着时单击 Shift 解锁”
变成退格；`Shift` / `Ctrl` / `Alt` / `Win` 按着时也放行。普通权限的钩子看不到提权窗口里的按键（UIPI），
游戏 / 反作弊也可能屏蔽，装不上时只记日志、不影响候选窗。

**两个模板**（都是从 `general_window` 那一个拆出来的；模板只给“某一类窗口”共用，本身不是窗口）：

- **独立窗口模板**（`crates/cloud-ui/src/independent_window_template/`，`IndependentWindowTemplate`）：注册窗口类 + 建一块
  **分层、不抢焦点**的弹出窗（`WS_EX_LAYERED | TOOLWINDOW | NOACTIVATE`，纯展示的再加 `TRANSPARENT`），
  置顶缺省关，建好后 `set_top_most(true)` 才进 topmost band（`SetWindowPos(HWND_TOPMOST)`，撤销用 `HWND_NOTOPMOST`）；
  并且**管名下的资产**（`Assets`）：宿主建好自己那块窗之后 `assets_mut().add(...)`，`Drop` 里**先** `assets.retire()`
  **再** `DestroyWindow` 自己 —— 资产的寿命就落在这段区间里。候选窗口、悬浮工具栏、状态切换提示都用它建窗，
  各自只留窗口过程与业务状态。**焦点**（`focused()`）也在这层：焦点缺省在自己身上，被指定给名下的资产后
  窗口过程里接鼠标的地方要按它让位；模板实现 `DesignatedAssetToGetFocus`（`designate_focus(name)` /
  `return_focus_to_owner` / `focus`，指定时自己**失焦** `unfocusing`、收回时**聚焦** `focusing`，两边都落到
  `sync_input()` 上：`cloud_ui::window::set_mouse_transparent` + 命中测试），所以**每块独立窗口都有**这个特性
  （见下“辅助窗口”那条）。
- **辅助窗口模板**（`crates/cloud-ui/src/auxiliary_window_template/`，`AuxiliaryWindowTemplate`）：给资产用的那块**分层面板** ——
  主题背景 + 圆角 + 阴影都出在一张预乘 RGBA 位图里，`cloud_ui::layered::present` 换成 BGRA 后
  `UpdateLayeredWindow` 一次贴上，窗口过程**不处理 `WM_PAINT`**。
  画什么由 `Content` 三选一：`Empty`（空面板）/ `KeyMap`（键位映射参考，`set_key_map`）/ `Document`
  （脚本内容，`set_document`，出图走 `Painter::render_document`，同时把每个元素的命中框（点）与
  `scale` / 阴影留白记在模板里给鼠标事件用）。三个属性 **宽 / 高 / 间隙**（`AuxiliaryWindowSpec`，物理像素）
  由 `set_spec` 设；没设过时：键位映射参考按版面自己定尺寸（高度按 `key_map_height`：竖排取宿主现在的内容高度、
  横排取“装 9 个候选项”那档，两者都不低于 316 物理像素），文档内容按 `Document` 自己的尺寸，空面板才按宿主形状算默认；
  `set_shadow` 开关阴影，`show` 按“位置 / 尺寸 / 版面版本 / 渲染器代号”判重，没变就不重贴。
  置顶同样缺省关（`set_top_most` 显式开），脚本窗口建好后会自己开；
  **焦点**：`new(painter, able_to_get_focus)`、`set_focused` 开关鼠标穿透（`WS_EX_TRANSPARENT`，命中测试读同一个位），
  没声明过的不接输入（记一条日志）。**鼠标**：`set_events` 装一个出口（脚本辅助窗口用），窗口过程把
  `WM_MOUSEMOVE` / `WM_MOUSELEAVE` / 左右键抬起变成 `PanelEvent`（内容区点坐标 + 1 起的命中元素；悬停只在换元素时派）；
  模板用 `thread_local` 的 `REGISTRY`（HWND → `Weak<AuxiliaryWindowTemplate>`，`attach` 登记）在窗口过程里找回自己。

**窗口的两类**（`server/src/ui/`）—— **规则见 [`docs/design/windows.md`](../design/windows.md)**（两类窗口、
所有者唯一且不转移、桥接 bridging、**焦点 focus**、资产克隆与资产窃取、**渲染 rendering**）。
这里只记实现落点：

- **独立窗口**（`independent window`）：候选窗口（`apps/windows/server/src/ui/candidates/`）、悬浮工具栏
  （`apps/windows/server/src/ui/status/`）、状态切换提示（`apps/windows/server/src/ui/status_tip/`）、
  脚本窗口（已迁到 CloudUI 宿主线程 `apps/windows/server/src/ui/script_host/`）—— 各有一块自己的窗与**自己的生命周期**；创建并显示后
  **总是具备焦点**。焦点不在自己身上时整块让开：自己那块窗鼠标穿透（`cloud_ui::window::set_mouse_transparent` 动
  `WS_EX_TRANSPARENT` 一个位），候选窗口的窗口过程在 `WM_NCHITTEST` 里另按 `CandidateWindow::focused()`
  （= 模板的 `focused()`）回 `HTTRANSPARENT`（点不着、滚轮也不是它的），缺省照常 `HTCLIENT`。宿主收起资产走
  `template.hide_assets()`（先让资产表自动归还焦点，再把自己那块窗的鼠标开关回位）。
- **辅助窗口**（`auxiliary window`）：挂在某块独立窗口上的辅助信息 / 提示窗口，是宿主的**资产**；
  这一层在 `crates/cloud-ui/src/auxiliary/`（`Asset` 资产 trait、`Assets` 宿主名下的资产表、`Bridge` 桥、`Host` 宿主形状、
  `Focus` 焦点在谁身上、`DesignatedAssetToGetFocus` 指定资产获取焦点的 trait）。
  宿主先建好自己那块窗再 `Assets::add`；`Drop` 里先 `Assets::retire` 再 `DestroyWindow` 自己
  （这段顺序由独立窗口模板保证）；显示 / 隐藏由宿主驱动（`Asset::sync` 里经 `Bridge` 向宿主要几何与开关）。
  `Assets::retire_named(name)` 是脚本 `close` 一件资产用的“放掉这一件”：不在焦点上就只删掉，
  焦点在它身上就归还给所有者、在后面的姊妹资产身上就把下标前移（`ScriptWindow::retire_asset` 之后补一次
  `focusing()` 让宿主的鼠标开关跟上）。
- **脚本窗口（历史实现，2026-12-14 已删除）**（原 `crates/cloudime-ui/src/script_window/`）：Lua `cloudime.window.*` 建出来的两类窗口。`ScriptWindows` 是 UI 线程上的
  管理器（`windows` / `auxiliaries` 两张表 + 共用 `SharedPainter` + 一个 `Arc<dyn Fn(ScriptWindowEvent)>` 出口）；
  `ScriptWindow` 用独立窗口模板 + `Document`（`Painter::render_document` 出图）、`ScriptAuxiliary` 用辅助窗口
  模板并作为宿主资产（`AssetHandle` 包一层 `Rc`，管理器和资产表各持一份）。脚本的请求由 Server 在每次派发后
  经 `UiCommand::ScriptWindow` 送上来（历史实现是 `Router::flush_script_windows`；当前主脚本线程 / 后台 worker 结果
  都由 `forward_script_windows` 转发，`startup` 早于输出端就存在 `pending_script_windows` 里补发）；鼠标事件反向走 `ScriptWindowEvents` → `Work::ScriptWindow` →
  `Router::handle_script_window_event` 派 `window` 事件（不受 `trigger_condition` 限制）。窗口过程用
  `thread_local` 的 `REGISTRY`（HWND → `Weak<ScriptWindow>`）找回状态；坐标从客户区减掉阴影留白再除 `scale`
  换成点；悬停只在换元素时派。**命中按形状**（2026-10-17）：`RenderedDocument.hits` 是 `Vec<Option<HitShape>>`
  （`Rect` / `RoundRect` / `Circle` / `Segment` / `Path`），路径命中用扁平化后的轮廓做**非零环绕**判定
  （`document::path_contours`，二次 / 三次贝塞尔按 0.25 点递归细分）—— 文字 / 图像 / SVG 仍是外框。
  **拖动**：`WM_LBUTTONDOWN` 记起点、`SetCapture`；`WM_MOUSEMOVE` 超过 4 像素就 `SetWindowPos` 挪整块窗
  （`position` 跟着改、名下资产 `sync` 重摆），抬起时拖过就不派 `click`；`WM_CAPTURECHANGED` 清拖动状态。
  **滚轮**：`WM_MOUSEWHEEL` 的 `lparam` 是**屏幕**坐标，先 `ScreenToClient` 再派 `wheel`（`delta` 在 `wparam` 高 16 位）。
  **键盘焦点**：左键按下 / `win:focus()` 发一个 `focus` 事件，收起 / `close` / `focus(false)` 发 `blur`；
  `Router` 记 `focused_script_window`，`key` 载荷据此多带 `window` / `window_id`（窗口不抢系统焦点，
  能收到哪些键由清单 `combination_modifiers` + `keys` 决定）。**混合 DPI**：`show` 的点坐标先按当前 DPI 猜落点、
  问目标显示器 DPI 再重算（`resolve_point`，最多迭代两次），签名里带 DPI，拖到另一块屏后
  `refresh_after_move` 按新 DPI 重画。
  `interactive` 映射到模板的 `transparent`，辅助窗口的 `interactive` 只是 `able_to_get_focus`，真要接鼠标
  得脚本 `aux:focus(true)` 走所有者指定。**窗口外观归脚本**：`create{ background = false }` 让
  `Renderer::render_document` 跳过面板底色 / 圆角的填充（`panel_canvas` 的 `background` 参数），
  内容区保持透明，脚本用一整块圆角 `rect` 等元素自己画背景；阴影按 `shadow` 走同一套通用阴影层
  （也可以再关掉，连阴影都不画）。随包的 `Scripts/test-caret-window/test-caret-window.lua` 就是这么画的
  （`background = false` / `shadow = false`，关闭按钮的悬停换色也全在 Lua 里），
  对应的行为测试在 `crates/cloudime-script/tests/caret_window_script.rs`，`runtime.rs` 只留宿主 API。
- **脚本窗口宿主（2026-12-13 起）**：Server 不再把 Lua `cloudime.window.*` 的独立窗口 / 辅助窗口请求送进
  `cloudime_ui::script_window`；`Router::set_script_window_sink` 装的是
  `apps/windows/server/src/ui/script_host/ScriptHostHandle`，专用线程跑
  `cloud_ui::run_host` 的消息循环，用 `AppHost::open_window` 建 `CloudUIAppWindow`。
  已接生命周期、AppLayout / 数据绑定、文本 / 列表 API、控件事件、辅助窗口（贴宿主右侧 / 置顶 /
  随宿主关闭）；窗口事件回 `clicked` / `text_changed` / `selected_index_changed` / `value_changed` /
  `focused` / `unfocused` / `key_pressed`。`CalendarChanged` / `ColorChanged` / `FontChanged` 映射到
  `value_changed` 并带 `event.date` / `event.color` / `event.font`；`TextPreedit` /
  `ActivePanelChanged` / `ActivePanelLayerChanged` / `ControlActivated` 不转发。同步消息 / 文本输入对话框
  也由宿主转成窗口级 `WindowUpdate`，在所有者 `Application::update` 的当前窗口上下文里调 CloudUI dialog
  并回信。脚本窗口的 `WindowOptions::icon` 统一设为 `WindowIcon::Resource(1)`（Server exe 的 `cloudime.ico`，
  与设置窗口一致），任务栏缩略图左上角据此显示约 16px 的小图标。
  仅 AppLayout 窗口请求保留，旧 `script_window` 代码已于 2026-12-14 删除，启动失败时由
  `NoopScriptWindowSink` 丢弃请求。窗口请求 / 事件自带 `script_instance` 归属，`script_pool` 在工人线程维护
  窗口归属并把 `window` 事件派回对应脚本实例（后台实例退场后窗口归属保留到关窗）。
  **层级**：独立脚本窗口用 CloudUI 普通顶层窗口（`top_most = false`），只有辅助窗口置顶；文本编辑直接由
  AppLayout 自绘，不再另建 topmost 文本宿主窗。旧 `cloudime-ui::script_window` 的文本宿主和脚本主窗口都在
  topmost 层，且 `sync_text_edits` 每帧 `edit.host.raise()`，会压住同样置顶的候选窗；随旧栈删除后根因已消失，
  候选窗无需额外改动。`AppLayout` 窗口不让候选窗被遮挡的约束由 `script_host` 的回归测试盯着。
- **区域**（`region`，2026-10-17，旧脚本窗口 API 已于 2026-12-14 随 v1 元素表删除，下面脚本侧描述仅作历史）：窗口内容里可以被鼠标**点击 / 拖拽**的范围，数据在
  `cloud_ui_render::document::Region`（名字 / `HitShape` / `draggable` + 合并 / 剪除形状），命中在
  `cloud_ui::region::hit`（后写的盖住先写的）。形状不限于矩形：`HitShape` 支持矩形 / 圆角 / 圆 / 线段 / 路径，
  脚本 `regions` 里用 `shape = "rect" | "round_rect" | "circle" | "path"`（不写就按 `cx` / `commands` 猜）。
  `contains` 先看 `pruned`（差集）、再看原始形状与 `combined`（并集）—— 命中只做成员判断。
  **关系判断**（`contains_region` / `intersects`）另走 `i_overlay`：把形状转成多边形，依次
  `union` / `difference` / `intersect` 算出实际轮廓与面积，只贴一条边不算相交；依赖在根
  `[workspace.dependencies]`（纯 Rust，无系统库）。脚本侧 `region_contains` / `region_relation`
  查的是句柄闭包里的**区域镜像**（`set_content` / `combine_region` / `prune_region` 时同步），
  在工人线程上直接算，不往 UI 线程发请求。脚本窗口的 `set_content` 把 `regions` 存进
  `ScriptWindow.regions`，`hit_at` 同时给元素与区域、事件载荷带 `region`；`combine_region` /
  `prune_region` 走 `Request::EditRegion` 直接改内容里的区域（只改命中、不重画）；
  `begin_drag` 按命中区域的 `draggable` 决定拖不拖窗口。悬浮工具栏把渲染器给的 `cell_edges`
  变成每个图标一个 `HitShape::Rect` 区域（名字 = 当前图标名），`Placement::on_click` 用
  `region.contains` 命中（不再按 x 边界）。
- **光标位置 / 安装目录**（2026-10-17）：`cloudime.caret()` 只置一个“要位置”标记（`Runtime::caret`），
  Server 在 `KeyResult.want_caret` 里请 DLL 量一次插入点；DLL 用异步只读编辑会话
  （`com/edit/caret.rs`，`insertion_rect` 折到选区终点）量完发 `ClientMessage::Caret`，Server 按
  插入点所在显示器 DPI 把像素换成**点**、连同工作区派 `caret` 事件（`dispatch/script.rs::caret_payload`）。
  这样脚本窗口的 `show{ x, y }` 与载荷同一单位，不用自己乘 DPI。`Runtime::load` 从脚本目录上一级
  取安装目录，Server 再用 `bundled_root()` 校正；`cloudime.install_dir()` / `install_path()` 给绝对路径，
  `shared_path` / `layout_path` / `dll_path` 分别锁在**当前脚本文件夹**的 `shared` / `layouts` / `dlls`，
  `saved_path` 在该脚本的 `saved` 下自动建子目录（只收相对路径），
  `canonicalize` 后必须仍在安装目录内。`svg` 元素新增 `path`（读文件文本，最多 2 MB），配合
  `install_path` 就能直接画随包的 `Images\SVG\*.svg`，不用把 SVG 抄进 Lua。
- **主题颜色**（2026-10-17）：`Runtime::set_theme_hook` 由 Server 装（`Router::new`），
  `cloudime.get_theme()` 每次现读：钩子拿 `Router.script_theme_name`（`script_theme` 优先，否则
  `curr_theme`）→ `config::load_theme`（带文件 mtime 缓存）→ `script::theme_table` 转成
  `{ candidate, bar, tip }` 三组 `#AARRGGBB` 字符串。换主题（`switch_script_theme` / 热加载
  `apply_config`）时同步 `script_theme_name`。`get_theme()` 在加载期还没有钩子，给 `nil`。
  `create` 的 `shadow` 缺省 **true**（与候选窗同一套阴影），与 `background`（面板填充）互不影响：
  `background = false, shadow = true` 就是“脚本画底色、输入法画阴影”。
- **静态控件**（2026-10-18）：`cloud-ui-render/src/control.rs` 用元素 traits（`ControlRender` =
  `TextElement` + `SvgElement` + `ImageElement` + `LineElement` + `RectElement` + `PathElement`）
  组合出 `Label`（多段彩色）/ `TextBlock`（多行、行距）/ `StaticShape`（线 / 矩形 / 圆角矩形 / 圆 / 路径）/
  `StaticImage`（`Arc<Pixmap>`，文件或句柄）/ `Panel`（相对坐标子控件；缺省无填充，边缘
  `#FFE0E0E0`、1 点，`fill` 可选）。`Label` 缺省候选词字体，`TextBlock` 缺省序号字体。
  `TextBlock` 另有 `width` / `auto_text_wrapping` / `max_lines` / `ellipsis`：前两者为真时按 `width`
  自动折行（中文逐字、ASCII 按词，显式 `\n` 优先），`max_lines > 0` 只留前几行、`ellipsis` 控制
  最后一行是否补“…”；折行算法 `wrap_text` / `wrap_text_limited` 同时给云朵 `View` 与页面布局测量复用。
  它们落在 `Element` 的控件变体上，`draw_element` 返回 `None`（**没有命中框**，不参与 hover / click /
  `element` 编号）；面板的子控件用 `origin` 平移递归绘制。Lua 端 `set_content` 解析 `label` /
  `text_block` / `static_shape` / `static_image` / `panel`（面板嵌套上限 8 层）。
  **静态文本更新**（2026-10-18）：`Label::update_content` 接收带颜色的 `Vec<LabelRun>`（不猜颜色），
  `TextBlock::update_content` 换 `text`；`Document::update_static_content(name, StaticTextContent)` 按
  `control_names` 找路径，`label` 只接 `Runs`、`text_block` 只接 `Text`。脚本
  `win:update_content(name, content)` 走 `WindowRequest::UpdateContent`，独立窗口直接重画，辅助窗口经
  模板改文档；不重建宿主、不产生命中框。
  `cloudime.image.load` 返回的用户数据持有 `Arc<Pixmap>`，脚本丢掉后元素仍持有；文件解码在
  `image::decode_image` 里先试 tiny-skia PNG，再交给 `image` crate（BMP / JPG，只开解码特性）。
  图像句柄方法（`scale` / `rotate` / `flip` / `to_gray` / `use_path_mask`）直接换掉内部位图：
  `image::scale_image` 双线性重采样、`rotate_image` 只收 90/180/270、`flip_image`、`gray_image`
  按 BT.601、`mask_image` 用 `tiny_skia::Mask` + `Pixmap::apply_mask`（路径坐标按图片像素）。
  `static_image` 的 `w` / `h` 可省，缺省取位图尺寸。
- **扁平 SVG 按钮**（`flat_svg_button`，2026-10-18）：动态控件的第一件。`FlatSvgButton` 持
  `ButtonShape`（rect / round_rect / circle / path，路径用按钮内坐标）、SVG 文本 / 画板尺寸、
  三组 `ButtonColors` 和 `ButtonState`。`Element::FlatSvgButton` 的 `draw_element` 返回
  `hit_shape`（与背景完全一致），所以它是可交互元素；解析内容时自动把它加进 `Document.regions`
  （名字取 `name`，缺省 `flat_svg_button_N`，`drag = false`）。窗口侧 `ScriptWindow` 用
  `hover_button` / `pressed_button` 两个下标在 `WM_MOUSEMOVE` / `WM_LBUTTONDOWN` / `WM_LBUTTONUP`
  时切状态并 `repaint`（`render_and_present`），脚本不用自己跟踪 hover / press；点击仍走原来的
  `window` 事件。SVG 换图靠重新 `set_content`。`icon_size`（2026-12-13）可把图标画得比按钮小，
  缺省仍是按钮短边；设置页标题栏的 38×28 按钮 / 12 点图标就靠它。
  **事件**：`WindowAction` 新增 `MouseEnter` / `MouseLeave` / `MousePressed` / `MouseReleased` /
  `MouseClicked` / `MouseDoubleClicked`；`ScriptWindowEvent` 多了 `ctrl` / `alt` / `shift`。
  enter / leave 在 `update_hover_button` 变按钮时派；pressed / released 在按下 / 抬起派，
  pressed 总是带修饰键；clicked / double 只在无修饰键且 `moved_since_press == false` 时派，
  双击用 `Instant` + `GetDoubleClickTime` + `SM_CXDOUBLECLK` / `SM_CYDOUBLECLK` 判，第二次
  先派 clicked 再派 double。
- **文本按钮**（`text_button`，2026-10-24）：复用 `FlatSvgButton` 承载背景 / 区域 / 按下态，只把
  `text: Some(ButtonText)`，并额外带 `ButtonShadow` 与 `Option<DefaultButton>`。`w` / `h` 是最小值，
  解析时按“最宽一行 + 左右各 12、行数 × 1.25 字号 + 上下各 6”撑开；文本按实际换行符 `\n` 分行，
  每行单独量宽后居中。绘制顺序是阴影（`show_shadow = true` 才画）→ 背景 → 文本；阴影沿用
  `Shadow` 的模糊半径，偏移可配。四态颜色存在 `normal` / `hovered` / `pressed` / `disabled`
  的 `ButtonColors` 里（背景 + 文本），`enabled = false` 时强制使用 disabled 并跳过鼠标 / 键盘处理。
  `default_button` 在 `ScriptWindow::set_content` 整页收集，超过一个非空绑定就全部失效；`Enter` /
  `Esc` 先于编辑框按键处理，命中后派 `clicked` 事件并在载荷里带虚拟键码；文本按钮的鼠标单击也派
  `clicked`，扁平 SVG 按钮仍用 `mouse_clicked`。
- **文本编辑宿主**（`text_edit`，2026-12-08 起）：`control::TextEdit` / `TextBox` 仍负责背景 / 边框 /
  可选 SVG / 内部滚动条与文本区几何；真正的编辑状态在 `text_edit::SelfDrawnTextHost` 里：
  一块弹出的分层宿主窗（owner = 脚本窗 / 独立应用窗口，`WS_EX_TOOLWINDOW` 必有，`WS_EX_TOPMOST`
  由 `top_most` 决定），内部 `cloud_ui_text::Editor`，绘制走
  `view::text_edit::add_self_drawn_content`（只画文字 / 选区 / 光标）→ `Painter::render_text_field`
  （无阴影、无面板背景）→ `layered::present`。控件背景 / 边框 / 滚动条仍由主窗口文档元素画，
  宿主空白处透明。
  `sync_text_edits` 按内容区坐标 + scale 摆位；列表盒行内的编辑框额外带裁剪矩形，宿主只显示交集。
  列表滚动时宿主必须在主窗口 `UpdateLayeredWindow` **之前**按新内容摆位（`render_and_present` 先
  `rebuild_text_edits` + `sync_text_edits`，再贴主窗口）。窗口按 8 行一块更新，块内只移动宿主位置；
  换窗时按名字复用未聚焦的宿主，避免整窗销毁重建造成闪烁。
  单行文本超过编辑区时横向滚动跟随光标；插入符 500 ms 闪烁由宿主窗口计时器驱动。
  键鼠：点击命中光标（Shift 扩展、双击选词、三击全选）、拖选自动滚动、滚轮只通知所有者；
  剪贴板 / 撤销 / 重做 / 右键菜单 / IME（TSF 或 IMM32）都在宿主里处理。
  TSF 文本存储的异步改动在每个消息 / `WM_PAINT` / 光标计时器里收；按新旧文本的差异区间写回编辑框
  （保留撤销历史），类型校验拒绝时用 `sync_force` 把镜像拉回编辑框；输入法 profile 切换会重建
  TSF / IMM32 后端。
  粘贴 / 外部赋值 / IME 提交统一 `\r\n`→`\n`，单行编辑框把换行换成空格；数字模式粘贴先 trim 再整段校验。
  方向键 / Home / End / PageUp/Down 移动光标后自动把视口带上，多行同时通知滚动条刷新。
  排版按“文本版本 + 光标 + 宽度 + 字体 / 行距”缓存（`TextGeometry.layout_cache`），
  光标闪烁 / 悬停只重画不重新整形。
  `read_only` / `deselect_on_blur` / `numeric_mode`（不支持输入法）保持原语义；
  `passkey` 仍显示 `*`，但 `cloud-ui-text` 的密码类型只接受 ASCII 字母 / 数字 / 半角标点并关闭输入法
  （旧宿主是“任意文本 + 显示掩码”）；普通文本用 `RichText`，接受任意 Unicode（含 emoji / 符号）。
  `font_name` / `font_size` 生效；`font_flag`（1 加粗 / 2 斜体 / 4 下划线 / 8 删除线）也已支持：
  整形按真实字重 / 斜体选字面（`Renderer::shape_text_styled`），下划线 / 删除线由 `draw_spans` 画。
  事件契约不变：`WM_TEXT_CHANGED` / `WM_TEXT_KEY` / `WM_TEXT_FOCUS` / `WM_TEXT_SCROLL` /
  `WM_TEXT_WHEEL` / `WM_TEXT_TRIPLE_CLICK` 由脚本窗转成 Lua 事件；同一文本的重复通知用 `last_text` 去重。
  宿主也响应 `WM_GETTEXT` / `WM_GETTEXTLENGTH`，外部工具 / 自动化仍能读到当前文本。
  多行 `text_box` 的滚动范围由宿主 `scroll_info()` 给出（`max` = 内容总高度 / 宽度，`page` = 视口），
  `scroll_state` 减 `page` 后写回 `Element::TextBox.h_scroll` / `v_scroll`；拖动 / 点轨道 / 滚轮动画
  通过 `set_scroll(x, y)` 回写宿主。内部滚动条不进 `regions`。
  TSF：`text_tsf` 的 `ITextStoreACP` 把文本 / 选区 / 光标矩形桥给输入法；微软拼音走 IMM32
  （`WM_IME_COMPOSITION` + `ImmSetCompositionWindow`），数字模式不建输入法上下文。
- **JSON 布局文件**（`cloudime-script/src/layout_file.rs`，2026-10-18）：`win:load_layout(path)` 与
  `create{ layout = path }` 读 JSON 后**先转成 Lua 内容表**，再交给 `window.rs::parse_document`；
  不复制元素解析逻辑，JSON 与 Lua 的字段 / 缺省值因此始终一致。支持顶层 `width` / `height` /
  `controls`（或 `elements`）/ `regions`，根也可以直接是控件数组；`null` 转成 Lua `nil`，
  数组转 1 起序列。单文件上限 4 MB；`svg_path` / `img.path` 先按布局文件目录、再逐级向上找，
  因此 `Scripts/<脚本>/layouts` 里的布局能引用安装根目录的 `Images/...`。
  **每个控件必须有 `name`**（英文字母开头、只含字母 / 数字 / 下划线、最长 255、布局内大小写敏感
  唯一、不能是 Rust 关键字）；名字收集进 `Document.control_names`，窗口事件载荷新增 `control`
  （`ScriptWindowEvent.control`），独立窗口和辅助窗口都按命中根元素查它。
  动态控件 / `regions` 的 `events = { 动作名 = 处理器名 }` 解析成 `Region.handlers`；动作名用
  `WindowAction::from_name` 校验。窗口事件载荷另有 `handler`（`ScriptWindowEvent.handler`）；
  没声明 `events` 时为 `nil`，旧脚本不受影响。静态元素上写 `events` 会报错（它没有自动命中框），
  要接事件请显式加 `regions`。
- **滚动条**（`hscroll_bar` / `vscroll_bar`，2026-10-18）：`control::ScrollBar` 是背景胶囊 +
  滑块胶囊；背景形状就是自动区域，`Region` 的 `drag = false`，避免按住时拖动整窗。`w` / `h`
  都可省、缺省 8（水平条通常只写长度 `w`，垂直条只写高度 `h`）。值域
  `value/min/max` 为 u64（缺省 0/0/100），`step` 为 u64（缺省 1，解析时拒绝 0）；值解析时夹取。
  滑块长度 `track/4`（至少一个厚度），`thumb_rect` / `value_at` 共用同一套几何；`ScriptWindow` 用
  `ScrollDrag` 保存按下点相对滑块的偏移，拖滑块更新值并 `SetCapture`；点非滑块区域按左/上减、
  右/下加一个 `step`；滚轮同理（向上减、向下加）并吞掉滚轮。拖拽外的改值用
  `ScrollAnimation` + 16 ms 定时器做约 140 ms ease-out，拖动则立即跟手；值变化派
  `value_changed`（`ScriptWindowEvent.value`），布局事件名 `value_changed` / `on_value_changed`
  归一。渲染器 `Element::ScrollBar` 画两段 `round_rect`；不写颜色时背景 `#FFC8C8C8`、滑块
  `#FF888888`，与 `text_box` 内部滚动条共用同一组缺省值（不再取主题 `badge` / `highlight`）。
  当前只支持顶层滚动条，面板里的滚动条还没有命中 / 拖动宿主。
- **焦点**（`auxiliary/mod.rs` 的 `Focus`、`auxiliary_window_template` 的 `set_focused`）：一组（独立窗口 +
  名下资产）里**任何时刻恰好一个**持有者，状态存在 `Assets` 里（`Cell<Focus>`），缺省 `Focus::Owner`。
  `Asset::name`（同一所有者名下唯一，`Assets::add` 里 `debug_assert` 查重）是**跨资产指认**用的名字 ——
  `Assets::designate_focus(name)` 按它认目标、`Assets::index_of` 也是它；名字返回 `&str` 而不是
  `&'static str`（脚本建的资产名字是运行期起的 `script-<id>`）。`Asset::able_to_get_focus`（缺省
  `false`）是**创建时**声明的“允许获取焦点”，没声明的 / 没这个名字的都返回 `false`；`return_focus_to_owner()`
  收回。换人时老的收 `unfocusing()`（**失焦**）、新的收 `focusing()`（**聚焦**），`move_focus` 里记一条
  `debug` 日志（`describe` 把持有者说成“所有者”或名字）—— 资产靠这两条通知开关自己的鼠标穿透（辅助窗口模板
  里只动 `WS_EX_TRANSPARENT` 一个位，命中测试读同一个位）。**同一所有者的两件资产之间转手经桥接**：
  `Bridge::designate_focus(name)` 由资产委托所有者去办（A1 → 桥 → A → A2），`Bridge::return_focus_to_owner()`
  是把焦点交还给所有者。**自动归还**两条：`Assets::hide`（收起）与 `Assets::retire`（生命周期末），都是
  “先归还再收起 / 放掉”；`Assets::sync` 里有一句 `debug_assert` 复核“焦点只可能落在所有者、或一件声明过的
  资产上”。⚠️ 这是**逻辑焦点**，谁都不去抢系统的 `SetFocus`（窗口全是 `WS_EX_NOACTIVATE`，抢了会把用户正在
  打字的应用弄丢）。生产调用方从 2026-10-17 起是脚本窗口（`aux:focus(true/false)` 经
  `DesignatedAssetToGetFocus`）；`Bridge::designate_focus` / `Bridge::return_focus_to_owner` 仍留给“资产自己
  要求转手”那类用法。
  **收资产不动焦点**：`Assets::add` 只往 `items` 里塞、不碰 `focus` —— 新来的哪怕声明了 `able_to_get_focus`
  也得所有者**指定**才拿得到；**资产克隆 / 窃取**（§5.1 / §5.2）来的就是这条路：特性跟原件一样（克隆件 /
  窃取件自带自己的 `able_to_get_focus`），焦点还留在所有者或姊妹资产身上。两边差别在原件：窃取时原件
  被销毁、它那一组销毁前按“生命周期末”自动归还焦点；克隆则原件与它那一组**一点不动**。
  **模态资产禁止克隆 / 窃取**：来源侧 `Assets::ensure_cloneable` 先查模态，命中直接 panic（不是返回失败），
  之后才看 `Asset::as_clonable`；`clone_asset` 原件不动，`steal_asset` 克隆成功后才 `retire_named` 原件。
- **渲染**（`docs/design/windows.md` §6）：元素各是一条 trait（`cloud-ui-render`）—— `elements` 里六条
  （`TextElement` / `SvgElement` / `ImageElement` / `LineElement` / `RectElement` / `PathElement`），实现是
  `Render`（离屏位图 + 共享字形管线，`measure` 也走它）。（曾经还有一份 GDI + GDI+ 的 `Paint`，2026-10-17 试完删了；
  那版在 git 历史里。）
  **内容裁剪**：`Canvas::set_clip` 把内容区（不含阴影留白）设成裁剪矩形；`fill_rect` / `fill_path` /
  `stroke_path` / 图像走 tiny-skia `Mask`，字形 / 位图混合走逐像素边界，所以超出窗口内容区的文字、路径、
  SVG、图像都不会显示；阴影和背景在设裁剪之前画，不受影响。
  **两处缓存**（2026-10-17）：① **阴影层缓存** —— 阴影只跟尺寸 / 圆角 / 模糊 / 偏移 / 颜色 / 缩放有关，跟内容无关，
  `Renderer` 按这个 key 留最多 4 份已经算好的 `Pixmap`（候选窗 / 键位映射 / 状态条 / 提示各一份），命中就整块
  `copy_from_slice`（`Render::blit`，目标这时还是空的）；没缓存时每帧要 3 遍盒式模糊 + 整画布混合，200% 缩放下
  一次 10.4ms、占整帧九成，缓存后 11.3ms → 0.74ms。② **量宽缓存** —— `TextPainter::measure` 把
  (文字, 字族, 字号, 行高, 斜体) → 宽度存进 `HashMap`（512 条封顶），布局阶段同一段字一次出帧会被量两三遍，
  命中后 `measure_frame` 35µs → 1.2µs，整帧内容再省 ~20%。
  **两处热路径**：③ **贴图前换通道**（`cloud_ui::layered::swap_rb`）—— RGBA → BGRA 只是每组 4 字节换 R / B，
  改成字节切片 + **SSSE3**（16 字节一组 shuffle，没有就标量），640×600@200% 那块 1.46MB 从 0.46ms 降到 0.06ms；
  ④ **字形合成**（`Canvas::blend_mask`）—— 按覆盖率把颜色预乘成 256 项表（每像素少 4 次乘法）、矩形先裁到画布内、
  再按行切片（不再每像素判边界）；9 行候选整帧 551µs → 501µs。
  窗口里只准经这些 trait 画。自绘的几个窗口**一律用渲染** —— 渲染器把一整帧出成预乘 RGBA 位图
  （就是那块**内存区域**）→ `cloud_ui::layered::present` 换通道 → `UpdateLayeredWindow(ULW_ALPHA)` **整块一次**贴上。
  窗口过程**不处理 `WM_PAINT`**、窗口类**不设 `hbrBackground`**、不调 `InvalidateRect`，所以没有“刷新把画布
  擦掉”的时机：贴上去的那一帧一直在，要变只能**再贴一帧**（重新出图）或**销毁窗口**。**能画的元素**：`text`（字形管线）/ `svg`（`svg.rs`：usvg + resvg 光栅化）/ `img`
  （`image.rs`：PNG 从文件或文件句柄读 + 解码 + 按目标矩形双线性缩放）/ `line`（细矩形或细长填充路径）/
  `rect`（含圆角矩形与圆：`fill_round_rect`，圆 = 半径取半边长）/ `path`（`fill_path`，tiny-skia 的路径）。

**辅助窗口**（资产模型在 `crates/cloud-ui/src/auxiliary/`，候选窗口的键位映射参考在
`apps/windows/server/src/ui/key_map/`）：眼下只一件资产 —— **键位映射参考**（`key_map/`，`KeyMapWindow`）：
用**辅助窗口模板**搭的实窗（分层面板：阴影 / 圆角 / 内容一张位图），
把当前方案的键位映射画成一张**键盘**给新手对着敲
（版面由 `input_schemes::key_map_layout()` 按当前方案生成 —— 三排格子 + 零声母表，经 `CandidateSink::set_auxiliary`
送到候选窗口、再落到资产上）。宿主是**候选窗口**（它实现 `Bridge`）：`CandidateWindow` 里 `assets_on` + `template.assets()`，
`show` 里 `sync_assets`（经桥驱动资产）、`hide` 里收起资产并把开关归零；窗口与资产的销毁都交给独立窗口模板。
它**没**声明 `able_to_get_focus`（建它的时候传的是 `AuxiliaryWindowTemplate::new(painter, false)`，
`KeyMapWindow::able_to_get_focus` 读的就是模板那份），所以这一组一直由候选窗口持有焦点；
将来要它接鼠标 / 键盘时把那个 `false` 改成 `true`，再由宿主 `designate_focus` 指定给它。
`Ctrl+F1` 那条路由 UI 线程递给候选窗口（`toggle_assets`）。
u 模式复用同一件资产，但走 `CandidateSink::set_symbol_aux(Option<KeyMapLayout>)`：`Some` 时临时显示四排符号格子
（从 52 逻辑点起算，再按 `MIN_KEY_MAP_HEIGHT` 316 物理像素补足最小高度、不跟候选窗同高），`None` 时收起并恢复
用户配置的键位映射参考；`symbol_assets_on` 与 `assets_on` 取或，两套开关互不影响。支持中英混输时进入 u 模式
先是字母输入（`UModeKind::Letter`，不显示资产），`Space` 切符号输入；没有混输时直接符号输入。
`Space` 在符号输入里切回字母输入；字母输入里只有拼音串还停在单个 `u` 时 Space 才切符号，出现别的字母后 Space
恢复普通选词 / 上屏。u 模式另有 `UModeKind::Chaizi`（`u@`）和 `UModeKind::Unicode`（`u#`）：裸 `u` 后紧跟
`@` / `#` 进入；无混输直接进 `Symbol` 时用 `UMode::fresh_prefix` 只把进入后的第一个非修饰键留给 `@` / `#`
入口，单独的 Shift 等修饰键不算；进入 / 退出输入态都调 `update_u_aux` 收起或恢复符号窗口，`recompose` 在查
Engine 之前走输入态分支生成 `u@body` / `u#body` 预编辑与候选（`chaizi::lookup(body, 50)` / `unicode_code_point`；
`CandidateKind::Shortcut`、空 `syllables`，`display = "字 提示"` + `reading = 提示`），上屏走
`Engine::commit_without_retraction`。拆字态字母转小写、`'` 保留、数字选当前页候选、方向键 / 翻页键移动 / 翻页；
码点态十进制数字、`0` 后的 `x` / `X` 与十六进制字母始终追加码点串（十进制最多 8 位、十六进制最多 8 位）；
两种都支持 `Space` / `Enter` 上屏、`Backspace` 删查询串（删空后再按一次
退回字母 / 符号态）、`Esc` 清空。u 模式的提示全部走说明窗口（`ui::v_mode::VModeHelpWindow`，与 V 模式 / 高级计算
的说明共用同一件辅助窗口资产）：`Router::u_help_mode` 在裸 `u` 字母输入 / `u@` / `u#` 时分别给出
`UModeHelp::Letter` / `Chaizi` / `Unicode`，常规候选窗经 `CandidateSink::set_u_mode_help`（`UiCommand::UModeHelp`）
更新并重画说明窗口；帧里的 `Frame.v_help` 也由 `Router::help_panel` 按“u 模式 → 高级计算 → V 模式”取同一份
`help_content` 下发，TSF 特殊候选窗把它并到右侧。三页标题都是“U模式”：裸 `u` 页是
“按空格进入快速符号输入”“按Tab打开特殊字符输入器”，再加 `u@` 拆字（例 `u@mumu` → 林）与 `u#` 码点
（例 `u#20113` / `u#0x4e91` → 云）两行介绍；`u@` 页是“输入笔画（横和提h / 竖和竖勾s / 撇p / 捺和点n / 折z），如“u@hhzn””与
“输入部件，如“u@ji'mu””两行，`u#` 页是“输入十进制或 0x 十六进制 Unicode 码点，空格上屏”；
出现别的字母或进入符号输入后自动收起。提示不再走 `Frame.hints` /
`hide_page`，候选窗页码照常显示；`Tab` 走 `CandidateSink::open_special_symbols` 让 UI 线程起
`SpecialSymbolsInserter.exe`（`UiCommand::OpenSpecialSymbols`），同时 `exit_u_mode()` 清空组句并退出 u 模式，
空帧让候选窗销毁收掉。符号输入状态仍显示“按空格退出符号输入”
（支持混输时，在候选窗 Tip 里）。
反向竖排（候选窗在光标上方 + 自动反向）时，u 模式的 UP / DOWN 也跟着列表方向翻过来
（`candidates.reversed_vertical()`，和普通候选导航同一套判断）。
符号格子左下角始终留一行
`KeyMapLayout::footer`（假名 / 西里尔提示或空行），正常符号画在格子下方、Shift 符号画在上方；键帽与符号表在
`server/src/dispatch/u_mode/mapping.rs`。`KeyMapLayout::fallback_family` 由 `Router::update_u_aux` 按分类填：假名用
`[candidate] japanese_font`，其余用 `symbol_font`；假名同时置 `fallback_first`（固定优先日文字体）。
`TextPainter::supports_char` 用 fontdb 的 `Query` 定位字族，再查该字体的 cmap
（`font.as_swash().charmap().map(ch) != 0`，按字族 + 字符缓存；不把系统回退算进来），
`draw_key_cap` 根据它与 `fallback_first` 决定用主字体还是补充字体。`Painter` 把这两个字族也加进字体库；
符号窗口显式换样式，别的文本仍走 cosmic-text 的普通回退链。`Ctrl+Alt+U` / `V` 在两种方案下都可用；非全拼 v 模式由
`Engine::start_expression` 强制表达式前缀，`query_inner` 在强制状态跳过双拼查询。
⚠️ `auxiliary_toggle` / `set_auxiliary` / `set_symbol_aux` 必须写在 `impl CandidateSink for UiHandle` 里：Router 拿的是
`Box<dyn CandidateSink>`，写成固有方法会落到 trait 的**空默认体**上（真机踩过，有回归测试盯着）。
显示方式与组合键在双键拼音的 `use_input_scheme.cfg` / 形码顶层目录的 `config.toml` 的 `key_map_reference`（`off` / `hotkey` / `always`）与 `key_map_hotkey`
（`RouterConfig::from` 从对应当前方案目录读，热加载跟着刷新；`always` 经 `CandidateSink::set_auxiliary_mode` 告诉候选窗口，
它每次 `show` 就把资产带上）。`hotkey` 那种方式下组句里按配置的那套组合键切（`Router::key_map_reference`，
**精确匹配**修饰键位图 + 虚拟键码）；`Ctrl+Alt` / `Alt+Shift` 那两套平时 DLL 不往 Server 送，所以 Server 把当前这套
随 `InputSettings::key_map_modifiers` / `key_map_key` 下发，DLL 在组句里专程送这一个键（见 `eats_key`）。

**以词定字模式**（`server/src/dispatch/word_locate.rs`）：候选窗口显示（组句）时按 `Ctrl + 主键盘 /`
（`VK_OEM_2` + `Ctrl`，不带 Alt / Win / Shift）进入 / 退出，`Esc` 直接 `Engine::clear` 并关整个候选窗。
`Router::word_locate: Option<WordLocate>` 保存拆分后的单字 `Candidate`（只取当前高亮候选
`layout.candidate(self.highlight)`，其文本非空且全是汉字、并且至少两个字才算可进入的纯中文词，按首次出现顺序去重）、进入时的
`preedit` / `cursor`；`recompose` 开头走 `recompose_word_locate` 分支，
不改 Engine 原拼音组句。数字键（含鼠标 `commit_index`）经 `quick_commit_candidate` 调 `Engine::commit_symbol`
直接上屏单字、不记学习、候选窗保留；`PageUp/PageDown` 与方向键翻页 / 移高亮；`Space` 在 `smart_symbols`
开着时走 `start_smart_space` / `release_smart_space`（`release_smart_space` 的 `handle_key_up` 路径与普通空格一致），
关着时 `commit_plain_space` 直接出空格；`Backspace` / `Delete` 设 `delete_before = 1` / `delete_after = 1`，
`Enter` 经 `commit_symbol("\r\n")` 提交 `\r\n`，三者都不消耗原拼音、候选窗保留（`ui::caps_lock` 注入的 `VK_BACK`
也走同一条路）；标点键复用 `apply_punctuation`，`Passthrough` 也转成显式 `Changed(Some(c))`，
窗口不关；其它字母 / 功能键吞掉，其它 Ctrl 组合 Passthrough。以词定字模式期间 `composed::raw_frame` 把下发的
`preedit` 置空、`cursor` 归零，`current_frame` / `self_drawn_frame` 跳过翻译 Tip，`decorate_frame` 再清
`tip` / `online` 并设 `frame.tip_label = "以词定字模式"`、`frame.hints = ["按Ctrl+主键盘/关闭", "按Escape退出输入"]`，
鼠标右键（`Translate`）与中键（`Speak`）在 `handle_candidate_event` 里直接忽略；原拼音仍在
`Composed` / `WordLocate` 里，退出恢复。TSF 侧空 `preedit` 让 `apply` 调 `end_composition` 收掉目标窗口
行内组句，但 `set_composing(!frame.is_empty())` 因候选仍在仍为真，继续吃键并用 `InsertTextAtSelection` 上屏单字。
`Shared::hides_inline_preedit` 识别“组句里 `preedit` 空、候选非空”：`key_sink` 的 `smart_space_key_for` 据此把
空格按未组句处理，按下记 `SpaceHold`、松开转 `KeyUp` 让 Server 走 `release_smart_space`，否则智能符号不生效。
`Frame.tip_label` 由 Server 自绘窗换 `Tone::CandidateText`（候选项文本色）、TSF 内绘窗换 `TipTone::Text`（`style.text`）；
CloudUI 的 `candidate_layout` / 横排 / 矩阵宽度与 TSF `base_content` 都会把标签与 `hints` 最长行算进去（上限 420 点），
避免额外内容被截断。
`candidates` 的来源角标与 `note_displayed` 在该模式跳过，`reset_composition` / `recompose` 空组句清掉状态；
`Ctrl+主键盘 /` 列入 `cloudime_script::is_reserved_combination` 与 `reserved_combo`，且 `word_locate` 开着时脚本不派发；
TSF 组句里的 `Ctrl + /` 本来就走 `ctrl_combo`。TSF `forward_key` 对“已吃键、帧与上一帧完全相同、无上屏 /
光标位移 / 删字”的回包置 `Next::Document.skip_update`，跳过编辑会话（不 `report_caret`），所以以词定字模式里的
无效按键（字母、超出候选索引的数字）不会带动候选窗位置。

**i 模式**（`server/src/dispatch/i_mode/`）：全拼空组句按 `i`、或 `Ctrl+Alt+I` 进（双拼的 `i` 是声母，只走
`Ctrl+Alt+I`）；`set_i_mode` 统一切换 `Router::i_mode`，双拼 / 形码进入时把键位映射参考设为 `Off`、退出时恢复配置；全拼没有这套映射参考，不碰它。
`recompose_i_mode` 在缓冲区只有 `i` 时只用 `Runtime::script_infos()` 里 `i_mode = true` 的脚本
（`manual` 恒真；带修饰键的组合键脚本看清单 `show_in_i_mode`；自动触发脚本恒假），按脚本文件夹名顺序生成候选（`text = 文件夹名`、
`display = 清单 name`，`CandidateKind::Shortcut`，候选角标在 `candidate_badges` 里特判成空），超过一个字母且开了
中英混输时改调 `Engine::query_english_words()` 只出英文词。按键在 `i_mode_key`：空格运行高亮脚本、Enter
`take_raw()` 上屏 `i`、Esc 清组句，数字按页内下标直接运行；`Ctrl+数字` 把 `description` 写进候选窗的 `online`
那一行，`Alt+数字` 用记事本打开 Lua 和源码里引用的 JSON，`Shift+数字` 同样运行脚本。运行走
`Runtime::dispatch_to_script(file, "manual", …)`（`ScriptInfo` / `Manifest.file` 记住文件名）；无论有没有
`commit`，`finish_i_mode` 都清组句并收起候选窗口（只清输入法组句，脚本自己的独立窗口不动）。
**单实例规则**：`spawn_manual_script` 先查 `ScriptPool::has_running_folder(id)`；已有主实例时直接调 `run_manual_script` 复用它，
不再多开。只有找不到任何运行实例时才走下面的后台 worker 兜底路径：先在工人线程分配实例、登记命令通道，再提交到
`ScriptWorkerPool`（线程数按 `[script] worker_threads`、忙时排队、空闲复用）；worker 线程用 `Runtime::load_file_instance` 建独立 Lua 状态，
窗口编号通过 `Runtime::set_window_id_allocator` 接进程级高号段计数器（从 `0x4000_0000` 起逐个递增，所有后台实例共用，不和主运行时从 1 起的
编号相撞，也不按实例分固定块）。worker 跑完初始事件后持续循环：建过窗口的实例在最后一个窗口关闭时结束（即使登记了
`cloudime.every`，记事本这类关窗后不能继续占 worker）；从不建窗口的纯后台实例由定时器 / 挂起请求维持，
二者都没有时结束；另外加载失败、panic、`Shutdown` 也会结束。每拍结果经 mpsc 回工人线程、由
`poll_background_scripts` 在 `tick` 里落地。
`dispatch/script_pool.rs::ScriptPool` 登记主运行时脚本与后台实例的 `ScriptInstanceId -> 实例信息`（含命令
通道）并维护 `window -> ScriptInstanceId` 归属；`ScriptPool::drop` 给后台 worker 发 `Shutdown`。
`window` 事件按归属回派：后台实例发 `ScriptWorkerCommand::WindowEvent` 给对应 worker（由 worker 在自己的 Lua
状态里拼载荷、派发并回传窗口请求），主运行时仍走原同步路径。
后台副本自己的脚本窗口拿到焦点时，`script_actions` 按 `window_owner` 找到**仍在跑的后台实例**，
`ScriptWorkerCommand::KeyEvent` 带载荷字段与回信通道同步等 worker 的 `WorkerReply`（`Router::script_sync_timeout`，缺省 2 秒；
超时后 worker 丢弃这一拍结果并回滚新建窗口记录，避免和主运行时副本重复落地 / 建窗）；主运行时用 `dispatch_except_script` 跳过同文件夹副本，
其余脚本照常合并动作，后台回复里的窗口请求再走同一份 `forward_script_windows` 转 UI。先把命令真正送进 worker 才跳过主副本：
worker 已退出 / 通道断开时 `start_background_key` 返回 `None`，或等待 `WorkerReply` 超时 / 断开时，主运行时里同文件夹的副本
会再派发一次这一键（`with_script_actions_for`）接手。后台实例的 `Finished` 才让登记表回收
（`finish_background`；Auto 来源同规则；窗口还开着时只标记停止并保留归属，最后一个窗口关闭后回收）。
运行期异常走 `fail_script`：先 `AutoScriptManager::remove_failed` / `ScriptPool::remove_instance` 并把实例名下窗口发 `Close`，
再经 `ScriptWindowSink::script_failed` 异步弹提示（脚本窗口宿主线程有开着的窗口时用 CloudUI `MessageDialog`，否则 `MessageBoxW`；
`Router` 在 sink 装好前先攒进 `pending_script_failures`），最后刷新引擎 V 模式；其他脚本继续运行。
`caret` 请求：worker 的 `collect_responses` 把 `runtime.take_caret_request()` 放进 `ScriptActions.caret`（`is_empty` 认它），
随 `ScriptWorkerOutput::Actions` / `WorkerReply` 回工人线程；工人线程记 `background_caret_wanted` 并在下一次 `KeyResult`
带上 `want_caret`，同时把发请求的实例记入 `background_caret_waiters`。`ClientMessage::Caret` 回来后，
`dispatch_caret_to_scripts` 照常派主运行时，并给每个 waiters 实例发 `ScriptWorkerCommand::Caret { rect }`，由 worker 自己拼
`caret_payload` 后 `dispatch_to_instance("caret", …)`；worker 退出时清理它的 waiter。
worker 的 `ScriptActions` 还带 `redraw` / `size`（`runtime.take_redraw_request` / `take_size_request`），
`poll_background_scripts` 落地时与主运行时的无按键回调走同一套：`apply_manual_actions` + 重画 / 尺寸 /
`order` / `display` + `reconcile_candidates`（主脚本线程的定时回调也走同一套 `apply_no_key_script_actions`）。
`handle_script_window_event` 收到 `Closed` 时如果关的正是聚焦中的脚本窗口，会清掉 `focused_script_window`。

“更多候选项”（`Router::show_more`，组句里 `Tab` 切、只活在一次组句里，`recompose` 收组句时清）：展开后一页从
`candidate_count`（5–9）变成**一整屏** `5 × candidate_count`（`Router::page_size`），`CandidateLayout::set_page_size`
就地换页大小；帧里给 `columns`（竖排 5 列、横排 `candidate_count` 列），渲染器见到 `columns > 0` 就走矩阵那条路
（`draw_matrix`），不再看竖排 / 横排——“竖排展开成 5 列”与“横排展开成 5 行”只差 `columns` 取谁。**每格宽度就是
“收起时那条高亮条的宽度”**：壳侧 `ui/candidates` 在收起态记住 `highlight_rects` 里高亮那条的宽，随渲染帧的
`min_cell_width` 下发（窗口隐藏时作废）；比它还长的候选截尾加“…”，短的原样留白，候选不够一屏时不补空列。
还没有这个宽度时（这次组句还没画过收起态）退回“一屏里最长的候选”并封顶 `MAX_CELL_EMS`。
序号在 `RenderData::set` 里按 `columns > 0` 清空（数字键那时是跳页、不再选词），角标照旧。展开态的方向键在网格里走
（`Router::move_highlight_in_grid`：上下换行、左右不越行），拼音光标改用 `[` `]`（`input.rs::apply_printable` 里
先于“上屏候选 + 上屏标点”那条路处理），数字 `1`–`9` / `0` 跳到第 1–9 / 10 页（`goto_page`，越界夹到最后一页），
`Ctrl + 数字` 不杀词、原样交还应用。

候选窗的鼠标（`ui/candidates/` 的 `WM_MOUSEMOVE` / `WM_LBUTTONDOWN` / `WM_RBUTTONDOWN` / `WM_MBUTTONDOWN` / `WM_MOUSEWHEEL`）：`redraw` 记下阴影留白
（内容区坐标 ↔ 客户区坐标），`cell_at` 拿 `last_rects` 命中有哪一格（两种排布都逐行 / 逐项给了矩形，所以**收起态也认单击**）；
单击发 `CandidateEvent::Commit`，悬停发 `CandidateEvent::Hover`、鼠标移出候选窗发 `HoverLeft`（`TrackMouseEvent` 的
`TME_LEAVE`），右键发 `Translate(Option<usize>)`，中键发 `Speak`，滚轮发 `Page(±1)`——两种状态都上报
（是否跟手 / 点得着由 `mouse_word_selection` 在 Router 里判定），
都走 UI 线程 → 工人线程的 `Work::Candidate`，与状态条同一条路。滚轮翻页走 `Router::scroll`（不是键盘那条 `page`）：
**只换这一页的内容，高亮留在窗口同一格**（原来第几格翻完还第几格，最后一页不满时格号夹到末尾），与“编辑拼音不把高亮
拉回页首”同一个意思。
`Router::handle_candidate_event` 里悬停直接挪高亮，并把鼠标指的那一格记进 `Router::hover_cell`；**它指的那一格又正好
是高亮时**，`recompose` 不把高亮拉回页首（否则每敲一键高亮条都会从页首滑到鼠标那儿），鼠标移出候选窗、组句结束或
窗口收起才清掉。开头还按 `[candidate] mouse_word_selection` 过一道：`off` 时**悬停 / 点选**一律不理会
（右键翻译、中键朗读、滚轮翻页照旧，那不是“选词”）；悬停与点选共用同一套门控
`Router::mouse_selection_allowed`（`more_candidates` 只有 `Router::show_more` 展开成网格那会儿才理会，
收起态连悬停都不让高亮跟着鼠标跑；`hover_follows` 直接复用它，只挪高亮、不上屏）。缺省 `off`（新用户不用鼠标选词）。**上屏要等 DLL**：候选窗在 Server 手里、收不到按键，所以文本先攒进 `Router::pending_commit`，DLL 下一拍
`Poll`（组句中 80 ms 一拍）用 `ServerMessage::Update::commit` 带回去，DLL 侧 `apply_poll_commit` 再走一次编辑会话落进
文档。老 DLL（协议 < `CANDIDATE_CLICK_SINCE`）认不出这段文本却又会跟着清组句，所以 Server 见到老协议直接不认
这一下点击（`supports_candidate_click`）。协议因此从 v15 升到 v16。

翻译 Tip（`dispatch/translate/`，配置 `[translate]`）：`Translate` 持有清单、打开着的词典（`.qj` / `.db`）与学习库
（`%APPDATA%\CloudIME\translate.db`），`configure` 挂在配置热加载那条路上（`reload::apply_config`）——换词典、
“重置学习内容”（`[translate] reset_counter` 变了就 `Learning::reset`）都在这里落地；学习库只有 Server 一个写入者，
设置程序只改配置文件，所以不用抢锁、也不会被内存里的旧值盖回去。清单是分层的：用户
`%LOCALAPPDATA%\CloudIME\LocalDictionary` 优先，其次安装目录；`ConfigReload` 每秒看一份用户释义表快照
（路径 / mtime / 长度），下载、替换、删除后走 `Translate::reload()` 重开当前词典。`self_drawn_frame` 给自绘帧补 `tip`
（只查**高亮候选**这一条，`Router::highlighted_text`）或多释义选择时的 `tip_choices`（`current_frame` 发给 DLL 的那份不带）。
按键在 `input.rs`：`Ctrl + 反引号`（`codes::BACKQUOTE = 0xC0`；DLL 那边所有带 Ctrl 的组合都会先问一趟 Server）查释义，
一条就 `Engine::commit_translation` 上屏、多条进 `begin_choices`；选择态下只有数字与 Esc 有效（`apply_key` 最前面分流到
`apply_choice_key`）。Core 的 `commit_translation` 只把**落进文档 / 日志 / 历史的文本**换成译文，拼音消耗、学习、
个人 n-gram、自动造词仍按候选走（`InputSource::Translation` 在评测里不计分）。

**发音**（`speech`，`Shift + 反引号` 与候选窗**鼠标中键**，`Router::speak`）：一条释义才念（`single_sense`），多条要么进
选择界面后念高亮那条（`apply_choice_key` / 选择界面里的中键）、要么不念；没有译文没动作。开着 `[translate] enabled`
且组句时这一键**一律吃掉**（`Effect::Navigated`，不再输入 `~`），没在组句 / 关掉开关时不认它、照旧打 `~`；中键在
关掉开关时也不出声。
语音走 Windows 的 SAPI（`ISpVoice`，“讲述人”念东西用的也是它）：`windows` crate 只生成接口，coclass GUID
（`CLSID_SpVoice` / `CLSID_SpObjectTokenCategory`）、`SPCAT_VOICES`、`SPF_ASYNC | SPF_PURGEBEFORESPEAK` 都得自己写；
声线按要念的文本认语言（汉字 / 假名 → `0x804`，字母 → `0x409`），COM 对象绑线程所以用 `thread_local` 留一份、
`SetVoice` 按语言去重，`Speak` 异步 + “新的顶掉旧的”不挡消息循环，念不出来只 `warn`（绝不影响打字）。
测试里 `emit` 换成记下文本（`take_recorded`），不真出声、也不要求机器有音频设备。
鼠标**右键**单击候选走的是同一个 `Router::translate_action`（结果 `TranslateAction::{Commit(Option<String>), Choosing, Nothing}`：
按键那条路把 `Commit` 回成 `Effect::Changed`，鼠标那条路攒进 `pending_commit` 等下一拍 `Poll` 带走），
只在 `[translate] enabled` 开着时响应。
多释义选择（`Translate::choices`，`Choices { index, word, senses, highlight }`）：自绘帧临时变成“顶部一行词条 +
下面每行一条释义”，**不画页码**（壳按 `tip_choices` 去掉底部那一行）、**展开态（Tab）下临时收回单列 / 单行**
（`frame.columns = 0`，退出后 `grid_columns()` 自然恢复），并且**有高亮条**：`highlight` 是“第几条释义”，
鼠标悬停挪它（`set_choice_highlight`）、单击选那一条上屏（与按它的数字键同一条路 `choose_sense`），
方向键也挪它（`move_choice_highlight`；这一屏就一列 / 一行，四个方向都当上一条 / 下一条）、空格选高亮那条
（`codes::SPACE`），数字键与 Esc 照旧；`Shift + 反引号` 在这一屏里念高亮那条（**不选、不退出**）；
这一屏是纯状态改动，动画走候选窗那一套（`Effect::Navigated`
之后照样 `reconcile_candidates(self_drawn_frame())`）；选择界面开着时**不重排**（`rescore` 那边跳过，
否则 `Choices.index` 这个布局下标会对到别的候选上）。**右键（`Translate`，点在窗口任何位置都上报，
没点中格子是 `None`）= `Esc` 取消**。不在选择界面时右键只认点中格子的那一下（`Translate(Some(index))`）。

在线翻译那一行（`dispatch/translate/online.rs`，见 `docs/design/online-translate.md`）：**只是一个显示位**，
内容由脚本给 —— 动作 `online = "文本"` / `{ text, state }` / `false`（清掉）。Server **不碰网络、不认识任何厂商**：
“翻”是脚本自己用 `cloudime.http_post` 做的。这一行归脚本（换候选、改拼音都不动它），
只有组句结束（`reset_composition` / 这一拍之后不在组句）才收；`self_drawn_frame` 把它塞进 `Frame::online`
（只给自绘窗用，不升协议版本）。
它**也参与 `Ctrl + 反引号` 上屏**：`Online` 记着“写这一行时高亮候选是谁”，
`Router::translate_action` 把 `Online::translation_for(word)` 当成一条释义**插在最前面**
（`pos = ONLINE_POS`“在线”，列表里显示成 `(在线)`）—— 只有它一条就直接上屏，和本地释义一起就进释义选择；
上屏它**不**记本地词典的“学会”（`commit_sense` 的 `record` 参数按来源给），陈旧的那一行（挪过候选）不认。
TSF 那边 `key_sink::would_eat` / `eats_key` 在**组句里**（候选窗显示着）把带 Ctrl（不带 Alt / Win）的组合先送进 Server 问一趟
（以前是个白名单：数字 / 回车 / 反引号 / T）—— 脚本才绑得上任意 `Ctrl` 组合；没人绑时 Server 回
`Passthrough`，按键照旧交给应用。**没在组句时**默认一律归应用（`Ctrl+A` / `Ctrl+C` 这类快捷键不能被输入法吃掉），
只有脚本声明过的那几套修饰键（`combination_key` 的 `combination_modifiers`，DLL 的 `wants_script_key`）与那几个具体的键本身
（`combination_key` 的 `keys`；DLL 的 `wants_declared_key` 只认**不带修饰键时**按下的那些）才先问一趟
（见“用户脚本”一节的触发条件）。没有脚本声明的 `Alt` / `Win` 组合不碰
（AltGr = Ctrl+Alt、Win 是系统键，都在外壳那一层）；有 `combination_modifiers` 声明时（含 `win+ctrl` / `win+alt` / `win+ctrl+alt` / `win+ctrl+shift` 等）DLL 按 `script_key_modifiers` 位图（u16 第 0–15 位，`1 << mask`；四个修饰键全按是第 15 位）送上来。右 Alt 不再被输入法占用，原样归应用（逐字输入模式改用主键盘 `/`）。
小牛翻译的两份实际脚本（候选版 / 独立窗口版）与其 `md5.lua` 已迁到脚本仓库
`https://github.com/WhiteCloud-OuO/CloudIME_ScriptWarehouse` 的 `src\` 下；安装包只装
`Scripts\template.lua`，源码仓库 `Scripts\examples` 里的示例都不随包。脚本拿到译文后会按
`cloudime.candidate.width()`（候选窗内容区宽度，点）折行（最多 5 行、超出的补“…”），
不再改窗口宽度 —— 窗口宽度只由候选决定。

TSF 原有数字 / OEM 标点 / 空格键码按当前布局用 `ToUnicodeEx` 解析（bit 2 避免改变键盘状态），
仅接受单个非代理项 UTF-16 单元。字母、小键盘和 AltGr 处理不变，不保证组合音符输入。
拼音显示位置（`[general] preedit`）在 Windows 上分两处落地：Server 把它读进 `RouterConfig.preedit` 并随 `Frame.preedit_mode`
下发给 DLL，DLL（`com/service/key_sink.rs`）按 `inline()` 决定要不要放行内拼音，Server（`ui/candidates/render_data.rs::window_preedit`）
按 `in_window()` 决定候选窗口顶部画不画拼音行；`window` 模式没有组句范围，光标矩形改从 `com/edit/anchor.rs::caret_rect`（当前选区）量。
连不上 Server 时 DLL 自己拉起它（`tsf/src/com/service/launch.rs`）：`ShellExecuteW` 起 `cloudime-server.exe`
（`uiAccess=true` 的 exe 用 `CreateProcess` 报 740），进程内 5 秒冷却 + 跨进程命名互斥体防止砸出一串 Server；
起完清掉重连退避，下一键就试。Server 只在登录时由“启动”文件夹拉起，中途挂了以前只能等下次登录。
找 exe 先读 `HKLM\Software\CloudIME\InstallDir`（完整安装的 DLL 在系统目录、旁边没有 exe，见下文“安装方式”），
没有才退回 DLL 同目录。宿主限定“用户桌面应用”：完整性级别 Medium 及以上、低于 SYSTEM——
LogonUI / consent.exe 在安全桌面上以 SYSTEM 跑，AppContainer 商店应用是 Low，这两类里不拉；
**不能只认 Medium**：关掉 UAC（`EnableLUA=0`）的机器上所有进程都是 High，只认 Medium 会让那样机器上 Server 一挂就再也起不来（2026-11-11 实测）。

词库导入（设置“词库”页）走 `cloudime-dictionary::import`：`.db` 校验后原样复制进 `WordBank\`（空词库拒绝）；`.qj` / `.tsv` / `.txt` / Rime `.dict.yaml` / 搜狗 `.scel` / 百度 `.bcd` 先由设置页调随包的
`cloudime-dict-convert import` 转成临时 `.db`（`%TEMP%`，导完删掉）再走同一条路。多选批量、页面显示每个文件的结果；
Server 每次轮询比对 `WordBank\` 的路径 / mtime / 长度快照，配置没变也重载新增、同名更新与移除（目录里有的都加载，没有 List.dat 启用开关）。

切换键（含左右侧别）与内置英文模式开关得在**按键到达之前**就知道
（单击判定在 `OnTestKeyUp`、是否登记语言栏按钮），但 DLL 跑在每个应用进程里、拿不到 Server 那份配置，
`%APPDATA%\CloudIME` 对 AppContainer 里的商店应用也读不到（那是给输入日志和 `.env` 用的目录，不该加 ACE）。
所以由 **Server 经协议下发**（`InputSettings`：`OpenSession` 回包带一次，之后每拍 `SyncMode` 跟着走；切换键与内置英文模式恒为固定值，Shift 侧别来自 `[input] switch_shift_side`，字段带 `serde(default)` 兼容旧端）、
DLL 不读文件、不查 mtime。`SessionOpened` 只回过协议版本对得上的 DLL——老的 `open` 是只写不读，
多回一条会被它当成下一次 `Poll` 的应答而报错，那条连接就废了；老 DLL 从 `ModeSync` 那一拍也能拿到同一份（新字段直接忽略）。

**UI-less（P1，2026-11-10）**：`TextService` 同时实现 `ITfTextInputProcessorEx`；`ActivateEx` 带
`TF_TMAE_UIELEMENTENABLEDONLY` 时记 `ui_less`。`com/uielement/` 的 `UiElementState` 缓存最新帧与三个标志
（`ui_less` / `host_draws` / `host_reads`），只在变化时经 `ClientMessage::UiElementState` 上报（默认全 `false`
不发初始消息，普通宿主零新增消息）；`lifecycle`
只在 `ui_less` 或 `InputSettings.host_reads_opt_in` 时创建 `CandidateElement`（`ITfUIElement` +
`ITfCandidateListUIElement` + Behavior），`BeginUIElement` 回 `FALSE` 后每帧 `UpdateUIElement`，
组句结束 / 停用 `EndUIElement`。getter 只读 `Shared` 里的本地帧；`GetString` 第一次被调用记 `host_reads`。
`Finalize` 的上屏文本挂到 `Shared.pending_ui_commit`，由 80ms 轮询那一拍写文档（不在元素回调里开编辑会话）；
`SetSelection` 同步回一帧后补一次 `UpdateUIElement`。UIElement 的创建 / 更新移到异步编辑会话 `apply` 成功之后
（`UpdateSession::DoEditSession`），组合真正建立后再 `BeginUIElement`，CUAS 才会把它映射成 `IMN_OPENCANDIDATE`；
会话失败 / 未受理时 `end_ui_element()` 清理。

**IMM32 兼容层专项（2026-12-26）**：`edit/imm32.rs` 负责三项线程级适配。默认位置指纹：
选区矩形（折叠到末尾）、组句起点、组合整体矩形三者全同且选区高 0 时判为“宿主没有插入点可报”
（`is_host_default_position`）；观测到正常排版组合矩形（选区有高、组合矩形有宽高且覆盖选区）时解除。
`CANDIDATEFORM` 三级降级：只在指纹命中或 TSF 完全量不到插入点时 `ImmGetContext → ImmGetCandidateWindow`，
只采信 `CFS_POINT` / `CFS_CANDIDATEPOS` / `CFS_EXCLUDE` 且落点在 `GetScreenExt` 内的点，按 `GetWnd` 的
`ClientToScreen` 换算后转物理像素，行高按 `GetDpiForWindow` 的 20×DPI/96 合成，记 `PLACE` 日志；
`CFS_DEFAULT` / 无显示区 / 越界失败关闭。`IMN_` 补发：只对已确认默认位置的线程，在组合开始、结束 / 上屏
向焦点窗口 `PostMessageW` 发 `IMN_OPENCANDIDATE` / `IMN_CLOSECANDIDATE`（结束先 OPEN 再 CLOSE 配对），
观测到正常排版组合矩形时解除并补 CLOSE；`gui_caret_unreliable` 保留到激活结束。
二级降级：组合整体矩形有宽度无高度时按 DPI 补行高并用显示区下沿截断；`GetGUIThreadInfo` 光标兜底只在
TSF / 组合矩形 / IMM 均失败且 `hwndCaret` 是当前 TSF 视图本身或子窗口时使用，IMM32 指纹线程跳过；
锚点日志统一带 `来源=`（组句范围 / 选区插入点 / 组合起点 / 组合整体矩形 / IMM32 CANDIDATEFORM /
Win32 光标 / 本段锚点 / CiceroUIWndFrame / 上次位置 / 鼠标）。

老控件（`TS_SS_TRANSITORY`）：`edit/transitory.rs` 用 `GetStatus().dwStaticFlags & TS_SS_TRANSITORY`
判定系统代管输入框；焦点控件类名包含 `richedit` / `edit`（含 WinForms 超类）时分别用
`EM_GETTEXTRANGE` / `GetWindowTextW + EM_GETSEL` 读光标后一个字。`edit/pairing.rs` 的 TSF 选区探测仍负责
空选区 / 前一个字，后一个字改问控件；`edit/update.rs` 对 transitory 成对补全不把光标交给 TSF
（与 Chromium / Word 的 `settle_caret` 共用现有 `SendInput` 方向键路径）。
UIElement 状态变化（`ui_less` / `host_draws` / `host_reads` / Begin / End）与锚点来源都写 TSF 日志。
测试宿主 `apps/windows/tools/cloudime-uiless-host --imm` 用 EDIT 控件走 CUAS（清 `WM_IME_SETCONTEXT`
的 `ISC_SHOWUIALL`，在 `IMN_*` 时打印并调用 `ImmGetCandidateListW`）。轮询拿到新帧时（本地整句模型重排改了切分 /
自动隔音符）`poll_preedit_change` 比较行内拼音，变了就由 `apply_poll_frame` 补一次异步编辑会话写入应用文档，
不必等下一键；帧缓存与 UIElement 同时刷新。

服务端（P1-D）：`SessionInfo.ui_element` 按 `focused` 会话压窗（`ui_less` / `host_draws` / 名单内 `host_reads`），
抑制时 `reconcile_candidates` 只收窗并保留 `last_rect`（宿主交还绘制权时能按原位置弹回），
`effective_preedit_mode` 强制 inline，状态切换提示不弹；`UiElementAction` 的 `Select` / `Finalize` / `Abort`
落到 `composed::ui_element_select` / `ui_element_finalize`（整段提交返回空帧 + 文本，部分提交继续组句）。

**进程内候选窗（2026-12-12，术语“特殊候选窗口”；Server 自绘的称“常规候选窗口”）**：`com/candidate_window/`（`mod.rs` 窗口生命周期 / 摆位，`paint.rs` GDI 字体与布局，
`canvas.rs` DIB + `UpdateLayeredWindow`（直角矩形、无阴影；`radius = 0` 时直接铺满不透明），`host.rs` 宿主进程名单 / 工作区 / DPI）。窗口是
`WS_POPUP | WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`，owner = 宿主 HWND，跟宿主同一 z-band；
每线程一扇，放在 `composition::Shared`（`candidate_window` / `candidate_options`），换宿主重建、`reset` 释放。
触发：`report_caret` 量到矩形后 `Shared::sync_in_process_candidates`——**`host_draws` 不拦配置内的进程内自绘**：
搜索 / 开始菜单与名单内 UI-less 游戏会回 `pbShow=FALSE`（不显示系统 UI 元素）但自己并不画候选，让位就会两头都收；
`InputSettings.in_process_candidates` 且 `host::immersive_host` 命中 Shell 名单，或 `in_process_for_app`
（`[candidate] in_process_programs` 按会话 exe 名）时建 / 刷新窗口；名单里被设置页开关关掉的程序
由 `InputSettings.in_process_excluded` 通知 DLL 让出（连沉浸式自动判断也不走）。其余宿主仍按 `host_draws` 让出。走进程内时**不报 `PositionCandidates`**，
改发 `HideCandidates` 收起 Server 那扇；建窗 / 贴图失败返回 `false`，退回 Server。**特殊窗口不参与鼠标交互**：
`WM_NCHITTEST` 一律回 `HTTRANSPARENT`，点击 / 悬停 / 滚轮全部穿透给下面的宿主窗口；DLL 不装低层鼠标钩子、
不 `SetCapture`、不处理鼠标消息，协议里也没有特殊窗口的鼠标动作。代价是特殊窗口里不能用鼠标选词、悬停不跟手、
滚轮不翻页，这些一律走键盘（上下键 / `PageUp` / `PageDown` / `Tab` 展开）。
帧里的附加内容与常规窗口同源：`current_frame` / `self_drawn_frame` 共用 `apply_choices`（多释义屏换成
`tip_choices` + `highlight`）与 `decorate_frame`（`online` / `notice` / `hints` / `hide_page` / `hide_index`），
DLL 按常规窗口的上下顺序画；展开网格按 `max_cell_width` 给每格封顶、截断加 `…`，网格里不画序号。
u 模式符号窗口的键位映射也并了进来：`Frame.symbol_aux` 带当前分类的 `KeyMapLayout`，特殊窗口在右侧
画 4 排键盘格（左上角键名、上方 Shift 符号、下方普通符号），中间一条竖线分隔（从窗口最上沿画到最下沿）；
有右侧面板时竖排高亮条改成距窗口左沿 / 分隔线各 4 物理像素。`UiElementState.in_process`
让 Server 收起自己的 u 模式辅助窗口，避免两处都画。**双拼 / 五笔的“键位映射参考”不接入特殊候选窗口**
（仍由 Server 的独立辅助窗口提供，系统搜索 / 开始菜单里会被宿主盖住，属已知限制）。
符号字号比键位映射参考大 3 点、键名大 1 点、分类提示再大 4 点；符号优先用拼音字体，缺字才换补充字体
（假名固定用日文字体）；分类提示（假名 / 西里尔 / 制表符-箭头）画在最后一排 Z 键左边的空白里、
以 Z 键格子为基准垂直居中，最多折 3 行（假名与制表符/箭头在“按下Tab切换”后显式换行）。附加文字行（`notice` /
`online` / `hints`）按最长一行把窗口加宽（上限约 420 逻辑像素），超出才截断加 `…`。V 模式 / 高级计算 /
U 模式提示的说明面板也并了进来：`Frame.v_help`（标题 + 正文段落 + 退出提示）随帧下发，特殊窗口在候选列右侧画一栏
（分隔线、标题候选色、正文额外内容色、退出提示角标色；面板最小宽 360、正文折行上限 520 逻辑像素），
Server 的独立说明窗口按 `Host::in_process` 收起。
样式来自 `InputSettings.candidate_style`（Server 侧 `RouterConfig::candidate_style()` 读主题与
`[candidate]` 的候选 / 拼音 / 序号 / 翻译 Tip 字体族与字号；1 物理像素边框用主题角标色；窗口最小宽度取
`candidate_box_minimum_width`；竖排高亮条与常规候选窗口一样铺满整行，左右各缩进半个内边距）。
角标与翻译 Tip 由 Server 放进 `Frame.badges` / `Frame.tip` 随帧下发（普通 DLL 忽略）；候选帧的 `Cell.badge`
为 `Option<String>`：优先取 `Candidate::display_and_hint()` 拆出的多字符提示（`u@` 读音 / `u#` 码点），
没有再用 `Frame.badges` 的单字来源角标；宽度按 `index_font` 计、颜色用主题 `badge`，与来源角标同一套样式（Cloud UI
`Row.badge` 同理由 `row.rs` 填 `display_and_hint` 提示）。序号按
`item_number_style` 画；竖排摆到光标上方且 `auto_reverse_candidate_order` 开着时反向排列（候选 1 贴光标、
拼音行在底部、Tip/页码在顶部）；键盘切换高亮用 16ms 定时器做 120ms 滑动。
脚本异步回来的 `online`（在线翻译）/ `notice` 不跟着按键走：DLL 在每 80ms 的 `Poll` 回包里取最新帧，
`CandidateWindow::refresh` 按上次锚点补画（帧没变就跳过）；常规窗口由 Server 自己 `reconcile_candidates` 刷新。
与常规候选窗口逐项对齐的部分（2026-12-12 后续）：

- **拼音行**：字族 / 字号取 `[candidate] pinyin_font`（`CandidateStyle.pinyin_family` / `pinyin_size`），
  按 `Frame.preedit` 的 `Typed` / `Rest` / `Corrected` 分段上色（Rest 用角标色，Corrected 画删除线），
  并在 `Frame.cursor` 那一位前面画一根拼音行高的光标（`pinyin_caret` 色）；
- **页码**：只要 `hide_page` 没开就一直画（单页也是 `1/1`），底部那一行高度恒定为“Tip 与序号里高的那个”，
  窗口高度不随页数跳；
- **翻译 Tip**：按段画（词性斜体、`;` / 读音括号用 `tip_meta`，释义按 `learned` 取 `tip_learned` / `tip_fresh`），
  放不下时逐段截断加 `…`；
- **在线翻译**：正文里的 `\n` 分行，前缀只画在第一行，块高按行数算；
- **主题 alpha**：GDI 画不出 alpha，半透明色先按自身 alpha 混到窗口底色（高亮条上再混高亮底色）再画，
  与常规窗口的观感一致；整窗仍是直角、不透明（不做整窗半透明）；
- **贴边侧放**：上下都放不下时按常规窗口的规则摆到光标左 / 右侧（`Placement::Side`），左右也放不下才贴边裁掉，
  竖排反向只认“在光标上方”；
- **辅助码**：两头补 `[` `]`，`auxiliary_typed` 那几位画下划线；辅助码宽度计入候选格宽度，不再压到下一列。
设计见 `docs/design/in-process-candidate-window.md`。

**安装方式（P2，2026-11-11）**：`cloudime.iss` 的 `[Tasks]` 两项互斥（`recommended` 缺省勾选 / `full`），
只有 `build.ps1 -SystemDeploy`（与 `-Sign` 绑死，单用直接报错）才定义 `SystemDeploy` 宏、整段 `[Tasks]` 与系统目录
`[Files]` / `[Run]` / `[UninstallRun]` / `[UninstallDelete]` 都在 `#if SystemDeploy` 里。完整安装把同一份 DLL 再写进
`{sys}\IME\CloudIME` 与 `{syswow64}\IME\CloudIME`，注册系统副本，`{app}` 那份留作兜底；`CurStepChanged(ssPostInstall)`
校验 `InprocServer32` 是否真指向系统副本，没指过去就退回 `{app}` 副本并写 `SystemDeploy=0`。
完整 → 推荐在 `PrepareToInstall` 里 `RemoveSystemDeploy`（反注册 + 删文件，删不掉的 `RestartReplace` 登记重启后删）。
`HKLM\Software\CloudIME\InstallDir`（64 位与 `WOW6432Node` 各一份）由 `[Registry]` 写，`launch.rs` 与
`scripts/reconfigure.ps1` 都先读它再决定 Server / 安装目录。
`[Code]` 里访问真实 System32 必须走 `SysDir64`（`{sysnative}`）：Setup 是 32 位进程，`FileExists('C:\Windows\System32\...')`
会被文件系统重定向到 SysWOW64，`RetireLoadedDllIn` 于是静默跳过，接着 `[Files]` 撞上被 explorer.exe 占用的系统 DLL、
整个安装回滚（2026-11-11 实测踩到，回滚还把 Server exe 留成了 `.old-*.exe`）。另：Inno 发现
`PendingFileRenameOperations` 命中自己的目标文件时会直接拒绝安装并提示“需要重启后才能继续”——
卸载后紧接着重装完整版会遇到，清掉那条挂起项再加一次改名腾位即可。
开发流程：`push-local.ps1 -Sign -SystemDir` 编签名版并走系统目录布局，`reconfigure.ps1 -SystemDir` 覆盖 + 注册系统副本。

## assets

- `assets/sample/`：手写样例词库，不是产品数据。
- `assets/defaults/`：安装时装给用户的缺省配置。目前只有 `intelligent-symbol.json`（智能符号规则）：
  安装器直接把它拷到 `%APPDATA%\CloudIME`（`onlyifdoesntexist`），`cloudime_platform::smart_symbol`
  的 `SMART_SYMBOL_TEMPLATE` 也是 `include_str!` 这一份 —— 改规则只改这里，别在代码里另抄一份。
- 英文词表词频：`uv run tools/corpus/english_frequency.py data/generated/english.tsv -o data/generated/english-frequency.tsv`，再 `... english <词表> --frequency <那个文件>`。
- `assets/ids/`：BabelStone `IDS.TXT`（Unicode 16.0，SHA256 见 `## crates/cloudime-ids`）、难输入部件清单
  `components.tsv`、部件 SVG `component-glyphs.tsv`（186 个部件的 path 段，来自字统网难输入部件接口）；
  `.gitattributes` 标成 `-text`，按原字节入库。

## tools/dict-convert

产品数据的生成工具，输出到 `data/generated/`（gitignore）。

> **2026-10-03**：中文词库的源数据与成品（`assets/lexicon/{01_characters, 02_common, 03_domains, 04_internet_slang, 00_meta}`、
> `dict.tsv`、`dicts/`、`mined_words.tsv`、`phrases.tsv`、`domain_words.tsv`）连同本地生成的
> `data/generated/{dict.qj, dicts/, lm.qj}` 已整体移除。
> **2026-11-25**：内置中文词库改用**万象拼音**（`rime-wanxiang-data` 的 14 个中文词库），由下面的 `wanxiang` 子命令生成
> `data/generated/dict.tsv`；旧 `lexicon` / `mine` / `phrases` 链路没有输入可跑，只留作历史；`english`、`bigram` 的英文 / 品牌 / 混杂部分仍有效。

- `wanxiang`：读 `rime-wanxiang-data` 的 `dicts/`（14 个中文词库）→ `data/generated/dict.tsv`。去调规则见
  `assets/lexicon/WANXIANG.md`：`ü/ǖǘǚǜ→v`，`j/q/x/y` 后的 `u` 也是 ü、统一写 `v`（`ju→jv`、`jue→jve`、`juan→jvan`、`jun→jvn`，`q/x/y` 同理），
  `ń/ň/ǹ→en`、`ńg/ňg/ǹg→ng`、`ḿ/m̀→me`；
  权重取前导数字（`76N`→76）并抬到 ≥1；同一 `(文字, 拼音)` 取最大权重合并；补一条 `哼 hng`（上游只有 `heng`）。
  词表过滤掉 `beta` 这类非拼音音节（当前只有 `西妥昔单抗β` 一条）。
- `wubi-phrases`（工具保留，数据已回滚）：读五笔 `table.tsv` 的单字全码，把万象 2–4 字纯中文词条按五笔规则生成短语。
  2026-12 因权重混乱把 `table.tsv` 回滚到极点原版（89,250 行），**默认不再应用**这个子命令；
  需要时自行生成并评估权重。来源许可见工具输出与 `wubi/NOTICE.md`。
- `lexicon`（旧链路，停用）：从 `assets/lexicon/`（自建词库源：规范字 + 常用词 + THUOCL 领域词）加 Unihan 读音（`data/unihan/Unihan_Readings.txt`）、多音字词标注（`--pinyin` 读 JSONL）、语料词频（`lm-unigram.tsv`）建基础词库 `dict.tsv`（8.7 万条），并把 THUOCL 领域词按语料次数 < 50 拆成
  `dicts/<领域>.tsv` + `.db`（11 本、13 万条，`--domain-keep-min`），流程见 `assets/lexicon/CLOUDIME.md`；`--extra-words` 并入人工挑的领域词 `assets/lexicon/domain_words.tsv`。单字 `kHanyuPinlu` 没列出的次要读音只用独立的 `MINOR_READING_SHARE` 权重，不乘常见读音的 top 频次，避免少见读音借到常见读音的量级。
- `english`：转 `assets/lexicon/05_english/00_all_words.tsv`；同编码优先保留含大写的专名写法（Windows ≠ windows），
  展示写法补充表 `07_display_forms.tsv` 后置读入。中英混杂词源在 `assets/lexicon/mixed_words.tsv`（`lexicon --extra-words`）。
  `--tech` 给技术词来源文件、`--tech-floor`（缺省 1000）：这些文件里的编码词频为 0 时写底值，避免 `kubectl` 沉底。
- `english-typos`：`assets/lexicon/05_english/06_misspellings.tsv` + `data/generated/english.tsv` →
  `data/generated/english-typos.tsv`（`误拼<TAB>建议词`，全小写）。只留纯字母、非自映射、建议词在词表里的行；
  每个误拼最多 5 条，按“误拼 → 建议词”排序。当前 98,393 对（跳过 1,312）。
- `cangjie5`：读 Jackchows/Cangjie5 的 `Cangjie5.txt` → `InputSchemes/ShapeCode/cangjie/table.tsv`
  （`编码<TAB>文字<TAB>权重`；132,440 行 / 103,601 字，保留全部地区多码，文件头注明来源）。`cangjie5-stem`：读
  Rime 的 `cangjie5.stem.dict.yaml` → `stem.tsv`（855 行）；`cangjie5-phrases`：读 `table.tsv` + `stem.tsv` +
  `WordBank/Dict.db`，按核心造词规则生成 2–10 字纯中文短语（当前权重 ≥1000、最多 10 万词，104,289 行）。
  `cangjie5-quick`：读 `table.tsv` + `WordBank/Dict.db`，按首尾码派生 `quick-table.tsv`（126,218 行 / 103,601 字，
  单字权重取 `words_hanzi` / `words_rare_char` 字频，没有记录为 1，按码 + 字去重）与 `quick-phrases.tsv`
  （2–5 字纯中文词按每字速成码拼接，单码字同时写带 `'` 与不带分隔两种写法，权重 ≥1000、最多 10 万词，114,808 行）。
- `shengbi-feidan`：读 `sbsrf` 的 `sbfd.dict.yaml` + `sbf.dict.yaml` → `InputSchemes/ShapeCode/shengbi/shengbi-feidan/table.tsv`。
  YAML 头到 `...` 之后按 `文字<TAB>编码<TAB>权重[<TAB>stem]` 读；权重省略按 1、0 改 1，同一 `(文字, 编码)` 取最大，
  源文件顺序保留；字符集 `a-z ' ; , . / 0-9`、最长 4 码。当前合并 48,161 条 / 43,283 个文字。
- `shengbi-feitian`：读 `sbft.dict.yaml` → `InputSchemes/ShapeCode/shengbi/shengbi-feitian/table.tsv`；字符集
  `a-z 0-9 ; '`、最长 10 码，当前 44,922 条。
- `shengbi-extended`：读 `--file` 指定的 extended 词典（飞单 `sbfm.extended.dict.yaml`、飞天 `sbft.extended.dict.yaml`），
  取前 4 码写 `extended.tsv`；飞单 1,066,641 条、飞天 1,066,637 条。
- `bigram`：统计语料；`--phrases` 给短语层、`--brand` 给品牌词（`assets/lexicon/brand.tsv`，云朵输入法 210）与中英混杂词（`mixed_words.tsv`，C盘 / B站：合成计数要成分词在语料里，C 不是 token，只能直接给一元，次数对着真词与整句候选定），领域词也走合成计数（语料里只有几十次的词当 token 统计会吸走成分词的二元证据）。
  词尾后缀（`这样子` / `孩子们` / `木头`）另派生一份“词干 → 后缀”的二元，次数等于该词的出现次数（`split_trailing_suffix`，日志里看 `suffix_pairs`）：
  分词器把这类词当一个 token，`这样 → 子` 这种接续在语料里只剩零星几次，整句里后缀字撑不起来（2026-11-11 `就是这样子` 输给 `就是这样字`）。
- `mine`：从语料挖词库没收的高频词并过滤（`oov_filter.rs`：虚词规则 + 相邻字对 PMI≥3，`--candidates` 只重过滤）。
- `phrases`：挖短语层（两遍扫语料：相邻两词、两段二元都够频的相邻三词，总次数与对话语料次数都 ≥ 2000 + 边界规则，读音由成分词拼出；我的 / 不知道 / 有没有 这类常用词表不收的组合，
  `assets/lexicon/phrases.tsv`；词库已并入过短语时重跑加 `--refresh`）。
- `pack dict|lm|model`：`dict` 写单份中文 `.db`，`lm` 写 `.qj`，`model` 写 `.qjm`。
- `word-bank`：合并中文（`data/generated/dict.tsv`）+ 英文（`data/generated/english.tsv`）+ 品牌 / 中英混杂（`assets/lexicon/{brand,mixed_words}.tsv`），
  按上面的判据写出一份 8 张表的 `WordBank\Dict.db`（`--chinese` / `--english` / `--extra` 可换源，`--name` / `--license` / `--source` 给元数据）。
  中文行 `language` = `中文`、`pinyin` 是音节空格分隔；英文行 `language` = `英文`、`text` 是小写编码、`pinyin` 是原样写法、进 `words_english`。
  同一 `(text, pinyin, language)` 先去重（权重大的胜出、相同则先到先得）再归表。命令：
  `cargo run --release -p cloudime-dict-convert -- word-bank --name 云朵基础词库 --license "MIT AND Unicode-3.0" --source assets/lexicon`。
- `plate --input assets/plates/车牌一览.xlsx --out data/generated/plates.qj`：拆 `京A、C、E` / `苏E、苏U` 这类多字母格，
  按省份简称拼音 + 字母建 key，写出 `Kind::Plate` 的 `.qj`（完整地名去掉行政后缀得到短地名）。
  `cargo run --release -p cloudime-dict-convert -- plate --out data/generated/plates.qj`。
- `phrase-db [路径] [--force]`：写出一份空的自定义短语库（缺省 `Phrases/Phrase.db`，含 `user` / `cloudime_default` 两张空表），
  只用来第一次生成这份文件。仓库根的 `Phrases/Phrase.db` 是**随仓库追踪的产品数据**（`cloudime_default` 表里的内置短语直接在里面手写），
  所以已存在时拒绝覆盖（加 `--force` 才整份换成空库，会丢掉内置短语）。安装包按 `onlyifdoesntexist` 装它。
- `rehead dict|lm|model <输入…>`：把改名前的 `.qj`（魔数 `QINGJIAN`）就地改成当前魔数 `CLOUDIME`，只改头 8 字节。
  改之前按容器完整校验一遍（版本、分节表、`META`）、改完再开一遍，坏文件原样报错不碰，已是新魔数的跳过；
  `tools/release/data-bundle.sh` 发包前拿同一套魔数当门禁，用法见 `docs/notes/release.md`“产品数据从哪来”。
- `import <输入> [--out <db>] [--weight 1000] [--lookup WordBank/Dict.db]`：第三方词库 → 云朵 `.db`（8 张分类表）。
  格式按扩展名认：`.qj`（交给 `Dictionary::from_path`）、`.tsv` / `.txt`（制表符或空格分隔的“词 + 拼音 + 权重”，文本编码认 UTF-8 / UTF-16 BOM / GBK）、
  Rime `.dict.yaml`（跳过 YAML 头，`name:` 记作词库名，拼音去声调数字）、搜狗 `.scel`（0x1540 拼音表 + 0x2628 码表，索引超出表长的是英文字母）、
  百度 `.bcd` / `.bdict`（0x350 起的声母 / 韵母索引表三种排布，英文行跳过）。只收中文词条；
  权重低于 100 一律抬到 100（否则会进稀有组、默认不显示）；没有拼音的行用 `--lookup` 给的词库补读音，补不上跳过并计数。
  设置页“导入词库”选到非 `.db` 时自动调它（`{app}\cloudime-dict-convert.exe`，`CREATE_NO_WINDOW`），装包与 `cargo-build.ps1` 都带上这个 exe。

`glossary-db`：把青简那套释义表 `.qj` 转成翻译 Tip 用的 `.db`（总表 `words` + 副表 `contents`）：中文词与译词照搬（一个词几条译词就写几条记录），拼音与首字母从 `--word-bank` 指的词库查（云朵 TSV / `.db` / `.qj` 都认，装机目录的 `WordBank\Dict.db` 直接就行），查不到的留空；`--out` 给目录就放进去、缺省与输入同目录。写完用读端重新打开核对词条数 / 译词数，对不上报错。
用法：`cargo run --release -p cloudime-dict-convert -- glossary-db LocalDictionary/glossary-en.qj --word-bank WordBank/Dict.db --out LocalDictionary`。

## tools/ids-build

生成 `data/generated/ids.qj` 的工具（包名 `cloudime-ids-build`，可执行文件 `ids-build`）。

```powershell
# 完整生成：IDS 查询 + 554 个难输入部件 + 分类报告
cargo run --release -p cloudime-ids-build -- --ids assets/ids/IDS.TXT `
  --components assets/ids/components.tsv --glyphs assets/ids/component-glyphs.tsv --dict data/generated/dict.tsv `
  --out data/generated/ids.qj --report data/generated/components-report.tsv

# 自动候选：默认只列词库打不出的（--derive-include-typeable 放开，--derive-min 默认 20）
cargo run --release -p cloudime-ids-build -- --derive --ids assets/ids/IDS.TXT `
  --components assets/ids/components.tsv --glyphs assets/ids/component-glyphs.tsv --dict data/generated/dict.tsv `
  --derive-out data/generated/components-candidates.tsv
```

- 读 `IDS.TXT`，按“规范化 IDS → 字”聚合，写 `TEXT / KEYS / HASH / ENTR / BYCH`；
  `〾` 只留标记、不参与键；方括号来源与 `UCS2003` 都计入来源位图；第三列起不以 `^` 开头的注释列跳过。
- `COMP`：`components.tsv`（字符 / 笔画 / 分类 / 启用），按码位排序写 20 字节的 `Component`。
  分类自动算：位置角色表 `⿰⿲ 旁`、`⿱ 头/底`、`⿳ 头/其它/底`、包围运算子 0 为 `围`、子 1 按其它
  且权重 ×0.5、`⿻` 其它、`㇯` 子 0 继承父角色、`⿾⿿` 继承；同字内每个角色取最大权重，跨字累加；
  深度按 `1/(1+d)` 衰减；归一化成 1000‰；主分类不足 300‰ 归“其它”；平票顺序
  `旁 > 头 > 底 > 围 > 其它`。
- 笔画：`components.tsv` > Unihan `kTotalStrokes`（多区域值取第一个）> IDS 递归（CJK Strokes 叶子算
  1 画）> 0；递归推算的条目打 `COMPONENT_FLAG_STROKE_ESTIMATED`。
- 可打出：`--dict` 的 `dict.tsv` 里有单字词条就打 `COMPONENT_FLAG_TYPEABLE`，部件抽屉默认隐藏这类。
- 报告 `components-report.tsv` 列：字符 / 码位 / 笔画 / 笔画来源 / 主分类 / 自动主分类 / 五类千分比 /
  低置信 / 覆盖冲突；生成时顺带打印低置信与笔画未知数量。
- 实测（554 个部件）：`旁 324 / 头 105 / 底 53 / 其它 39 / 围 33`，低置信 0，笔画未知 0；
  `--derive` 默认门槛下给出 19 个候选（𤣩 / ㇒ / 𠆢 / 𩙿 / ⺄ / 𠘨 …）。
- 生成结果不提交仓库（`/data` 已 gitignore）；同一输入两次生成的字节一致。

## apps/windows/ids

组字工具窗口 `cloudime-ids.exe`（`cargo run -p cloudime-windows-ids`，调试时可 `-- --data <ids.qj>`）。
独立普通 Win32 进程，走 `cloud-ui` 的 `run_native`；**整窗自绘**（无边框 + 自绘标题栏），
不碰 Server / TSF / 协议。

- 数据：`data/generated/ids.qj`，查找顺序是 `--data` > exe 同目录 `data/generated/ids.qj` > 当前目录；
  找不到或打不开时整窗显示错误页（带生成命令），不 panic。
- 渲染：不用 `View` 拼布局（递归槽位表达不了），直接建 `Document`；
  文本输入框用 `cloud_ui::TextEditField`（每帧借一个最小 `View` 生成自绘元素后并回 `Document`），
  结果列表复用 `cloud_ui_render::build_text_list` 与 `cloud_ui::Theme` 样式。
- 字体：`RenderSettings.candidate_font` / `pinyin_font` 指定“Microsoft YaHei UI”——系统 UI 字体的
  GDI 字体链接不覆盖 IDS 运算符（U+2FF0..），不指定会画成空心框；扩展区部件缺字仍可能显示占位
  （设计上的降级：结果行仍可双击复制）。
- 结构符号字体：启动时 `glyph.rs::installed_family` 用 DirectWrite `FindFamilyName` 依次找
  `LXGW WenKai / 霞鹜文楷 / … Screen / … GB / … TC`，找到就把 `RenderSettings.item_number_font`
  配成它。组字工具没有序号，`FontSlot::ItemNumber` 这一槽借给结构符号：结构按钮（整颗按钮、
  含中文结构名）、画布 `Node::Op` 角标、表达式行都用它；一个都没装时这一槽写配置里的字体，
  外观与普通按钮一致。霞鹜文楷的 U+2FF0.. 本身画成虚线框 + 分隔线（字体设计如此，不是缺字）。
  换字体要重启 `cloudime-ids.exe` 才生效。
- 画布：`composer` 是纯状态机（`Node::{Empty, Char, Wildcard, Op}` + active 路径），
  `canvas::layout` 按运算符切矩形（`⿰/⿲` 横、`⿱/⿳` 纵、包围内缩、`⿻` 左右分栏、一元内缩），
  `canvas::paint` 画盒子 / 字 / 结构角标，每个槽写 `slot:<path>` 区域；点区域改 active。
- 交互：结构按钮（`op:<IdsOp::ALL 下标>`）拆当前槽；部件输入框（宿主名 `ids.input`）+ 填入 / ？ / 退格 / 清空；
  查询或回车把 `to_ids()` 交给 `IdsDatabase`（含 `？` 走通配，最多 200 条）；结果双击写剪贴板。
- 复用：结果列表复用 `build_text_list`，自己补 `ids.results#<原下标>` 行区域与滚动条 `ScrollTarget`
  （`apps/windows/ids/src/results.rs`，与 `cloud_ui::view::text_list` 同一套几何）。
- 实测：`⿰木？` 返回 2484 条、列表可滚；双击第一行复制到 `U+3B41`；输入框粘贴中文正常。
- 窗口壳：云朵无边框窗口 + `caption_height: 36`，`app/chrome.rs` 画标题、最小化 / 关闭（没有最大化），
  尺寸与配色对齐 `cloud-ui-demo` 的浅色 / 深色标题栏（38×28、圆角 6、图标 12、关闭悬停红底）；
  窗口拖动与双击最大化由窗口壳负责，背景圆角随最大化在 12 / 0 之间切换。
- 配色：`theme.rs` 读 `%APPDATA%\CloudIME\config.toml` 的 `[theme] curr_theme`，
  在用户 / 随包 `Themes\` 里找 JSON，把候选窗口的背景 / 正文 / 页码 / `extra` 映射成
  `cloud_ui::Theme`；找不到就用内置深色。打开时默认 `Composer::with_structure(⿰)`，两个空槽。
- 交互：结构按钮显示 `⿰ 左右结构` 这类中文名（发送的仍是 `op:<下标>`）；部件输入框（`TextEditField`）只保留一个汉字，
  输入变化时直接写入当前槽并跳槽，不再需要“填入”按钮；点画布任意槽会调用 `TextEditField::focus(false)`
  把焦点交回输入框，同时把该槽的内容同步进输入框：
  叶子就是那个字，结构子树先 `ids_at` 拼成 IDS 再 `lookup_exact`（含递归展开）换成字，
  查不到就清空。
- 部件抽屉（V2）：右侧 300 点，三个标签 `笔画 / 分类 / 最近`；顶部搜索框按字符、码位
  十六进制（`2008E`）或 IDS 片段 / 运算符缩写（`LR`、`RD`）过滤；网格 4 列 56 点，
  支持滚轮与拖动右侧滚动条。抽屉顶端与组字画布外框顶端对齐，结构按钮行不随抽屉缩窄。
  点击 tile 走 `Composer::insert` 并自动跳槽，同时记进“最近”（去重、最多 12）。
  网格画在一层 `Element::SelfDrawingPanel { clip: true }` 里（坐标相对网格左上角）：
  滚到一半的行只显示落在网格内的部分，不会压住上方的分类 chip 或下方的预览行 / 底部按钮；
  tile 命中区也按网格矩形裁过，半行瓦片点不到预览行上。
- 部件字形：`assets/ids/component-glyphs.tsv` 存字统网 186 个难输入部件的 SVG path；
  `ids-build` 把它们写成 `ids.qj` 的 `CTEXT` 分节，`Component.svg_off/svg_len` 指过去。
  抽屉与画布优先画 `Element::Svg`，其次系统字体，最后只显示码位 `U+XXXX`；
  不再出现 `UD丿口` 这类结构缩写。`GlyphProbe` 仍用 DirectWrite `HasCharacter` 判断系统字形。
- 实测：分类页 `旁` 第一项“僉”能插入画布；非 BMP 部件 tile 画 SVG 轮廓；单击画布槽后
  直接粘贴“木”即填入，再点另一槽粘贴“水”，查询命中 `⿰木水`。
- 已接入：悬浮状态条“工具 → 组字工具”固定项（`tools.rs` 的 `open_composer`，不走 `tools.list`，
  因为清单是 `onlyifdoesntexist` 装的，老安装升级后不会多出新行）；构建与打包在
  `apps/windows/installer/build.ps1`（CI 用）、本机 `cargo-build.ps1` / `push-local.ps1` /
  `reconfigure.ps1`、`cloudime.iss` 里都带上 exe 与 `{app}\data\generated\ids.qj`；
  `tools/release/data-bundle.sh` 的 `PRODUCT_FILES` 也加上了 `ids.qj`。
- 发布验证（2026-11-17）：release 编出 `cloudime-ids.exe`（8.6 MB）；`push-local.ps1` 覆盖安装后
  Server 正常启动；安装包 ISCC 编译通过（184.7 MB），stage 里确认有 `cloudime-ids.exe` 与 `ids.qj`；
  安装目录的 exe 直接启动并读取 `data\generated\ids.qj`。

## apps/windows/ssi

特殊字符输入器 `SpecialSymbolsInserter.exe`（`cloudime-windows-symbols`）：从悬浮状态条“特殊字符”
启动，纯 `cloud-ui` 窗口（`AppLayout` JSON + `Application` 后端），不碰 Server / TSF / 协议。旧 VFB 工程留在 `legacy/`（只作参考，不参与构建）。

- 界面：`src/app.json`（窗口、`button_slide_rail` 标签栏、`tile_grid` 符号方格、花体页的 `text_edit` + 13 个 `text_button` + 结果 `text_block` + `copy` 按钮、状态 `label`）；`SsiApp` 只维护状态、每帧 `data` 和 `LayoutEvent` 路由，不再手写 `Document` / `Element` / `Region`，旧的 `ui.rs` 与 `app/chrome.rs` 已删除。窗口标题栏用 Cloud UI 内置 `title_bar`（仅显示关闭按钮）。
- 数据：`assets/{pages,glyphs,styles}.tsv`，`include_str!` 编进 exe。`glyphs.tsv` 每行
  `页<TAB>x<TAB>y<TAB>字符`，坐标沿用旧工程（28×28 按钮、步长 31，分组靠坐标空开），
  运行时按所有页共用的坐标框（456×403）在 `tile_grid` 里统一缩放、居中；6 页共 546 个字符（56/111/76/100/110/93）。
  `styles.tsv` 是 13 种花体样式的 52 个码位（A–Z + a–z，十六进制），与 `app.json` 的 13 个 `style-N` 按钮一一对应（改样式数量要同时改 `app.json`；`app_layout_data_validates_for_every_page_and_kana_mode` 测试会核对绑定）；顶部 7 个页面标签用 `button_slide_rail`（`TAB_RAIL = "tabs"`，点击 / 滚轮切页，`text_size` 按窗口宽度动态缩小；高度 36，配色沿用设置页的白底 / `#F0C8F1FF` 滑块 / 黑字），常用符号页的 `✿` 替换旧版的 `۞`。
  改字符只需改 TSV；数据由旧 `.frm`（UTF-8，`Caption` 里就是真字符）一次性导出。
- 网格与面板：面板 `padding: 12` 给符号留出内圈（按钮不贴面板圆角）；窗口默认 620×700，最小 540×580。
  `tile_grid` 的 `items` 每帧由后端从当前页生成（坐标减去全局 `min_x / min_y`）：可见格按 `glyph`，日文页右侧“无 / 浊゛ / 半゜”按 `kind: "control"` 并带 `selected`。`SsiApp.item_actions` 记录每个方格项对应的原始符号下标或变体开关，`TileGridClicked` / `TileGridSecondaryClicked` / `TileGridHovered` 用它翻译；引擎自己画悬停 / 选中，应用不再维护 `glyph_rects`。
- 日文假名页：右侧“无 / 浊゛ / 半゜”是变体开关（`kana.rs`），不是字符按钮 ——
  完全照旧版 `Form6` 的做法：切换模式时**只显示有对应变体的假名**，并把按钮文字换成变体写法。
  “浊゛”显示旧版 `KVd` 里的 42 项（う→ゔ、ウ→ヴ、か / さ / た / は 行及其片假名），
  “半゜”只显示は行 / ハ行 10 项（は→ぱ…）；其余项不放进 `items`，位置不动。“无”恢复全部 107 个假名。
  旧版没有 ワ→ヷ、ゝ→ゞ 这类扩展映射，这里也不收。点击 / 右键用的是按钮当时显示的字。
- 制表符页的框线字符（U+2500..U+257F）在 `items` 里标 `slot: "item_number"`，这一槽在 `main.rs` 配成
  “宋体-PUA”（旧版逐按钮指定的字体）；启动时用 DirectWrite `FindFamilyName` 探测，
  本机没装就退回 Microsoft YaHei UI。其余符号仍用 Segoe UI Symbol。
- 窗口：`layout.window()` 取标题 / 尺寸 / 最小尺寸 / 圆角 / 标题栏设置（`app.json` 里 `allow_resize: false`，固定为 `620×700` 不可拖拽缩放），再设 `top_most: true`、`no_activate: true`、`shadow: true`、`render_settings`（`cloud-ui` 默认无边框分层窗口）。
  `no_activate` 创建时加 `WS_EX_NOACTIVATE`、显示用 `SW_SHOWNOACTIVATE`，
  `WM_MOUSEACTIVATE` 返回 `MA_NOACTIVATE`；`Context::set_no_activate` 可在运行时开关（2026-12-14 补回 `cloud-ui` 上游并同步）。
  **坑**：`SW_SHOWNOACTIVATE` 不会给分层窗口留下更新区，启动时 `UpdateWindow` 什么都不画，
  必须补一次 `InvalidateRect`（`run_native` 里已处理），否则窗口是透明的。
- 输入：左键 `SendInput` + `KEYEVENTF_UNICODE`（代理对按两个 UTF-16 单元发），右键写
  `CF_UNICODETEXT` 剪贴板。点击不激活窗口，前台仍是目标程序；万一焦点在自己身上
  （从第 7 页切回来）就先 `AttachThreadInput` + `SetForegroundWindow` 把前台还给上一个目标窗口，
  再注入（目标窗口在启动时记一次、每次注入前用 `GetForegroundWindow` 刷新）。
- 第 7 页：切过去时 `set_no_activate(false)`，下一帧 `SetForegroundWindow` + `layout.focus("ssi.input")`
  （窗口命令在画完这一帧才执行，所以激活要推迟一帧）；离开时恢复 `no_activate` 并 `layout.blur()`。
  `Theme` 在 `main.rs` 设 `input_height = Some(34.0)`；AppLayout 的 `text_edit` 负责文本、焦点、IME 和光标，输入变化走 `LayoutEvent::TextChanged`，样式点击走 `ButtonClicked` 并重算结果，`复制结果` 写剪贴板。
  样式按钮的样例是 `convert("Abc", style)`（大写 A + 小写 b、c，与旧版 `Tag` 里的三个码位一致）：
  大写 / 小写共用一个字形的样式显示成 ⒜⒝⒞ / 🅐🅑🅒 这样，有区分的显示成 Ⓐⓑⓒ / 𝐀𝐛𝐜；选中项用 `selected` 绑定切换强调色。
  结果用只读 `text_block`（`auto_wrap: false`、`max_lines: 1`、`ellipsis: true`）截断加“…”，
  走 cosmic-text 的逐字回退，和样式按钮同一套字体；结果只读，复制走按钮（不做选中 / 手动复制）。
- 字体：`candidate_font` 用“Segoe UI Symbol”——符号在它是单色字形，落到 Segoe UI Emoji 会变成
  彩色（☑ 变蓝框）；缺字由 cosmic-text 回退到中文 / 假名字体（`symbol_font` / `japanese_font` 只是
  补充字体）。花体样式的 🅐 / 𝔄 这类字符也能靠回退画出来。
- 构建：`cargo-build.ps1` 带上 `-p cloudime-windows-symbols`，产物 `target\release\SpecialSymbolsInserter.exe`；
  `installer/build.ps1`、`cloudime.iss`、`reconfigure.ps1` 都改成从 `target\release` 取，不再用旧 VFB 成品。

## apps/windows/tools/cloudime-wordbank-transformer

命令行词库转换工具 `cwt.exe`（`cargo run --release -p cloudime-wordbank-transformer -- …`）：把第三方词库
（`.yaml` Rime 词典 / `.tsv` / `.dat` 及其它制表符文本）转成云朵的 `.db`，用法与逐列含义见该目录的 `README.md`。
输出走引擎的 **format 2**（单张 `words(text, pinyin, language, weight)` + `meta`，`meta.format = "2"`），`DictDb::from_path` 直接能读；
语言按词里有没有汉字判（中文 `text` = 词、`pinyin` = 音节空格分隔；英文 `text` = 小写编码、`pinyin` = 原样写法），
同一 `(词, 拼音)` 去重、权重大的胜出——与 `word-bank` / `DictDb::write` 那套一致。

子目录 `cwt-gui/` 是同一工具的窗口外壳（VisualFreeBasic 源码 + 随仓库带的成品 `cwt-gui/release64/cwt-gui.exe`）：
拖入 `.yaml` / `.tsv` / `.dat` 文件后调用**同目录的 `cwt.exe`** 转换、随后自行退出。成品是预编译的，构建时只拷不编
（见根 `build-installer.ps1` 与 `installer/cloudime.iss`），装进 `{app}\tools\`；安装包的 `tools.list` 登记的就是
`cwt-gui.exe`，因此**必须与 `cwt.exe` 同目录**。

## crates/cloud-ui / cloud-ui-render / cloud-ui-text（新 CloudUI 同步）

- 这三个 crate 从 `D:\Programming\RUST\CloudUI` 整层同步；`crates/cloud-ui-core` / `cloud-ui-types` 也按上游更新。
- 旧 IME UI 栈 `crates/cloudime-ui` 已于 2026-12-14 删除：Server、IDS、SSI、设置程序与脚本窗口都改用 `crates/cloud-ui`；脚本窗口宿主在 Server `apps/windows/server/src/ui/script_host/`，渲染器已统一到 `crates/cloud-ui-render`。
- 自绘文本编辑（`crates/cloud-ui` 的 `TextEditField` 与 `cloud-ui-text`）支持 Lua `font_flag`：字重 / 斜体参与整形，下划线 / 删除线在绘制层补线。
- 同步 `crates/cloud-ui` 时，图片测试 fixture 在本仓库放在 `crates/cloud-ui/tests/fixtures/cloud-ui-demo-256.png`，测试路径已改；不要改回 `apps/cloud-ui-demo/resources/`。
- 新 `cloud-ui` 的 `Cargo.toml` 额外依赖 `cloud-ui-render` / `cloud-ui-text`；根 `Cargo.toml` 已加入 `heic-decoder` / `qcms` / `unicode-segmentation`。
- `crates/cloud-ui-render` 已于 2026-12-14 清掉本地旧元素表扩展（`Element::TextEdit` / `TextBox`、`SvgAlign`、`TextBoxScroll`、`Document::text_edits` / `text_boxes`），与上游 CloudUI 对齐；同步时仍按内容合并并保留本仓库需要的 IME 扩展。
- `crates/cloud-ui` 的 `app_layout.rs` 也有 IME 侧扩展，同步时要保留：`numeric_slide_rail.maximum` 支持 `{{path}}` 绑定（页数这类运行时范围），`custom` 节点名登记进按钮集合（自定义 `icon_button` 的点击按 `ButtonClicked` 报上来），`focus` / `select_all_text` 用于打开编辑窗口时聚焦并全选。`app/mod.rs` 的 `Context::set_opacity`（当前窗口自己淡入 / 淡出）也是本仓库加的，窗口壳在 `update` 之后把 `ctx.opacity` 写进 `AppWindow.opacity`。
- 2026-12-09 同步：CloudUI 把积压改动整理成 6 个提交（MessageDialog 图标、HEIF/ICC、统一圆角与滚动条、数据驱动控件与焦点导航、settings-demo、文档）；库代码本仓库在 2026-12-08 已按工作树同步，这次只更新 `Images/SVG/cloud-ui-message-dialog` 与 `cloud-ui` / `cloudime-ui` 两处 `dialog/message.rs` 内嵌 SVG。
- 2026-12-11 同步窗口高度动画：`WindowOptions::use_window_animation`（缺省 false）/ `window_animation_time`（毫秒，缺省 220），JSON `window` 同名。开启后窗口出现时客户区高度 1 → 目标高度（ease-out），关闭（标题栏 ×、Alt+F4、`Context::close`）先缩到 1 再销毁；动画在窗口壳里按每帧文档高度驱动，分层窗口贴图会自动改窗口大小。动画期间吞掉鼠标 / 键盘 / IME / 光标消息，控件暂时不可交互。动画开始前按目标高度把整帧预渲染一次（含阴影留白），过程中每帧只从缓存位图按当前高度裁一段贴出去，不逐帧重排 / 重绘；展开是最终界面自上而下展开，收起是同一张缓存帧从下往上收起。演示在 CloudUI 的 `apps/window-animation`。
- 2026-12-11 对话框也支持高度动画：`DialogStyle` 新增 `use_window_animation`（缺省 false）/ `window_animation_time`（毫秒，缺省 220）。`BlockingPanel` 打开对话框前先预渲染整帧、按 1 点高度显示后展开；按钮关闭 / 取消先缩回 1 点再销毁。动画期间鼠标 / 键盘 / IME 屏蔽，悬停过渡暂停（重画会把窗口撑回整帧）。
- 2026-12-11 复合控件的辅助窗口强制开高度动画：`ComboBox` / `CalendarBox` / `QuickColorBox` / `QuickFontBox` 弹窗固定 `use_window_animation: true`、`window_animation_time: 200`，出现与收起走窗口壳同一套逻辑。`CalendarBox` 用 `CalendarStyle` 的宽高算弹窗位置（动画中窗口只有 1 点高，读 `GetWindowRect` 会算歪）。
- 2026-12-11 窗口高度动画帧率提到约 72fps：`WM_TIMER` 按 15.6ms 对齐且会被系统合并，实测只有 45–64fps；改用消息循环里的可等待定时器（`SetWaitableTimerEx` 容差传 0 不参与合并，14ms 一帧），动画期间 `timeBeginPeriod(1)` 提升系统时钟精度。`run_native` 的消息循环相应改成 `MsgWaitForMultipleObjectsEx` + `PeekMessage`，窗口壳不再用 `WM_TIMER` 推进高度动画。`cloud-ui` 的 windows features 增加 `Win32_Media` / `Win32_Security`。
- 2026-12-12 窗口高度动画期间不画阴影：新增 `Shadow::invisible()`（留白 / 圆角与 `Shadow::panel()` 一致，颜色全透明），`cloud-ui` 的 app 窗口在 `height_animation` 期间用它出图，动画结束后的那一帧恢复 `Shadow::panel()`。三类对话框（`MessageDialog` / `TextInputDialog` / `TextListDialog`）走 `AuxiliaryWindowTemplate::set_shadow_hidden`：展开前隐藏、结束后恢复并重画这一帧，收起动画也先隐藏；四类下拉复合控件（`ComboBox` / `CalendarBox` / `QuickColorBox` / `QuickFontBox`）走 app 窗口自动生效。详见 CloudUI `docs/design/app-host.md` §2.1.1 与 `dialog.md`。
- 2026-12-13 新增关闭透明淡出：`Context::set_close_fade(true)`，标题栏 × / Alt+F4 / `Context::close()` 都由窗口壳把不透明度在 220ms 内淡到 0 再销毁（与短语编辑窗口的淡入淡出一致，不改窗口高度）。“下载其他词典”窗口用 `WindowOptions::opacity = 0.0` + 应用逐帧 `ctx.set_opacity` 淡入，关闭走窗口壳淡出；设置页遮罩在窗口真正消失后再 0.35→0 淡掉。CloudUI 同步新增 `Context::set_opacity` 与 `set_close_fade`。
- 2026-12-13 QuickColorBox 主按钮左侧加 30pt 实色预览框（连续曲率圆角 8、1 物理像素黑边，内部直接铺当前 RGB，不叠白底 / alpha）；外框与圆角先吸附到物理像素，直边和 1px 边框不发虚，内部不会出现透明色混出的杂色。按钮宽度收到 162，加上 8pt 间距正好占主题页 `color_box` 的 200pt 槽，不再被右侧滚动条压住。颜色绑定每帧同步，切主题 / 改色时预览框跟着变。
- 2026-12-16 形码目录重构：顶层 `shengbi/` 合并声笔飞单 / 飞天为“声笔输入”，子方案放 `shengbi/shengbi-feidan/`、`shengbi/shengbi-feitian/`，`shengbi/config.toml` 记显示名与子方案选择；`wubi/config.toml` 承接原来根 `use_input_scheme.cfg` 的五笔选项（含键位映射参考），根 `use_input_scheme.cfg` 只保留当前顶层方案 `scheme`，旧布局与旧选项由 `migrate_legacy_layout` 自动迁移（升级安装时旧方案目录的 `banks\` 也会并入新目录）；设置页新增“声笔方案”`combo_box`，Server 键位映射从当前形码顶层目录 `config.toml` 读。
- 2026-12-16 双键拼音新增简拼（`[input] use_jian_pin`，与全键拼音共用；设置页双键拼音面板加“使用简拼”开关 `dual-use-jian-pin`）：单键按方案映射声母精确匹配（`v=zh`、`i=ch`、`u=sh`，`z` 不匹配 `zh`），零声母键按 `zero_initials` 首键相同的完整音节组匹配；除原有完整双拼外给出全简拼、首字全码 + 后续声母、前面声母 + 后续全码和任意混合读法（上限 32 种），全部切分与各自按键跨度合进一次 `query_reading` 统一排序（完整读法优先、简拼候选随后），读法也参与整句；候选上屏按 `typed_span_for_syllables` 对齐吃键，选前缀候选剩余按键保留；`SyllablePattern` 增加 `initial` / `group` 精确匹配，字典收窄对这两种模式走精确扫描；带大写辅助码的按键仍走严格解析。
- 2026-12-16 降低双拼简拼对神经模型的影响：整句 `push_sentences` 对双拼改走 `push_shuangpin_sentences`（按层次与静态词库评分排序后取最多 3 种结构不同的读法并行组句、合并去重后统一神经重打分；完整读法可出整句时只用完整层，完整读法组不出整句时才回退到简拼 / 混合读法；全键拼音仍走 `sentence_segmentation` 结构键），知意选词模型与显示用 `representative_segmentation`（取排好序的第一个读法，完整双拼优先、简拼按静态词库 Viterbi 选；见上面“读法分层与静态词库评分”与“双拼整句多读法”），`rerank_choices` 接收切分归一化拼音串（`choice_keys_for_segmentation`：完整音节拼全、简拼用前缀，不再拿方案原始按键按全拼前缀碰运气对齐），双拼送模型串不再随精确词命中频率切换；混合档整句打分门槛 `sentence_scorer_applies_patterns` 对双拼按实际按键两键一音节折算；双拼整句候选 `sentence_rank` 用代表切分的实际简拼数 / 末音节完整度，不再固定拿最佳结构键；`compose_key` 带 `initial` / `group` 标记、`char_emission` 对这两种模式改用 `SyllablePattern::accepts` 精确判定。前一份备份 tag：`backup-2026-12-16-double-pinyin-jianpin`（提交 72855610）。
- 2026-12-16 双拼读法评分降成本：新增 `sentence::lexicon_syllable_score` 复用 `SpanCache` 的 `lex:` 前缀缓存给单音节 / 声母 / 零声母组粗排；B 层超过 8 种时先粗排取前 8 跑完整 Viterbi，其余只按粗排分排序；`query_reading` 的词级查词只遍历排序前 4 种切分（`CANDIDATE_READING_LIMIT`），其余读法不再逐种查词 / 进候选池。异步 Server 路径不变：同步查询只记录待打分文本，神经分回来后重查再排。
- 2026-12-16 双拼解析补 fallback 与残码清理：`expand_with_abbreviations` 在严格 `expand` 整串为空时先跑 `walk_fallback`（两键合法就继续完整配对，拼不成 / 落单的键按声母或零声母组当简拼，下一键重新起音节，手动 `'` 不跨过）；`Reading` 带 `key_count`，`rank_reading_segmentations` 按 `spans` 覆盖率在有完整覆盖读法时丢掉 `ypa` 这类只读前半截的残码切分（只剩残码时保留并扣 `READING_UNCOVERED_PENALTY`）；候选上屏与辅助码对齐仍走 `typed_span_for_syllables` / `typed_auxiliary_for_syllables`。
- 2026-12-16 修双拼辅助码两处：`show_raw_input=false` 展开拼音行漏掉大写辅助码（`parser::Syllable` 带 `auxiliary`、`join_marked` 拼上，`kai'faF` / `ni'haoNH`）；简拼 / 混合读法下逐字辅助码筛选与显示改用候选音节与原始按键对齐（`Table::typed_auxiliary_for_syllables`），简拼 + 辅助码（`nhcF` / `nhcNH`）也能对上，不再按整段读法套别的读法的大写码。
- 2026-12-16 新增“英文单词之间智能插入空格”：`[input] smart_space_between_english_words`（缺省 `true`），全键拼音与双键拼音面板在“中英文混合输入”下方各一个开关、读写同一项。只在中文输入状态、当前方案的中英文混合输入开启时生效；`commit_index` 对 `CandidateKind::English` 且最终上屏文本全是 ASCII 字母的候选，若 `smart_text` 末字是 ASCII 字母，就在前面补一个半角空格（`hello|` 选 `world` → `hello world`）；回车原样上屏的待上屏文本全部是 ASCII 字母（如 `world` / `JsonFile`）也走同一规则，包含中文（如 `Json文件` / `电脑CPU`）跳过；中英混合整句 `Sentence`、英文模式、非纯英文候选、光标前非英文字母都不补。换输入框（`Surrounding.context` 变化）清掉旧 `smart_text`；协议 v30 新增 `CaretChanged`，TSF 在没被吃掉的编辑 / 导航 / 直通按键前通知 Server 清掉本地前文，新开记事本或清空文本后再次输入都不会误带前一个末尾的空格。
- 2026-12-12 形码新增“在候选项显示剩余编码”：`wubi/config.toml` 的 `remaining_codes`（缺省 true），能力位 `[Options] RemainingCodes`。纯五笔候选的完整编码比已敲前缀长时，把剩余那一段填进 `Candidate::auxiliary`，候选窗按来源角标样式画成 `[ms]`。
- 2026-12-12 形码新增“Z 模式自动造词”：`wubi/config.toml` 的 `z_auto_learn` / `z_auto_learn_weight`（缺省 false / 2000，权重 10–65535），能力位 `[Options] ZModeAutoLearn`。z 模式上屏的两字及以上词语，五笔码表没有的按五笔词组规则（二字各取前两码、三字 1+1+2、四字各取一码、多字前三 + 末）算码，写进当前方案的 `WordBank\ShapeCode\<方案>\user-words.tsv`（按方案分家）；已有词不重复造。
- 2026-12-12 形码用户词按方案分家：`FrequencyLearner::from_path_with_banks` 第三个参数给 `shape` 路径，`Learner::set_shape_words_path` 切方案时写回旧文件、读新文件；旧的共享 `%APPDATA%\CloudIME\user-shape-words.tsv` 启动时复制给每个现有方案并改名 `.legacy`。形码的导入词库放方案目录 `banks\*.tsv|*.txt`，跟 `table.tsv` 合并解析，设置页“形码输入”面板能导入 / 移除。
- 2026-12-12 设置页“词库”新增用户自造词表：列出 `UserWordBank.db` 每条（词 / 拼音 / 语言 / 当前权重），可改权重（`base = 新权重`、重选次数清 0）或删除；Server 在跑时走 `ClientMessage::UserWord` 改内存并立即 flush（`PROTOCOL_VERSION` 27→28），连不上才直接改文件。
- 2026-12-12 设置页“导入词库”支持 `.qj` / `.tsv` / `.txt` / Rime `.dict.yaml` / 搜狗 `.scel` / 百度 `.bcd`：非 `.db` 先调随包的 `cloudime-dict-convert import` 转临时 `.db` 再导入（工具新增 `import` 子命令，随安装包分发；文本权重低于 100 抬到 100，缺拼音的词用内置 `Dict.db` 补读音）。
- 2026-12-12 智能符号改为空格**松开时**才上屏：协议 `KeyEvent` 增加 `pressed`（`PROTOCOL_VERSION` 24→25），TSF `OnKeyUp` 只把输入法吃掉过的空格转给 Server；按住超过 1000ms 松开插入普通空格，≤1000ms 才按单 / 双击规则换符号。
- 2026-12-13 新增无初始窗口的宿主入口 `run_host` / `AppHost` / `HostWake`：宿主线程跑消息循环，`AppHost::open_window` 建第一块窗口，`HostWake::wake()` 从别的线程唤醒并在宿主线程跑回调；`AppHost::quit()` 退出。`WindowId` 同时补了 `show(Option<(i32, i32)>)` / `hide()`，宿主可以操作别的窗口的显隐。Server 的脚本窗口线程用它（见 `apps/windows/server/src/ui/script_host/`）。
- 2026-12-14 同步键位映射参考的通用辅助窗口能力：`cloud-ui` 的 `AuxiliaryWindowTemplate` 增加 `Content::KeyMap` / `set_key_map` / `set_symbol_key_map`（接收 `cloud_ui_render::KeyMapLayout`，沿用格子尺寸 / 最低高度 / 符号窗口逻辑），`auxiliary::Asset` / `Assets` 加同名转发；`cloud-ui` 仍不依赖 `cloudime-platform`。Server 侧新增 `ui/key_map::to_render_layout` 适配平台版面，只读 spike 在 `apps/windows/server/examples/key_map_spike.rs`，测试在 `apps/windows/server/tests/key_map_spike.rs`，结论见 `docs/plan/server-cloud-ui-migration.md`。
- 2026-12-14 Server 候选窗 / 状态条 / 状态提示 / 键位映射参考 / V 模式说明已迁到 `cloud_ui`，候选窗口按 `in_process` 自行收起资产，真机回归记录见 `docs/plan/server-cloud-ui-migration.md`。
- 2026-12-14 同步 `Context::set_no_activate`：上游 CloudUI 先在 `D:\Programming\RUST\CloudUI` 补回窗口命令（`WS_EX_NOACTIVATE` 运行时开关）并更新 `app-host.md` / `cloud-ui-app.md`，再同步回本仓库；SSI 第 7 页切页与 `key_map_spike` 测试不再引用 `cloudime-ui`。IDS / SSI 迁到 `cloud-ui`：窗口选项改 `minimum_width` / `minimum_height` + 无边框默认，主题改 `cloud_ui::Theme` + 本地深色映射，输入框改 `TextEditField` 并由应用处理 `take_changed` / 焦点 / IME 同步；`crates/cloudime-ui` 与 workspace 依赖已删除。
- 2026-12-14 脚本窗口兼容残留清理：删除 `cloud-ui-render` 的旧 `Element::TextEdit` / `TextBox` 标记与控件，以及 `cloudime-script/src/window.rs` 的 v1 元素表解析、`set_content` / `text_list` / 区域 API / `create_dialog` 等旧窗口代码；`layout_file.rs` 只保留 AppLayout 顶层检查，`script_host` 只消费 AppLayout 窗口请求。
- 2026-12-14 AppLayout `window` 新增可选 `background`（`#RRGGBB` / `#AARRGGBB`）：缺省仍用主题 `Theme::background`，设置后整窗背景（标题栏透明叠在它上面）改用它；上游 CloudUI 提交 `72c0727` 后同步回本仓库。云朵记事本布局用 `#FFFFFFFF` 统一整窗/双栏纯白背景。
- 2026-12-14 AppLayout 根页面高度扣除标题栏（上游 CloudUI 提交 `bb76542`）：`title_bar: true` 时把根页面节点固定为 `host_height - Theme::title_bar().height`，避免 `align: stretch` / `grow` 的页面撑满整窗导致底部被裁掉。TSF 按键转发前调用 `AllowSetForegroundWindow(ASFW_ANY)`，脚本窗口在 Server 进程里 `SetForegroundWindow` 不再被系统拦下。
- 2026-12-14 `run_host` 在最后一个窗口关闭后不再退出消息循环（`run_native` 保持原行为）：此前脚本宿主线程会在首次关闭脚本窗口后结束，`ScriptHostHandle` 之后的窗口请求全落到已断开的通道里，导致云朵记事本关一次后再也打不开。
- 2026-12-21 后台重排唤醒统一节拍：`cloudime_core` 导出 `RESCORE_DEBOUNCE`（30ms）、`RESCORE_POLL_INTERVAL`（20ms）、`RESCORE_MAX_WAIT`（2s）与 `Wake` / `WakeSlot`，整句与选词 worker 交结果时 `wake.ring()`；Server `dispatch/rescore/state.rs` 改用核心常量，`ipc/pipe.rs` 注入 `Work::Wake` 唤醒回调，工人循环收到后立刻拉取结果，不再等固定轮询间隔。
- 2026-12-21 句末英文与纠错竞争：`engine/query/english_tail.rs` 新增 `competes_with_correction` 与 `best_correction_score`，句末英文词与纠错读法按静态分公平比较；非邻键替换扣 3.0、边界越界残缺拼音扣 10.0，补充 3 个英文混输回归用例。
- 2026-12-21 全拼跨音节边界换位：新增 `engine/query/boundary.rs`。完整全拼且原样整句由弱词组成时，对相邻弱词边界尝试末三键换位（`limaina` 的 `main` 修成 `mian` + `a`，给出“里面啊”），过 `is_boundary_transpose` 且修后整句静态分领先 2 nat 才插到前排备选位，不抢首选；上屏时按 `correction/typo` 记敲错学习。
- 2026-12-21 学习与撤回增强：`Learner` 增加 `learn_auto_word` / `is_auto_user_word` / `has_user_word` / `penalize_skipped` / `restore_skipped`；`UserWordBank.db` 增加 `auto` 列并兼容旧库，自动造词以低权重收录（上限 20），选满 3 次转正，手动造词不降级；显式重选时对首位隐式降权并把增量记进 `LastCommit`，撤销时退回；只删词尾后改选支持只退回被替换词的词尾学习（`Commit::apply_retraction` 按 `keys_spell` / `syllables` 处理）。
- 2026-12-21 整句展示上限与知意重排：`sentence_display_limit` 按音节数递减前台整句上限（0–2 → 1、3–4 → 3、5+ → 2）；`ALTERNATE_MIN_SYLLABLES` 降到 3，3 音节起进入 16 条整句池和知意选词重排；Viterbi `k > 1` 时每格保留 `NBEST_HISTORIES.min(k)` 条来路以产出真实多路径；`rerank_choices` 在 Balanced/Saver 下为整句池后的全覆盖词级候选预留窗口、按截断后的位置修正词级先验，`multi_sentence_pool` 混排时统一 1.0 尺度；同音词按读法合并概率，末音节未打全的补全词仍能靠知意升上来；整词路径只来自用户自造词时不再蒸发后面的真整句。
- 2026-12-22 同步上游 CloudUI 篮子（`basket`）动态控件：新增 `crates/cloud-ui/src/basket/`（文件占用句柄、唯一标识符、容量 / 扩展名过滤、`Stream` / `Text` / `Binary` 三种读写形式及 `discard` / `reload` / `clear` / `clone_to_file` / `pick_up` / `read_file` / `save_file` / `synchronize`）、`view/basket.rs`（圆角填充、实线 / 虚线边框与文字）、`AppLayout` 的 `basket` JSON 节点 / `basket_*` API / `LayoutEvent::BasketFilesDropped` / `LayoutEvent::BasketWarning`，以及窗口壳 `DragAcceptFiles` + `WM_DROPFILES` → `AppEvent::FilesDropped`；`cloud-ui` 的 windows features 增加 `Win32_Storage_FileSystem`。脚本窗口把 `BasketFilesDropped` / `BasketWarning` 转成 `window` 事件 `files_dropped` / `basket_warning`；`win:basket(name)` 通过同步钩子 `ScriptWindowSink::basket` → `HostCommand::Basket` → `WindowUpdate::Basket` 在 CloudUI 宿主线程执行 `files` / `picked` / `discard` / `reload` / `clear` / `clone_to_file` / `pick_up` / `read_file` / `save_file` / `synchronize`，`read_file("stream")` 返回 Lua 数据流对象。上游设计文档在 CloudUI 仓库 `docs/design/basket.md`。
- 2026-12-23 同步上游 CloudUI 的 SSI 迁移前置能力：新增 `crates/cloud-ui/src/view/tile_grid.rs`（`View::tile_grid`、`TileGridStyle` / `TileItem` / `TileKind` / `TileSlot`）与 AppLayout `tile_grid` 节点（`items` 绑定、`grid_width` / `grid_height` / `tile_size` / `padding` / `text_size`，左键 `TileGridClicked`、右键 `TileGridSecondaryClicked`、悬停 `TileGridHovered`，区域名 `{name}.tile_grid.{index}`）；`text_button` 增加 `font_size` / 背景与文字四态颜色 / `selected` 绑定及选中配色；`label` / `text_block` 的 `color` / `size` / `font_family` 支持绑定；`button_slide_rail` 增加 `padding` / `gap` / `radius` / `thumb_inset` 且 `text_size` 支持绑定；新增 `AppLayout::blur()`；`tile_grid` 的悬停背景 / 文字 / 描边复用 `text_button` 的 120ms `hover_progress` 过渡（`TileGridStyle` 增加 `hover_text`，`Document.animating` 驱动 16ms 重绘），JSON 节点增加 `hover_background` / `hover_border` / `hover_text` 颜色覆盖；悬停动画状态的 key 按格子类型 / 逻辑坐标 / 文字标识而不是项下标，避免列表增删重排时旧悬停进度落到别的格子（日文假名切换变体隐藏部分假名时，左侧格子会误显悬停色）；`text_edit` 增加 `background` 字段（主题 token 或颜色字符串，覆盖编辑框内部填充色）。本仓库 `app_layout.rs` 原有的 IME 扩展（`numeric_slide_rail.maximum` 绑定、`custom` 图标按钮事件、`select_all_text` 等）与 Table 单元格纵向对齐保持不变。上游文档见 `D:\Programming\RUST\CloudUI\docs\design\app-layout.md`。
- 2026-12-21 TSF 候选窗锚点与空对退格：`edit/anchor.rs` 增加 `has_layout` / `plausible`（高为正且宽高不能都不足 2 像素），过滤 AutoCAD 的 1×0 / 1×1 屏幕角残片并单独记录 `TS_E_NOLAYOUT`；组句文字写入前先量插入点作段首种子，组句期间量不到时按“本拍量到 → 本段锚点 → 系统 IME 小窗 → 同窗口上次位置 → 等待/鼠标”取锚点，失败时置补报标记，轮询每拍开只读会话重测，每键最多 6 次。成对补全后在 `edit/update.rs` 挂瞬态 `VK_BACK` 保留键，退格命中时核对光标前后一对（或补完 2 秒内读不到后文、250ms 内刚发过左移）后用 `VK_BACK + VK_DELETE` 一起删，否则只发普通退格；`CaretChanged` 同时清掉 Server 的 `pending_close`。
- 2026-12-26 同步上游 CloudUI 编辑框边框修复（提交 `df255ef`）：`TextEditStyle::border_width` 按物理像素解释（缺省 1px，不随 DPI 缩放），`border_points` 把正宽度取整至少 1 物理像素再按窗口 scale 换成点；单行高度间隙与四边内缩都用它，离屏层里外框与内填充四边吸附后宽度一致（150% 下不再出现左/上 2px、右/下 1px），新增 120%～200% DPI 回归测试。上游文档在 CloudUI 仓库 `docs/design/app-layout.md`。
- 2026-12-31 同步上游 CloudUI 加载条（`loading_bar`）静态控件：新增 `crates/cloud-ui/src/view/loading_bar.rs`（`LoadingBarStyle::{Progress, Bounce}`、`View::loading_bar(style, value)`；两条胶囊圆角矩形沿用水平滚动条的 6pt 厚度 / 圆角 / 轨道与滑块配色，缺省 180 × 6 点，无命中区域、不进焦点顺序）；`progress` 滑块左端贴齐轨道并随 `value` 变宽，`bounce` 固定宽度滑块单程 1 秒左右往返直到 `value == 100` 停成满条（`Document.animating` 驱动 16ms 重绘）；`AppLayout` 增加 `loading_bar` JSON 节点（`style` / `value` 均可绑定，`value` 超过 100 自动按 100，非负整数校验，允许进 `list_box` 静态行模板）。本仓库 `app_layout.rs` 原有的 IME 扩展保持不变。上游文档见 `D:\Programming\RUST\CloudUI\docs\design\app-layout.md` §3.14 与 `view-controls.md` §10.2。
- 2026-12-26 同步上游 CloudUI 控件边框统一（提交 `6fe947a`）：`view::border_points` 把物理像素线宽取整至少 1px 再按窗口 scale 换成点；文本按钮 / 图标按钮、面板（`add_panel` 与 `Element::Panel`）、篮子、按钮滑轨、方格悬停描边、ActivePanel 边框、列表盒复选框与对话框按钮统一改为固定物理像素，不再随 DPI 变粗；单行编辑框高度、`TextInputDialog` 文本区间隙也用同一换算。列表盒 / 文本列表原本在物理像素图层里按整像素描边，保持不变；单选 / 复选 / 开关 / 滑轨 / 色块 / 提示图标原本已按物理像素。新增按钮与面板在 150% 下的回归测试。
- 2026-12-26 IMM32 兼容层专项：`edit/imm32.rs`（默认位置指纹、CANDIDATEFORM 三级降级、IMN_OPEN/CLOSE 线程状态机、DPI 行高合成）、`edit/transitory.rs`（`TS_SS_TRANSITORY` 与 Win32 Edit/RichEdit 后字探测）、锚点日志来源与 GUI caret 兜底、UIElement 改为组合建立后再注册、`cloudime-uiless-host --imm`、`host_drawn_candidates` 缺省内置 `MapleStory.exe`。
- 2026-12-26 输入体验与数据治理三项：选择记录按候选完整全拼归一化（`wod` / `wode` 共享 `wo de` 键，查询取输入键与完整拼音键最大，撤销一并退回）；TSF 轮询帧变更时同步已写进应用的行内拼音；配置增加 `config_version` 版本迁移（旧标点改名先于旧键搬迁），设置“调试”页新增“重置学习数据”（协议 v32 `ResetLearning` / `LearningReset`，`Engine::reset_learning` 清空词频 / 用户词 / 自造词 / 选择 / n-gram / 敲错 / 个人英文 / 形码词 / 统计 / 生词本并落盘）。
- 2026-12-26 Lua 脚本 `combination_modifiers` 放全：`ctrl` / `alt` / `shift` / `win` 的任意非空组合都接受（共 16 种位图，新增 `win` / `win+alt+shift` / `win+ctrl+alt+shift` / `ctrl+alt+shift` / `shift` 等），`+` 顺序与大小写随意；TSF 的 `InputSettings.script_key_modifiers`（u16 位图）与 `system_hotkey`（`MOD_WIN`）原本就按位图通用，协议不变。`lua.md`、`Scripts/template.lua`、`docs/design/script.md`、用户文档同步。
- 2026-12-26 Lua 文件对话框 / 剪贴板清空 / 快捷键等待：新增 `cloudime.window.save_file_dialog{…}:show()`（系统 `IFileSaveDialog`，支持缺省目录 / 文件名 / 扩展名 / 过滤器，`default_dir` 会先去掉 `\\?\` 扩展路径前缀再交给 Shell，返回路径或取消 `nil`）；新增 `cloudime.clipboard.clear()`（`EmptyClipboard`）；`cloudime.keyboard.press` 发送前改为等待全部物理修饰键松开（不再只等组合键自身的修饰键），配合 `Win+Alt+F11` 脚本先快照剪贴板再 `Ctrl+C`。脚本仓库新增 `quick-save`“快速存储”。
- 2026-12-26 Lua 候选窗取消 API：新增 `cloudime.candidate.cancel(keep_input)`（`keep_input` 缺省 false 取消并关闭，相当于 Escape；true 相当于 Insert 只上屏已选文本并关闭；以词定字 / 多释义选择 / u 非字母态 / i 脚本列表等不支持 Insert 时回退取消）。Runtime 请求 → `ScriptActions.cancel` → `Router::cancel_composition`；按键 / 无按键回调 / 后台 worker / candidates / 系统热键 / manual 路径都接入，协议不变。
- 2026-12-26 脚本窗口建窗前 `set_text` / `focus_text`：AppLayout 的自绘编辑框要等第一次 `build` 才登记进 state，`ScriptWindowApp` 在首次 `view` 建出控件后补写文本 / 聚焦并请求一帧重绘；此前在线查询 / 小牛窗口建窗时 `win:set_text("query"/"source", …)` 失败导致输入框空白。
- 2026-12-26 脚本 `cancel` 后的残留拼音：系统热键没有 TSF `KeyResult` 那一拍，`apply_poll_frame` 收到空帧时补上 `set_composing(false)`；窗口抢焦点早于 80ms 轮询、应用提前终止组句时，`CompositionSink::OnCompositionTerminated` 用 `ecWrite` 清掉刚定下来的拼音（仅当 Server `Commit` 返回 `None`、缓冲已被 `cancel` 清掉），普通失焦仍保留原样拼音。
- 2026-12-26 Lua 候选窗状态 API：`cloudime.candidate.is_showing()`（`Viewport` 增加可见原子量，经 `CandidateSink::is_showing` / `ScriptRuntimeShared.candidate_showing` 给脚本）、`cloudime.candidate.highlight.get_text()`（`ScriptCandidatesSnapshot.highlight` 每次同步刷新高亮候选 `display_text()`）与 `cloudime.candidate.highlight.set_text(text|nil)`（`ScriptActions.highlight_text` → `apply_candidate_actions` 改高亮候选 `display`，只改显示不改上屏文本；nil 恢复默认；无高亮候选忽略；类型严格）。协议不变。
- 2026-12-26 仓颉五代接入 Z 模式：`cangjie/scheme.toml` 写 `ZModes = true`、`Wildcard = false`（标准 / 速成共用；非开头的 `z` 仍是编码字母），第一个键 `z` 走临时拼音并在候选右侧标仓颉完整码（标准 1–5 码 / 速成 1–2 码，简繁输出后按显示字形重查）；`[Options] ZModeAutoLearn = true` 让“Z 模式自动造词”对仓颉生效，`learn_z_mode_word` 按 `encode_cangjie_phrase` 写入当前标准 / 速成用户词（码表已有则跳过，权重沿用 `z_auto_learn_weight`）。仓颉的用户选项独立存 `cangjie/config.toml`（`mode` / `extended_chars` / `z_auto_learn` / `z_auto_learn_weight`，与 `wubi/config.toml` 互不影响），安装包像 `wubi/config.toml` 一样只在没有时铺一份（`Excludes: "config.toml"` + `onlyifdoesntexist`）。
- 2026-12-29 自造词修复：自动词改成 `base` 保存真实初始权重、未转正时 `weight()` 才压到 20，复用满 3 次转正后恢复正常权重（旧库只存过 20 的补到 2000）；分次选词 / 整句上屏 / 两段连选再次拼出已有自造词也记一次复用（`Learner::reuse_user_word`），同一趟上屏 `try_auto_word` 与 `finish_buffer` 去重；设置页显式改权重清 `auto` 转正。设置页读自造词列表前先 `server::flush_learning()`，不再漏看 Server 内存里还没到 60 秒落盘周期的自造词。
