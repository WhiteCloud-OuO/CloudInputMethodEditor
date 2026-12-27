//! `cloudime_translate_dictionary` 的参数。

use schemars::JsonSchema;
use serde::Deserialize;

use super::TranslateSense;

/// 本地翻译词典（`LocalDictionary`）与词条管理。
#[derive(Debug, Deserialize, JsonSchema)]
pub struct TranslateDictionaryRequest {
    /// 操作：`list` / `select` / `import` / `create` / `remove` / `list_entries` / `save_entry` / `remove_entry`。
    pub action: String,

    /// 词典清单里的文件名（如 `glossary-en.db`）；词条操作按它找文件。
    pub file: Option<String>,

    /// `import` / `create`：清单里显示的词典名。
    pub name: Option<String>,

    /// `import`：源词典文件 `.db` 或 `.qj` 的路径。
    pub source_path: Option<String>,

    /// `import`：目标文件已存在时是否覆盖，缺省 true。
    pub overwrite: Option<bool>,

    /// `import` / `create`：导入 / 创建后是否立刻切换为当前词典，缺省 false。
    pub select: Option<bool>,

    /// `save_entry` / `remove_entry` / `list_entries`：词条文本。
    pub word: Option<String>,

    /// `save_entry`：改名时的原词条文本。
    pub old_word: Option<String>,

    /// `list_entries`：按词或译文筛选（子串）。
    pub query: Option<String>,

    /// 列表分页偏移，缺省 0。
    pub offset: Option<usize>,

    /// 列表每页条数，缺省 50、最多 500。
    pub limit: Option<usize>,

    /// `save_entry`：写入 `contents` 副表的拼音（空格分隔音节）。
    pub pinyin: Option<String>,

    /// `save_entry`：该词的全部释义（至少一条）。
    pub translations: Option<Vec<TranslateSense>>,
}
