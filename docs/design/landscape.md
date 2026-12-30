# 同类项目与数据源

## 水杉输入法（MetasequoiaIME）

- https://github.com/metasequoiaime/MetasequoiaImeTsf
- Windows 专用，纯 TSF，自研引擎（非 Rime），GPL-3.0。截至 2026-09 约 950 star，近期新增 5000+ 用户。
- 已经实现了“候选旁显示译文”：竖排候选窗中为候选项显示中文与**所选语种**的互译，每项最多两条简短释义；
  本地词典优先，未命中可走腾讯云 TMT 或自建 DeepLX 兼容服务。
- 另有日文罗马字输入模式、中英混输。
- issue 里翻译功能相关的反馈占比不低（错译、想直接上屏译文、日语学习模式加罗马音、短语翻译不准），
  说明用户在实际使用这个功能。

对云朵输入法的意义：

- 云朵输入法相对水杉的差异：Rust 写的平台无关 Core、更克制的候选窗口。
- 云朵输入法的输入法本体需要先达到“不比水杉差”这条线。
- 水杉的 TSF 代码可以作为 Phase 5 的参考，但它是 GPL-3.0，除非云朵输入法也选 GPL，否则不能搬。
- 水杉的进程结构（TSF DLL + 独立 Server 进程 + UI）是 Windows 平台层应采用的结构。

## Rime

- https://rime.im/
- librime（C++，约 5 万行）+ 各平台前端，Windows 上是 Weasel（小狼毫）。
- 云朵输入法的“Core + 薄壳”架构与 Rime 相同，Rime 证明了这个结构能跑十几年。
- Rime 候选自带 comment 字段，前端显示在候选旁。

## 数据源

