# 仓颉五代方案的数据来源与许可

本目录的 `table.tsv`、`stem.tsv` 来自两个上游，许可各自保留；`quick-table.tsv`、`quick-phrases.tsv` 由 `table.tsv` 派生；方案配置与转换脚本属于云朵输入法。

## 主码表：`table.tsv`

- 上游项目：<https://github.com/Jackchows/Cangjie5>（倉頡五代補完計劃）
- 使用的文件：`Cangjie5.txt`（一般排序，繁简共用）
- 核对提交：`c9b64e77`（2026-10-18）
- 上游说明：由「仓颉平台 2012」的《五仓世纪》码表修改而来；朱邦復為仓颉发明人，原始码表属公共领域。
- 许可：MIT License，版权声明与全文见同目录 `LICENSE-Cangjie5-MIT.txt`。
- 本项目改动：去掉表头 / 注释 / 标注列，转换成 `编码<TAB>文字<TAB>权重`；同一字的全部地区字形码全部保留，编码统一为小写 `a`–`z`、最长 5 码，权重统一为 1。

## 尾锚表：`stem.tsv`

- 上游项目：<https://github.com/rime/rime-cangjie>
- 使用的文件：`cangjie5.stem.dict.yaml`
- 核对文件头来源：《五仓世纪》单字码表 / 惜緣兄制作的仓颉五代构词码 / 佛振修订（2012-04-08）。
- 许可：文件头标注 GPL，Rime 仓库 LICENSE 为 LGPL-3.0；本项目按上游许可保留 `LICENSE-rime-cangjie-LGPL-3.0.txt` 与上游 `AUTHORS-rime-cangjie.txt`（来源：朱邦復 / Chu Bong-Foo 公共领域原作，惜緣兄构词码，佛振修订，Gong Chen 等 Rime 开发者）。
- 本项目改动：只取 `文字<TAB>造词码` 两列作为尾锚表 `stem.tsv`；用于自动造词时计算包围结构字的尾码。

## 短语表：`phrases.tsv`

- 由云朵项目按仓颉五代造词规则从自有产品中文词库（`WordBank/Dict.db`，主要来自万象拼音 CC BY 4.0 等，见 `WordBank` 的许可说明）自动编码生成；
- 只收 2–10 字纯中文词，权重沿用词库词频；
- 与上游 Rime 的 cangjie5 词表 / 八股文无关；重新生成：

```bash
cargo run -p cloudime-dict-convert -- cangjie5-phrases --table InputSchemes/ShapeCode/cangjie/table.tsv --stem InputSchemes/ShapeCode/cangjie/stem.tsv --words WordBank/Dict.db --out InputSchemes/ShapeCode/cangjie
```

## 速成表：`quick-table.tsv` / `quick-phrases.tsv`

- 由本目录 `table.tsv` 按仓颉速成规则（首尾码）派生：1–2 码保持原样、`z` 开头的符号码不归约，其余取首码与尾码；同一字的相同速成码去重，`z` 开头码保留。
- 单字权重取自云朵中文词库单字字频（没有记录的字为 1），用于速成候选排序；许可随 `table.tsv` 的 MIT。
- `quick-phrases.tsv` 由云朵中文词库 2–5 字词按每字速成码拼接生成：单码字后同时保留带 `'` 分隔与不带分隔两种写法。
- 重新生成：

```bash
cargo run -p cloudime-dict-convert -- cangjie5-quick --table InputSchemes/ShapeCode/cangjie/table.tsv --words WordBank/Dict.db --out InputSchemes/ShapeCode/cangjie
```

## 重新生成

```bash
cargo run -p cloudime-dict-convert -- cangjie5 --source <Jackchows/Cangjie5 仓库> --out InputSchemes/ShapeCode/cangjie
cargo run -p cloudime-dict-convert -- cangjie5-stem --source <rime-cangjie/cangjie5.stem.dict.yaml> --out InputSchemes/ShapeCode/cangjie
cargo run -p cloudime-dict-convert -- cangjie5-phrases --table InputSchemes/ShapeCode/cangjie/table.tsv --stem InputSchemes/ShapeCode/cangjie/stem.tsv --words WordBank/Dict.db --out InputSchemes/ShapeCode/cangjie
cargo run -p cloudime-dict-convert -- cangjie5-quick --table InputSchemes/ShapeCode/cangjie/table.tsv --words WordBank/Dict.db --out InputSchemes/ShapeCode/cangjie
```
