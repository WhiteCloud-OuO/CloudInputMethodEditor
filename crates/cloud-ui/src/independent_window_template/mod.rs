//! **独立窗口模板**（`independent_window_template`）：给「独立窗口」（`docs/notes/crate-notes.md`
//! 「窗口的两类」）共用的那点壳子。
//!
//! 建出来的是**一块空壳窗**：
//!
//! - 注册窗口类（窗口过程由调用方给）并建一块**分层、不抢焦点**的弹出窗
//!   （`WS_EX_LAYERED | TOOLWINDOW | NOACTIVATE`；纯展示的再加 `TRANSPARENT` 让鼠标穿透），
//!   缺省不置顶，置顶由 [`IndependentWindowTemplate::set_top_most`] 设；
//! - 管**名下的资产**（辅助窗口，见 [`super::auxiliary`]）：独立窗口把自己那块窗建好之后再
//!   [`IndependentWindowTemplate::assets_mut`] 往里加，`Drop` 里**先**放掉资产、**再**销毁自己这块窗 ——
//!   资产的寿命就落在这段区间里。
//!
//! 画什么、怎么摆、什么时候显示，仍由各独立窗口自己定（候选窗口见 `ui/candidates`，
//! 悬浮工具栏见 `ui/status`，状态切换提示见 `ui/status_tip`）。
//!
//! **置顶**：记住被设为置顶的意图；名下有模态辅助窗口资产时暂时不作用到独立窗口（由模态资产置顶），
//! 模态资产销毁后恢复（见 `docs/design/windows.md` §4.1）。
//!
//! **焦点**：每一块独立窗口创建并显示后**总是具备焦点**（这一组的焦点缺省就在它身上），而且它**都**
//! 实现了「指定资产获取焦点」（[`DesignatedAssetToGetFocus`]）—— 可以把焦点指定给名下某件声明了
//! `able_to_get_focus` 的资产，或者收回来。焦点不在自己身上时整块让开：自己那块窗鼠标穿透
//! （`WS_EX_TRANSPARENT`，[`crate::window::set_mouse_transparent`]），窗口过程的 `WM_NCHITTEST` 也按
//! [`IndependentWindowTemplate::focused`] 回 `HTTRANSPARENT`（点不着、滚轮也不是它的）。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HCURSOR, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, Result};

use crate::auxiliary::{Assets, DesignatedAssetToGetFocus, Focus};
use crate::window::{module_handle, set_mouse_transparent, set_top_most};
use crate::window_class::WindowClass;

thread_local! {
    /// 本线程独立窗口模板的**置顶意图**（HWND → 是否被设为置顶）：模态辅助窗口销毁时据此决定
    /// 是否把所有者重新置顶。不是模板建的窗口查不到，按「原先置顶」恢复。
    static REQUESTED_TOP_MOST: RefCell<HashMap<isize, bool>> = RefCell::new(HashMap::new());
}

/// 独立窗口模板窗口的置顶意图；不是模板建的窗口返回 `None`。
pub(crate) fn requested_top_most(hwnd: HWND) -> Option<bool> {
    REQUESTED_TOP_MOST.with(|map| map.borrow().get(&(hwnd.0 as isize)).copied())
}

/// 独立窗口的窗口过程：每块独立窗口自己实现一个（要按 HWND 找回自己的状态）。
pub type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

/// 独立窗口模板建出来的那块空壳窗。
pub struct IndependentWindowTemplate {
    /// 自己那块分层窗。
    hwnd: HWND,

    /// 名下的资产（辅助窗口）。
    assets: Assets,

    /// 被设为置顶的意图；名下有模态资产期间暂时不作用到实际窗口（由模态资产置顶）。
    top_most: Cell<bool>,
}

impl IndependentWindowTemplate {
    /// 建一块独立窗口：注册 `class`（窗口过程 = `wndproc`），再建一个隐藏的弹出窗。
    ///
    /// `transparent` = 纯展示、鼠标穿透；`cursor` 给要接鼠标的窗口（候选窗口）一个箭头。
    pub fn new(
        class: &'static WindowClass,
        class_name: PCWSTR,
        title: PCWSTR,
        wndproc: WndProc,
        transparent: bool,
        cursor: Option<HCURSOR>,
    ) -> Result<Self> {
        class.ensure(|| WNDCLASSEXW {
            lpfnWndProc: Some(wndproc),
            hInstance: module_handle(),
            hCursor: cursor.unwrap_or_default(),
            lpszClassName: class_name,
            ..Default::default()
        })?;
        let mut style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        if transparent {
            style |= WS_EX_TRANSPARENT;
        }
        let hwnd = unsafe {
            CreateWindowExW(
                style,
                class_name,
                title,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(module_handle()),
                None,
            )?
        };
        REQUESTED_TOP_MOST.with(|map| {
            map.borrow_mut().insert(hwnd.0 as isize, false);
        });
        Ok(Self {
            hwnd,
            assets: Assets::default(),
            top_most: Cell::new(false),
        })
    }

