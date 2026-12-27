//! `cloudime_word_bank` 的参数。

use schemars::JsonSchema;
use serde::Deserialize;

/// 词库与用户自造词管理。
#[derive(Debug, Deserialize, JsonSchema)]
pub struct WordBankRequest {
    /// 操作：`list` / `import` / `remove` / `list_user_words` / `save_user_word` / `remove_user_word`。
    pub action: String,

    /// `import`：要导入的词库文件路径（`.db` 或可转换格式）。
    pub source_path: Option<String>,

    /// `remove`：第三方词库文件名（如 `law.db`）。
    pub file: Option<String>,

    /// `list_user_words`：按词或拼音筛选（子串）。
    pub query: Option<String>,

    /// 列表分页偏移，缺省 0。
    pub offset: Option<usize>,

    /// 列表每页条数，缺省 100、最多 1000。
    pub limit: Option<usize>,

    /// `save_user_word` / `remove_user_word`：词条文本。
    pub text: Option<String>,

    /// `save_user_word`：中文词的全拼（空格分隔音节）；英文词留空。
    pub pinyin: Option<String>,

    /// `save_user_word`：语言，`chinese`（缺省）或 `english`。
    pub language: Option<String>,

    /// `save_user_word`：权重，新词缺省 1000。
    pub weight: Option<f64>,
}
