//! 中文音节纠错：把「词 + 正确读音 + 常见错误读音」的表读进来，按错误读音找词。

mod rule;
mod table;

pub use rule::SyllableCorrection;
pub use table::SyllableCorrections;
