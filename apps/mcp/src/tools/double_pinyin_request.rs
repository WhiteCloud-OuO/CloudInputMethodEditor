//! `cloudime_double_pinyin` 的参数。

use schemars::JsonSchema;
use serde::Deserialize;

/// 双键拼音方案、辅助码表与辅助码条目管理。
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DoublePinyinRequest {
    /// 操作：`list_schemes` / `get_scheme` / `save_scheme` / `delete_scheme` / `select_scheme` /
    /// `set_auxiliary_using` / `set_auxiliary_mode` / `set_mixture_input` /
    /// `set_candidate_auxiliary` / `set_key_map_reference` / `set_key_map_hotkey` / `apply` /
    /// `list_auxiliary` / `import_auxiliary` / `delete_auxiliary` / `select_auxiliary` /
    /// `list_auxiliary_entries` / `save_auxiliary_entry` / `remove_auxiliary_entry`。
    pub action: String,

    /// 方案 id（不含后缀，如 `xiaohe`）；`save_scheme` 可写 `id.toml` / `id.ini`。
    pub id: Option<String>,

    /// 辅助码文件名（含 `.tsv` / `.txt` 后缀）。
    pub file: Option<String>,

    /// `save_scheme`：完整方案文件文本。
    pub content: Option<String>,

    /// `import_auxiliary`：源辅助码表文件路径（与 `content` 二选一）。
    pub source_path: Option<String>,

    /// `import_auxiliary`：同名文件已存在时是否覆盖，缺省 true。
    pub overwrite: Option<bool>,

    /// `set_auxiliary_using` / `set_mixture_input` / `set_candidate_auxiliary`：开关值。
    pub enabled: Option<bool>,

    /// `set_auxiliary_mode`：辅助码匹配方式（`per_char` / `double_head` / `double_tail` / `first_last`）。
    /// `set_key_map_reference`：键位映射参考显示方式（`off` / `hotkey` / `always`）。
    pub mode: Option<String>,

    /// `set_key_map_hotkey`：键位映射参考组合键（如 `ctrl+f1`）。
    pub hotkey: Option<String>,

    /// `list_auxiliary_entries` / `save_auxiliary_entry` / `remove_auxiliary_entry`：词。
    pub word: Option<String>,

    /// 辅助码（1–4 位英文字母）。
    pub code: Option<String>,

    /// `save_auxiliary_entry`：修改已有条目时原来的词。
    pub old_word: Option<String>,

    /// `save_auxiliary_entry`：修改已有条目时原来的码。
    pub old_code: Option<String>,

    /// 条目列表按词或码筛选（子串）。
    pub query: Option<String>,

    /// 列表分页偏移，缺省 0。
    pub offset: Option<usize>,

    /// 列表每页条数，缺省 100、最多 1000。
    pub limit: Option<usize>,
}
