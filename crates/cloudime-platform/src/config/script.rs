//! `[script]` 分节：用户脚本（安装目录 `Scripts\<脚本文件夹>\` 下的入口 `.lua`）。
//!
//! 规则（每个脚本必须最先声明清单、判无效的脚本不加载、只在此处写开关）见 `docs/design/script.md`。

use serde::{Deserialize, Serialize};

/// 后台 / 手动脚本实例的 worker 线程数缺省值。
pub const DEFAULT_SCRIPT_WORKERS: usize = 4;
/// 后台脚本 worker 线程数下限。
pub const MIN_SCRIPT_WORKERS: usize = 1;
/// 后台脚本 worker 线程数上限。
pub const MAX_SCRIPT_WORKERS: usize = 16;

fn default_worker_threads() -> usize {
    DEFAULT_SCRIPT_WORKERS
}

/// `[script]` 分节。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScriptConfig {
    /// 禁用的脚本**文件夹名**（`Scripts\<名字>\`，大小写不敏感）；空 = 全启用。
    ///
    /// 设置页的「启用 / 禁用」开关写这里。Server **启动时**按它跳过（改完要重启 Server，
    /// 与「改脚本要重启」同一条）。
    pub disabled: Vec<String>,

    /// 把脚本声明的组合快捷键注册成 TSF 全局热键（只在中文输入状态抢占）。
    pub global_hotkeys: bool,

    /// 后台 / 手动脚本实例的 worker 线程数（`1..=16`，缺省 4）；Server 启动时建池，改完要重启。
    #[serde(default = "default_worker_threads")]
    pub worker_threads: usize,
}

impl Default for ScriptConfig {
    fn default() -> Self {
        Self {
            disabled: Vec::new(),
            global_hotkeys: false,
            worker_threads: default_worker_threads(),
        }
    }
}

impl ScriptConfig {
    /// 夹到合法范围后的 worker 线程数（手改配置写成 0 / 99 也不会建不出池或开太多线程）。
    pub fn worker_count(&self) -> usize {
        self.worker_threads
            .clamp(MIN_SCRIPT_WORKERS, MAX_SCRIPT_WORKERS)
    }
}
