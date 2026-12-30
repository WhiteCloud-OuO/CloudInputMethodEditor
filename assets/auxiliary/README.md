# 双键拼音辅助码表

本目录是双键拼音的**随包辅助码表**源文件与许可证。安装时整份装到 `assets\auxiliary\`，
程序首次运行把顶层 `.tsv` 播种到 `InputSchemes\DoubleKeysPinyin\AuxiliaryCodes\`（同名已有就不动），
设置页“输入 → 双键拼音 → 辅助码方案”下拉里直接就能选到。用户自己放 `.tsv` / `.txt` 进
`AuxiliaryCodes\` 也照旧会在下拉里出现。

| 文件 | 覆盖 | 码长 | 来源 | 许可 |
|---|---|---|---|---|
| `墨奇码.tsv` | 96,351 个字符（每条一个码） | 2 位 | [gaboolic/moqima-tables](https://github.com/gaboolic/moqima-tables) 的 `moqima_gb18030.txt`，快照 commit `405a7ca94886f265a00df45dcac2fed245b5bbe1`（2026-12-17） | **MIT**，Copyright (c) 2024 gaboolic |
| `万象自然码.tsv` | 40,441 个字符 / 49,402 条码（一字多码写多行） | 以 2 位为主，少量 1 / 3 位 | [HowcanoeWang/rime-lua-aux-code](https://github.com/HowcanoeWang/rime-lua-aux-code) 的 `aux_code/ZRM-wanxiang.txt`，快照 commit `f9780033396f8998697c2a004d40bd543c46308b`（2026-08-13）；该表整理自 [amzxyz/rime-wanxiang](https://github.com/amzxyz/rime-wanxiang) 的自然码辅助码 | **CC BY 4.0**（AMZXYZ / 万象拼音，协议主页 <https://creativecommons.org/licenses/by/4.0/>） |

格式与规则见 `docs/design/input-schemes.md` §4：一行一个“字 / 词 + 制表符 + 码”，一个词多个码就写多行；
**码里的字母大小写随便写，读进来统一转成大写**（这里已经是转好的大写）；最长 4 位，格式不对的行读的时候跳过。
默认选表是 `万象自然码.tsv`（`DEFAULT_AUXILIARY`，也是文件名升序第一份）；`墨奇码.tsv` 排第二。

## 转换与修改说明

- `墨奇码.tsv`：源文件 `moqima_gb18030.txt`（SHA-256 `66deab4aaba1285e3c85eb3a364c21bc08db1911b61df8e934f0d006ca7e7923`）
  原为三列 `字 \t 码 \t 拆分`。云朵去掉第三列拆分、把码转大写、按字排序，得到
  `墨奇码.tsv`（SHA-256 `86397b787f8e2c1dc247aae444d95d01a7f41c2b564b9b92057a14167c3c4164`），未改码值。
- `万象自然码.tsv`：源文件 `ZRM-wanxiang.txt`（SHA-256 `fafc0706d37626f2882bc9eabc1c95d2ca45572f834995ae7c5001a9206dc1eb`）
  原为 `字=码`。云朵把 `=` 换成制表符、把码转大写、去重并按字 / 码排序，得到
  `万象自然码.tsv`（SHA-256 `aa8aa3486e452e16b23dc2b6ae00af2e7ac7ddf7fdcb9f2109ddfa2139a78a29`），未改码值。
- 源文件与快照不随仓库保存，按上表链接获取；许可见 `licenses/LICENSE-MIT-moqima.txt` 与
  `licenses/LICENSE-CC-BY-4.0.txt`（CC BY 4.0 全文也与中文词库的许可同文，随包在 `WordBank\` 另有一份）。
  `assets/documents/thanks.md` 里有对应的署名与修改说明。
- **不背书**：上述转换由云朵输入法完成，不代表墨奇码 / 万象拼音作者对云朵输入法的认可或推荐。

## 本机开发样本（不随包）

`samples/` 下还有两张旧的**首右辅助码**样本，只供本机开发 / 验证，**不随安装包分发**，也不会被播种：

- `samples/首右辅助码2.0.tsv`：20,896 行，`字\t码`（如 `爱\tPD`、`情\tXH`）
- `samples/首右plus辅助码.tsv`：8,070 行（如 `云\tHI`、`朵\tJM`）

这两张表的来源**尚未确认**（经查不是首道双拼制作的），在确认来源与许可之前不要随包分发，
也不要把它们当成可再分发的数据。要试用时把它们手动拷进 `InputSchemes\DoubleKeysPinyin\AuxiliaryCodes\`。
