# cloudime-imm32-host

开发用手动测试宿主：一个传统 Win32 窗口，内含单行 / 多行 `EDIT` 控件（`TS_SS_TRANSITORY`，经系统 IMM32→TSF 兼容层接入云朵输入法）。

- 两个输入框都可以直接打字，候选窗口由云朵 Server 绘制；
- 底部只读日志框（同时打印到控制台）记录 `IMN_*` 通知与 `ImmGetCandidateListW` 读到的候选内容；
- 清空 `WM_IME_SETCONTEXT` 的 `ISC_SHOWUIALL`，模拟不显示系统自带 IME 界面的老程序。

## 运行

```powershell
cargo run --release -p cloudime-imm32-host
```

不随安装包发布。