    /// 自己那块窗。
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// 置顶开关；缺省不置顶（`new` 不写 `WS_EX_TOPMOST`）。
    ///
    /// 记录的是独立窗口**被设为置顶**的意图：名下有模态辅助窗口资产时先暂不作用到实际窗口
    /// （由模态资产置顶），等模态辅助窗口销毁后按这个意图恢复。
    pub fn set_top_most(&self, top_most: bool) {
        self.top_most.set(top_most);
        REQUESTED_TOP_MOST.with(|map| {
            map.borrow_mut().insert(self.hwnd.0 as isize, top_most);
        });
        self.sync_top_most();
    }

    /// 把置顶意图同步到实际窗口：名下有模态资产时独立窗口不置顶。
    fn sync_top_most(&self) {
        let top_most = self.top_most.get() && self.assets.modal().is_none();
        set_top_most(self.hwnd, top_most);
    }

    /// 建好后链式设置置顶。
    pub fn with_top_most(self, top_most: bool) -> Self {
        self.set_top_most(top_most);
        self
    }

    /// 名下的资产（辅助窗口）：**建好自己这块窗之后**往里加。
    pub fn assets_mut(&mut self) -> &mut Assets {
        &mut self.assets
    }

    /// 见 [`Self::assets_mut`]。
    pub fn assets(&self) -> &Assets {
        &self.assets
    }

    /// 这一组的焦点在不在**自己**（独立窗口）身上。窗口过程里接鼠标的那几处（`WM_NCHITTEST`）
    /// 按它让位：焦点被指定给名下的资产时，所有者整块窗鼠标穿透、不再接受鼠标。
    pub fn focused(&self) -> bool {
        self.assets.focus() == Focus::Owner
    }

    /// 自己这会儿接不接受输入：焦点在自己身上，而且名下**没有模态资产**。
    ///
    /// 模态辅助窗口打开时，所有者整块让开（鼠标穿透、不接键盘），但仍然活着 ——
    /// 桥接、`sync`、内容更新照旧（见 [`Assets::set_modal`]）。
    pub fn accepts_input(&self) -> bool {
        self.focused() && self.assets.modal().is_none()
    }

    /// 名下的模态资产名字；`None` = 没有模态。
    pub fn modal_asset(&self) -> Option<&str> {
        self.assets.modal()
    }

    /// 设置 / 取消名下叫 `name` 的资产的**模态**（同一所有者名下只允许一件）。
    ///
    /// `false` = 没动：没这件资产、状态本来就是这样、或者另一件资产已经是模态。
    pub fn set_asset_modal(&self, name: &str, modal: bool) -> bool {
        let changed = self.assets.set_modal(name, modal);
        if changed {
            // 模态开 / 关都直接影响所有者接不接输入与置顶
            self.sync_input();
            self.sync_top_most();
        }
        changed
    }

    /// 收起名下的资产（宿主收起时调）：资产表会先**自动归还焦点**（§4），之后自己这块窗的鼠标开关
    /// 也跟着回位 —— 否则会留下一块「看不见的窗还占着鼠标穿透」的状态。
    pub fn hide_assets(&self) {
        self.assets.hide();
        self.focusing();
    }

    /// 自己那块窗的**鼠标开关**跟当前状态对齐：焦点不在自己身上、或者有模态资产时整块让开
    /// （鼠标穿透到下面的窗口）。焦点换人（[`DesignatedAssetToGetFocus`]）、模态开 / 关之后都要调一遍。
    fn sync_input(&self) {
        set_mouse_transparent(self.hwnd, !self.accepts_input());
    }
}

/// **独立窗口都具备**「指定资产获取焦点」（`designated_asset_to_get_focus`）这个特性 —— 由模板实现，
/// 所以每块独立窗口都有：焦点从自己身上**指定**给名下某件资产，或者**收回来**（见 [`Focus`]）。
impl DesignatedAssetToGetFocus for IndependentWindowTemplate {
    fn designate_focus(&self, name: &str) -> bool {
        let moved = self.assets.designate_focus(name);
        if moved {
            // 焦点交给了名下的资产：自己**失焦**
            self.unfocusing();
        }
        moved
    }

