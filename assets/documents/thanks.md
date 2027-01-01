# 致谢

云朵输入法是基于 [青简输入法](https://qingjian.app) 修改的输入法。下面按类别记录直接使用的项目、数据、模型与字体，并对为云朵输入法做出贡献的个人/组织做出致谢；
新增随包数据或有特殊许可的依赖时，请同步更新本文件，并在对应目录保留许可证原文。

## 特别致谢

## **[Panic~大佬](https://github.com/yenharvey)**

云朵输入法从诞生到每一个细小的进步，都离不开Panic大佬的指导，在此特别致谢。

## 输入方案与词库

- **极点五笔社区词库**（[KyleBing/rime-wubi86-jidian](https://github.com/KyleBing/rime-wubi86-jidian)，MIT，Copyright (c) Kyle Bing）：
  五笔 86 主码表 `table.tsv`；许可全文见 `InputSchemes/ShapeCode/wubi/LICENSE-wubi86-jidian.txt`。
- **Rime / 小狼毫**（<https://rime.im/ >）：输入法“Core + 薄壳”架构与方案数据的先行者。
- **《通用规范汉字表》**（教育部、国家语委）：汉字字表；iDvel 转录，shengdoushi 分级核对。
- **《现代汉语常用词表（草案）》**（教育部 2008）：常用词与读音；liuxilu 校对版。
- **THUOCL**（清华大学自然语言处理实验室，MIT）：领域词。
- **Unihan**（Unicode Consortium，Unicode License v3）：汉字读音。
- **开放词典网**（<http://kaifangcidian.com/>）：汉语拆字字典（**CC BY 3.0**），`u@` 拆字数据来源；说明见仓库 `data/chaizi/README.md`。
- **CNS11643 中文标准交换码**：笔顺资料加大陆笔顺顺序覆盖表，`u@` 笔顺数据来源；说明同上。
- **青简输入法**（[qingjian-team](https://github.com/qingjian-team/qingjian)，GPL-3.0-or-later）：`u@` 拆字使用的 `chaizi.tsv` / `stroke.tsv` / `parts.tsv` 与上游生成链说明；说明与 SHA-256 见仓库 `data/chaizi/README.md`。
- **中文维基百科**（CC BY-SA 4.0）：语言模型语料之一。
- **LCCC**（清华大学 CoAI，MIT）：语言模型语料之一。
- **ESDB / SCOWL**（[en-wl/wordlist](https://github.com/en-wl/wordlist)，© Kevin Atkinson，MIT-like）：英文词表。
- **CSpell software-terms**（[cspell-dicts](https://github.com/streetsidesoftware/cspell-dicts)，MIT）：英文技术词。
- **typos**（[crate-ci/typos](https://github.com/crate-ci/typos)，MIT / Apache-2.0，本包采用 MIT）：误拼对照。
- **wordfreq**（[rspeer/wordfreq](https://github.com/rspeer/wordfreq)，代码 MIT，词频数据按 CC BY-SA）：英文词频。
- **AMZXYZ**（ https://github.com/amzxyz ）：**[万象拼音](https://amzxyz.github.io/rime-wanxiang/)** 作者。内置中文词库来自 [`rime-wanxiang-data`](https://github.com/amzxyz/rime-wanxiang-data) 的 14 个中文拼音词库（CC BY 4.0，协议主页 <https://creativecommons.org/licenses/by/4.0/>）；云朵去除了声调、合并词库、清洗权重并补了 `哼 hng`。修改说明见安装目录 `WordBank\WANXIANG.md`，许可证全文见 `WordBank\LICENSE-CC-BY-4.0.txt`；仓库源文件在 `assets/lexicon/`。
- **王永民**：五笔输入作者。
- **朱邦复**：仓颉输入作者。
- **倉頡五代補完計劃**（[Jackchows/Cangjie5](https://github.com/Jackchows/Cangjie5)，MIT）：仓颉五代码表 `table.tsv`（来自《五仓世纪》修订）；许可见 `InputSchemes/ShapeCode/cangjie/LICENSE-Cangjie5-MIT.txt`。
- **Rime / 仓颉方案**（[rime/rime-cangjie](https://github.com/rime/rime-cangjie)，LGPL-3.0 / GPL）：仓颉尾锚表 `stem.tsv`；许可见 `InputSchemes/ShapeCode/cangjie/LICENSE-rime-cangjie-LGPL-3.0.txt`。
- **仓颉之友·馬來西亞**（chinesecj.com）：《五仓世纪》仓颉码表来源。
- **周志农**、**何海峰**：自然码双拼、小鹤双拼作者。
- **墨奇码**（[gaboolic/moqima-tables](https://github.com/gaboolic/moqima-tables)，MIT，Copyright (c) 2024 gaboolic）：双键拼音内置辅助码 `墨奇码.tsv`，取自 `moqima_gb18030.txt`，由云朵去掉拆分列、统一大写并排序；说明与许可全文见安装目录 `assets\auxiliary\README.md`、`assets\auxiliary\licenses\LICENSE-MIT-moqima.txt`。
- **万象自然码辅助码**（AMZXYZ / 万象拼音，[amzxyz/rime-wanxiang](https://github.com/amzxyz/rime-wanxiang)，CC BY 4.0，协议主页 <https://creativecommons.org/licenses/by/4.0/>）：双键拼音内置辅助码 `万象自然码.tsv`，经 `HowcanoeWang/rime-lua-aux-code` 的 `aux_code/ZRM-wanxiang.txt` 整理为“字→码”，云朵改为制表符分隔、统一大写并去重排序；修改说明与署名见 `assets\auxiliary\README.md`，许可全文见 `assets\auxiliary\licenses\LICENSE-CC-BY-4.0.txt`。
- **首道双拼** https://github.com/shoudaoshuangpin ：首道双拼作者。
- **戴石麟（顶功）** https://github.com/sbxlmdsl ：声笔输入方案作者，授权了声笔输入。

## 字体

- **更纱黑体 Sarasa Gothic**（[be5invis/Sarasa-Gothic](https://github.com/be5invis/Sarasa-Gothic)，OFL 1.1）：
  字根字体 `zigen.ttf` 由它的子集裁剪而来，许可见 `InputSchemes/ShapeCode/wubi/OFL.txt`；安装包内的更纱黑体 UI SC 字体可在安装时可选安装，许可全文见 `assets/documents/SarasaGothic-LICENSE.txt`。

## 本地模型

- **东南大学张厂军**：[知意输入法](https://github.com/dd1000001000/zhiyi_ime) 的作者，提供知意 1.4V2-Long-L12 模型权重（Apache-2.0），用于增强 / 混合档的候选重排与按音节出字。
- **青简输入法**（[qingjian-team](https://github.com/qingjian-team/qingjian)，GPL-3.0-or-later）：含章·通变 / 含章·知微本地整句模型（[`qingjian-models`](https://github.com/qingjian-team/qingjian-models)，GPL-3.0-or-later）；以及翻译 Tip 的英 / 日 / 西 / 德 / 越释义表（[`qingjian-dicts`](https://github.com/qingjian-team/qingjian-dicts)）。德语作者 Haoyu Xi、西语作者 Tofuzhu、越南语作者 Joelee，许可分别见下载页与 `LocalDictionary\README.md`。说明见安装目录 `Models\README.md` 与 `LocalDictionary\README.md`。
- **ONNX Runtime**（[microsoft/onnxruntime](https://github.com/microsoft/onnxruntime)，MIT）：知意模型推理。
- **Candle**（[huggingface/candle](https://github.com/huggingface/candle)，MIT / Apache-2.0）：含章·知微模型推理。
- **Andrew West（魏安）/ BabelStone**（[babelstone.co.uk](https://babelstone.co.uk/CJK/IDS.TXT)）：CJK 汉字的 IDS 组字数据；上游声明为事实数据、可自由使用，云朵仍保留来源与维护者署名。

## 开源软件

- **Rust** 与 **crates.io** 上的所有依赖维护者。
- **cosmic-text**（[pop-os/cosmic-text](https://github.com/pop-os/cosmic-text)，含 [qingjian-team](https://github.com/qingjian-team/cosmic-text) 的光学字号补丁）：文字整形与排版。
- **tiny-skia**、**resvg**：绘制与 SVG 栅格化。
- **OpenCC**（[BYVoid/OpenCC](https://github.com/BYVoid/OpenCC)，经 `ferrous-opencc`）：简繁转换。
- **SQLite**（公有领域）：词库存档。
- **LuaJIT** 与 **mlua**：用户脚本运行时。
- **Windows API 绑定**（[microsoft/windows-rs](https://github.com/microsoft/windows-rs)）：Win32 / COM / TSF 调用。

## 其他支持

- **田纪草** https://github.com/RainyGrass ：云朵输入法宣传和推广。
- **陆凡（苏小凡Channel）** https://github.com/fanlusky ：水杉输入法作者，提供了符号成对补全的思路。
- **小莫（涼風羽月）** https://github.com/houko ：水杉输入法作者，提供了状态切换提示的思路。

维护约定：只用于理解思路、没有随包分发的内容不列入本清单；随包数据与许可策略以
[`docs/design/landscape.md`](docs/design/landscape.md) 为准。
