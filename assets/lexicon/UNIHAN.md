# Unihan 读音

`WordBank\Dict.db` 里汉字与部分词条的拼音读音来自 Unicode 的 **Unihan** 数据库。

## 来源

- 上游：Unicode Consortium，<https://www.unicode.org/Public/UCD/latest/ucd/Unihan.zip>
- 使用字段：`kMandarin`、`kHanyuPinyin`、`kXHC1983` 等读音字段（按版本取可用项）；
- 用途：给字表、词库里的多音字补读音；云朵只取读音，不用 Unihan 的释义或字形数据。

## 修改

- 提取读音字段，转成拼音；
- 去声调、`ü → v`；
- 多音字按词条上下文选取主读音（词库源数据自带的读音优先，缺的才用 Unihan 补）；
- 不复制 Unihan 的注释文本。

## 许可与署名

Unicode Inc. 以 **Unicode License V3** 提供这些数据文件，许可证全文见同目录
[`LICENSE-Unicode-3.0.txt`](LICENSE-Unicode-3.0.txt)，版权声明：

```text
Copyright © 1991-2026 Unicode, Inc.
```

按许可要求，版权与许可声明随 `WordBank\Dict.db` 的 META（`license` 含 `Unicode-3.0`）
与本说明一起保留；不使用 Unicode 的名称做推广，也不暗示 Unicode 为云朵输入法背书。
