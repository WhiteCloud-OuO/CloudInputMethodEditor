//! 反向同步：监听「输入法开 / 关」（系统 Ctrl + Space）compartment，变了让 service 跟着改模式。
//! 回调里只读不写；自己写触发的那次读回与当前相同，service 里忽略。
//! 转换模式只写不跟：它属于线程管理器、每个线程一份，不能拿来改所有应用共用的全局模式。

use windows::Win32::UI::TextServices::{
    GUID_COMPARTMENT_KEYBOARD_OPENCLOSE, ITfCompartment, ITfCompartmentEventSink,
    ITfCompartmentEventSink_Impl, ITfSource, ITfThreadMgr,
};
use windows::core::{GUID, Interface, Result, implement};

use crate::com::log::log;
use crate::com::service;

#[implement(ITfCompartmentEventSink)]
struct SystemModeSink;

impl ITfCompartmentEventSink_Impl for SystemModeSink_Impl {
    fn OnChange(&self, rguid: *const GUID) -> Result<()> {
        if unsafe { *rguid } == GUID_COMPARTMENT_KEYBOARD_OPENCLOSE {
            service::on_keyboard_open_changed();
        }
        Ok(())
    }
}

/// 挂上的回调（source + cookie），停用时 [`unadvise`]。
pub(crate) type Advice = Vec<(ITfSource, u32)>;

/// 挂不上只记日志：系统 Ctrl + Space 不起作用，别的切换入口照常。
pub(crate) fn advise(thread_mgr: &ITfThreadMgr) -> Advice {
    let sink: ITfCompartmentEventSink = SystemModeSink.into();
    [("输入法开 / 关", super::openclose_compartment(thread_mgr))]
        .into_iter()
        .filter_map(|(what, compartment)| {
            compartment
                .and_then(|compartment| advise_one(&compartment, &sink))
                .map_err(|error| log(&format!("监听{what}失败: {error}")))
                .ok()
        })
        .collect()
}

fn advise_one(
    compartment: &ITfCompartment,
    sink: &ITfCompartmentEventSink,
) -> Result<(ITfSource, u32)> {
    let source: ITfSource = compartment.cast()?;
    let cookie = unsafe { source.AdviseSink(&ITfCompartmentEventSink::IID, sink)? };
    Ok((source, cookie))
}

pub(crate) fn unadvise(advice: Advice) {
    for (source, cookie) in advice {
        let _ = unsafe { source.UnadviseSink(cookie) };
    }
}
