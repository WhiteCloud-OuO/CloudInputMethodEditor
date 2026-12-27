//! 脚本运行实例登记表：只在 Server 工人线程上使用。
//!
//! 文件夹名 `id` 表示脚本身份；[`ScriptInstanceId`] 表示某一次运行。主运行时里的每个脚本、
//! i 模式后台启动的每个实例都会登记在这里，窗口创建 / 关闭时同步维护 `window -> instance` 归属。

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;

use cloudime_script::{ScriptInfo, ScriptInstanceId, WindowId, WindowRequest};

use super::script_worker::ScriptWorkerCommand;

/// 脚本实例的来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScriptSource {
    /// 启动时加载进主运行时，长期存在。
    Main,
    /// i 模式 `Shift+数字` 在独立线程里启动的一次性实例。
    Background,
    /// 自动触发脚本的常驻后台实例（在主运行时之外、由后台脚本池管理）。
    Auto,
}

/// 一个登记在案的脚本实例（后台实例退场后若窗口还在，会保留到窗口关闭）。
#[derive(Debug)]
pub(super) struct ScriptInstance {
    pub folder: String,
    pub name: String,
    pub source: ScriptSource,
    pub windows: HashSet<WindowId>,
    running: bool,
    command: Option<Sender<ScriptWorkerCommand>>,
}

/// 工人线程上的脚本实例表。
#[derive(Debug, Default)]
pub(super) struct ScriptPool {
    instances: HashMap<ScriptInstanceId, ScriptInstance>,
    window_owner: HashMap<WindowId, ScriptInstanceId>,
}

impl ScriptPool {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// 登记主运行时加载的脚本实例。
    pub(super) fn register_main(&mut self, infos: &[ScriptInfo]) {
        for info in infos {
            self.instances.insert(
                info.instance_id,
                ScriptInstance {
                    folder: info.id.clone(),
                    name: info.name.clone(),
                    source: ScriptSource::Main,
                    windows: HashSet::new(),
                    running: true,
                    command: None,
                },
            );
        }
    }

    /// 后台脚本启动前由工人线程分配实例编号并登记命令通道。
    pub(super) fn start_background(
        &mut self,
        folder: &str,
        name: &str,
        command: Sender<ScriptWorkerCommand>,
    ) -> ScriptInstanceId {
        self.start_instance(ScriptSource::Background, folder, name, command)
    }

    /// 自动触发脚本的常驻后台实例：在工人线程分配实例编号并登记命令通道。
    pub(super) fn start_auto(
        &mut self,
        folder: &str,
        name: &str,
        command: Sender<ScriptWorkerCommand>,
    ) -> ScriptInstanceId {
        self.start_instance(ScriptSource::Auto, folder, name, command)
    }

    fn start_instance(
        &mut self,
        source: ScriptSource,
        folder: &str,
        name: &str,
        command: Sender<ScriptWorkerCommand>,
    ) -> ScriptInstanceId {
        let instance_id = ScriptInstanceId::allocate();
        self.instances.insert(
            instance_id,
            ScriptInstance {
                folder: folder.to_owned(),
                name: name.to_owned(),
                source,
                windows: HashSet::new(),
                running: true,
                command: Some(command),
            },
        );
        instance_id
    }

    /// 后台脚本 worker 退出：没有窗口就回收；还有窗口则保留归属信息，等窗口关闭再回收。
    pub(super) fn finish_background(&mut self, instance_id: ScriptInstanceId) {
        let Some(instance) = self.instances.get_mut(&instance_id) else {
            return;
        };
        if instance.source == ScriptSource::Main {
            return;
        }
        instance.running = false;
        instance.command = None;
        if instance.windows.is_empty() {
            self.instances.remove(&instance_id);
        }
    }

    /// 移走主运行时与自动触发实例的登记，并返回它们名下的窗口编号（脚本热重载时关掉旧窗口）。
    /// i 模式起的 Background 实例与窗口保持不动。
    pub(super) fn take_script_windows(&mut self) -> Vec<WindowId> {
        let mut windows = Vec::new();
        let removed: HashSet<ScriptInstanceId> = self
            .instances
            .iter()
            .filter(|(_, instance)| instance.source != ScriptSource::Background)
            .map(|(id, _)| *id)
            .collect();
        for id in &removed {
            if let Some(instance) = self.instances.get(id) {
                windows.extend(instance.windows.iter().copied());
            }
        }
        for id in &removed {
            self.instances.remove(id);
        }
        self.window_owner
            .retain(|_, owner| !removed.contains(owner));
        windows.sort_unstable();
        windows.dedup();
        windows
    }

