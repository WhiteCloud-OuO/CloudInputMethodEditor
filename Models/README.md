# 本地模型

安装目录 `Models\` 放本地整句模型，Server 按设置加载；全部离线，不联网。

## 含章（通变 / 知微）

- 文件：`hanzhang-tongbian-small.qjm`、`hanzhang-zhiwei-small.qjm`（随安装包放在 `Models\`）；
- 来源：青简输入法的模型仓库 [`qingjian-team/qingjian-models`](https://github.com/qingjian-team/qingjian-models)，
  由青简训练；
- 许可：**GPL-3.0-or-later**，与云朵输入法本身的代码许可一致，全文见安装目录根下的 `LICENSE`；
- 用途：`hanzhang-tongbian` 按拼音给整句候选重排，`hanzhang-zhiwei` 读光标前文重排；
  云朵只做加载与推理适配，不修改权重。

## 知意 1.4V2-Long-L12

- 文件：`Models\laya-zhen-long-l12-int8g\`（`laya.int8g.onnx`、`tokenizer.json`、`unified_vocab.json`）；
- 来源：东南大学张厂，[`dd1000001000/zhiyi_ime`](https://github.com/dd1000001000/zhiyi_ime)；
- 许可：**Apache-2.0**，全文见同目录 [`LICENSE`](laya-zhen-long-l12-int8g/LICENSE)；
- 用途：候选页重排与按音节出字；ONNX int8 原样转发。

## 分发

`Models\README.md` 随包安装；含章按 GPL-3.0-or-later 分发，知意按 Apache-2.0 分发。
两者版权归各自作者，云朵不暗示作者为云朵输入法背书。
