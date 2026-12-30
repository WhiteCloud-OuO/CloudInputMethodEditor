//! 自动触发脚本的常驻后台实例管理：每个自动触发脚本（时间段 / 候选拼音 / 焦点程序 /
//! 不带修饰键的单键）在后台脚本池里各占一个常驻 worker，独立 Lua 状态，主运行时不再加载它们。
//!
//! 工人线程侧只通过普通 Rust 命令 / 回信与它们通信：`key` / `candidates` 同步等回信，
//! `focus` 异步投递，`time` / 定时器 / HTTP / MCP 回调由 worker 自己轮询并回传结果。

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use cloudime_core::Candidate;
use cloudime_platform::protocol::{InputMode, KeyEvent};
use cloudime_script::{
    ScriptEntry, ScriptFailure, ScriptInfo, ScriptInstanceId, TriggerCondition, WindowId,
    WindowRequest,
};

use super::script::ScriptActions;
use super::script_pool::ScriptPool;
use super::script_worker::{
    RuntimeMetadata, ScriptRuntimeShared, ScriptWorkerCommand, ScriptWorkerOutput,
    ScriptWorkerPool, WorkerReady, WorkerReply, WorkerStart, WorkerTrigger,
};

/// 启动常驻自动触发实例时等它加载 + startup 握手的最长时间（与主脚本线程的 startup 等待一致）。
const AUTO_START_TIMEOUT: Duration = Duration::from_secs(2);

struct AutoScriptInstance {
    info: ScriptInfo,
    instance: ScriptInstanceId,
    order: usize,
    command: Sender<ScriptWorkerCommand>,
    events: HashSet<String>,
    metadata: RuntimeMetadata,
    alive: bool,
}

/// 一次自动触发脚本按键派发所需的载荷字段。
pub(super) struct AutoKeyInput<'a> {
    pub event: &'a KeyEvent,
    pub app: Option<&'a str>,
    pub mode: InputMode,
    pub composing: bool,
    pub highlight: &'a str,
    pub script_window: Option<(WindowId, String)>,
    /// 这一键是不是云输入上屏快捷键（`cloud_input` 脚本只在这一拍收 `key`）。
    pub cloud_commit: bool,
}

/// 一次自动触发脚本同步派发（按键 / 候选）合并后的结果。
#[derive(Default)]
pub(super) struct AutoSyncResult {
    pub actions: ScriptActions,
    pub windows: Vec<WindowRequest>,
    /// 这一拍里调过 `cloudime.caret()` 的实例：下一次 DLL 量完光标要回派给它们。
    pub caret_instances: Vec<ScriptInstanceId>,
    /// 这一拍里发生运行期异常、已从 worker 销毁的脚本。
    pub failures: Vec<ScriptFailure>,
}

/// 工人线程上的自动触发脚本后台实例表。
#[derive(Default)]
pub(super) struct AutoScriptManager {
    instances: Vec<AutoScriptInstance>,
    metadata: RuntimeMetadata,
    startup_caret_instances: Vec<ScriptInstanceId>,
    startup_windows: Vec<WindowRequest>,
}

