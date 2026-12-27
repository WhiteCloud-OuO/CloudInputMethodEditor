//! `cloudime_shape_code` 的参数。

use schemars::JsonSchema;
use serde::Deserialize;

/// 形码方案、导入词库与码表条目管理。
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ShapeCodeRequest {
    /// 操作：`list_schemes` / `select_scheme` / `list_banks` / `import_bank` / `remove_bank` / `list_entries` / `save_entry` / `remove_entry`。
    pub action: String,

    /// 顶层形码方案 id（`wubi` / `shengbi` / `cangjie`）；不给用当前方案。
    pub scheme: Option<String>,

    /// 分组方案的叶子方案 id（`shengbi-feidan` 等）；不给用当前叶子。
    pub leaf: Option<String>,

    /// `import_bank` / `remove_bank`：`banks\` 下的文件名（`.tsv` / `.txt`）。
    pub name: Option<String>,

    /// `import_bank`：源词表文件路径（与 `content` 二选一）。
    pub source_path: Option<String>,

    /// `import_bank`：直接给出的词表文本（与 `source_path` 二选一）。
    pub content: Option<String>,

    /// `import_bank`：同名文件已存在时是否覆盖，缺省 true。
    pub overwrite: Option<bool>,

    /// 码表文件（相对叶子方案目录，如 `table.tsv` 或 `banks/extra.tsv`）；不给用 `table.tsv`。
    pub file: Option<String>,

    /// `list_entries`：按编码或文字筛选（子串）。
    pub query: Option<String>,

    /// 列表分页偏移，缺省 0。
    pub offset: Option<usize>,

    /// 列表每页条数，缺省 100、最多 1000。
    pub limit: Option<usize>,

    /// `save_entry` / `remove_entry`：编码（小写字母集）。
    pub code: Option<String>,

    /// `save_entry` / `remove_entry`：文字。
    pub text: Option<String>,

    /// `save_entry`：修改已有条目时原来的编码。
    pub old_code: Option<String>,

    /// `save_entry`：修改已有条目时原来的文字。
    pub old_text: Option<String>,

    /// `save_entry`：权重，新条目缺省 100。
    pub weight: Option<u32>,
}