| 用途 | 来源 | 许可 | 备注 |
|---|---|---|---|
| 拼音词库（产品） | **万象拼音**（[`amzxyz/rime-wanxiang-data`](https://github.com/amzxyz/rime-wanxiang-data)）的 14 个中文词库：`zi` / `jichu` / `cuoyin` / `duoyin` / `diming` / `mingren` / `yiren`，以及 `yixue` / `huaxue` / `yaopin` / `wuzhong` / `taifeng` / `fangyan` / `shici`；2026-11-24 快照 | **CC BY 4.0**（AMZXYZ / 万象拼音） | `dict-convert wanxiang` 去调、`ü → v`、`j/q/x/y` 后的 `u` 是 ü，统一写 `v`、`n/ng → en/ng`、`m → me`，按 `(词, 拼音)` 取最大权重合并；再 `word-bank` 生成 `WordBank\Dict.db`。修改说明见 `assets/lexicon/WANXIANG.md`，许可证全文见 `assets/lexicon/LICENSE-CC-BY-4.0.txt`。旧的自建字表 / 常用词 / THUOCL 链路已停用；英文词表不动，语言模型 2026-11-26 已用万象词库重建（140 万词 / 600 万条二元） |
| 五笔词库（产品） | 极点五笔社区词库（[`KyleBing/rime-wubi86-jidian`](https://github.com/KyleBing/rime-wubi86-jidian)）的 `wubi86_jidian.dict.yaml` | **MIT**（Copyright (c) Kyle Bing） | 转成 `InputSchemes\ShapeCode\wubi\table.tsv`；许可全文与修改说明见 `InputSchemes/ShapeCode/wubi/LICENSE-wubi86-jidian.txt` / `NOTICE.md` |
| 英文词表（产品） | 同一数据包 `05_english`：ESDB（en-wl/wordlist，MIT-like）、CSpell software-terms（MIT）、typos 误拼对照（MIT） | 均宽松，许可原文随包 | `dict-convert english` 取纯字母词 9.5 万，词频 wordfreq；误拼对照表生成 `english-typos.tsv`，供 `[input] english_correction` 使用（见 `english-correction.md`）。取代雾凇 en_dicts |
| 语言模型语料 | 中文维基（HF `wikimedia/wikipedia` 20231101.zh） | CC BY-SA 4.0 | 百科体，第一人称、口语词几乎没有（去 / 累 这类词计数极低），单独用它整句会偏向地名术语；由它统计的 bigram 表按 CC BY-SA 对待 |
| 语言模型语料 | LCCC（清华 `thu-coai/lccc`，微博对话） | MIT | 口语对话，补维基缺的日常用语；两份语料合并统计。`tools/corpus/parquet_to_text.py` 转文本，`dict-convert bigram` 统计 |
| 语言模型 | Rime 八股文 / octagram | essay 只是词频表；octagram 是 LGPL | 未采用：essay 没有二元信息，octagram 文件格式是 Rime 私有的 |
| 英文词频 | wordfreq（Python 包） | 代码 MIT，数据 CC-BY-SA 等 | 只取每个词的 Zipf 频率数字给英文补全排序，`tools/corpus/english_frequency.py` 生成 `english-frequency.tsv`（gitignore） |
| 拆字 / 笔顺（产品，编进 Core） | 开放词典网汉语拆字字典（<http://kaifangcidian.com/>）；CNS11643 笔顺资料加大陆笔顺顺序覆盖表；青简输入法部件别名表 | 拆字数据 **CC BY 3.0**；笔顺按 CNS11643 / 覆盖表来源；`parts.tsv` 沿用青简（GPL-3.0-or-later） | `data/chaizi/chaizi.tsv` / `stroke.tsv` / `parts.tsv` 由 `include_str!` 编进 `cloudime-core`，不另装文件；取自青简提交 `e5467ebc`，说明与 SHA-256 见 `data/chaizi/README.md` |
| 双拼辅助码（产品） | 墨奇码（[`gaboolic/moqima-tables`](https://github.com/gaboolic/moqima-tables)）的 `moqima_gb18030.txt`；万象自然码辅助码（[`amzxyz/rime-wanxiang`](https://github.com/amzxyz/rime-wanxiang)）经 `HowcanoeWang/rime-lua-aux-code` 的 `aux_code/ZRM-wanxiang.txt` 整理 | 墨奇码 **MIT**（Copyright (c) 2024 gaboolic）；万象自然码 **CC BY 4.0**（AMZXYZ / 万象拼音） | 生成为 `assets/auxiliary/墨奇码.tsv` / `万象自然码.tsv`；安装包装到 `assets\auxiliary\`，首次运行播种到 `InputSchemes\DoubleKeysPinyin\AuxiliaryCodes\`；来源、修改与许可原文见 `assets/auxiliary/README.md` 与 `assets/auxiliary/licenses/` |

## 许可策略

- 代码：GPL-3.0-or-later（2026-09-07 定，此前测试阶段是“保留所有权利”）。选强 copyleft 是为了堵闭源抄走，与鼠须管 / 水杉一致；名字与 logo 不授权。
  `LICENSE` 与 README 保持一致（原先设置“关于”页还显示一份摘要，该页已删）。
- 产品数据的源文件进 `assets/`（`assets/lexicon/` 英文词库源与万象的来源 / 许可说明），带各自的许可证与署名文件；
  万象 77 MB 的 YAML 源不随仓库，快照、修改与重建命令记在 `assets/lexicon/WANXIANG.md`；语料、Unihan 这类体积大或可重新下载的中间输入放仓库根目录 `data/`（gitignore），生成物在 `data/generated/`。
  许可与本项目不兼容的数据（雾凇拼音）已不再使用，连开发测试也不用，免得产品数据被它污染。
  例外：仓颉尾锚表 `InputSchemes/ShapeCode/cangjie/stem.tsv` 来自 Rime `cangjie5.stem.dict.yaml`，按上游 LGPL-3.0 / GPL 单独作为数据文件保留并附许可全文，不混入其他数据源；其余仓颉码表（Jackchows MIT）与短语表（内部词库派生）仍各自独立。
- 数据文件不并入代码许可：每个数据源在 `assets/` 下带自己的 LICENSE 和署名文件，README 里列出。
  CC BY 只需署名；CC BY-SA 的 share-alike 只约束数据本身及其修改版，不传染到代码。
- 致谢清单 `assets/documents/thanks.md` 在仓库 `assets/documents/` 下维护，并随安装包装进安装目录 `assets\documents\` 下：装机后用户能直接看到第三方数据、模型、
  字体与个人贡献的署名；新增随包来源时同时更新它和本页。
- 每新增一个数据源或依赖，同步更新上表和 README 的 License 一节。
- GPL 项目（水杉、部分 Rime 前端）的代码只能读不能搬。

## 随包数据清单

产品包里带的数据与各自的许可：

| 数据 | 来源与许可 |
|---|---|
| 中文词库 | 万象拼音（AMZXYZ，CC BY 4.0），14 个中文词库合并；去除声调、`ü → v`、合并与权重清洗 |
| 五笔词库 | 极点五笔社区词库（KyleBing/rime-wubi86-jidian，MIT，Copyright (c) Kyle Bing） |
| 仓颉五代码表 | Jackchows/Cangjie5 `Cangjie5.txt`（MIT，一般排序，简繁共用；核对提交 `c9b64e77`）转成 `InputSchemes\ShapeCode\cangjie\table.tsv`，保留同一字全部地区字形码；许可全文与修改说明见 `cangjie/LICENSE-Cangjie5-MIT.txt` / `NOTICE.md` |
| 仓颉尾锚表 | Rime/rime-cangjie `cangjie5.stem.dict.yaml`（文件头 GPL，仓库 LICENSE LGPL-3.0；独立数据文件 `cangjie/stem.tsv`，许可全文 `cangjie/LICENSE-rime-cangjie-LGPL-3.0.txt`；自动造词尾码用） |
| 仓颉短语表 | 云朵中文词库（`WordBank\Dict.db`，万象等 CC BY 4.0）按仓颉规则自动编码生成 `cangjie/phrases.tsv`；来源与重建命令见 `cangjie/NOTICE.md` |
| 语言模型 | 中文维基百科（CC BY-SA 4.0）与 LCCC（清华大学 CoAI，MIT）语料统计；说明见 `assets/lexicon/LANGUAGE-MODEL.md`，CC BY-SA 全文随包 |
| 英文词表 | ESDB / SCOWL（© Kevin Atkinson，按其许可保留版权声明）；CSpell 词典（MIT）；typos（MIT）；词频来自 wordfreq（代码 MIT，数据 CC BY-SA） |
| 汉字读音 | Unihan（Unicode Inc.，Unicode License V3）；说明见 `assets/lexicon/UNIHAN.md`，许可全文随包 |
| 本地词典 | 青简输入法的 LLM 离线生成释义表（青简自建，模型输出）；云朵转成 `.db` 并补拼音 / 首字母；说明见 `LocalDictionary/README.md` |
| 含章模型 | 青简训练的含章·通变 / 知微，GPL-3.0-or-later；说明见 `Models/README.md`，GPL 全文随包（根 `LICENSE`） |
| 知意模型 | 东南大学张厂，Apache-2.0；`Models/laya-zhen-long-l12-int8g/LICENSE` 随包 |
| 组字数据 | BabelStone IDS（Andrew West，事实数据，上游声明可自由使用）；说明见 `assets/ids/README.md` |
| 拆字 / 笔顺 | 开放词典网汉语拆字字典（CC BY 3.0）、CNS11643 笔顺资料、青简部件别名表（GPL-3.0-or-later）；编进 Core，说明与哈希见 `data/chaizi/README.md` |
| 取名 / 车牌 | 取名表与车牌表由云朵项目本地生成，无需第三方许可；双拼辅助码见上表（随包带墨奇码与万象自然码） |

各许可证原文在 `assets/` 对应目录下。雾凇拼音（GPL）已彻底移除，不要再引入。