impl AutoScriptManager {
    /// 为扫描出来的自动触发脚本各起一个常驻后台 worker，并同步等它们加载 / startup 完成。
    pub(super) fn start(
        entries: &[ScriptEntry],
        shared: &ScriptRuntimeShared,
        script_pool: &mut ScriptPool,
        pool: &ScriptWorkerPool,
        background_sender: Sender<ScriptWorkerOutput>,
    ) -> Self {
        pool.set_resident_count(entries.len());
        let mut manager = Self::default();
        for (order, entry) in entries.iter().enumerate() {
            if script_pool.has_running_folder(&entry.info.id) {
                tracing::warn!(
                    script = %entry.info.name,
                    folder = %entry.info.id,
                    "脚本已有运行实例，单实例规则下跳过重复启动"
                );
                continue;
            }
            let (command_sender, command_receiver) = mpsc::channel();
            let instance =
                script_pool.start_auto(&entry.info.id, &entry.info.name, command_sender.clone());
            let (ready_sender, ready_receiver) = mpsc::channel();
            let job = WorkerStart {
                instance,
                folder: entry.info.id.clone(),
                path: entry.path.clone(),
                app: shared.focused_app(),
                mode: InputMode::default(),
                trigger: WorkerTrigger::Resident,
                surrounding: shared.surrounding(),
                viewport: shared.viewport(),
                ready: Some(ready_sender),
            };
            if !pool.submit(
                job,
                command_receiver,
                background_sender.clone(),
                shared.clone(),
            ) {
                tracing::error!(
                    script = %entry.info.name,
                    folder = %entry.info.id,
                    instance = instance.raw(),
                    "后台脚本池已关闭，无法启动自动触发脚本"
                );
                script_pool.finish_background(instance);
                continue;
            }
            let (metadata, startup_actions, startup_windows) =
                match ready_receiver.recv_timeout(AUTO_START_TIMEOUT) {
                    Ok(ready) => {
                        let WorkerReady {
                            instance: ready_instance,
                            metadata,
                            startup_actions,
                            startup_windows,
                        } = ready;
                        if ready_instance != instance {
                            tracing::warn!(
                                expected = instance.raw(),
                                got = ready_instance.raw(),
                                "自动触发脚本启动握手的实例编号对不上"
                            );
                        }
                        (metadata, startup_actions, startup_windows)
                    }
                    Err(error) => {
                        tracing::warn!(
                            %error,
                            script = %entry.info.name,
                            folder = %entry.info.id,
                            instance = instance.raw(),
                            "自动触发脚本启动握手超时，按清单信息继续登记"
                        );
                        let mut info = entry.info.clone();
                        info.instance_id = instance;
                        let mut metadata = fallback_metadata(&info);
                        metadata.infos.push(info);
                        (metadata, ScriptActions::default(), Vec::new())
                    }
                };
            let Some(mut info) = metadata.infos.first().cloned() else {
                tracing::warn!(
                    script = %entry.info.name,
                    folder = %entry.info.id,
                    instance = instance.raw(),
                    "自动触发脚本加载失败，跳过后台实例"
                );
                script_pool.finish_background(instance);
                continue;
            };
            info.instance_id = instance;
            let mut instance_metadata = metadata;
            if let Some(first) = instance_metadata.infos.first_mut() {
                first.instance_id = instance;
            }
            if startup_actions.caret {
                manager.startup_caret_instances.push(instance);
            }
            manager.startup_windows.extend(startup_windows);
            manager.metadata.merge_from(&instance_metadata);
            let events = instance_metadata.handler_events.clone();
            tracing::info!(
                script = %info.name,
                folder = %info.id,
                instance = instance.raw(),
                priority = info.priority,
                "自动触发脚本已进入后台脚本池"
            );
            manager.instances.push(AutoScriptInstance {
                info,
                instance,
                order,
                command: command_sender,
                events,
                metadata: instance_metadata,
                alive: true,
            });
        }
        manager
    }

    /// 停掉并清空当前自动触发实例（脚本热重载 / 测试替换脚本目录用）。
    pub(super) fn shutdown(&mut self, script_pool: &mut ScriptPool) {
        for instance in &self.instances {
            let _ = instance.command.send(ScriptWorkerCommand::Shutdown);
        }
        let ids: Vec<ScriptInstanceId> = self
            .instances
            .iter()
            .map(|instance| instance.instance)
            .collect();
        self.instances.clear();
        for id in ids {
            script_pool.finish_background(id);
        }
    }

    /// 取走 startup 阶段攒下的光标请求实例与窗口请求。
    pub(super) fn take_startup(&mut self) -> (Vec<ScriptInstanceId>, Vec<WindowRequest>) {
        (
            std::mem::take(&mut self.startup_caret_instances),
            std::mem::take(&mut self.startup_windows),
        )
    }

    pub(super) fn v_mode(&self) -> &[cloudime_core::shortcut::ScriptVMode] {
        &self.metadata.v_mode
    }

    pub(super) fn script_infos(&self) -> &[ScriptInfo] {
        &self.metadata.infos
    }

    pub(super) fn wanted_keys(&self) -> Vec<u32> {
        self.metadata.wanted_keys()
    }

    pub(super) fn combination_hotkeys(&self) -> Vec<(u8, u32)> {
        self.metadata.combination_hotkeys()
    }

    pub(super) fn system_hotkeys(&self) -> Vec<(u8, u32)> {
        self.metadata.system_hotkeys()
    }

    pub(super) fn combination_masks(&self) -> u16 {
        self.metadata.combination_masks
    }

