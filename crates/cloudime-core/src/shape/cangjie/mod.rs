//! 仓颉五代的自动造词编码与连续输入组句。
//!
//! 编码规则与 Rime `cangjie5` 对齐：单字多码全部参与组合，`x` / `z` 开头的码不参与造词，
//! 可选 `stem` 表给包围结构字提供尾锚（`'` 前的码是尾码）。

mod data;
mod encoder;
mod filter;
mod formula;
mod quick;
mod sentence;

pub(crate) use data::CangjieData;
pub(crate) use filter::is_basic_cjk_text;
pub(crate) use quick::normalize_quick_input;
pub use quick::quick_code;
pub use sentence::CangjieSentence;
