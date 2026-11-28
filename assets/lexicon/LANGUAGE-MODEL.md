# 语言模型（lm.qj）

`data/generated/lm.qj` 是云朵输入法的中文统计语言模型，给整句候选与候选排序用。

## 来源

| 语料 | 来源 | 许可 |
|---|---|---|
| 中文维基百科 | Hugging Face `wikimedia/wikipedia` 的 `20231101.zh` 快照 | CC BY-SA 4.0 |
| LCCC | 清华大学 CoAI `thu-coai/lccc`（微博对话） | MIT |

两份语料都只用于统计词频与相邻词对次数，不随安装包分发原文。

## 生成

```bash
python tools/corpus/parquet_to_text.py <维基 parquet 目录> data/corpus/wiki.txt
python tools/corpus/parquet_to_text.py <LCCC parquet 目录> data/corpus/lccc.txt
cargo run --release -p cloudime-dict-convert -- bigram \
  --input data/corpus/wiki.txt --input data/corpus/lccc.txt \
  --lexicon data/generated/dict.tsv --out data/generated/lm.qj
```

词表来自内置中文词库（万象拼音）；统计时按词表分词，只保留词表里的词与二元组。

## 许可与署名

- 维基百科部分：由中文维基百科贡献者以 **CC BY-SA 4.0** 提供，许可证全文见同目录
  [`LICENSE-CC-BY-SA-4.0.txt`](LICENSE-CC-BY-SA-4.0.txt)，来源 <https://www.wikipedia.org/>；
- LCCC 部分：清华大学 CoAI，**MIT**，来源 <https://github.com/thu-coai/lccc>；
- 由这两份语料统计出的 unigram / bigram 计数与 `lm.qj` 按 **CC BY-SA 4.0** 分发
  （share-alike 只约束这份统计数据及其修改版，不传染云朵的代码）；
- 云朵对语料做了分词、计数、截断与打包，未保留原文；
- 不暗示维基百科、清华大学 CoAI 或 LCCC 为云朵输入法背书。

`lm.qj` 的 META 记录 `license = "CC-BY-SA-4.0 AND MIT"`、`attribution` 与 `source`。
