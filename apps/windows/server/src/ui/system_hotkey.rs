//! UI 线程的系统级热键：按脚本清单 `system_hotkey` 的列表用 `RegisterHotKey` 注册 / 注销，
//! 收到 `WM_HOTKEY` 交给工人线程；脚本不吃时先临时注销再 `SendInput` 重放，稍后补登记。

use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use crate::dispatch::keyboard;

/// 等应用处理完重放按键再重新注册，免得同一个组合被再次截走。
const RESTORE_DELAY_MS: u32 = 120;

/// 系统级热键事件出口：UI 线程收到 `WM_HOTKEY` 时把（修饰键位图, 虚拟键码）交给工人线程。
pub type SystemHotkeyEvents = Box<dyn Fn(u8, u32) + Send>;

struct RegisteredHotkey {
    id: i32,
    modifiers: u8,
    virtual_key: u32,
}

pub(super) struct SystemHotkeys {
    desired: Vec<(u8, u32)>,
    registered: Vec<RegisteredHotkey>,
    next_id: i32,
    restore_timer: Option<usize>,
    on_hotkey: SystemHotkeyEvents,
}

impl SystemHotkeys {
    pub(super) fn new(on_hotkey: SystemHotkeyEvents) -> Self {
        Self {
            desired: Vec::new(),
            registered: Vec::new(),
            next_id: 1,
            restore_timer: None,
            on_hotkey,
        }
    }

    /// 用新列表替换当前注册的热键（没变就什么都不做）。
    pub(super) fn sync(&mut self, hotkeys: Vec<(u8, u32)>) {
        if self.desired == hotkeys {
            return;
        }
        self.cancel_restore();
        self.unregister_all();
        self.desired = hotkeys;
        self.register_missing();
    }

    /// `WM_HOTKEY` 到了：按 wParam 的 id 找回组合键并回报工人线程。
    pub(super) fn on_hotkey(&mut self, id: i32) {
        let Some(entry) = self.registered.iter().find(|entry| entry.id == id) else {
            return;
        };
        let (modifiers, virtual_key) = (entry.modifiers, entry.virtual_key);
        (self.on_hotkey)(modifiers, virtual_key);
    }

    /// 脚本没吃掉这个组合：先临时注销它再重放回前台，稍后由定时器补登记。
    pub(super) fn replay(&mut self, modifiers: u8, virtual_key: u32) {
        let Some(index) = self
            .registered
            .iter()
            .position(|entry| entry.modifiers == modifiers && entry.virtual_key == virtual_key)
        else {
            keyboard::replay_hotkey(modifiers, virtual_key);
            return;
        };
        let entry = self.registered.remove(index);
        if let Err(error) = unsafe { UnregisterHotKey(None, entry.id) } {
            tracing::warn!(
                %error,
                combination = %cloudime_script::combination_name(modifiers, virtual_key),
                "临时注销系统热键失败"
            );
        }
        keyboard::replay_hotkey(modifiers, virtual_key);
        self.schedule_restore();
    }

    /// `WM_TIMER` 的 id 是不是补登记热键的那只定时器。
    pub(super) fn is_restore_timer(&self, id: usize) -> bool {
        self.restore_timer == Some(id)
    }

    /// 重放后的补登记定时器到点。
    pub(super) fn restore(&mut self) {
        let Some(timer) = self.restore_timer.take() else {
            return;
        };
        let _ = unsafe { KillTimer(None, timer) };
        self.register_missing();
    }

    fn register_missing(&mut self) {
        for (modifiers, virtual_key) in self.desired.clone() {
            if modifiers == 0
                || virtual_key == 0
                || self
                    .registered
                    .iter()
                    .any(|entry| entry.modifiers == modifiers && entry.virtual_key == virtual_key)
            {
                continue;
            }
            let id = self.allocate_id();
            match unsafe { RegisterHotKey(None, id, hotkey_modifiers(modifiers), virtual_key) } {
                Ok(()) => {
                    tracing::info!(
                        combination = %cloudime_script::combination_name(modifiers, virtual_key),
                        "系统热键已注册"
                    );
                    self.registered.push(RegisteredHotkey {
                        id,
                        modifiers,
                        virtual_key,
                    });
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        combination = %cloudime_script::combination_name(modifiers, virtual_key),
                        "注册系统热键失败（可能被其它程序占用）"
                    );
                }
            }
        }
    }

    fn allocate_id(&mut self) -> i32 {
        // 应用自定义热键 id 范围 0x0001–0xBFFF，避开 DLL / 其他库共享段。
        loop {
            let id = self.next_id;
            self.next_id = if self.next_id >= 0xBFFF {
                1
            } else {
                self.next_id + 1
            };
            if self.registered.iter().all(|entry| entry.id != id) {
                return id;
            }
        }
    }

    fn unregister_all(&mut self) {
        for entry in self.registered.drain(..) {
            if let Err(error) = unsafe { UnregisterHotKey(None, entry.id) } {
                tracing::warn!(
                    %error,
                    combination = %cloudime_script::combination_name(entry.modifiers, entry.virtual_key),
                    "注销系统热键失败"
                );
            }
        }
    }

    fn schedule_restore(&mut self) {
        if self.restore_timer.is_some() {
            return;
        }
        // `SetTimer(None, 0, …)` 由系统分配 timer id，必须按返回值认（传入非零 id 时
        // 线程定时器的实际 id 可能与传入值不同，WM_TIMER 就对不上了 —— 真机踩过）。
        let timer = unsafe { SetTimer(None, 0, RESTORE_DELAY_MS, None) };
        if timer == 0 {
            // 定时器建不起来（极少见）：立刻补登记，至少不让热键永久失效。
            self.register_missing();
        } else {
            self.restore_timer = Some(timer);
        }
    }

    fn cancel_restore(&mut self) {
        if let Some(timer) = self.restore_timer.take() {
            let _ = unsafe { KillTimer(None, timer) };
        }
    }
}

impl Drop for SystemHotkeys {
    fn drop(&mut self) {
        self.cancel_restore();
        self.unregister_all();
    }
}

/// 清单的修饰键位图（bit0 ctrl / bit1 alt / bit2 shift / bit3 win）→ `RegisterHotKey` 的标志。
pub(super) fn hotkey_modifiers(mask: u8) -> HOT_KEY_MODIFIERS {
    let mut modifiers = MOD_NOREPEAT;
    if mask & 0b0001 != 0 {
        modifiers |= MOD_CONTROL;
    }
    if mask & 0b0010 != 0 {
        modifiers |= MOD_ALT;
    }
    if mask & 0b0100 != 0 {
        modifiers |= MOD_SHIFT;
    }
    if mask & 0b1000 != 0 {
        modifiers |= MOD_WIN;
    }
    modifiers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_modifiers_map_script_bits_to_win32_flags() {
        let flags = hotkey_modifiers(0b1011);
        assert!(flags.contains(MOD_NOREPEAT));
        assert!(flags.contains(MOD_CONTROL));
        assert!(flags.contains(MOD_ALT));
        assert!(flags.contains(MOD_WIN));
        assert!(!flags.contains(MOD_SHIFT));
        assert_eq!(hotkey_modifiers(0), MOD_NOREPEAT);
    }
}
