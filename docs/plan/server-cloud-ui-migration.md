# Server 侧迁到 CloudUI

状态：进行中（2026-12-14）；Phase 0 键位映射参考只读 spike 与 Phase 1 Server 主窗口迁移已完成。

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
- 生产路径在 Phase 0 保持原样，Phase 1 切换。

### Phase 1：候选窗 / 状态条 / 状态提示迁移（2026-12-14 完成）

- `apps/windows/server/src/ui/` 的候选窗、状态条、状态提示、键位映射参考、V 模式说明全部
  改用 `cloud_ui` 的 `auxiliary` / `auxiliary_window_template` / `independent_window_template` /
  `layered` / `painter` / `monitor` / `window_class`；`dispatch::RenderSettings` 改为
  `cloud_ui::RenderSettings`。
- `apps/windows/server/Cargo.toml` 移除正常的 `cloudime-ui` 依赖，仅保留在 `dev-dependencies`
  供 `key_map_spike` 做旧渲染路径尺寸对照；Server 正常二进制不再链接 `cloudime-ui`。
- `cloud-ui::auxiliary::Host` 不增加 IME 专用的 `in_process` 字段：`CandidateWindow::sync_assets`
  在 `suppressed` 或 `in_process` 时统一 `hide_assets()`，V 模式说明不再单独检查宿主字段。
- 键位映射参考在 `CandidateWindow::set_asset_key_map` / `set_symbol_key_map` 里经
  `key_map::to_render_layout` 转换后交给 `cloud_ui::auxiliary::Assets`；V 模式说明仍走
  `AuxiliaryWindowTemplate::set_document`。
- 真机回归（debug Server 临时替换安装目录 exe，测试后已还原；配置也还原为 `full_pinyin`）：
  - 记事本输入 `nihao`：候选窗可见（240×362），截图排版 / 阴影 / 候选行正常；
  - 悬浮状态条可见（248×92），图标正常；
  - 单击 Shift 切中 / 英：状态切换提示可见（92×92），约 1 秒后自动收起；
  - `v` 触发 V 模式说明辅助窗口可见，文本排版正常；
  - 临时切到双键拼音并开启 `key_map_reference = always`：候选窗右侧键位映射辅助窗口可见
    （907×375），三排键盘 + 零声母表绘制正常。

### 后续

- Server 已完成候选窗 / 状态条 / 状态提示 / 键位映射 / V 模式说明的 CloudUI 切换；
  下一步可清理 `cloudime-ui` 仅剩的 IME 旧栈或继续迁移 IDS / SSI 的 `cloudime-ui` 使用点，
  并补做 release 构建 / 真机长稳回归。
