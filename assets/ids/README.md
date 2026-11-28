# 组字数据（IDS）

`data/generated/ids.qj` 是组字查字用的 IDS 索引，来自 BabelStone 的 IDS 数据。

## 来源

- 上游：<https://babelstone.co.uk/CJK/IDS.TXT>
- 维护者：Andrew West（魏安），Unicode 16.0，2025-06-27 版本；
- 仓库副本：`assets/ids/IDS.TXT`（原始文件，含头部说明）。

## 许可

IDS 描述的是汉字的部件组合事实，按上游文件头声明：

> Under U.S. copyright law, data (i.e. a collection of facts) is not eligible to copyright
> protection ... anyone is free to make use of the IDS data provided in this file for personal
> or commercial purposes without asking permission or providing attribution.

上游同时放弃了对文件呈现格式的版权主张。云朵仍保留来源与维护者署名，不暗示 Andrew West
或 BabelStone 为云朵输入法背书。

`components.tsv` / `component-glyphs.tsv` 是云朵整理的部件表与字形对照，随仓库放在
`assets/ids/`；`data/generated/ids.qj` 由 `tools/ids-build` 生成。
