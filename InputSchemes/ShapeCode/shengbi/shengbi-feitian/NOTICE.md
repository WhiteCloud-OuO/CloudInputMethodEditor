# 声笔飞天方案说明

本目录的码表来自声笔输入法（`sbsrf`）11.0：

- 上游：<https://sbxlm.github.io>（作者：戴石麟 等）
- 上游数据：`sbft.dict.yaml`、`sbft.extended.dict.yaml`
- 数据说明与文件哈希：[`assets/lexicon/SHENGBI.md`](../../../../assets/lexicon/SHENGBI.md)

## 授权

声笔输入法作者在交流群中明确表态同意云朵输入法随包携带完整声笔输入功能。该授权由项目维护者在群内申请并取得，记录日期 2026-11-27；授权针对云朵输入法的使用与分发，不等同于上游仓库的通用开源许可证。

`sbsrf` 本身没有附带 `LICENSE` / `COPYING` / `NOTICE` 文件。本目录按作者授权使用其码表，不复制其 Lua 实现；分发时保留作者署名、来源链接与本说明，不暗示作者为云朵输入法背书。

## 修改说明

- `table.tsv`：合并 `sbft.dict.yaml` 的基础字词，权重 `0` 写成 `1`，同一 `(文字, 编码)` 取最大权重；
- `extended.tsv`：`sbft.extended.dict.yaml` 的 4 码词条，按 code4 排序，用作四码词组与 `sssS` / `ssSs` 大写过滤；
- 不套用 Rime `encoder`，不用 Rime Lua 运行时；
- 生成命令见 `tools/dict-convert` 的 `shengbi-feitian` / `shengbi-extended` 子命令。

beta.2.2a 只做静态表、42 延迟顶与四码 extended 查询；过滤强度、动态笔画筛选、数选词、反查、提示、简繁、用户词在后续实现。
