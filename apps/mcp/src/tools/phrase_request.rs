//! `cloudime_phrase` 的参数。

use schemars::JsonSchema;
use serde::Deserialize;

/// 用户短语的查看、增删改与导入导出。
#[derive(Debug, Deserialize, JsonSchema)]
pub struct PhraseRequest {
    /// 操作：`list` / `save` / `remove` / `import` / `export`。
    pub action: String,

    /// `list`：按短语内容、候选显示或输入码筛选（子串）。
    pub query: Option<String>,

    /// 列表分页偏移，缺省 0。
    pub offset: Option<usize>,

    /// 列表每页条数，缺省 100、最多 1000。
    pub limit: Option<usize>,

    /// `save` / `remove`：输入码（1–32 个小写英文字母）。
    pub code: Option<String>,

    /// `save` / `remove`：原样上屏的短语内容。
    pub text: Option<String>,

    /// `save`：候选里显示的内容；不填则显示短语内容。
    pub title: Option<String>,

    /// `save`：候选位置 1–9，缺省 2。
    pub position: Option<u32>,

    /// `save`：编辑已有短语时原来的输入码。
    pub old_code: Option<String>,

    /// `save`：编辑已有短语时原来的短语内容。
    pub old_text: Option<String>,

    /// `import`：要合并进来的 `.db` 短语库路径。
    pub source_path: Option<String>,

    /// `export`：导出目标 `.db` 路径。
    pub destination: Option<String>,
}