    pub(super) fn wants_surrounding_text(&self) -> bool {
        self.metadata.wants_surrounding_text
    }

    pub(super) fn has_any_handlers(&self) -> bool {
        self.metadata.has_any_handlers
    }

    pub(super) fn has_handlers(&self, event: &str) -> bool {
        self.metadata.has_handlers(event)
    }

    /// 同步把一次按键派给匹配的自动触发脚本：普通组合键按清单匹配修饰键 + 键；
    /// `cloud_input` 脚本只在云输入上屏键这一拍（`cloud_commit`）收 `key`。
    pub(super) fn request_key(
        &mut self,
        input: AutoKeyInput<'_>,
        timeout: Duration,
    ) -> AutoSyncResult {
        let mask = input.event.modifiers.mask();
        let mut pending: Vec<(usize, Receiver<WorkerReply>)> = Vec::new();
        for (index, instance) in self.instances.iter_mut().enumerate() {
            if !instance.alive || !instance.events.contains("key") {
                continue;
            }
            let listening = match instance.info.trigger {
                TriggerCondition::CombinationKey => {
                    u16::from(instance.info.combination_modifiers) == mask
                        && instance.info.wanted_keys.contains(&input.event.virtual_key)
                }
                TriggerCondition::CloudInput => {
                    input.cloud_commit
                        && u16::from(instance.info.combination_modifiers) == mask
                        && instance.info.wanted_keys.contains(&input.event.virtual_key)
                }
                _ => false,
            };
            if !listening {
                continue;
            }
            let (reply, response) = mpsc::channel();
            let command = ScriptWorkerCommand::KeyEvent {
                event: *input.event,
                app: input.app.map(str::to_owned),
                mode: input.mode,
                composing: input.composing,
                highlight: input.highlight.to_owned(),
                script_window: input.script_window.clone(),
                cloud_commit: input.cloud_commit,
                reply,
            };
            if instance.command.send(command).is_err() {
                instance.alive = false;
                tracing::warn!(
                    instance = instance.instance.raw(),
                    script = %instance.info.name,
                    "自动触发脚本后台实例已退出，跳过这一次按键"
                );
                continue;
            }
            pending.push((index, response));
        }
        self.collect_replies(pending, timeout)
    }

    /// 同步把 `candidates` 事件派给所有候选触发脚本。
    pub(super) fn request_candidates(
        &mut self,
        app: Option<&str>,
        pinyin: &str,
        candidates: &[Candidate],
        weights: &HashMap<String, f64>,
        timeout: Duration,
    ) -> AutoSyncResult {
        let mut pending: Vec<(usize, Receiver<WorkerReply>)> = Vec::new();
        for (index, instance) in self.instances.iter_mut().enumerate() {
            if !instance.alive
                || !matches!(
                    instance.info.trigger,
                    TriggerCondition::CandidateContext | TriggerCondition::CloudInput
                )
                || !instance.events.contains("candidates")
            {
                continue;
            }
            let (reply, response) = mpsc::channel();
            let command = ScriptWorkerCommand::Candidates {
                app: app.map(str::to_owned),
                pinyin: pinyin.to_owned(),
                candidates: candidates.to_vec(),
                weights: weights.clone(),
                reply,
            };
            if instance.command.send(command).is_err() {
                instance.alive = false;
                tracing::warn!(
                    instance = instance.instance.raw(),
                    script = %instance.info.name,
                    "自动触发脚本后台实例已退出，跳过这一次候选事件"
                );
                continue;
            }
            pending.push((index, response));
        }
        self.collect_replies(pending, timeout)
    }

    /// 异步把焦点变化派给焦点程序触发脚本；app 过滤由 worker 里的清单决定。
    pub(super) fn dispatch_focus(&mut self, app: &str) {
        for instance in &mut self.instances {
            if !instance.alive || !instance.events.contains("focus") {
                continue;
            }
            if instance
                .command
                .send(ScriptWorkerCommand::Focus {
                    app: Some(app.to_owned()),
                })
                .is_err()
            {
                instance.alive = false;
                tracing::warn!(
                    instance = instance.instance.raw(),
                    script = %instance.info.name,
                    "自动触发脚本后台实例已退出，跳过这一次焦点事件"
                );
            }
        }
    }