    /// 这个文件夹当前有没有正在运行的实例（任意来源）：每个脚本最多只允许一个实例。
    pub(super) fn has_running_folder(&self, folder: &str) -> bool {
        self.instances
            .values()
            .any(|instance| instance.running && instance.folder.eq_ignore_ascii_case(folder))
    }

    /// 运行期异常销毁实例：移走登记并返回它名下的窗口编号（由工人线程统一关闭）。
    pub(super) fn remove_instance(&mut self, instance_id: ScriptInstanceId) -> Vec<WindowId> {
        let Some(instance) = self.instances.remove(&instance_id) else {
            return Vec::new();
        };
        let mut windows: Vec<WindowId> = instance.windows.into_iter().collect();
        self.window_owner.retain(|_, owner| *owner != instance_id);
        windows.sort_unstable();
        windows.dedup();
        windows
    }

    /// 还有没有正在跑的后台 worker（工人循环据此保持较短的 tick 间隔，及时收 worker 结果）。
    pub(super) fn has_running_background(&self) -> bool {
        self.instances
            .values()
            .any(|instance| instance.source != ScriptSource::Main && instance.running)
    }

    /// 这个实例是不是后台 worker 实例。
    pub(super) fn is_background(&self, instance_id: ScriptInstanceId) -> bool {
        self.instances
            .get(&instance_id)
            .is_some_and(|instance| instance.source != ScriptSource::Main)
    }

    /// 这个后台实例的 worker 还在跑（命令通道还在）；退出后窗口仍登记着时返回 `false`。
    pub(super) fn is_background_running(&self, instance_id: ScriptInstanceId) -> bool {
        self.instances.get(&instance_id).is_some_and(|instance| {
            instance.source != ScriptSource::Main && instance.running && instance.command.is_some()
        })
    }

    /// 把一条命令送进后台实例的 worker；实例已退出 / 通道断开返回 `false`。
    pub(super) fn send_command(
        &self,
        instance_id: ScriptInstanceId,
        command: ScriptWorkerCommand,
    ) -> bool {
        let Some(instance) = self.instances.get(&instance_id) else {
            return false;
        };
        if instance.source == ScriptSource::Main {
            return false;
        }
        instance
            .command
            .as_ref()
            .is_some_and(|sender| sender.send(command).is_ok())
    }

    /// 把窗口事件送进后台实例的 worker；实例已退出 / 通道断开返回 `false`。
    pub(super) fn send_window_event(
        &self,
        instance_id: ScriptInstanceId,
        event: cloudime_script::ScriptWindowEvent,
    ) -> bool {
        self.send_command(
            instance_id,
            ScriptWorkerCommand::WindowEvent(Box::new(event)),
        )
    }

    /// 记下一次窗口请求里的创建归属。
    pub(super) fn observe_requests(&mut self, requests: &[WindowRequest]) {
        for request in requests {
            match request {
                WindowRequest::Create(id, spec) => {
                    self.bind_window(*id, spec.script_instance);
                }
                WindowRequest::CreateAuxiliary(id, spec) => {
                    self.bind_window(*id, spec.script_instance);
                }
                _ => {}
            }
        }
    }

    /// 窗口已销毁：释放窗口归属；后台实例已退场且没窗口了就回收。
    pub(super) fn window_closed(&mut self, window: WindowId) {
        if let Some(instance_id) = self.window_owner.remove(&window)
            && let Some(instance) = self.instances.get_mut(&instance_id)
        {
            instance.windows.remove(&window);
            let recycle = !instance.running && instance.windows.is_empty();
            if recycle {
                self.window_owner.retain(|_, owner| *owner != instance_id);
                self.instances.remove(&instance_id);
            }
        }
    }

    /// 某块窗口属于哪个脚本实例。
    pub(super) fn owner_of_window(&self, window: WindowId) -> Option<ScriptInstanceId> {
        self.window_owner.get(&window).copied()
    }

    /// 按实例编号查运行实例。
    pub(super) fn instance(&self, instance_id: ScriptInstanceId) -> Option<&ScriptInstance> {
        self.instances.get(&instance_id)
    }

