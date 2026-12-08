//! 最小 `ITextStoreACP`：文本桥到自绘编辑框，`GetTextExt` 返回自绘光标矩形。
//!
//! 只实现 TSF 组句真正会走的那几个方法；格式化文本 / 嵌入对象 / 属性一律 `E_NOTIMPL`。
//! 锁是同步授予的（`RequestLock` 里直接回调 `OnLockGranted`），宿主 UI 线程不会被跨线程锁住。

use std::cell::RefCell;

use windows::Win32::Foundation::{E_NOTIMPL, HWND, POINT, RECT, S_FALSE, S_OK};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{FORMATETC, IDataObject};
use windows::Win32::UI::TextServices::{
    ITextStoreACP, ITextStoreACP_Impl, ITextStoreACPSink, TEXT_STORE_LOCK_FLAGS,
    TEXT_STORE_TEXT_CHANGE_FLAGS, TS_AE_END, TS_AE_START, TS_AS_LAYOUT_CHANGE, TS_AS_SEL_CHANGE,
    TS_ATTRVAL, TS_LC_CHANGE, TS_RT_PLAIN, TS_RUNINFO, TS_SELECTION_ACP, TS_SELECTIONSTYLE,
    TS_STATUS, TS_TEXTCHANGE,
};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{
    BOOL, Error, GUID, IUnknown, Interface, PCWSTR, PWSTR, Ref, Result, implement,
};

use super::{byte_to_utf16, caret_rect, edit, set_selection, snapshot, utf16_to_byte};

struct StoreState {
    sink: Option<ITextStoreACPSink>,
    /// `AdviseSink` 里请求的通知掩码。
    mask: u32,
    hwnd: HWND,
}

/// 自绘编辑框的 TSF 文本存储；内容在 [`super`] 的线程镜像里。
#[implement(ITextStoreACP)]
pub(crate) struct TextStore {
    state: RefCell<StoreState>,
}

impl TextStore {
    pub(crate) fn new(hwnd: HWND) -> Self {
        Self {
            state: RefCell::new(StoreState {
                sink: None,
                mask: 0,
                hwnd,
            }),
        }
    }

    /// 光标 / 布局变了；TSF 用来重算候选窗位置。
    pub(crate) fn notify_layout(&self) {
        let state = self.state.borrow();
        if state.mask & TS_AS_LAYOUT_CHANGE == 0 {
            return;
        }
        if let Some(sink) = &state.sink {
            let _ = unsafe { sink.OnLayoutChange(TS_LC_CHANGE, 0) };
        }
    }

    /// 选区变了。
    pub(crate) fn notify_selection(&self) {
        let state = self.state.borrow();
        if state.mask & TS_AS_SEL_CHANGE == 0 {
            return;
        }
        if let Some(sink) = &state.sink {
            let _ = unsafe { sink.OnSelectionChange() };
        }
    }

    fn notify(&self, change: TS_TEXTCHANGE) {
        let sink = self.state.borrow().sink.clone();
        if let Some(sink) = sink {
            let _ = unsafe { sink.OnTextChange(TEXT_STORE_TEXT_CHANGE_FLAGS(0), &change) };
        }
        // 文本存储改了正文：让窗口下一帧把镜像同步回编辑框。
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                Some(self.state.borrow().hwnd),
                None,
                false,
            );
        }
    }
}

impl ITextStoreACP_Impl for TextStore_Impl {
    fn AdviseSink(&self, _riid: *const GUID, punk: Ref<IUnknown>, dwmask: u32) -> Result<()> {
        crate::text_tsf::debug_log(|| format!("store.AdviseSink mask={dwmask:#x}"));
        if let Ok(sink) = punk.ok()?.cast::<ITextStoreACPSink>() {
            let mut state = self.state.borrow_mut();
            state.sink = Some(sink);
            state.mask = dwmask;
        }
        Ok(())
    }

    fn UnadviseSink(&self, _punk: Ref<IUnknown>) -> Result<()> {
        self.state.borrow_mut().sink = None;
        Ok(())
    }

    fn RequestLock(&self, dwlockflags: u32) -> Result<windows::core::HRESULT> {
        crate::text_tsf::debug_log(|| format!("store.RequestLock flags={dwlockflags}"));
        let sink = self.state.borrow().sink.clone();
        if let Some(sink) = sink {
            unsafe { sink.OnLockGranted(TEXT_STORE_LOCK_FLAGS(dwlockflags))? };
            Ok(S_OK)
        } else {
            Ok(S_FALSE)
        }
    }

    fn GetStatus(&self) -> Result<TS_STATUS> {
        Ok(TS_STATUS {
            dwDynamicFlags: 0,
            dwStaticFlags: 0,
        })
    }