    /// 后台 worker 发回 `Finished`：只标记实例已退出，后续派发会跳过它。
    pub(super) fn on_finished(&mut self, instance: ScriptInstanceId) {
        let mut changed = false;
        if let Some(entry) = self
            .instances
            .iter_mut()
            .find(|entry| entry.instance == instance)
            && entry.alive
        {
            entry.alive = false;
            changed = true;
            tracing::warn!(
                instance = instance.raw(),
                script = %entry.info.name,
                "自动触发脚本后台实例退出"
            );
        }
        if changed {
            self.rebuild_metadata();
        }
    }

    /// 运行期异常：把出错实例从常驻表里摘掉并刷新合并元数据，后续不再派发。
    pub(super) fn remove_failed(&mut self, instance: ScriptInstanceId) -> bool {
        let Some(index) = self
            .instances
            .iter()
            .position(|entry| entry.instance == instance)
        else {
            return false;
        };
        let entry = self.instances.remove(index);
        let _ = entry.command.send(ScriptWorkerCommand::Shutdown);
        self.rebuild_metadata();
        true
    }

    fn rebuild_metadata(&mut self) {
        self.metadata = RuntimeMetadata::default();
        for entry in &self.instances {
            if entry.alive {
                self.metadata.merge_from(&entry.metadata);
            }
        }
    }

    fn collect_replies(
        &self,
        mut pending: Vec<(usize, Receiver<WorkerReply>)>,
        timeout: Duration,
    ) -> AutoSyncResult {
        pending.sort_by_key(|(index, _)| {
            let instance = &self.instances[*index];
            (instance.info.priority, instance.order)
        });
        let deadline = Instant::now() + timeout;
        let mut result = AutoSyncResult::default();
        for (index, response) in pending {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match response.recv_timeout(remaining) {
                Ok(reply) => {
                    let instance = &self.instances[index];
                    if !reply.failures.is_empty() {
                        result.failures.extend(reply.failures);
                        continue;
                    }
                    if reply.actions.caret {
                        result.caret_instances.push(instance.instance);
                    }
                    result.actions.merge_actions(reply.actions);
                    result.windows.extend(reply.windows);
                }
                Err(error) => {
                    let instance = &self.instances[index];
                    tracing::warn!(
                        %error,
                        instance = instance.instance.raw(),
                        script = %instance.info.name,
                        "自动触发脚本同步处理超时 / 断开，忽略这一拍"
                    );
                }
            }
        }
        result
    }
}

impl Drop for AutoScriptManager {
    fn drop(&mut self) {
        for instance in &self.instances {
            let _ = instance.command.send(ScriptWorkerCommand::Shutdown);
        }
    }
}

/// 启动握手超时 / 失败时，用探针读到的清单信息拼一份保守的元数据，至少能把请求派给 worker。
fn fallback_metadata(info: &ScriptInfo) -> RuntimeMetadata {
    let (combination_hotkeys, combination_masks) = if info.trigger
        == TriggerCondition::CombinationKey
        && info.combination_modifiers != 0
        && !info.system_hotkey
    {
        (
            info.wanted_keys
                .iter()
                .map(|key| (info.combination_modifiers, *key))
                .collect(),
            1u16 << info.combination_modifiers,
        )
    } else {
        (Vec::new(), 0)
    };
    let system_hotkeys = if info.system_hotkey
        && info.trigger == TriggerCondition::CombinationKey
        && info.combination_modifiers != 0
    {
        info.wanted_keys
            .iter()
            .map(|key| (info.combination_modifiers, *key))
            .collect()
    } else {
        Vec::new()
    };
    let event = match info.trigger {
        TriggerCondition::CombinationKey => "key",
        TriggerCondition::TimeRange => "time",
        TriggerCondition::CandidateContext | TriggerCondition::CloudInput => "candidates",
        TriggerCondition::FocusApp => "focus",
        TriggerCondition::Manual => "manual",
    };
    let mut metadata = RuntimeMetadata {
        wanted_keys: if info.system_hotkey {
            Vec::new()
        } else {
            info.wanted_keys.clone()
        },
        combination_hotkeys,
        combination_masks,
        system_hotkeys,
        wants_surrounding_text: info.trigger == TriggerCondition::CombinationKey,
        has_any_handlers: true,
        ..Default::default()
    };
    metadata.handler_events.insert(event.to_owned());
    if info.trigger == TriggerCondition::CloudInput {
        metadata.handler_events.insert("key".to_owned());
    }
    metadata
}
