//! 脚本窗口在宿主线程上的登记表。
//!
//! 这里只记「脚本要一块什么窗口、内容送到哪一步、CloudUI 窗口建出来没有」，
//! 真正的窗口操作由 [`super::apply_request`] 调 CloudUI。

use std::collections::HashMap;

use cloudime_script::{AuxiliarySpec, LayoutSpec, ScriptInstanceId, WindowId, WindowSpec};

/// 一块脚本窗口在宿主里的状态。
struct Entry {
    name: String,
    spec: WindowSpec,
    layout: Option<LayoutSpec>,
    texts: HashMap<String, String>,
    list_items: HashMap<String, Vec<String>>,
    /// 辅助窗口的宿主；独立窗口是 `None`。
    owner: Option<WindowId>,
    /// 辅助窗口与宿主之间的间隙（点）。
    gap: f32,
    /// 辅助窗口是不是模态（显示时禁用宿主）。
    modal: bool,
    /// 辅助窗口每次显示是否居中盖在宿主上。
    center: bool,
    open: bool,
    visible: bool,
}

/// 第一次显示要建的窗口参数。
pub(super) struct CreatePlan {
    pub spec: WindowSpec,
    pub layout: Option<LayoutSpec>,
    pub texts: HashMap<String, String>,
    pub list_items: HashMap<String, Vec<String>>,
    pub owner: Option<WindowId>,
    pub gap: f32,
    pub modal: bool,
    pub center: bool,
}

/// 已经建过的窗口再次显示时需要的信息。
pub(super) struct ShowInfo {
    pub owner: Option<WindowId>,
    pub center: bool,
    pub modal: bool,
    pub spec: WindowSpec,
}

/// 显示请求该做什么。
pub(super) enum ShowPlan {
    /// 还没建 CloudUI 窗口：按这份参数建一块。
    Create(Box<CreatePlan>),
    /// 已经建过：显示 / 提到前台。
    Show(Box<ShowInfo>),
    /// 没有这块窗口（已经被关掉）。
    Missing,
}

/// 关闭请求该做什么。
pub(super) enum ClosePlan {
    /// 交给 CloudUI 关；`Closed` 事件等窗口销毁时由窗口自己发。
    Close,
    /// 还没建过窗口：不会再有销毁回调，直接发 `Closed`。
    Drop,
}

/// 一次关闭要带走的名字（事件载荷要用）。
pub(super) struct Closing {
    pub plan: ClosePlan,
    pub name: String,
    pub script_instance: ScriptInstanceId,
}

/// 脚本窗口登记表；只在 CloudUI 宿主线程上使用。
pub(super) struct ScriptWindowTable {
    windows: HashMap<WindowId, Entry>,
}

impl ScriptWindowTable {
    pub(super) fn new() -> Self {
        Self {
            windows: HashMap::new(),
        }
    }

    /// 登记一块新窗口；编号重复返回 `false`。
    pub(super) fn create(&mut self, id: WindowId, spec: WindowSpec) -> bool {
        if self.windows.contains_key(&id) {
            return false;
        }
        self.windows.insert(
            id,
            Entry {
                name: spec.name.clone(),
                spec,
                layout: None,
                texts: HashMap::new(),
                list_items: HashMap::new(),
                owner: None,
                gap: 0.0,
                modal: false,
                center: false,
                open: false,
                visible: false,
            },
        );
        true
    }

    /// 登记一块辅助窗口；宿主不存在 / 编号重复返回 `false`。
    pub(super) fn create_auxiliary(&mut self, id: WindowId, spec: AuxiliarySpec) -> bool {
        if self.windows.contains_key(&id) || !self.windows.contains_key(&spec.owner) {
            return false;
        }
        let window_spec = WindowSpec {
            script_instance: spec.script_instance,
            name: spec.name,
            width: spec.width.unwrap_or(160.0),
            height: spec.height.unwrap_or(120.0),
            interactive: spec.interactive,
            shadow: spec.shadow,
        };
        self.windows.insert(
            id,
            Entry {
                name: window_spec.name.clone(),
                spec: window_spec,
                layout: None,
                texts: HashMap::new(),
                list_items: HashMap::new(),
                owner: Some(spec.owner),
                gap: spec.gap.unwrap_or(16.0),
                modal: spec.modal,
                center: spec.center,
                open: false,
                visible: false,
            },
        );
        true
    }

    /// 换 AppLayout 布局；窗口没登记返回 `false`。
    pub(super) fn set_layout(&mut self, id: WindowId, layout: LayoutSpec) -> bool {
        let Some(entry) = self.windows.get_mut(&id) else {
            return false;
        };
        entry.layout = Some(layout);
        true
    }

