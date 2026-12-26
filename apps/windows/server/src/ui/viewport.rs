//! 候选窗最后一次画出来的内容区尺寸与可见状态：给脚本的 `cloudime.candidate.width()` /
//! `cloudime.candidate.is_showing()` 读。
//!
//! UI 线程每画一帧写一次、工人线程在脚本问的时候读，跨线程，所以用原子量存
//! （而不是 `Rc<Cell>`）。尺寸的 `0` 表示「还没画过 / 已经收起」。

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// 候选窗内容区尺寸（点）与可见状态的共享格子。
#[derive(Default)]
pub(crate) struct Viewport {
    width: AtomicU32,
    height: AtomicU32,
    showing: AtomicBool,
}

impl Viewport {
    /// 记下这次画出来的内容区尺寸（点）。
    pub(crate) fn set(&self, width: f32, height: f32) {
        self.width.store(width.to_bits(), Ordering::Relaxed);
        self.height.store(height.to_bits(), Ordering::Relaxed);
    }

    /// 取最近一次的内容区尺寸（点）；没画过（或已经收起）返回 `None`。
    pub(crate) fn get(&self) -> Option<(f32, f32)> {
        let width = f32::from_bits(self.width.load(Ordering::Relaxed));
        if width <= 0.0 {
            return None;
        }
        let height = f32::from_bits(self.height.load(Ordering::Relaxed));
        Some((width, height))
    }

    /// 窗口收了（或这一帧没内容）：当作现在没有窗口。
    pub(crate) fn clear(&self) {
        self.set(0.0, 0.0);
        self.showing.store(false, Ordering::Relaxed);
    }

    /// 候选窗实际显示 / 隐藏了：`cloudime.candidate.is_showing()` 读这个。
    pub(crate) fn set_showing(&self, showing: bool) {
        self.showing.store(showing, Ordering::Relaxed);
    }

    /// 候选窗当前是否实际可见。
    pub(crate) fn is_showing(&self) -> bool {
        self.showing.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::Viewport;

    /// 没画过 / 收了都算没有；画过之后给的就是记进去的尺寸。
    #[test]
    fn viewport_reports_the_last_rendered_size() {
        let viewport = Viewport::default();
        assert_eq!(viewport.get(), None);

        viewport.set(240.0, 96.0);
        assert_eq!(viewport.get(), Some((240.0, 96.0)));

        viewport.clear();
        assert_eq!(viewport.get(), None);
    }

    #[test]
    fn showing_follows_the_window_state() {
        let viewport = Viewport::default();
        assert!(!viewport.is_showing());
        viewport.set_showing(true);
        assert!(viewport.is_showing());
        viewport.set(240.0, 96.0);
        viewport.clear();
        assert!(!viewport.is_showing(), "收窗口时一起清掉可见状态");
    }
}
