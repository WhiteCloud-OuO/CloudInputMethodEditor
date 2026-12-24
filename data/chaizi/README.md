# u 模式拆字数据

`u@` 拆字查询用的三张表，编进 `cloudime-core`（`include_str!`），不随安装包另带文件。

## 文件

- `chaizi.tsv`：拆字表，一行一个拆法：`字<TAB>读音<TAB>拆法部件串<TAB>各部件读音<TAB>拆法来源`。
  - 部件串用空格分隔同字的多个拆法；同一拆法的部件连写。
  - 各部件读音与部件一一对应，部件之间用 `'` 分隔，同一部件多读音用 `,` 分隔。
  - 最后一列 `jt` / `ft` 标出简体 / 繁体字典来源。
- `stroke.tsv`：`字<TAB>笔顺`，笔顺用 `h` 横 / `s` 竖 / `p` 撇 / `n` 点捺 / `z` 折。
- `parts.tsv`：部件别名，手工维护。三列 `部件<TAB>别名读音（空格分隔）<TAB>笔顺（空格分隔的 h/s/p/n/z）`。

## 来源与许可

- 拆字数据：开放词典网汉语拆字字典（<http://kaifangcidian.com/>），**CC BY 3.0**。
- 笔顺数据：CNS11643 笔顺资料加大陆笔顺顺序覆盖表，按常用字 / 繁体字表过滤。
- `parts.tsv`：沿用青简输入法的部件别名表（GPL-3.0-or-later）。

三份文件直接取自青简输入法仓库 `qingjian-team/qingjian` 的 `crates/qingjian-core/data/`（提交 `e5467ebcac900a5d991f021f31b08b132a76f85a`），未做内容改动：

| 文件 | SHA-256 |
| --- | --- |
| `chaizi.tsv` | `91e7dd69b521fc120f70d67bf94aa7ffd2ec785e8e15dde8c493bbc359aa9342` |
| `stroke.tsv` | `6f04ab11a2dab2a49c22fba1c956955092f9a910b52d925412657222229eaaa7` |
| `parts.tsv` | `8a88d858d94f8633022cc517169f49ec8e292965dc7a5559f67bd61ec25bd0c1` |

青简的上游生成链：`chaizi.tsv` 由 `qingjian-dict-convert chaizi` 从 `qingjian-dicts/official/upstream/chaizi`（開放詞典網拆字字典）与基础词库读音生成；`stroke.tsv` 由 `stroke --filter` 从 CNS11643 数据生成。云朵第一版直接收录生成物，未在 `tools/dict-convert` 里另写生成命令。