    /// 只换 AppLayout 数据；当前不是 AppLayout 窗口返回 `false`。
    pub(super) fn set_data(&mut self, id: WindowId, data: serde_json::Value) -> bool {
        let Some(entry) = self.windows.get_mut(&id) else {
            return false;
        };
        let Some(layout) = entry.layout.as_mut() else {
            return false;
        };
        layout.data = data;
        true
    }

    /// 记下一次 `set_text`；窗口还没显示时等 `Show` 再一起应用。
    pub(super) fn set_text(&mut self, id: WindowId, name: String, text: String) -> bool {
        let Some(entry) = self.windows.get_mut(&id) else {
            return false;
        };
        entry.texts.insert(name, text);
        true
    }

    /// 记下一次列表替换；窗口还没显示时等 `Show` 再一起应用。
    pub(super) fn set_list_items(
        &mut self,
        id: WindowId,
        name: String,
        items: Vec<String>,
    ) -> bool {
        let Some(entry) = self.windows.get_mut(&id) else {
            return false;
        };
        entry.list_items.insert(name, items);
        true
    }

    /// 显示请求：第一次显示要建 CloudUI 窗口，之后只显示 / 提前台。
    pub(super) fn show(&mut self, id: WindowId) -> ShowPlan {
        let Some(entry) = self.windows.get_mut(&id) else {
            return ShowPlan::Missing;
        };
        entry.visible = true;
        if entry.open {
            return ShowPlan::Show(Box::new(ShowInfo {
                owner: entry.owner,
                center: entry.center,
                modal: entry.modal,
                spec: entry.spec.clone(),
            }));
        }
        ShowPlan::Create(Box::new(CreatePlan {
            spec: entry.spec.clone(),
            layout: entry.layout.clone(),
            texts: entry.texts.clone(),
            list_items: entry.list_items.clone(),
            owner: entry.owner,
            gap: entry.gap,
            modal: entry.modal,
            center: entry.center,
        }))
    }

    /// 这块窗口是可见模态辅助窗口时，返回它禁用的宿主编号。
    pub(super) fn modal_owner(&self, id: WindowId) -> Option<WindowId> {
        let entry = self.windows.get(&id)?;
        if !entry.modal {
            return None;
        }
        entry.owner
    }

    /// 某个宿主名下有没有可见的模态辅助窗口。
    pub(super) fn owner_has_visible_modal(&self, owner: WindowId) -> bool {
        self.windows
            .values()
            .any(|entry| entry.owner == Some(owner) && entry.modal && entry.visible)
    }

    /// 当前窗口的 AppLayout 布局（换数据 / 重载时宿主要用）。
    #[cfg(test)]
    pub(super) fn layout(&self, id: WindowId) -> Option<&LayoutSpec> {
        self.windows.get(&id)?.layout.as_ref()
    }

    /// 记下 CloudUI 建出来的窗口。
    pub(super) fn mark_open(&mut self, id: WindowId) {
        if let Some(entry) = self.windows.get_mut(&id) {
            entry.open = true;
        }
    }

    /// 某块独立窗口名下的辅助窗口编号。
    pub(super) fn dependents(&self, owner: WindowId) -> Vec<WindowId> {
        self.windows
            .iter()
            .filter(|(_, entry)| entry.owner == Some(owner))
            .map(|(id, _)| *id)
            .collect()
    }

    /// 用户从标题栏关掉 / 进程收尾销毁了窗口：登记表里同步删掉。
    pub(super) fn closed(&mut self, id: WindowId) {
        self.windows.remove(&id);
    }

    /// 收起窗口；`true` 表示这次要真的发一次 hide。
    pub(super) fn hide(&mut self, id: WindowId) -> bool {
        let Some(entry) = self.windows.get_mut(&id) else {
            return false;
        };
        let was_visible = entry.visible;
        entry.visible = false;
        was_visible
    }

    /// 取走一块窗口的关闭计划；登记表里同样删掉它。
    pub(super) fn take_close(&mut self, id: WindowId) -> Option<Closing> {
        let entry = self.windows.remove(&id)?;
        let plan = if entry.open {
            ClosePlan::Close
        } else {
            ClosePlan::Drop
        };
        Some(Closing {
            plan,
            name: entry.name,
            script_instance: entry.spec.script_instance,
        })
    }

