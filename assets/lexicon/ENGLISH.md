# 英文词表与词频

内置英文词表来自 `05_english/` 数据包，打包进 `WordBank\Dict.db` 的英文表。

## 来源

| 数据 | 来源 | 许可 |
|---|---|---|
| 常用 / 扩展 / 专名与词形 | English Speller Database（[en-wl/wordlist](https://github.com/en-wl/wordlist)） | MIT-like，Copyright © Kevin Atkinson，原文见 [`05_english/sources/ESDB_Copyright.txt`](05_english/sources/ESDB_Copyright.txt) |
| 软件技术词 | [CSpell software-terms](https://github.com/streetsidesoftware/cspell-dicts) | MIT，原文见 [`05_english/sources/CSpell_LICENSE-MIT.txt`](05_english/sources/CSpell_LICENSE-MIT.txt) |
| 误拼对照 | [typos](https://github.com/crate-ci/typos) | MIT（上游 MIT / Apache-2.0 双许可，本包取 MIT），原文见 [`05_english/sources/typos_LICENSE-MIT.txt`](05_english/sources/typos_LICENSE-MIT.txt) |
| 词频 | [wordfreq](https://github.com/rspeer/wordfreq) | 代码 MIT，词频数据按 CC BY-SA，原文见 [`LICENSE-CC-BY-SA-4.0.txt`](LICENSE-CC-BY-SA-4.0.txt) |

详细字段、筛选规则与来源清单见 [`05_english/README.md`](05_english/README.md) 与 `05_english/sources/sources.json`。

## 修改

- 只取纯字母词（含词内撇号），9.5 万条；
- 按 casefold 去重，保留原始大小写；
- 词频取 wordfreq 的 Zipf 值，换算成整数权重；
- 误拼对照只保留建议词也在总表里的条目。

## 分发

安装包把本说明、`05_english/README.md` 与上面四份许可原文装到 `WordBank\english\`；
`Dict.db` 的 META `license` 含 `CC-BY-SA-4.0`，`attribution` 列出 ESDB / SCOWL、CSpell、typos、wordfreq。
不暗示上述项目或作者为云朵输入法背书。