    fn return_focus_to_owner(&self) -> bool {
        let moved = self.assets.return_focus_to_owner();
        if moved {
            // 焦点回到自己身上：**聚焦**
            self.focusing();
        }
        moved
    }

    fn focus(&self) -> Focus {
        self.assets.focus()
    }

    /// **聚焦**：焦点在自己身上，接鼠标。独立窗口创建并显示后就是这个状态。
    fn focusing(&self) {
        self.sync_input();
    }

    /// **失焦**：把焦点交给了名下某件资产 —— 自己那块窗整块让开（鼠标穿透）。
    fn unfocusing(&self) {
        self.sync_input();
    }
}

impl Drop for IndependentWindowTemplate {
    fn drop(&mut self) {
        // 资产的寿命到宿主销毁**之前**为止：先放掉它们（模态资产销毁时还要按置顶意图恢复本窗），
        // 再销毁自己这块窗。
        self.assets.retire();
        REQUESTED_TOP_MOST.with(|map| {
            map.borrow_mut().remove(&(self.hwnd.0 as isize));
        });
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::DefWindowProcW;
    use windows::core::w;

    use super::IndependentWindowTemplate;
    use crate::auxiliary::{Asset, Bridge};
    use crate::auxiliary_window_template::AuxiliaryWindowTemplate;
    use crate::window::is_top_most;
    use crate::window_class::WindowClass;

    static CLASS: WindowClass = WindowClass::new();

    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    struct Panel {
        template: Rc<AuxiliaryWindowTemplate>,
    }

    impl Asset for Panel {
        fn name(&self) -> &str {
            "panel"
        }

        fn sync(&self, _owner: &dyn Bridge) {}

        fn hide(&self) {}

        fn set_modal(&self, modal: bool) {
            self.template.set_modal(modal);
        }
    }

    fn independent_window() -> IndependentWindowTemplate {
        IndependentWindowTemplate::new(
            &CLASS,
            w!("CloudUITestIndependentTopMost"),
            w!("cloud-ui-test"),
            wndproc,
            false,
            None,
        )
        .expect("独立窗口")
    }

    fn panel_of(owner: &IndependentWindowTemplate) -> Rc<AuxiliaryWindowTemplate> {
        let painter = Rc::new(RefCell::new(None));
        Rc::new(AuxiliaryWindowTemplate::new(painter, true, Some(owner.hwnd())).expect("辅助窗口"))
    }

    #[test]
    fn modal_asset_suspends_and_restores_top_most_independent_window() {
        let _guard = crate::auxiliary_window_template::window_test_lock();
        let mut owner = independent_window();
        let panel = panel_of(&owner);
        owner.assets_mut().add(Box::new(Panel {
            template: Rc::clone(&panel),
        }));
        owner.set_top_most(true);
        assert!(is_top_most(owner.hwnd()));

        assert!(owner.set_asset_modal("panel", true));
        assert!(
            !is_top_most(owner.hwnd()),
            "置顶独立窗口在模态期间暂时取消置顶"
        );
        assert!(is_top_most(panel.hwnd()), "模态辅助窗口资产置顶");

        assert!(owner.set_asset_modal("panel", false));
        assert!(is_top_most(owner.hwnd()), "模态取消后重新置顶独立窗口");

        // 模态期间再次请求独立窗口置顶：先不动，等模态取消后再恢复
        assert!(owner.set_asset_modal("panel", true));
        owner.set_top_most(true);
        assert!(!is_top_most(owner.hwnd()), "模态期间独立窗口保持不置顶");
        assert!(owner.set_asset_modal("panel", false));
        assert!(is_top_most(owner.hwnd()), "模态取消后按置顶意图恢复");

        drop(panel);
        drop(owner);
    }

    #[test]
    fn modal_asset_leaves_non_top_most_independent_window_alone() {
        let _guard = crate::auxiliary_window_template::window_test_lock();
        let mut owner = independent_window();
        let panel = panel_of(&owner);
        owner.assets_mut().add(Box::new(Panel {
            template: Rc::clone(&panel),
        }));
        assert!(!is_top_most(owner.hwnd()));

        assert!(owner.set_asset_modal("panel", true));
        assert!(!is_top_most(owner.hwnd()), "未置顶独立窗口保持不变");
        assert!(is_top_most(panel.hwnd()), "模态辅助窗口资产置顶");

        assert!(owner.set_asset_modal("panel", false));
        assert!(!is_top_most(owner.hwnd()), "模态取消后独立窗口仍不置顶");
        assert!(!is_top_most(panel.hwnd()));

        drop(panel);
        drop(owner);
    }
}