    /// 还登记着几块窗口。
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.windows.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str) -> WindowSpec {
        WindowSpec {
            script_instance: ScriptInstanceId::from_raw(1),
            name: name.to_owned(),
            width: 640.0,
            height: 420.0,
            interactive: true,
            shadow: true,
        }
    }

    #[test]
    fn create_registers_once_and_keeps_spec_for_the_first_show() {
        let mut table = ScriptWindowTable::new();
        assert!(table.create(1, spec("示例窗口")));
        assert!(!table.create(1, spec("重复")), "同一个编号只认第一次");
        assert_eq!(table.len(), 1);

        match table.show(1) {
            ShowPlan::Create(plan) => {
                assert_eq!(plan.spec.name, "示例窗口");
                assert_eq!((plan.spec.width, plan.spec.height), (640.0, 420.0));
            }
            _ => panic!("第一次显示应该建窗口"),
        }
    }

    #[test]
    fn app_layout_is_kept_until_show_and_data_updates_in_place() {
        let mut table = ScriptWindowTable::new();
        table.create(2, spec("AppLayout"));
        let layout = LayoutSpec {
            path: std::path::PathBuf::from("ui.json"),
            data: serde_json::json!({ "name": "甲" }),
        };
        assert!(table.set_layout(2, layout));
        assert!(table.set_data(2, serde_json::json!({ "name": "乙" })));
        assert_eq!(table.layout(2).expect("布局").data["name"], "乙");
        match table.show(2) {
            ShowPlan::Create(plan) => {
                let layout = plan.layout.expect("AppLayout");
                assert_eq!(layout.data["name"], "乙");
                assert_eq!(layout.path, std::path::PathBuf::from("ui.json"));
            }
            _ => panic!("应该带着 AppLayout 建窗口"),
        }
    }

    #[test]
    fn text_and_list_writes_before_show_are_applied_with_the_layout() {
        let mut table = ScriptWindowTable::new();
        table.create(6, spec("待显示"));
        assert!(table.set_layout(
            6,
            LayoutSpec {
                path: std::path::PathBuf::from("ui.json"),
                data: serde_json::Value::Null,
            }
        ));
        assert!(table.set_text(6, "title".to_owned(), "新标题".to_owned()));
        assert!(table.set_list_items(6, "rows".to_owned(), vec!["甲".to_owned(), "乙".to_owned()]));
        match table.show(6) {
            ShowPlan::Create(plan) => {
                assert_eq!(plan.texts.get("title").map(String::as_str), Some("新标题"));
                assert_eq!(plan.list_items.get("rows").map(Vec::len), Some(2));
            }
            _ => panic!("应该带着文本 / 列表建窗口"),
        }
    }

    #[test]
    fn auxiliary_window_keeps_its_owner_and_gap() {
        let mut table = ScriptWindowTable::new();
        table.create(10, spec("宿主"));
        assert!(table.create_auxiliary(
            11,
            AuxiliarySpec {
                script_instance: ScriptInstanceId::from_raw(1),
                name: "附注".to_owned(),
                owner: 10,
                width: Some(180.0),
                height: Some(90.0),
                gap: Some(12.0),
                modal: true,
                center: true,
                interactive: true,
                shadow: false,
            }
        ));
        assert!(table.dependents(10).contains(&11));
        match table.show(11) {
            ShowPlan::Create(plan) => {
                assert_eq!(plan.owner, Some(10));
                assert_eq!(plan.gap, 12.0);
                assert!(plan.modal);
                assert!(plan.center);
                assert_eq!((plan.spec.width, plan.spec.height), (180.0, 90.0));
                assert!(!plan.spec.shadow);
            }
            _ => panic!("辅助窗口应该带宿主参数建出来"),
        }
        table.mark_open(11);
        assert_eq!(table.modal_owner(11), Some(10));
        assert!(table.owner_has_visible_modal(10));
        assert!(table.hide(11));
        assert!(!table.owner_has_visible_modal(10));
        match table.show(11) {
            ShowPlan::Show(info) => {
                assert_eq!(info.owner, Some(10));
                assert!(info.modal);
                assert!(info.center);
            }
            _ => panic!("第二次显示应复用并带回居中 / 模态信息"),
        }
    }

    #[test]
    fn second_show_reuses_the_cloud_window() {
        let mut table = ScriptWindowTable::new();
        table.create(7, spec("面板"));
        table.mark_open(7);

        assert!(matches!(table.show(7), ShowPlan::Show(_)));
        // 收起之后再显示还是同一块窗口。
        assert!(table.hide(7));
        assert!(!table.hide(7), "已经收起就不要再发一次 hide");
        assert!(matches!(table.show(7), ShowPlan::Show(_)));
    }

    #[test]
    fn closing_a_window_that_never_opened_does_not_wait_for_destroy() {
        let mut table = ScriptWindowTable::new();
        table.create(3, spec("未显示"));
        let closing = table.take_close(3).expect("登记过");
        assert_eq!(closing.name, "未显示");
        assert!(matches!(closing.plan, ClosePlan::Drop));
        assert!(table.take_close(3).is_none(), "取走一次就删掉");

        table.create(4, spec("已显示"));
        table.mark_open(4);
        let closing = table.take_close(4).expect("登记过");
        assert!(matches!(closing.plan, ClosePlan::Close));
    }

    #[test]
    fn unknown_ids_are_reported_instead_of_panicking() {
        let mut table = ScriptWindowTable::new();
        assert!(matches!(table.show(99), ShowPlan::Missing));
        assert!(!table.hide(99));
        assert!(table.take_close(99).is_none());
    }
}
