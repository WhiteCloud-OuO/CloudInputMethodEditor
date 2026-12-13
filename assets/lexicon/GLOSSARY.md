# 本地词典（翻译 Tip）

翻译 Tip 的释义表有两处来源：

- 随包：安装目录 `LocalDictionary\`，清单 `dictionaries.list` 一行 `显示名=文件名`；
- 下载：`%LOCALAPPDATA%\CloudIME\LocalDictionary\`，同样有 `dictionaries.list`，同名文件优先。

随包目前只有英文词典 `glossary-en.db`。其他语言在「设置 → 翻译 → 下载其他词典」里获取，下载后**不会自动切换**，要在「本地词典」下拉里手动选。

## 来源与许可

释义表来自 **青简输入法**（[`qingjian-team/qingjian-dicts`](https://github.com/qingjian-team/qingjian-dicts)），云朵只下载原始 `.qj`，不重新翻译或改写：

| 语言 | 许可 | 作者 |
|---|---|---|
| 英语 | CC-BY-SA-4.0 | 青简 |
| 德语 | GPL-3.0-or-later | Haoyu Xi |
| 西语 | GPL-3.0-or-later | Tofuzhu |
| 日语 | CC-BY-SA-4.0 | 青简 |
| 越南语 | GPL-3.0-or-later | Joelee |

青简的释义表由其使用大语言模型离线批量生成；作者、许可与来源也写在云朵的下载索引 `assets/glossary/index.json` 里，设置页会显示。
云朵只下载青简的原始 `.qj`，按各表在 `dict.toml` 里的原许可使用；署名与来源链接保留，也不暗示青简为云朵输入法背书。

## 随包英文词典的重建

随包的 `glossary-en.db` 是从青简 `glossary-en.qj` 转成 SQLite 的：

```powershell
cargo run --release -p cloudime-dict-convert -- glossary-db LocalDictionary/glossary-en.qj `
  --word-bank WordBank/Dict.db --out LocalDictionary
```

下载的释义表保留 `.qj`，不转 `.db`。