    fn QueryInsert(
        &self,
        acpteststart: i32,
        acptestend: i32,
        cch: u32,
        pacpresultstart: *mut i32,
        pacpresultend: *mut i32,
    ) -> Result<()> {
        let text = snapshot().text;
        let len = byte_to_utf16(&text, text.len()) as i32;
        let start = acpteststart.clamp(0, len);
        let end = acptestend.clamp(start, len);
        unsafe {
            if !pacpresultstart.is_null() {
                *pacpresultstart = start;
            }
            if !pacpresultend.is_null() {
                *pacpresultend = end + cch as i32;
            }
        }
        Ok(())
    }

    fn GetSelection(
        &self,
        ulindex: u32,
        ulcount: u32,
        pselection: *mut TS_SELECTION_ACP,
        pcfetched: *mut u32,
    ) -> Result<()> {
        let state = snapshot();
        let anchor = byte_to_utf16(&state.text, state.anchor);
        let caret = byte_to_utf16(&state.text, state.caret);
        crate::text_tsf::debug_log(|| {
            format!(
                "store.GetSelection index={ulindex} count={ulcount} anchor={anchor} caret={caret} len={}",
                state.text.encode_utf16().count()
            )
        });
        unsafe {
            if ulindex == 0 && ulcount > 0 && !pselection.is_null() {
                *pselection = TS_SELECTION_ACP {
                    acpStart: anchor.min(caret) as i32,
                    acpEnd: anchor.max(caret) as i32,
                    style: TS_SELECTIONSTYLE {
                        ase: if caret < anchor {
                            TS_AE_END
                        } else {
                            TS_AE_START
                        },
                        fInterimChar: BOOL(0),
                    },
                };
                if !pcfetched.is_null() {
                    *pcfetched = 1;
                }
            } else if !pcfetched.is_null() {
                *pcfetched = 0;
            }
        }
        Ok(())
    }

    fn SetSelection(&self, ulcount: u32, pselection: *const TS_SELECTION_ACP) -> Result<()> {
        if ulcount > 0 && !pselection.is_null() {
            let selection = unsafe { *pselection };
            set_selection(
                selection.acpStart.max(0) as usize,
                selection.acpEnd.max(0) as usize,
            );
        }
        Ok(())
    }

