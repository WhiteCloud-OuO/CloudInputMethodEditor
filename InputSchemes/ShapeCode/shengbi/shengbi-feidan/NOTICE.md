# 声笔飞单方案说明

本目录的码表来自声笔输入法（`sbsrf`）11.0：

- 上游：<https://sbxlm.github.io>（作者：戴石麟 等）
- 上游数据：`sbfd.dict.yaml`、`sbf.dict.yaml`
- 数据说明与文件哈希：[`assets/lexicon/SHENGBI.md`](../../../../assets/lexicon/SHENGBI.md)

## 授权

声笔输入法作者在交流群中明确表态同意云朵输入法随包携带完整声笔输入功能。该授权由项目维护者在群内申请并取得，记录日期 2026-11-27；授权针对云朵输入法的使用与分发，不等同于上游仓库的通用开源许可证。

`sbsrf` 本身没有附带 `LICENSE` / `COPYING` / `NOTICE` 文件。本目录按作者授权使用其码表，不复制其 Lua 实现；分发时保留作者署名、来源链接与本说明，不暗示作者为云朵输入法背书。

## 修改说明

- 合并 `sbfd.dict.yaml` 与 `sbf.dict.yaml` 的单字 / 基础词组；
- 权重 `0` 统一写成 `1`；
- 同一 `(文字, 编码)` 取最大权重；
- 只保留 `编码<TAB>文字<TAB>权重` 三列，不保留 Rime `stem`；
- 不套用 Rime `encoder`，词组使用源文件已有编码；
- 生成命令见 `tools/dict-convert` 的 `shengbi-feidan` 子命令。

beta.1 的飞单只做静态前缀查询与手动选词；二码顶、大写模式、反查、部首提示、简繁、用户词等能力在后续版本实现。
