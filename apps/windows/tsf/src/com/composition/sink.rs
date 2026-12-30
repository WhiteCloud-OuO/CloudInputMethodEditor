use std::rc::Rc;

use windows::Win32::UI::TextServices::{
    ITfComposition, ITfCompositionSink, ITfCompositionSink_Impl,
};
use windows::core::{Ref, Result, implement};

use super::Shared;
use crate::com::log::log;

/// 应用强行结束我们的组句（如点到别处）时框架回调。拼音已被框架定成普通文本：
/// 普通失焦保留原样拼音并记下 Server 缓冲要清；但若 Server 缓冲已经清掉（脚本 `cancel`
/// 赶在轮询前让窗口失焦），要立刻删掉刚落下的拼音，不能让它留在应用里。
#[implement(ITfCompositionSink)]
pub(super) struct CompositionSink {
    shared: Rc<Shared>,
}

impl CompositionSink {
    pub(super) fn new(shared: Rc<Shared>) -> Self {
        Self { shared }
    }
}

impl ITfCompositionSink_Impl for CompositionSink_Impl {
    fn OnCompositionTerminated(
        &self,
        ecwrite: u32,
        composition: Ref<ITfComposition>,
    ) -> Result<()> {
        log("组句被应用终止，清本地状态");
        let server = self.shared.commit_after_termination();
        if matches!(server, Some(None)) {
            let cleared = composition
                .ok()
                .ok()
                .and_then(|composition| unsafe { composition.GetRange().ok() });
            match cleared {
                Some(range) => {
                    if let Err(error) = unsafe { range.SetText(ecwrite, 0, super::empty_utf16()) } {
                        log(&format!("取消组句时清残留拼音失败: {error}"));
                    }
                }
                None => log("取消组句时拿不到组句范围，残留拼音未清"),
            }
        }
        if let Some(context) = self.shared.last_context() {
            crate::com::edit::composition_ended(&context);
        }
        self.shared.terminated(server.is_some());
        Ok(())
    }
}