    fn GetText(
        &self,
        acpstart: i32,
        acpend: i32,
        pchplain: PWSTR,
        cchplainreq: u32,
        pcchplainret: *mut u32,
        prgruninfo: *mut TS_RUNINFO,
        cruninforeq: u32,
        pcruninforet: *mut u32,
        pacpnext: *mut i32,
    ) -> Result<()> {
        let text = snapshot().text;
        let units: Vec<u16> = text.encode_utf16().collect();
        let len = units.len() as i32;
        let start = acpstart.clamp(0, len);
        // TSF 用 `acpend = -1` 表示「到文本末尾」。
        let end = if acpend < 0 {
            len
        } else {
            acpend.clamp(start, len)
        };
        let count = ((end - start) as u32).min(cchplainreq);
        crate::text_tsf::debug_log(|| {
            format!("store.GetText {acpstart}..{acpend} req={cchplainreq} count={count}")
        });
        if !pchplain.is_null() && count > 0 {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    units[start as usize..].as_ptr(),
                    pchplain.0,
                    count as usize,
                );
            }
        }
        unsafe {
            if !pcchplainret.is_null() {
                *pcchplainret = count;
            }
            if !prgruninfo.is_null() && cruninforeq > 0 {
                *prgruninfo = TS_RUNINFO {
                    uCount: count,
                    r#type: TS_RT_PLAIN,
                };
            }
            if !pcruninforet.is_null() {
                *pcruninforet = u32::from(count > 0);
            }
            if !pacpnext.is_null() {
                *pacpnext = start + count as i32;
            }
        }
        Ok(())
    }

    fn SetText(
        &self,
        _dwflags: u32,
        acpstart: i32,
        acpend: i32,
        pchtext: &PCWSTR,
        cch: u32,
    ) -> Result<TS_TEXTCHANGE> {
        let inserted = unsafe { std::slice::from_raw_parts(pchtext.0, cch as usize) };
        crate::text_tsf::debug_log(|| {
            format!(
                "store.SetText {acpstart}..{acpend} len={cch} text={:?}",
                String::from_utf16_lossy(inserted)
            )
        });
        let change = edit(acpstart.max(0) as usize, acpend.max(0) as usize, inserted);
        self.notify(change);
        Ok(change)
    }

    fn GetFormattedText(&self, _acpstart: i32, _acpend: i32) -> Result<IDataObject> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn GetEmbedded(
        &self,
        _acppos: i32,
        _rguidservice: *const GUID,
        _riid: *const GUID,
    ) -> Result<IUnknown> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn QueryInsertEmbedded(
        &self,
        _pguidservice: *const GUID,
        _pformatetc: *const FORMATETC,
    ) -> Result<BOOL> {
        Ok(BOOL(0))
    }

    fn InsertEmbedded(
        &self,
        _dwflags: u32,
        _acpstart: i32,
        _acpend: i32,
        _pdataobject: Ref<IDataObject>,
    ) -> Result<TS_TEXTCHANGE> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn InsertTextAtSelection(
        &self,
        _dwflags: u32,
        pchtext: &PCWSTR,
        cch: u32,
        pacpstart: *mut i32,
        pacpend: *mut i32,
        pchange: *mut TS_TEXTCHANGE,
    ) -> Result<()> {
        let inserted = unsafe { std::slice::from_raw_parts(pchtext.0, cch as usize) };
        crate::text_tsf::debug_log(|| {
            format!(
                "store.InsertTextAtSelection len={cch} text={:?}",
                String::from_utf16_lossy(inserted)
            )
        });
        let state = snapshot();
        let start = byte_to_utf16(&state.text, state.anchor);
        let end = byte_to_utf16(&state.text, state.caret);
        let change = edit(start.min(end), start.max(end), inserted);
        self.notify(change);
        unsafe {
            if !pacpstart.is_null() {
                *pacpstart = change.acpStart;
            }
            if !pacpend.is_null() {
                *pacpend = change.acpNewEnd;
            }
            if !pchange.is_null() {
                *pchange = change;
            }
        }
        Ok(())
    }

    fn InsertEmbeddedAtSelection(
        &self,
        _dwflags: u32,
        _pdataobject: Ref<IDataObject>,
        _pacpstart: *mut i32,
        _pacpend: *mut i32,
        _pchange: *mut TS_TEXTCHANGE,
    ) -> Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn RequestSupportedAttrs(
        &self,
        _dwflags: u32,
        _cfilterattrs: u32,
        _pafilterattrs: *const GUID,
    ) -> Result<()> {
        Ok(())
    }

    fn RequestAttrsAtPosition(
        &self,
        _acppos: i32,
        _cfilterattrs: u32,
        _pafilterattrs: *const GUID,
        _dwflags: u32,
    ) -> Result<()> {
        Ok(())
    }

    fn RequestAttrsTransitioningAtPosition(
        &self,
        _acppos: i32,
        _cfilterattrs: u32,
        _pafilterattrs: *const GUID,
        _dwflags: u32,
    ) -> Result<()> {
        Ok(())
    }

    fn FindNextAttrTransition(
        &self,
        _acpstart: i32,
        _acphalt: i32,
        _cfilterattrs: u32,
        _pafilterattrs: *const GUID,
        _dwflags: u32,
        _pacpnext: *mut i32,
        _pffound: *mut BOOL,
        _plfoundoffset: *mut i32,
    ) -> Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn RetrieveRequestedAttrs(
        &self,
        _ulcount: u32,
        _paattrvals: *mut TS_ATTRVAL,
        pcfetched: *mut u32,
    ) -> Result<()> {
        if !pcfetched.is_null() {
            unsafe { *pcfetched = 0 };
        }
        Ok(())
    }

    fn GetEndACP(&self) -> Result<i32> {
        let text = snapshot().text;
        let len = byte_to_utf16(&text, text.len()) as i32;
        crate::text_tsf::debug_log(|| format!("store.GetEndACP -> {len}"));
        Ok(len)
    }

    fn GetActiveView(&self) -> Result<u32> {
        Ok(0)
    }

    fn GetACPFromPoint(&self, _vcview: u32, _ptscreen: *const POINT, _dwflags: u32) -> Result<i32> {
        Ok(-1)
    }

    fn GetTextExt(
        &self,
        _vcview: u32,
        acpstart: i32,
        acpend: i32,
        prc: *mut RECT,
        pfclipped: *mut BOOL,
    ) -> Result<()> {
        // 输入法按**范围起点**定位候选窗：组合区间用起点（组合开始处），
        // 光标选区退化成当前光标。
        let rect = if acpstart >= 0 {
            let text = snapshot().text;
            let byte = utf16_to_byte(&text, acpstart as usize);
            crate::text_tsf::rect_at_screen(byte).unwrap_or_else(caret_rect)
        } else {
            caret_rect()
        };
        crate::text_tsf::debug_log(|| format!("store.GetTextExt {acpstart}..{acpend} → {rect:?}"));
        unsafe {
            if !prc.is_null() {
                *prc = rect;
            }
            if !pfclipped.is_null() {
                *pfclipped = BOOL(0);
            }
        }
        Ok(())
    }

    fn GetScreenExt(&self, _vcview: u32) -> Result<RECT> {
        let mut rect = RECT::default();
        let hwnd = self.state.borrow().hwnd;
        unsafe { GetClientRect(hwnd, &mut rect)? };
        let mut top_left = POINT {
            x: rect.left,
            y: rect.top,
        };
        let mut bottom_right = POINT {
            x: rect.right,
            y: rect.bottom,
        };
        unsafe {
            let _ = ClientToScreen(hwnd, &mut top_left);
            let _ = ClientToScreen(hwnd, &mut bottom_right);
        }
        Ok(RECT {
            left: top_left.x,
            top: top_left.y,
            right: bottom_right.x,
            bottom: bottom_right.y,
        })
    }

    fn GetWnd(&self, _vcview: u32) -> Result<HWND> {
        Ok(self.state.borrow().hwnd)
    }
}
