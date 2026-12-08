//! TSF 客户端：线程级的 `ITfThreadMgr` 与每块自绘输入的文档 / 上下文。
//!
//! Server UI 线程只建一次 `ITfThreadMgr`；键盘消息先给 `ITfKeystrokeMgr`，被输入法吃掉就
//! 不再交给编辑框。CloudIME 的候选窗 / 提交因此能作用到自绘编辑框。
//!
//! 文本内容通过调用方提供的 `ITextStoreACP`（[`super::text_store`]）读写。

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::TextServices::{
    CLSID_TF_InputProcessorProfiles, CLSID_TF_ThreadMgr, GUID_TFCAT_TIP_KEYBOARD,
    ITfActiveLanguageProfileNotifySink, ITfActiveLanguageProfileNotifySink_Impl, ITfContext,
    ITfDocumentMgr, ITfInputProcessorProfileMgr, ITfKeystrokeMgr, ITfSource, ITfThreadMgr,
    TF_INPUTPROCESSORPROFILE, TF_POPF_ALL,
};
use windows::Win32::UI::WindowsAndMessaging::{WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP};
use windows::core::{BOOL, Error, GUID, Interface, Result, implement};

thread_local! {
    /// UI 线程的 TSF 管理器；按需初始化，失败后不反复重试。
    static THREAD: RefCell<Option<Rc<TsfThread>>> = const { RefCell::new(None) };
    /// 输入法 profile 切换过（由 TSF 通知置位）。
    static PROFILE_CHANGED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 监听线程级输入法切换；IMM32 后端也用得上（切回 TSF 输入法要立刻换回来）。
pub(crate) fn watch_profile_changes() {
    let _ = TsfThread::get();
}

/// 这一次拿到切换通知后清掉标记。
pub(crate) fn take_profile_changed() -> bool {
    PROFILE_CHANGED.with(|flag| flag.replace(false))
}

#[implement(ITfActiveLanguageProfileNotifySink)]
struct ActiveProfileSink;

impl ITfActiveLanguageProfileNotifySink_Impl for ActiveProfileSink_Impl {
    fn OnActivated(
        &self,
        _clsid: *const GUID,
        _guidprofile: *const GUID,
        _activated: BOOL,
    ) -> Result<()> {
        PROFILE_CHANGED.with(|flag| flag.set(true));
        Ok(())
    }
}

/// 诊断日志：`CLOUDUI_IME_DEBUG` 设置时写到 `%TEMP%\cloudui-ime.<pid>.log`。
fn debug(message: impl FnOnce() -> String) {
    use std::io::Write;
    use std::sync::OnceLock;
    static ENABLED: OnceLock<bool> = OnceLock::new();
    if !*ENABLED.get_or_init(|| std::env::var_os("CLOUDUI_IME_DEBUG").is_some()) {
        return;
    }
    let path = std::env::temp_dir().join(format!("cloudui-ime.{}.log", std::process::id()));
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{}", message());
    }
}

struct TsfThread {
    thread_mgr: ITfThreadMgr,
    keystroke: ITfKeystrokeMgr,
    client_id: u32,
    /// 输入法 profile 切换监听；必须一直持有。
    _profile_sink: ITfActiveLanguageProfileNotifySink,
}

impl TsfThread {
    fn get() -> Option<Rc<Self>> {
        THREAD.with(|slot| {
            if slot.borrow().is_none() {
                match Self::initialize() {
                    Ok(thread) => *slot.borrow_mut() = Some(Rc::new(thread)),
                    Err(error) => {
                        tracing::warn!(%error, "TSF 初始化失败，退化为普通键盘输入");
                        return None;
                    }
                }
            }
            slot.borrow().clone()
        })
    }

    fn initialize() -> Result<Self> {
        unsafe {
            // Server UI 线程原本没初始化 COM；TSF 要求 STA。
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let thread_mgr: ITfThreadMgr =
            unsafe { CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)? };
        let client_id = unsafe { thread_mgr.Activate()? };
        let keystroke: ITfKeystrokeMgr = thread_mgr.cast()?;
        let profile_sink: ITfActiveLanguageProfileNotifySink = ActiveProfileSink.into();
        let source: ITfSource = thread_mgr.cast()?;
        let _ =
            unsafe { source.AdviseSink(&ITfActiveLanguageProfileNotifySink::IID, &profile_sink) };
        Ok(Self {
            thread_mgr,
            keystroke,
            client_id,
            _profile_sink: profile_sink,
        })
    }

    fn set_focus(&self, document: Option<&ITfDocumentMgr>) {
        let result = unsafe { self.thread_mgr.SetFocus(document) };
        let focused = unsafe { self.thread_mgr.GetFocus().ok() };
        debug(|| {
            format!(
                "SetFocus({}) → {:?}，GetFocus 是文档：{}",
                document.is_some(),
                result.map(|_| ()),
                focused.is_some()
            )
        });
    }
}

