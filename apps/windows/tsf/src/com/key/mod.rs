//! 按键相关：TSF 虚拟键码到协议 [`KeyEvent`](cloudime_platform::protocol::KeyEvent) 的翻译（[`event`]）、
//! 单击中英切换键的判定（[`tap`]，键与 Shift 左右侧别来自协议 `InputSettings`）、Ctrl + Alt + Space 的保留键登记（[`preserved`]）。

pub(crate) mod event;
mod layout;
pub(crate) mod preserved;
mod tap;

pub(crate) use self::tap::KeyTap;