    /// 当前登记在运行中的实例数。
    #[cfg(test)]
    pub(super) fn running_count(&self) -> usize {
        self.instances.len()
    }

    fn bind_window(&mut self, window: WindowId, instance_id: ScriptInstanceId) {
        if let Some(previous) = self.window_owner.insert(window, instance_id)
            && let Some(instance) = self.instances.get_mut(&previous)
        {
            instance.windows.remove(&window);
        }
        if let Some(instance) = self.instances.get_mut(&instance_id) {
            instance.windows.insert(window);
        }
    }
}

impl Drop for ScriptPool {
    fn drop(&mut self) {
        for instance in self.instances.values() {
            if let Some(command) = &instance.command {
                let _ = command.send(ScriptWorkerCommand::Shutdown);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloudime_script::{AuxiliarySpec, WindowSpec};

    fn info(instance: u64, folder: &str) -> ScriptInfo {
        ScriptInfo {
            instance_id: ScriptInstanceId::from_raw(instance),
            id: folder.to_owned(),
            name: folder.to_owned(),
            description: None,
            file: "main.lua".to_owned(),
            trigger: cloudime_script::TriggerCondition::Manual,
            combination_modifiers: 0,
            wanted_keys: Vec::new(),
            system_hotkey: false,
            i_mode: true,
            priority: 0,
        }
    }

    fn spec(instance: ScriptInstanceId, name: &str) -> WindowSpec {
        WindowSpec {
            script_instance: instance,
            name: name.to_owned(),
            width: 240.0,
            height: 120.0,
            interactive: true,
            shadow: true,
        }
    }

    #[test]
    fn main_and_background_instances_have_distinct_ids() {
        let mut pool = ScriptPool::new();
        let first = ScriptInstanceId::allocate();
        let second = ScriptInstanceId::allocate();
        pool.register_main(&[info(first.raw(), "demo"), info(second.raw(), "other")]);
        let (command, _receiver) = std::sync::mpsc::channel();
        let background = pool.start_background("demo", "示例脚本", command);
        assert_ne!(background, first);
        assert_ne!(background, second);
        assert_eq!(pool.running_count(), 3);
        assert_eq!(
            pool.instance(background).map(|instance| instance.source),
            Some(ScriptSource::Background)
        );
        pool.finish_background(background);
        assert_eq!(pool.running_count(), 2);
    }

    #[test]
    fn windows_are_owned_and_released() {
        let mut pool = ScriptPool::new();
        let main = ScriptInstanceId::allocate();
        pool.register_main(&[info(main.raw(), "demo")]);
        let (command, _receiver) = std::sync::mpsc::channel();
        let background = pool.start_background("demo", "示例脚本", command);
        let main_window = spec(main, "main");
        let aux = AuxiliarySpec {
            script_instance: background,
            name: "aux".to_owned(),
            owner: 10,
            width: None,
            height: None,
            gap: None,
            modal: false,
            center: false,
            interactive: false,
            shadow: true,
        };
        pool.observe_requests(&[
            WindowRequest::Create(10, main_window),
            WindowRequest::CreateAuxiliary(11, aux),
        ]);
        assert_eq!(pool.owner_of_window(10), Some(main));
        assert_eq!(pool.owner_of_window(11), Some(background));
        pool.window_closed(10);
        assert_eq!(pool.owner_of_window(10), None);
        assert_eq!(pool.owner_of_window(11), Some(background));
    }

    #[test]
    fn background_instance_stays_while_its_windows_are_open() {
        let mut pool = ScriptPool::new();
        let main = ScriptInstanceId::allocate();
        pool.register_main(&[info(main.raw(), "demo")]);
        let (command, _receiver) = std::sync::mpsc::channel();
        let background = pool.start_background("demo", "示例脚本", command);
        pool.observe_requests(&[WindowRequest::Create(20, spec(background, "后台窗口"))]);
        assert!(pool.is_background_running(background));
        pool.finish_background(background);
        assert!(
            !pool.is_background_running(background),
            "退出后不再能收命令"
        );
        assert_eq!(pool.running_count(), 2, "窗口还在时保留实例信息");
        assert!(pool.instance(background).is_some());
        assert_eq!(pool.owner_of_window(20), Some(background));

        pool.window_closed(20);
        assert_eq!(pool.owner_of_window(20), None);
        assert!(
            pool.instance(background).is_none(),
            "最后一个窗口关掉后回收"
        );
    }
}
