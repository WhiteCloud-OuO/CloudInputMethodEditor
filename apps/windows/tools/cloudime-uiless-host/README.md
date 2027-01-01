# cloudime-uiless-host

开发用的最小 TSF UI-less 宿主，验证云朵输入法的 UIElement 数据链路：

- 以 `TF_TMAE_UIELEMENTENABLEDONLY` 激活线程；
- 实现 `ITfUIElementSink`，`BeginUIElement` 回 `pbShow=FALSE`（宿主自己画）；
- 在 `UpdateUIElement` 里读 `ITfCandidateListUIElement`，打印条数、高亮、页码、候选文本；
- 自带最小 `ITextStoreACP`，组句 / 上屏能落进文本存区；
- `--imm` 模式改用普通 Win32 `EDIT` 控件，经系统 IMM32→TSF 兼容层（CUAS）接入：
  清掉 `WM_IME_SETCONTEXT` 的 `ISC_SHOWUIALL`，在 `IMN_OPENCANDIDATE` / `IMN_CHANGECANDIDATE` /
  `IMN_CLOSECANDIDATE` 时打印并调用 `ImmGetCandidateListW`，验证老宿主候选链路；
- 退出时打印文本存区 / EDIT 控件内容。

## 用法

先确保 Windows 当前输入法是**云朵输入法**，然后在仓库根跑：

```powershell
cargo run -p cloudime-uiless-host -- --auto
```

`--auto` 会在窗口出现 1.2 秒后自动敲 `nihao` + 空格。`--text <按键串>` 可以换成自定义 ASCII 按键（例如 `--text "u@mumu "` 验证拆字上屏、`--text "u#20113 "` 或 `--text "u#0x4e91 "` 验证十进制 / 十六进制码点；`\n` 回车、`\x08` 退格、`\x1b` Esc）。去掉 `--auto` 则手动点一下窗口再打字：

```powershell
cargo run -p cloudime-uiless-host
```

老控件 / IMM32 桥接基线用 `--imm`（可配 `--auto` 或 `--text` 自动输入）：

```powershell
cargo run -p cloudime-uiless-host -- --imm --auto
```

`--imm` 模式默认只验证老编辑器能正常组句 / 上屏；要验证宿主经 CUAS 收到
`IMN_OPENCANDIDATE` 并调用 `ImmGetCandidateListW`，需让服务端为它创建 UIElement：
把 `cloudime-uiless-host.exe` 临时写进配置的 `[candidate] host_drawn_candidates`
（或把测试 exe 改名为缺省名单里的 `MapleStory.exe` 并使用缺省配置），等一秒配置热加载后再跑。

`--auto-pick` 用来验宿主动作：敲 `nihao`（不补空格），0.8 秒后调用
`ITfCandidateListUIElementBehavior::SetSelection(1)` 和 `Finalize()`，应看到：

```text
[auto-pick] SetSelection(1)
[uielement] Update id=0
  [uielement] count=9 selection=Some(1) ...
[auto-pick] Finalize()
[uielement] End id=0
文本存区: "你会"    # 第二个候选，具体词随词库
```

预期输出（节选）：

```text
[uielement] Begin id=0 -> pbShow=FALSE
[uielement] Update id=0
  [uielement] count=9 selection=Some(0) page=Some(0) items=["你好", "你会", ...]
[uielement] End id=0
文本存区: "你好"
```

## 说明

- 不随安装包发布，也不注册 TSF；只用于开发验证。
- 服务端按 `host_draws` / `ui_less` / `host_reads` 收起自己的候选窗与 `SetSelection` / `Finalize` 动作已接入，
  可用这个宿主在真机上做完整验证。
- 控制台如果显示中文乱码，是 PowerShell 代码页的问题；文本存区内容本身是 UTF-8。
