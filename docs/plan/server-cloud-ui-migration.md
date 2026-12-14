# Server 侧迁到 CloudUI

状态：进行中（2026-12-14）；先做 **Phase 0：键位映射参考只读 spike**，不动 Server 生产路径。

## 目标

Server 的候选窗 / 状态条 / 状态提示 / 键位映射参考 / V 模式说明仍走 `crates/cloudime-ui` 旧栈。
目标是把它们迁到 `crates/cloud-ui`，并保持 IME 专用类型（`cloudime-platform` 的方案、协议等）
不进入 `cloud-ui`；`cloudime-platform` 到 `cloud_ui_render` 的适配放在 Server 侧。

## Phase 0：键位映射参考只读 spike（2026-12-14 完成）

### 改动

- `crates/cloud-ui`（CloudUI 上游仓库先提交，再同步回本仓库）：
  - `AuxiliaryWindowTemplate` 增加通用 `Content::KeyMap(cloud_ui_render::KeyMapLayout, Option<f32>)`，
    提供 `set_key_map` / `set_symbol_key_map`；沿用原 `cloudime-ui` 的格子尺寸 / 最低高度 /
    符号窗口逻辑，但只依赖 `cloud_ui_render::KeyMapLayout`，不依赖 `cloudime-platform`。
  - `auxiliary::Asset` 增加 `set_key_map` / `set_symbol_key_map` 默认空实现，
    `Assets` 增加同名转发方法。
- `apps/windows/server/src/ui/key_map/mod.rs`：
  - 新增只读适配函数 `to_render_layout(&KeyMapLayout) -> cloud_ui_render::KeyMapLayout`，
    字段逐一映射 `KeyCap` / `rows` / `zero_initials` / `footer` / `symbol` / `fallback_*` /
    `roots` / `roots_pua`。
- `apps/windows/server/tests/key_map_spike.rs`：
  - 用内置首道双拼样例方案验证字段适配；
  - 用带全部可选字段的合成版面验证完整映射；
  - 用 `cloud-ui` 的 `Painter::render_key_map` 渲染适配后的版面，确认尺寸与旧 `cloudime-ui`
    渲染路径一致。
- `apps/windows/server/examples/key_map_spike.rs`：
  - 只读演示：平台样例方案 → `to_render_layout` → CloudUI `AuxiliaryWindowTemplate::set_key_map`
    → 宿主窗口右侧辅助窗口。

运行只读示例（仓库根目录）：

```powershell
$env:CLOUDIME_UIACCESS=0
cargo run -p cloudime-windows-server --example key_map_spike
```

### 结论

- `cloudime-platform::input_schemes::KeyMapLayout` → `cloud_ui_render::KeyMapLayout` 可以只靠
  Server 侧纯函数适配，不需要把平台类型拖进 `cloud-ui`；
- `cloud-ui` 的辅助窗口模板现在具备通用键位映射绘制能力（含符号窗口的固定格子 / 最低高度逻辑），
  不再需要 `cloudime-ui` 的 `ime` 特性专属 `Content::KeyMap`；
- 真机冒烟：同时出现 `CloudUIAppWindow` 宿主窗和 `CloudIMEAuxiliaryWindow` 辅助窗口（只读、鼠标穿透），
  首道双拼样例渲染为 3 行键盘 + 12 个零声母；
- 生产路径仍保持原样（Server 继续用 `cloudime-ui`），下一步再逐个迁移键位映射参考资产和候选窗口。

### 迁移前仍需处理

- `cloud-ui::auxiliary::Host` 当前没有 `cloudime-ui` 里的 `in_process` 字段（特殊候选窗口进程内自绘时
  说明类资产要收起）；候选窗口迁移时要补进 `Host` / `Bridge` 或改由 Server 侧过滤。
- `cloud-ui` 的 `IndependentWindowTemplate` / `AuxiliaryWindowTemplate` 与 `cloudime-ui` 仍有 IME
  行为差异，候选窗 / 状态条迁移前要逐项对照并做真机回归。
