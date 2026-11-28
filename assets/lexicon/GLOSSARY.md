# 本地词典（翻译 Tip）

安装目录 `LocalDictionary\` 放翻译 Tip 用的释义表，清单 `dictionaries.list` 一行 `显示名=文件名`。
随包目前只有英文词典 `glossary-en.db`。

## 来源

释义表来自 **青简输入法**（[`qingjian-team/qingjian`](https://github.com/qingjian-team/qingjian)）：

- 青简的释义表由大语言模型（英语 / 日语 / 德语用 DeepSeek，越南语用 gpt-5.5）离线批量生成，
  青简自建，随表不含第三方词典内容；
- 云朵从青简的 `glossary-en.qj` 转成 SQLite `.db`（`dict-convert glossary-db`），
  并用内置词库补拼音与首字母；
- 只做格式转换与补字段，没有重新翻译或改写释义。

青简的数据来源清单把释义表列为「模型输出，许可干净」，见
[青简数据来源清单](https://github.com/qingjian-team/qingjian/blob/main/docs/design/landscape.md)。
云朵保留青简的署名与来源链接，不把这份释义表单独再许可，也不暗示青简为云朵输入法背书。

## 重建

```powershell
cargo run --release -p cloudime-dict-convert -- glossary-db LocalDictionary/glossary-en.qj `
  --word-bank WordBank/Dict.db --out LocalDictionary
```

`.qj` 源文件不随仓库；需要时从青简的数据包取得，或直接使用仓库里的 `glossary-en.db`。
