//! 候选里的音节纠错标注：哪个字是按正确读音纠正来的，正确读音是什么。

use serde::{Deserialize, Serialize};

/// 候选文本里一个被纠正的字（按字符下标，从 0 起）与它的正确读音。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyllableCorrectionMark {
    pub char_index: usize,
    pub pinyin: String,
}
