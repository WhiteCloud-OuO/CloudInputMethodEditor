# 声笔输入法数据

## 来源

- 上游：声笔输入法（`sbsrf`），版本 **11.0**；
- 本机快照：`D:\下载内容\sbsrf`；
- 作者：戴石麟（<https://sbxlm.github.io>）等，见各方案文件头部署名。

beta.1 使用的基础表：

| 文件 | 内容 | 条目 | SHA256 |
|---|---|---:|---|
| `sbfd.dict.yaml` | 飞单单字 | 23,380 | `7ca3e2d0cbfefd6c9fd857edbed2cceebf69507d16af0aa01fb74646c17bce0d` |
| `sbf.dict.yaml` | 飞码 / 飞单 / 飞讯共用的基础字词、缩减码 | 24,802 | `41509cfd1483973f822ff9226561a3a7b5626604d7208bc9426c2e229692e7f2` |
| `sbfm.dict.yaml` | 飞码自定义补充（当前为空表） | 0 | `25690ef1cf01db53c33549d794bcf9e44c325a2f2e062a0a71d24acbc4dd7709` |
| `sbfd.schema.yaml` | 飞单规则 | — | `bd785ebbcdce0af1a7b3ec3bfe02c131e01c04b7d9c1d0d7c2d2f69a13a0afa4` |
| `sbfm.schema.yaml` | 飞码规则 | — | `3f8a9b64d9e08801f76b8dc8c6a58994405f7fa80712a6a9669e96a59319ae53` |

beta.2 使用的扩展表：

| 文件 | 内容 | 条目 | SHA256 |
|---|---|---:|---|
| `sbfm.extended.dict.yaml` | 飞单大写词的 6 码扩展（取前 4 码） | 1,066,641 | `ba75a23604ed639f5545b4246e461ba5d313dc2e727396146a2a09fdf8967c74` |
| `sbft.dict.yaml` | 飞天基础字词 | 44,926 | `46eed80afa63eb868b955f92a5674043ce5a79ce49fdd2a6596fd8e63c9ada62` |
| `sbft.extended.dict.yaml` | 飞天 4 码扩展 | 1,066,742 | `d48f003108934ad06bdd81b5dbaf0214222bacc11bc870c300683272d2b62ab5` |
| `sbft.schema.yaml` | 飞天规则 | — | `3ac3d076e6ec12658f5e822a7abbdc0e5c4cb55fc9033f2cb9b805a812ca7381` |
| `sbfc.dict.yaml` | 声笔反查单字 4 码 | 23,365 | `d2859c283a99737e7597e521eb7d32e494f6dec12023d803362bb53a77928c6d` |
| `lua/sbxlm/radicals.txt` | 反查部首 | — | `65678873b8459e941717ac204eacbf0f5d426985ca0b5208cf5842947de5b806` |
| `bihua.dict.yaml` | 笔画反查（aeiou） | 21,181 | `7a0e4f73416c491c8221da818e75c8ae7f917e8021cae08ebbab9d1766e9652b` |

`sbft` / `sbft.extended` / `sbfm.extended` 只在 beta.2 使用，beta.1 不导入。

## 授权

声笔输入法作者在交流群中明确表态同意云朵输入法随包携带完整声笔输入功能。该授权由项目维护者在群内申请并取得，记录日期 2026-11-27；授权针对云朵输入法的使用与分发，不等同于上游仓库的通用开源许可证。

`sbsrf` 目录本身没有附带 `LICENSE` / `COPYING` / `NOTICE` 文件。本仓库按作者授权使用其码表与规则，不复制其 Lua 实现；分发时保留作者署名、来源链接与修改说明，不暗示作者为云朵输入法背书。

发布前应保留一份可核验的授权记录（群内表态截图或维护者说明），并在方案目录的 `NOTICE.md` 中引用本文件。

## beta.1 数据范围

- `sbfd` 全部单字 + `sbf` 全部基础字词：
  - 合并后 **48,161** 个 `(文字, 编码)`；
  - **43,283** 个不同文字；
  - 编码字符集：`a-z`、`'`、`;`、`,`、`.`、`/`、`0-9`；
  - 最大码长 **4**；
  - 权重为 0 的条目保留，导入时按 1 处理（与声笔“按权重排序、0 不丢”一致）。
- 不导入 `sbft` / `sbft.extended` / `sbfm.extended`；
- 不使用 Rime encoder、Lua 顶功 / popping / 提示 / 部首等运行时；
- 大写第二 / 第三码、二码顶、延迟顶等属于 beta.2。

## beta.2 数据范围

- 飞单大写词：`sbfm.extended` 的 6 码词条取前 4 码，1,066,641 条；
- 飞天：`sbft.dict.yaml` 基础表 44,922 条（1–10 码）+ `sbft.extended` 的 4 码前缀 1,066,637 条；
- 编码字符集：飞单 `a-z`、`'`、`;`、`,`、`.`、`/`、`0-9`；飞天 `a-z`、`0-9`、`;`、`'`；
- 仍不导入 encoder 动态规则、Lua popping / 提示 / 部首运行时；这些按 CloudIME 自己的规则实现。
- `a` 拼音反查：`sbfc.dict.yaml` 的 4 码 + `radicals.txt` 的部首 → `reverse.tsv`（21,143 条）。
- 笔画反查：`bihua.dict.yaml` → `strokes.tsv`（21,181 条，`aeiou`，码长 1–12）。
- 候选提示：`sbf` / `sbfd` / `sbft` 的 `code` 与 `stem` 列 → `hints.tsv`（飞单 43,283 个文字、飞天 40,147 个）。

## 转换规则

`dict-convert` 转换时：

1. 读取 YAML 头部之后的 `text<TAB>code<TAB>weight[<TAB>stem]` 行；`weight` 省略的 15 行（`sbf` 的「增加条目」）按 `1` 处理；
2. 只保留 `text`、`code`、`weight`，不保留 `stem`；
3. 权重 `0` 写成 `1`；同一 `(文字, 编码)` 去重，权重取最大；
4. 编码只允许 `a-z`、`'`、`;`、`,`、`.`、`/`、`0-9`，最大长度 4；
5. 不把 Rime 的 `encoder` 规则套到 beta.1 静态表上；词组用源文件里已有的编码；
6. 输出格式沿用 `InputSchemes/ShapeCode/shengbi/<子方案>/table.tsv` 的「编码 + 制表符 + 文字 + 制表符 + 权重」。

beta.1 只做静态前缀查询，不实现顶功；因此 `sbf` 中含 `;` / `'` 等“选字 / 顶屏”语义的编码，在 beta.1 里只按普通编码字符处理，具体交互在 D1 设计。

## 许可与来源同步

- 本文件是 `assets/lexicon/` 下的声笔数据说明；
- 正式方案目录 `InputSchemes/ShapeCode/shengbi/shengbi-feidan/NOTICE.md` 引用本文件；
- 若上游后续提供正式许可证，以最严格的一份为准，并更新本文件与 NOTICE。