/// 当前键盘输入法 profile 的 CLSID；拿不到为 `None`。
pub(crate) fn active_profile_clsid() -> Option<windows::core::GUID> {
    let manager: ITfInputProcessorProfileMgr =
        unsafe { CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER) }
            .ok()?;
    let mut profile = TF_INPUTPROCESSORPROFILE::default();
    unsafe { manager.GetActiveProfile(&GUID_TFCAT_TIP_KEYBOARD, &mut profile) }.ok()?;
    Some(profile.clsid)
}

/// 当前键盘输入法的 TSF profile（调试日志用）。
pub(crate) fn active_profile() -> String {
    let manager: ITfInputProcessorProfileMgr = match unsafe {
        CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)
    } {
        Ok(manager) => manager,
        Err(_) => return "未知输入法".to_owned(),
    };
    let mut profile = TF_INPUTPROCESSORPROFILE::default();
    if unsafe { manager.GetActiveProfile(&GUID_TFCAT_TIP_KEYBOARD, &mut profile) }.is_err() {
        return "未知输入法".to_owned();
    }
    format!(
        "clsid={:?} profile={:?} lang={:#x} hkl={:?}",
        profile.clsid, profile.guidProfile, profile.langid, profile.hkl
    )
}

/// 一块自绘输入的 TSF 上下文。
pub(crate) struct TsfContext {
    thread: Rc<TsfThread>,
    document: ITfDocumentMgr,
}

impl TsfContext {
    /// 用调用方提供的 `ITextStoreACP` 建文档 / 上下文。
    pub(crate) fn create_document(hwnd: HWND, store: &windows::core::IUnknown) -> Result<Self> {
        let thread = TsfThread::get().ok_or_else(|| Error::from(E_FAIL))?;
        let document = unsafe { thread.thread_mgr.CreateDocumentMgr()? };
        let mut context: Option<ITfContext> = None;
        let mut cookie = 0u32;
        unsafe {
            document.CreateContext(thread.client_id, 0, store, &mut context, &mut cookie)?;
            let context = context.ok_or_else(|| Error::from(E_FAIL))?;
            document.Push(&context)?;
            // 把窗口和文档关联起来：部分输入法（微软拼音）按窗口找文档 / 插入点。
            let _ = thread.thread_mgr.AssociateFocus(hwnd, Some(&document));
        }
        Ok(Self { thread, document })
    }

    pub(crate) fn focus(&self) {
        self.thread.set_focus(Some(&self.document));
    }

    pub(crate) fn blur(&self) {
        self.thread.set_focus(None);
    }

    /// 当前 TSF 文档焦点是不是这一块。
    pub(crate) fn has_focus(&self) -> bool {
        unsafe {
            self.thread
                .thread_mgr
                .GetFocus()
                .ok()
                .is_some_and(|document| document == self.document)
        }
    }

    /// 把一个键盘消息先交给 TSF；返回 `true` = 输入法吃掉了，编辑框不要再处理。
    pub(crate) fn key(&self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
        match msg {
            WM_KEYDOWN | WM_SYSKEYDOWN => unsafe {
                if self
                    .thread
                    .keystroke
                    .TestKeyDown(wparam, lparam)
                    .map(BOOL::as_bool)
                    .unwrap_or(false)
                {
                    return self
                        .thread
                        .keystroke
                        .KeyDown(wparam, lparam)
                        .map(BOOL::as_bool)
                        .unwrap_or(false);
                }
                // 有的输入法（如微软拼音）`TestKeyDown` 不返回 TRUE，但 `KeyDown` 会吃键。
                // 再试一次：没吃就是普通按键，吃了才拦下来。
                self.thread
                    .keystroke
                    .KeyDown(wparam, lparam)
                    .map(BOOL::as_bool)
                    .unwrap_or(false)
            },
            WM_KEYUP | WM_SYSKEYUP => unsafe {
                if self
                    .thread
                    .keystroke
                    .TestKeyUp(wparam, lparam)
                    .map(BOOL::as_bool)
                    .unwrap_or(false)
                {
                    return self
                        .thread
                        .keystroke
                        .KeyUp(wparam, lparam)
                        .map(BOOL::as_bool)
                        .unwrap_or(false);
                }
                self.thread
                    .keystroke
                    .KeyUp(wparam, lparam)
                    .map(BOOL::as_bool)
                    .unwrap_or(false)
            },
            _ => false,
        }
    }
}

impl Drop for TsfContext {
    fn drop(&mut self) {
        // 只有自己仍是文档焦点时才清空全局焦点：销毁一块未聚焦的宿主不能把
        // 另一个正在输入的宿主打回“没有 TSF 文档”。
        if self.has_focus() {
            self.thread.set_focus(None);
        }
        let _ = unsafe { self.document.Pop(TF_POPF_ALL) };
    }
}
