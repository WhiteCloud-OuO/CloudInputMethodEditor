//! 形码输入（`[input] input_schemes = "shape_code"`）的方案目录（设计见 `docs/design/shape-code.md`）。
//!
//! 安装目录下：
//!
//! ```text
//! InputSchemes/ShapeCode/
//!   use_input_scheme.cfg   键值行：scheme = wubi / shengbi（只记当前方案目录）
//!   wubi/
//!     config.toml          五笔的用户级设置
//!     scheme.toml          [Info] Name / Version / Author，[Shape] Table / MaxCodeLength
//!     table.tsv            编码<TAB>文字<TAB>权重
//!   shengbi/
//!     config.toml          声笔输入的设置与「声笔方案」选择
//!     shengbi-feidan/
//!       scheme.toml
//!       table.tsv
//!     shengbi-feitian/
//!       scheme.toml
//!       table.tsv
//!   cangjie/               以后的方案，一个方案一个目录
//! ```
//!
//! 顶层目录本身含 `scheme.toml` 就是独立方案；不含 `scheme.toml`、但子目录含 `scheme.toml` 就是分组方案
//! （声笔输入），由自己的 `config.toml` 选子方案。换当前方案只改根目录 `use_input_scheme.cfg` 的 `scheme`。
//! Core 不读文件：这里把 `table.tsv` 解析成 [`cloudime_core::shape::Table`] 再交给 Engine。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use cloudime_core::shape::{
    CodeAlphabet, DEFAULT_CODE_ALPHABET, ExtendedTable, HintTable, ReverseTable, Table,
    TableOptions,
};

use super::key_map::KEYBOARD_ROWS;
use super::{KeyCap, KeyMapLayout};

/// 方案文件（每个方案目录一份）。
pub const SCHEME_FILE: &str = "scheme.toml";

/// 顶层方案目录里的用户设置文件（`wubi/config.toml`、`shengbi/config.toml`）。
pub const CONFIG_FILE: &str = "config.toml";

/// 方案文件里没写 `Table` 时用的码表文件名。
pub const DEFAULT_TABLE: &str = "table.tsv";

/// 方案文件里没写 `LevelOne` 时用的一级简码文件名。
pub const DEFAULT_LEVEL_ONE: &str = "level1.tsv";

/// 方案文件里没写 `Roots` 时用的字根表文件名（键位映射参考用）。
pub const DEFAULT_ROOTS: &str = "roots.tsv";

/// 方案文件里没写 `RootsPua` 时用的 PUA 字根表文件名（有字根字体时用）。
pub const DEFAULT_ROOTS_PUA: &str = "roots_pua.tsv";

/// 方案文件里没写 `RootFontFamily` 时的字族名（`tools/root-font/gen_roots_font.py` 生成的字根字体用它）。
pub const DEFAULT_ROOT_FONT_FAMILY: &str = "云朵字根";

/// 方案文件里没写 `MaxCodeLength` 时的最长编码长度（五笔 4 键）。
pub const DEFAULT_MAX_CODE_LENGTH: usize = 4;

/// 方案目录 `config.toml` 里的键（用户级；不再写根目录 `use_input_scheme.cfg`）。
const KEY_MIXTURE_INPUT: &str = "mixture_input";
const KEY_UNIQUE_COMMIT: &str = "unique_commit";
const KEY_FIFTH_KEY_COMMIT: &str = "fifth_key_commit";
const KEY_REMAINING_CODES: &str = "remaining_codes";
const KEY_Z_AUTO_LEARN: &str = "z_auto_learn";
const KEY_Z_AUTO_LEARN_WEIGHT: &str = "z_auto_learn_weight";
const KEY_EXTENDED_CHARS: &str = "extended_chars";
const KEY_CANGJIE_MODE: &str = "mode";
const KEY_MAP_REFERENCE: &str = "key_map_reference";
const KEY_MAP_HOTKEY: &str = "key_map_hotkey";
const KEY_SCHEME: &str = "scheme";
const KEY_NAME: &str = "name";

/// 从旧版根目录 `use_input_scheme.cfg` 搬到 `wubi/config.toml` 的键。
const LEGACY_OPTION_KEYS: [&str; 8] = [
    KEY_MIXTURE_INPUT,
    KEY_UNIQUE_COMMIT,
    KEY_FIFTH_KEY_COMMIT,
    KEY_REMAINING_CODES,
    KEY_Z_AUTO_LEARN,
    KEY_Z_AUTO_LEARN_WEIGHT,
    KEY_MAP_REFERENCE,
    KEY_MAP_HOTKEY,
];

/// 旧版声笔方案直接放在 `ShapeCode/` 根下的两个目录名。
const LEGACY_SHENGBI_IDS: [&str; 2] = ["shengbi-feidan", "shengbi-feitian"];

/// Z 模式自动造词的默认权重。
pub const DEFAULT_Z_AUTO_LEARN_WEIGHT: u32 = 2000;

/// 形码方案**支持**哪些用户级开关（`scheme.toml` 的 `[Options]`）。
///
/// 这些是五笔特有的（英文混输 / 四码唯一自动上屏 / 第五码顶字），别的形码方案没写就不显示、也不生效；
/// 以后仓颉 / 声笔有自己的一套选项时，往里加自己的能力位。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShapeCapabilities {
    pub mixture_input: bool,
    pub unique_commit: bool,
    pub fifth_key_commit: bool,
    /// 支持「键位映射参考」（辅助窗口画字根）。
    pub key_map: bool,
    /// 支持形码混输时的英文纠错。
    pub english_correction: bool,
    /// 支持「在候选项显示剩余编码」。
    pub remaining_codes: bool,
    /// 支持「Z 模式（临时拼音）自动造词」。
    pub z_auto_learn: bool,
    /// 支持「包括扩展区字符」（仓颉五代；缺省关，关时只显示基本区）。
    pub extended_chars: bool,
    /// 支持「标准仓颉 / 速成仓颉」模式切换（仓颉五代；缺省标准仓颉）。
    pub cangjie_mode: bool,
}

impl ShapeCapabilities {
    /// 一个可选设置都没有（设置页那块面板只显示方案信息与按钮）。
    pub fn is_empty(self) -> bool {
        !self.mixture_input
            && !self.unique_commit
            && !self.fifth_key_commit
            && !self.key_map
            && !self.english_correction
            && !self.remaining_codes
            && !self.z_auto_learn
            && !self.extended_chars
            && !self.cangjie_mode
    }
}

/// 形码的用户级开关。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapeOptions {
    /// 英文混输：五笔候选后面追加英文词（缺省**关**）。
    pub mixture_input: bool,

    /// 四码唯一时自动上屏（缺省**开**）。
    pub unique_commit: bool,

    /// 第五码顶字上屏（缺省**开**；英文混输开着时由壳跳过这一项）。
    pub fifth_key_commit: bool,

    /// 在候选项显示剩余编码（缺省**开**）。
    pub remaining_codes: bool,

    /// Z 模式（临时拼音）打出的词语自动加入形码用户词库（缺省**关**）。
    pub z_auto_learn: bool,

    /// Z 模式自动造词的默认权重（10–65535，缺省 2000）。
    pub z_auto_learn_weight: u32,

    /// 仓颉是否包括扩展区字符（缺省**关**，关时只显示基本区）。
    pub extended_chars: bool,

    /// 仓颉是否使用速成仓颉（首尾码）模式（缺省**关**，即标准仓颉）。
    pub cangjie_quick: bool,
}

impl Default for ShapeOptions {
    fn default() -> Self {
        Self {
            mixture_input: false,
            unique_commit: true,
            fifth_key_commit: true,
            remaining_codes: true,
            z_auto_learn: false,
            z_auto_learn_weight: DEFAULT_Z_AUTO_LEARN_WEIGHT,
            extended_chars: false,
            cangjie_quick: false,
        }
    }
}

/// 形码方案目录：**安装目录**下的 `InputSchemes\ShapeCode`（`bundled_root()` 下，不负责创建）。
///
/// 与双键拼音的方案目录同级；安装程序同样给 `InputSchemes\` 这棵目录授了「普通用户可写」。
pub fn shape_code_dir() -> Option<PathBuf> {
    crate::resources::bundled_root().map(|root| root.join("InputSchemes").join("ShapeCode"))
}

/// 方案里的导入词库目录：`banks\`（用户导入的形码词表放这里，跟 `table.tsv` 一起当码表读）。
pub const BANKS_DIR: &str = "banks";

/// 一个方案目录下的导入词库目录。
pub fn banks_dir(scheme_dir: &Path) -> PathBuf {
    scheme_dir.join(BANKS_DIR)
}

/// 方案目录里能当码表读的导入词库文件（`banks\*.tsv` / `*.txt`，按文件名升序）。
pub fn bank_files(scheme_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(banks_dir(scheme_dir)) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        extension.eq_ignore_ascii_case("tsv")
                            || extension.eq_ignore_ascii_case("txt")
                    })
        })
        .collect();
    files.sort_by_key(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
    });
    files
}

/// 顶层方案目录里的一个叶子方案（独立方案就是它自己；声笔输入下是飞单 / 飞天）。
#[derive(Debug)]
pub struct ShapeLeaf {
    /// 叶子方案 id：目录名（`wubi` / `shengbi-feidan` / `shengbi-feitian`）。
    pub id: String,

    /// 含 `scheme.toml` 的方案目录。
    pub dir: PathBuf,

    /// 读出来的方案；`Err` 里是失败原因（设置页用红字展示）。
    pub scheme: Result<ShapeScheme, ShapeSchemeError>,
}

impl ShapeLeaf {
    /// 下拉里显示的名字：读不出来就用目录名兜底。
    pub fn label(&self) -> String {
        match &self.scheme {
            Ok(scheme) => scheme.name.clone(),
            Err(_) => self.id.clone(),
        }
    }

    /// 读不出来时那一串原因（读得出来就是空的）。
    pub fn problems(&self) -> String {
        match &self.scheme {
            Ok(_) => String::new(),
            Err(error) => error.to_string(),
        }
    }
}

/// 顶层方案目录：独立方案（`wubi`）或分组方案（`shengbi`）。
#[derive(Debug)]
pub struct ShapeEntry {
    /// 顶层方案 id：目录名（写进根目录 `use_input_scheme.cfg`）。
    pub id: String,

    /// 顶层方案目录（`config.toml` 在这里）。
    pub dir: PathBuf,

    /// 顶层下拉里显示的名字。
    pub name: String,

    /// 是否由子目录组成（声笔输入）；独立方案为 `false`。
    pub grouped: bool,

    /// 可选叶子方案；独立方案只有自己一个，分组方案是各子目录（按目录名升序）。
    pub leaves: Vec<ShapeLeaf>,
}

impl ShapeEntry {
    /// 顶层下拉里显示的名字。
    pub fn label(&self) -> String {
        self.name.clone()
    }

    /// 至少有一份读得出来的叶子方案。
    pub fn is_usable(&self) -> bool {
        self.leaves.iter().any(|leaf| leaf.scheme.is_ok())
    }
}

/// 一份读出来的形码方案。
#[derive(Debug)]
pub struct ShapeScheme {
    /// `[Info] Name`：设置页列表里显示的名字。
    pub name: String,

    /// `[Info] Version`。
    pub version: String,

    /// `[Info] Author`；没写就是空串。
    pub author: String,

    /// `[Shape] MaxCodeLength`：最长编码长度。
    pub max_code_length: usize,

    /// 这个方案支持哪些用户级开关（`[Options]`，五笔特有的三项 + 键位映射参考）。
    pub capabilities: ShapeCapabilities,

    /// 键位映射参考用的字根：键 → 代表性字根（`[Shape] Roots` 指的表；没有就是空）。
    pub roots: BTreeMap<char, Vec<String>>,

    /// 码表文件（`[Shape] Table` 相对方案目录）。
    pub table_path: PathBuf,

    /// 方案行为开关（编码字符集、z 模式、数字编码等）。
    pub options: TableOptions,

    /// 解析好的码表。
    pub table: Table,

    /// 飞单大写词用的 4 码前缀表；没有就是 `None`。
    pub extended: Option<ExtendedTable>,

    /// 声笔反查表（`a` 拼音反查的码 + 部首）；没有就是 `None`。
    pub reverse: Option<ReverseTable>,

    /// 笔画反查表（`aeiou` 笔画前缀）；没有就是 `None`。
    pub strokes: Option<Table>,

    /// 提示表（文字 → 其它编码，候选右侧提示缩减码 / 声声词）；没有就是 `None`。
    pub hints: Option<HintTable>,

    /// 从 `banks\` 加载的导入词库文件名（按加载顺序；设置页列出来、可以移除）。
    pub imported_banks: Vec<String>,
}

/// 读方案失败的原因。
#[derive(Debug, thiserror::Error)]
pub enum ShapeSchemeError {
    /// 文件读不出来（不在 / 没权限）。
    #[error("{path} 读不出来：{source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },

    /// 不是合法的 TOML / 不是 UTF-8。
    #[error("{path} 不是合法的 TOML：{source}")]
    Toml {
        path: PathBuf,
        source: toml::de::Error,
    },

    /// 必填项缺失。
    #[error("缺少必填项 {0}")]
    Missing(&'static str),

    /// 取值不合规（码表为空、长度不是整数等）。
    #[error("{0}")]
    Invalid(String),
}

/// 扫方案目录：顶层含 `scheme.toml` 的目录是独立方案；不含 `scheme.toml`、但子目录含
/// `scheme.toml` 的目录是分组方案（声笔输入）。都按目录名（大小写不敏感）升序。
/// 旧版放在根下的 `shengbi-feidan` / `shengbi-feitian` 会先自动搬进 `shengbi/`。
/// 目录不在 / 读不动 → 空表。
pub fn list(dir: &Path) -> Vec<ShapeEntry> {
    migrate_legacy_layout(dir);
    let Ok(files) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<(String, PathBuf)> = files
        .flatten()
        .map(|file| file.path())
        .filter(|path| path.is_dir())
        .filter_map(|path| {
            let id = path.file_name()?.to_str()?.to_owned();
            Some((id, path))
        })
        .collect();
    paths.sort_by_key(|(id, _)| id.to_ascii_lowercase());

    let mut entries: Vec<ShapeEntry> = Vec::new();
    for (id, path) in paths {
        if path.join(SCHEME_FILE).is_file() {
            let scheme = load(&path);
            let name = scheme
                .as_ref()
                .map(|scheme| scheme.name.clone())
                .unwrap_or_else(|_| id.clone());
            let leaf = ShapeLeaf {
                id: id.clone(),
                dir: path.clone(),
                scheme,
            };
            entries.push(ShapeEntry {
                id,
                dir: path,
                name,
                grouped: false,
                leaves: vec![leaf],
            });
        } else {
            let leaves = child_leaves(&path);
            if leaves.is_empty() {
                continue;
            }
            let name = config_string(&path, KEY_NAME)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| id.clone());
            entries.push(ShapeEntry {
                id,
                dir: path,
                name,
                grouped: true,
                leaves,
            });
        }
    }
    // 升级后旧目录可能还留在根下（新目录已装好时迁移不会覆盖）；同名的按分组里的子方案隐藏。
    let grouped_leaf_ids: BTreeSet<String> = entries
        .iter()
        .filter(|entry| entry.grouped)
        .flat_map(|entry| entry.leaves.iter())
        .map(|leaf| leaf.id.to_ascii_lowercase())
        .collect();
    entries.retain(|entry| {
        entry.grouped || !grouped_leaf_ids.contains(&entry.id.to_ascii_lowercase())
    });
    entries.sort_by_key(|entry| entry.id.to_ascii_lowercase());
    entries
}

/// 分组目录下的叶子方案（直接子目录里含 `scheme.toml` 的），按目录名升序。
fn child_leaves(dir: &Path) -> Vec<ShapeLeaf> {
    let Ok(files) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut children: Vec<(String, PathBuf)> = files
        .flatten()
        .map(|file| file.path())
        .filter(|path| path.is_dir() && path.join(SCHEME_FILE).is_file())
        .filter_map(|path| {
            let id = path.file_name()?.to_str()?.to_owned();
            Some((id, path))
        })
        .collect();
    children.sort_by_key(|(id, _)| id.to_ascii_lowercase());
    children
        .into_iter()
        .map(|(id, path)| ShapeLeaf {
            scheme: load(&path),
            id,
            dir: path,
        })
        .collect()
}

/// 读一个方案目录：`scheme.toml` + 它指的码表。
pub fn load(dir: &Path) -> Result<ShapeScheme, ShapeSchemeError> {
    load_for_mode(dir, None)
}

/// 同 [`load`]；`quick_override` 供测试直接指定仓颉模式，实际调用按配置里的 `mode` 决定。
fn load_for_mode(
    dir: &Path,
    quick_override: Option<bool>,
) -> Result<ShapeScheme, ShapeSchemeError> {
    let path = dir.join(SCHEME_FILE);
    let text = std::fs::read_to_string(&path).map_err(|source| ShapeSchemeError::Read {
        path: path.clone(),
        source,
    })?;
    let root: toml::Value = toml::from_str(&text).map_err(|source| ShapeSchemeError::Toml {
        path: path.clone(),
        source,
    })?;
    let info = section(&root, "Info")?;
    let name = required(info, "Name")?;
    let version = required(info, "Version")?;
    let author = optional(info, "Author").unwrap_or_default();
    let shape = section(&root, "Shape").ok();
    let capabilities = capabilities(&root);
    let quick_mode = quick_override
        .unwrap_or_else(|| capabilities.cangjie_mode && read_options(dir).cangjie_quick);
    let quick = quick_mode.then(|| section(&root, "Quick").ok()).flatten();
    let field = |key: &str| {
        quick
            .and_then(|quick| optional(quick, key))
            .or_else(|| shape.and_then(|shape| optional(shape, key)))
    };
    let table_name = field("Table")
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_TABLE.to_owned());
    let max_code_length = match field("MaxCodeLength") {
        Some(value) => match value.trim().parse::<usize>() {
            Ok(length) if (1..=10).contains(&length) => length,
            _ => {
                return Err(ShapeSchemeError::Invalid(format!(
                    "MaxCodeLength = `{value}` 不合规：写 1–10 的整数"
                )));
            }
        },
        None => DEFAULT_MAX_CODE_LENGTH,
    };
    let alphabet_text = field("CodeAlphabet")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_CODE_ALPHABET.to_owned());
    let alphabet = CodeAlphabet::new(&alphabet_text).map_err(|error| {
        ShapeSchemeError::Invalid(format!("CodeAlphabet = `{alphabet_text}` 不合规：{error}"))
    })?;
    let flag =
        |key: &str, default: bool| field(key).map_or(default, |value| super::flag_of(&value));
    let phrase_encoding = field("PhraseEncoding").unwrap_or_default();
    let (cangjie, cangjie_quick) = match phrase_encoding.trim() {
        "" => (false, false),
        value if value.eq_ignore_ascii_case("cangjie5") => (true, false),
        value if value.eq_ignore_ascii_case("quick5") => (true, true),
        value => {
            return Err(ShapeSchemeError::Invalid(format!(
                "PhraseEncoding = `{value}` 不支持：只认 `cangjie5` / `quick5`"
            )));
        }
    };
    let options = TableOptions {
        alphabet,
        z_modes: flag("ZModes", true),
        wildcard: flag("Wildcard", true),
        digits_as_code: flag("DigitsAsCode", false),
        name_plate: flag("NamePlate", true),
        pinyin_v_mode_shortcuts: flag("PinyinVModeShortcuts", false),
        candidate_dedup: flag("CandidateDedup", true),
        cangjie,
        cangjie_quick,
        cangjie_sentence: flag("Sentence", false),
        phrase_abbreviation: section(&root, "Options")
            .ok()
            .and_then(|options| optional(options, "PhraseAbbreviation"))
            .is_some_and(|value| super::flag_of(&value)),
        top_immediate: top_immediate(&root)?,
        top_delayed: match top_item(&root, "Delayed") {
            None => false,
            Some(value) if value.as_integer() == Some(42) => true,
            Some(_) => {
                return Err(ShapeSchemeError::Invalid(
                    "Top.Delayed 只认 42（第 4 码顶前 2 码）".to_owned(),
                ));
            }
        },
        extended_always: top_item(&root, "ExtendedAlways")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        numeric_hints: top_item(&root, "NumericHints")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        filter_strength: top_item(&root, "FilterStrength")
            .and_then(|value| value.as_integer())
            .unwrap_or(0)
            .clamp(0, 6) as u8,
    };
    let table_path = dir.join(table_name.trim());
    let mut source =
        std::fs::read_to_string(&table_path).map_err(|source| ShapeSchemeError::Read {
            path: table_path.clone(),
            source,
        })?;
    // 可选短语表（仓颉自动造词生成）：跟主码表一起解析，权重照旧按第三列排。
    if let Some(name) = field("Phrases").filter(|value| !value.trim().is_empty()) {
        let path = dir.join(name.trim());
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                if !source.ends_with('\n') {
                    source.push('\n');
                }
                source.push_str(&text);
                tracing::info!(path = %path.display(), "形码短语表已合并进码表");
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                tracing::debug!(path = %path.display(), "没有形码短语表");
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "形码短语表读不出来，已跳过");
            }
        }
    }
    // `banks\` 是用户导入的形码词表：跟主码表一起解析，权重照旧按第三列排。
    let mut imported_banks = Vec::new();
    for path in bank_files(dir) {
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                if !source.ends_with('\n') {
                    source.push('\n');
                }
                source.push_str(&text);
                imported_banks.push(
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or_default()
                        .to_owned(),
                );
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "导入的形码词库读不出来，已跳过")
            }
        }
    }
    let (mut table, problems) =
        Table::parse_with_options(&source, max_code_length, options.clone());
    if !problems.is_empty() {
        tracing::warn!(
            path = %table_path.display(),
            banks = imported_banks.len(),
            skipped = problems.len(),
            first = %problems[0],
            "形码码表有格式不对的行，已跳过"
        );
    }
    if !imported_banks.is_empty() {
        tracing::info!(
            path = %table_path.display(),
            banks = imported_banks.len(),
            entries = table.len(),
            "形码导入词库已合并进码表"
        );
    }
    if table.is_empty() {
        return Err(ShapeSchemeError::Invalid(format!(
            "码表 {} 里一条能用的条目都没有",
            table_path.display()
        )));
    }
    // 仓颉方案的尾锚表可选：没写 `Stem` / 文件不在就退回普通末码造词；速成模式不使用尾锚。
    if table.cangjie()
        && !table.cangjie_quick()
        && let Some(name) = field("Stem").filter(|value| !value.trim().is_empty())
    {
        let stem_path = dir.join(name.trim());
        match std::fs::read_to_string(&stem_path) {
            Ok(source) => {
                let problems = table.load_cangjie_stem(&source);
                if !problems.is_empty() {
                    tracing::warn!(
                        path = %stem_path.display(),
                        skipped = problems.len(),
                        first = %problems[0],
                        "仓颉尾锚表有格式不对的行，已跳过"
                    );
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                tracing::warn!(path = %stem_path.display(), "没有仓颉尾锚表，造词使用普通末码");
            }
            Err(error) => {
                tracing::warn!(%error, path = %stem_path.display(), "仓颉尾锚表读不出来，造词使用普通末码");
            }
        }
    }
    // 一级简码表可选：没写 `LevelOne` 就用 `level1.tsv`，文件不在就是没有一级简码。
    let level_one_name = shape
        .and_then(|shape| optional(shape, "LevelOne"))
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_LEVEL_ONE.to_owned());
    let level_one_path = dir.join(level_one_name.trim());
    match std::fs::read_to_string(&level_one_path) {
        Ok(source) => {
            let problems = table.load_level_one(&source);
            if !problems.is_empty() {
                tracing::warn!(
                    path = %level_one_path.display(),
                    skipped = problems.len(),
                    first = %problems[0],
                    "一级简码表有格式不对的行，已跳过"
                );
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            tracing::debug!(path = %level_one_path.display(), "没有一级简码表");
        }
        Err(error) => {
            return Err(ShapeSchemeError::Read {
                path: level_one_path,
                source: error,
            });
        }
    }
    // 字根表可选（键位映射参考用）：没写 `Roots` 就用 `roots.tsv`。
    let roots_name = shape
        .and_then(|shape| optional(shape, "Roots"))
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_ROOTS.to_owned());
    let roots_path = dir.join(roots_name.trim());
    let mut roots = BTreeMap::new();
    match std::fs::read_to_string(&roots_path) {
        Ok(source) => {
            let problems = load_roots(&source, &mut roots);
            if !problems.is_empty() {
                tracing::warn!(
                    path = %roots_path.display(),
                    skipped = problems.len(),
                    first = %problems[0],
                    "字根表有格式不对的行，已跳过"
                );
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            tracing::debug!(path = %roots_path.display(), "没有字根表");
        }
        Err(error) => {
            return Err(ShapeSchemeError::Read {
                path: roots_path,
                source: error,
            });
        }
    }
    // 飞单大写词的 4 码前缀表可选：`[Top] Extended` 指的文件必须在方案目录里。
    let extended_name = section(&root, "Top")
        .ok()
        .and_then(|top| optional(top, "Extended"))
        .filter(|value| !value.trim().is_empty());
    let extended = match extended_name {
        Some(name) => {
            let path = dir.join(name.trim());
            match std::fs::read_to_string(&path) {
                Ok(source) => {
                    let (table, problems) = ExtendedTable::parse(&source);
                    if !problems.is_empty() {
                        tracing::warn!(
                            path = %path.display(),
                            skipped = problems.len(),
                            first = %problems[0],
                            "extended 前缀表有格式不对的行，已跳过"
                        );
                    }
                    if table.is_empty() {
                        tracing::warn!(path = %path.display(), "extended 前缀表是空的");
                        None
                    } else {
                        tracing::info!(
                            path = %path.display(),
                            rows = table.len(),
                            "飞单 extended 前缀表已加载"
                        );
                        Some(table)
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    tracing::warn!(path = %path.display(), "extended 前缀表不存在，大写词不可用");
                    None
                }
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "extended 前缀表读不出来");
                    None
                }
            }
        }
        None => None,
    };
    let reverse_name = section(&root, "Top")
        .ok()
        .and_then(|top| optional(top, "Reverse"))
        .filter(|value| !value.trim().is_empty());
    let reverse = match reverse_name {
        Some(name) => {
            let path = dir.join(name.trim());
            match std::fs::read_to_string(&path) {
                Ok(source) => {
                    let (table, problems) = ReverseTable::parse(&source);
                    if !problems.is_empty() {
                        tracing::warn!(
                            path = %path.display(),
                            skipped = problems.len(),
                            first = %problems[0],
                            "反查表有格式不对的行，已跳过"
                        );
                    }
                    if table.is_empty() {
                        tracing::warn!(path = %path.display(), "反查表是空的");
                        None
                    } else {
                        tracing::info!(
                            path = %path.display(),
                            rows = table.len(),
                            "声笔反查表已加载"
                        );
                        Some(table)
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    tracing::warn!(path = %path.display(), "反查表不存在，a 反查不可用");
                    None
                }
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "反查表读不出来");
                    None
                }
            }
        }
        None => None,
    };
    let strokes = section(&root, "Top")
        .ok()
        .and_then(|top| optional(top, "Strokes"))
        .filter(|value| !value.trim().is_empty())
        .and_then(|name| {
            let path = dir.join(name.trim());
            match std::fs::read_to_string(&path) {
                Ok(source) => {
                    let alphabet = CodeAlphabet::new("aeiou").expect("笔画字符集固定合法");
                    let options = TableOptions {
                        alphabet,
                        z_modes: false,
                        wildcard: false,
                        ..TableOptions::default()
                    };
                    let (table, problems) = Table::parse_with_options(&source, 12, options);
                    if !problems.is_empty() {
                        tracing::warn!(
                            path = %path.display(),
                            skipped = problems.len(),
                            first = %problems[0],
                            "笔画反查表有格式不对的行，已跳过"
                        );
                    }
                    if table.is_empty() {
                        tracing::warn!(path = %path.display(), "笔画反查表是空的");
                        None
                    } else {
                        tracing::info!(
                            path = %path.display(),
                            rows = table.len(),
                            "声笔笔画反查表已加载"
                        );
                        Some(table)
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    tracing::warn!(path = %path.display(), "笔画反查表不存在");
                    None
                }
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "笔画反查表读不出来");
                    None
                }
            }
        });
    let hints = section(&root, "Top")
        .ok()
        .and_then(|top| optional(top, "Hints"))
        .filter(|value| !value.trim().is_empty())
        .and_then(|name| {
            let path = dir.join(name.trim());
            match std::fs::read_to_string(&path) {
                Ok(source) => {
                    let (table, problems) = HintTable::parse(&source);
                    if !problems.is_empty() {
                        tracing::warn!(
                            path = %path.display(),
                            skipped = problems.len(),
                            first = %problems[0],
                            "提示表有格式不对的行，已跳过"
                        );
                    }
                    if table.is_empty() {
                        tracing::warn!(path = %path.display(), "提示表是空的");
                        None
                    } else {
                        tracing::info!(
                            path = %path.display(),
                            entries = table.len(),
                            "声笔提示表已加载"
                        );
                        Some(table)
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    tracing::warn!(path = %path.display(), "提示表不存在，候选不显示提示码");
                    None
                }
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "提示表读不出来");
                    None
                }
            }
        });
    Ok(ShapeScheme {
        name,
        version,
        author,
        max_code_length,
        capabilities,
        roots,
        table_path,
        options,
        table,
        extended,
        reverse,
        strokes,
        hints,
        imported_banks,
    })
}

/// 读 `[Top]` 里的一个键（大小写不敏感）。
fn top_item<'a>(root: &'a toml::Value, key: &str) -> Option<&'a toml::Value> {
    let top = section(root, "Top").ok()?;
    top.iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value)
}

/// 读 `[Top] Immediate = [2, 3, 4]`：即时顶功的码长列表。
fn top_immediate(root: &toml::Value) -> Result<Vec<usize>, ShapeSchemeError> {
    let Some(value) = top_item(root, "Immediate") else {
        return Ok(Vec::new());
    };
    let Some(values) = value.as_array() else {
        return Err(ShapeSchemeError::Invalid(
            "Top.Immediate 必须是码长数组，例如 [2, 3, 4]".to_owned(),
        ));
    };
    let mut lengths = Vec::new();
    for value in values {
        let Some(length) = value.as_integer() else {
            return Err(ShapeSchemeError::Invalid(
                "Top.Immediate 里只能写整数".to_owned(),
            ));
        };
        let length = usize::try_from(length).unwrap_or(0);
        if !(1..=10).contains(&length) {
            return Err(ShapeSchemeError::Invalid(format!(
                "Top.Immediate 的码长 `{length}` 不合规：写 1–10"
            )));
        }
        if !lengths.contains(&length) {
            lengths.push(length);
        }
    }
    lengths.sort_unstable();
    Ok(lengths)
}

/// 读 `[Options]` 里这个方案支持的用户级开关；节不在 / 没写就是全不支持。
fn capabilities(root: &toml::Value) -> ShapeCapabilities {
    let Some(options) = section(root, "Options").ok() else {
        return ShapeCapabilities::default();
    };
    let flag = |key: &str| optional(options, key).is_some_and(|value| super::flag_of(&value));
    ShapeCapabilities {
        mixture_input: flag("MixtureInput"),
        unique_commit: flag("UniqueCommit"),
        fifth_key_commit: flag("FifthKeyCommit"),
        key_map: flag("KeyMap"),
        english_correction: flag("EnglishCorrection"),
        remaining_codes: flag("RemainingCodes"),
        z_auto_learn: flag("ZModeAutoLearn"),
        extended_chars: flag("ExtendedChars"),
        cangjie_mode: flag("CangjieMode"),
    }
}

/// 顶层方案目录列表：`(id, 目录, 是否分组)`，按 id 升序；只扫目录名，不加载码表。
fn top_scheme_dirs(root: &Path) -> Vec<(String, PathBuf, bool)> {
    let Ok(files) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut tops: Vec<(String, PathBuf, bool)> = files
        .flatten()
        .map(|file| file.path())
        .filter(|path| path.is_dir())
        .filter_map(|path| {
            let id = path.file_name()?.to_str()?.to_owned();
            let grouped = if path.join(SCHEME_FILE).is_file() {
                false
            } else if !child_scheme_ids(&path).is_empty() {
                true
            } else {
                return None;
            };
            Some((id, path, grouped))
        })
        .collect();
    let grouped_leaf_ids: BTreeSet<String> = tops
        .iter()
        .filter(|(_, _, grouped)| *grouped)
        .flat_map(|(_, dir, _)| child_scheme_ids(dir))
        .map(|id| id.to_ascii_lowercase())
        .collect();
    tops.retain(|(id, _, grouped)| {
        *grouped || !grouped_leaf_ids.contains(&id.to_ascii_lowercase())
    });
    tops.sort_by_key(|(id, _, _)| id.to_ascii_lowercase());
    tops
}

/// 分组目录下含 `scheme.toml` 的子目录 id，按目录名升序。
fn child_scheme_ids(dir: &Path) -> Vec<String> {
    let Ok(files) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = files
        .flatten()
        .map(|file| file.path())
        .filter(|path| path.is_dir() && path.join(SCHEME_FILE).is_file())
        .filter_map(|path| path.file_name()?.to_str().map(str::to_owned))
        .collect();
    ids.sort_by_key(|id| id.to_ascii_lowercase());
    ids
}

/// 把 `source` 目录下目标里还没有的文件挪到 `target`（升级时合并旧方案目录的导入词库）。
fn merge_missing_files(source: &Path, target: &Path) {
    let Ok(entries) = std::fs::read_dir(source) else {
        return;
    };
    for entry in entries.flatten() {
        let from = entry.path();
        let to = target.join(entry.file_name());
        if from.is_dir() {
            merge_missing_files(&from, &to);
            continue;
        }
        if to.exists() {
            continue;
        }
        if let Some(parent) = to.parent()
            && std::fs::create_dir_all(parent).is_err()
        {
            continue;
        }
        if std::fs::rename(&from, &to).is_err() && std::fs::copy(&from, &to).is_err() {
            tracing::warn!(from = %from.display(), to = %to.display(), "合并旧形码词库失败");
        }
    }
}

/// 读方案目录 `config.toml` 的顶层键值表（大小写不敏感由调用方处理）。
fn config_table(dir: &Path) -> Option<toml::Table> {
    let text = std::fs::read_to_string(dir.join(CONFIG_FILE)).ok()?;
    if text.trim().is_empty() {
        return None;
    }
    toml::from_str::<toml::Value>(&text)
        .ok()?
        .as_table()
        .cloned()
}

fn table_value<'a>(table: &'a toml::Table, key: &str) -> Option<&'a toml::Value> {
    table
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value)
}

/// 读 `config.toml` 的字符串键；布尔 / 整数也转成字符串方便兼容旧写法。
fn config_string(dir: &Path, key: &str) -> Option<String> {
    let table = config_table(dir)?;
    match table_value(&table, key)? {
        toml::Value::String(text) => Some(text.clone()),
        toml::Value::Boolean(flag) => Some(flag.to_string()),
        toml::Value::Integer(number) => Some(number.to_string()),
        _ => None,
    }
}

/// 读 `config.toml` 的布尔键；也认旧的 `on` / `off` / `1` / `0` 字符串。
fn config_bool(table: &toml::Table, key: &str, default: bool) -> bool {
    match table_value(table, key) {
        Some(toml::Value::Boolean(flag)) => *flag,
        Some(toml::Value::String(text)) => super::flag_of(text),
        Some(toml::Value::Integer(number)) => *number != 0,
        _ => default,
    }
}

/// 改 `config.toml` 的一个顶层键（文件不在 / 空文件就新建；保留其它键与注释）。
fn set_config_value(
    dir: &Path,
    key: &str,
    value: impl Into<toml_edit::Value>,
) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(CONFIG_FILE);
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let mut document: toml_edit::DocumentMut = if existing.trim().is_empty() {
        toml_edit::DocumentMut::new()
    } else {
        existing.parse().map_err(|error| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{} 不是合法的 TOML：{error}", path.display()),
            )
        })?
    };
    let existing_key = document
        .as_table()
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(name, _)| name.to_owned());
    if let Some(existing_key) = existing_key {
        if existing_key == key {
            document[key] = toml_edit::value(value);
        } else {
            document.remove(&existing_key);
            document[key] = toml_edit::value(value);
        }
    } else {
        document[key] = toml_edit::value(value);
    }
    cloudime_core::storage::write_atomic_str(&path, &document.to_string())
}

fn set_config_flag(dir: &Path, key: &str, on: bool) -> std::io::Result<()> {
    set_config_value(dir, key, on)
}

/// 旧版根目录 `use_input_scheme.cfg` 的一个形码选项搬到 `wubi/config.toml`。
fn migrate_option_value(dir: &Path, key: &str, raw: &str) -> std::io::Result<()> {
    let value = raw.trim();
    match key {
        KEY_Z_AUTO_LEARN_WEIGHT => {
            let weight = value
                .parse::<u32>()
                .unwrap_or(DEFAULT_Z_AUTO_LEARN_WEIGHT)
                .clamp(10, 65535);
            set_config_value(dir, key, i64::from(weight))
        }
        KEY_MAP_REFERENCE => set_config_value(dir, key, super::KeyMapReference::of(value).key()),
        KEY_MAP_HOTKEY => set_config_value(dir, key, super::KeyMapHotkey::of(value).value()),
        _ => set_config_flag(dir, key, super::flag_of(value)),
    }
}

/// 旧版布局升级：
/// - 根下的 `shengbi-feidan` / `shengbi-feitian` 搬进 `shengbi/`；
/// - 根 `use_input_scheme.cfg` 里旧的 `scheme = shengbi-feidan` 改成 `scheme = shengbi`，
///   并把旧子方案写进 `shengbi/config.toml`；
/// - 根 `.cfg` 里的形码选项搬进 `wubi/config.toml`，根 `.cfg` 只留 `scheme`。
fn migrate_legacy_layout(root: &Path) {
    for id in LEGACY_SHENGBI_IDS {
        let old = root.join(id);
        let target = root.join("shengbi").join(id);
        if old.is_dir() && old.join(SCHEME_FILE).is_file() {
            if !target.exists() {
                let group = root.join("shengbi");
                match std::fs::create_dir_all(&group).and_then(|()| std::fs::rename(&old, &target))
                {
                    Ok(()) => {
                        tracing::info!(from = %old.display(), to = %target.display(), "已把旧声笔方案目录搬进 shengbi/")
                    }
                    Err(error) => tracing::warn!(%error, id, "搬旧声笔方案目录失败"),
                }
            } else {
                // 新版本目录已经装好（升级安装）：把旧方案目录里的导入词库 / 用户数据搬过去，别丢。
                let old_banks = old.join(BANKS_DIR);
                if old_banks.is_dir() {
                    merge_missing_files(&old_banks, &target.join(BANKS_DIR));
                }
            }
        }
    }

    let cfg = super::read_config(root);
    let old_scheme = cfg
        .get("scheme")
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    let mut root_scheme = old_scheme.clone();
    let mut rewrite_root = false;

    if LEGACY_SHENGBI_IDS
        .iter()
        .any(|id| id.eq_ignore_ascii_case(&old_scheme))
    {
        let group = root.join("shengbi");
        if std::fs::create_dir_all(&group).is_ok() {
            if let Err(error) = set_config_value(&group, KEY_SCHEME, old_scheme.clone()) {
                tracing::warn!(%error, "写 shengbi/config.toml 失败");
            }
            root_scheme = "shengbi".to_owned();
            rewrite_root = true;
        }
    }

    let has_legacy_options = LEGACY_OPTION_KEYS.iter().any(|key| cfg.contains_key(*key));
    if has_legacy_options {
        let wubi = root.join("wubi");
        if wubi.is_dir() {
            for key in LEGACY_OPTION_KEYS {
                if let Some(raw) = cfg.get(key)
                    && let Err(error) = migrate_option_value(&wubi, key, raw)
                {
                    tracing::warn!(%error, key, "搬旧形码选项到 wubi/config.toml 失败");
                }
            }
        }
        if !root_scheme.is_empty() {
            rewrite_root = true;
        }
    }

    if rewrite_root
        && !root_scheme.is_empty()
        && let Err(error) = write_current(root, &root_scheme)
    {
        tracing::warn!(%error, "重建形码方案的 use_input_scheme.cfg 失败");
    }
}

/// 只读一个方案目录的 `scheme.toml` 能力位（不加载码表；读不出来就是全不支持）。
fn read_capabilities(dir: &Path) -> ShapeCapabilities {
    let Ok(text) = std::fs::read_to_string(dir.join(SCHEME_FILE)) else {
        return ShapeCapabilities::default();
    };
    match toml::from_str::<toml::Value>(&text) {
        Ok(root) => capabilities(&root),
        Err(_) => ShapeCapabilities::default(),
    }
}

/// 读字根表：一行 `键<TAB>字根 字根 …`；返回格式不对的行。
fn load_roots(source: &str, roots: &mut BTreeMap<char, Vec<String>>) -> Vec<String> {
    let mut problems = Vec::new();
    for (index, raw) in source.lines().enumerate() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, rest)) = line.split_once('\t') else {
            problems.push(format!("第 {} 行：缺少制表符，已跳过", index + 1));
            continue;
        };
        let mut chars = key.trim().chars();
        let (Some(key), None) = (chars.next(), chars.next()) else {
            problems.push(format!("第 {} 行：键要正好一个字符，已跳过", index + 1));
            continue;
        };
        if !key.is_ascii_lowercase() {
            problems.push(format!(
                "第 {} 行：键 `{key}` 只认小写 a–z，已跳过",
                index + 1
            ));
            continue;
        }
        let at_key: Vec<String> = rest.split_whitespace().map(str::to_owned).collect();
        if at_key.is_empty() {
            problems.push(format!("第 {} 行：没有字根，已跳过", index + 1));
            continue;
        }
        roots.insert(key, at_key);
    }
    problems
}

/// 五笔的键位映射参考：三排键盘，每格是这个键上的字根（`z` 标成「通配」），右上角是一级简码。
///
/// 字根默认用**普通汉字**表示；方案自带字根字体时传 `pua = true`，渲染器换成字根字族。
/// 每格最多 3 行 × 4 个字根（格子宽度有限，渲染器只在换行处切）。
fn shape_key_map_layout(
    roots: &BTreeMap<char, Vec<String>>,
    level_one: &BTreeMap<char, String>,
    pua: bool,
) -> KeyMapLayout {
    let rows = KEYBOARD_ROWS
        .iter()
        .enumerate()
        .map(|(index, row)| {
            // 五笔只用 a–y，第二排没有 `;`
            let letters = if index == 1 { "asdfghjkl" } else { *row };
            letters
                .chars()
                .map(|key| KeyCap {
                    key: key.to_ascii_uppercase().to_string(),
                    initial: if key == 'z' {
                        String::new()
                    } else {
                        level_one.get(&key).cloned().unwrap_or_default()
                    },
                    mapping: if key == 'z' {
                        "通配".to_owned()
                    } else {
                        roots
                            .get(&key)
                            .map(|roots| {
                                roots
                                    .chunks(4)
                                    .take(3)
                                    .map(|chunk| chunk.concat())
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                            .unwrap_or_default()
                    },
                    shifted: String::new(),
                })
                .collect()
        })
        .collect();
    KeyMapLayout {
        rows,
        zero_initials: Vec::new(),
        footer: None,
        symbol: false,
        fallback_family: None,
        fallback_first: false,
        roots: true,
        roots_pua: pua,
    }
}

/// 读 PUA 字根表：一行 `键<TAB>码位 码位…`（`E001` 或 `U+E001`），转成字符。
fn load_pua_roots(source: &str, roots: &mut BTreeMap<char, Vec<String>>) -> Vec<String> {
    let mut problems = Vec::new();
    for (index, raw) in source.lines().enumerate() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, rest)) = line.split_once('\t') else {
            problems.push(format!("第 {} 行：缺少制表符，已跳过", index + 1));
            continue;
        };
        let mut chars = key.trim().chars();
        let (Some(key), None) = (chars.next(), chars.next()) else {
            problems.push(format!("第 {} 行：键要正好一个字符，已跳过", index + 1));
            continue;
        };
        if !key.is_ascii_lowercase() {
            problems.push(format!(
                "第 {} 行：键 `{key}` 只认小写 a–z，已跳过",
                index + 1
            ));
            continue;
        }
        let mut at_key = Vec::new();
        for token in rest.split_whitespace() {
            let code = token.trim_start_matches("U+").trim_start_matches("u+");
            match u32::from_str_radix(code, 16).ok().and_then(char::from_u32) {
                Some(root) if (0xE000..=0xF8FF).contains(&(root as u32)) => {
                    at_key.push(root.to_string());
                }
                _ => problems.push(format!(
                    "第 {} 行：`{token}` 不是 BMP 私用区码位，已跳过",
                    index + 1
                )),
            }
        }
        if at_key.is_empty() {
            problems.push(format!("第 {} 行：没有可用字根，已跳过", index + 1));
            continue;
        }
        roots.insert(key, at_key);
    }
    problems
}

/// 方案目录里的字根字体（`[Shape] RootFont` + `RootFontFamily`）：文件存在才返回。
///
/// 字族名必须和字体 `name` 表里的字族一致（字体是以「我们给的名字」注册进字体库的），
/// 对不上时 `FontLibrary` 会在日志里报「指定字族没有找到字体」，字根退回普通汉字。
fn root_font_in(scheme_dir: &Path, root: &toml::Value) -> Option<(String, PathBuf)> {
    if !capabilities(root).key_map {
        return None;
    }
    let shape = section(root, "Shape").ok()?;
    let font_name = optional(shape, "RootFont").filter(|value| !value.trim().is_empty())?;
    let family = optional(shape, "RootFontFamily")
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_ROOT_FONT_FAMILY.to_owned());
    let path = scheme_dir.join(font_name.trim());
    path.is_file().then_some((family, path))
}

/// 当前顶层方案所选叶子方案的目录（声笔要再读 `shengbi/config.toml`）。
#[derive(Debug, Clone)]
struct CurrentPaths {
    /// 顶层方案目录（它的 `config.toml` 放用户设置）。
    entry_dir: PathBuf,
    /// 叶子方案目录（含 `scheme.toml` 与码表）。
    leaf_dir: PathBuf,
    /// 叶子方案 id（用户词 / 导入词库按它分家）。
    leaf_id: String,
}

/// 当前顶层方案目录与叶子方案目录；只扫目录结构与 `config.toml`，不加载码表。
fn current_paths_in(root: &Path) -> Option<CurrentPaths> {
    migrate_legacy_layout(root);
    let tops = top_scheme_dirs(root);
    let first = tops.first()?.clone();
    let wanted = super::read_current(root).unwrap_or_default();
    let (top_id, top_dir, grouped) = tops
        .into_iter()
        .find(|(id, _, _)| id.eq_ignore_ascii_case(wanted.trim()))
        .unwrap_or(first);
    if !grouped {
        return Some(CurrentPaths {
            entry_dir: top_dir.clone(),
            leaf_dir: top_dir,
            leaf_id: top_id,
        });
    }
    let children = child_scheme_ids(&top_dir);
    let first_leaf = children.first()?.clone();
    let wanted_leaf = config_string(&top_dir, KEY_SCHEME).unwrap_or_default();
    let leaf_id = children
        .into_iter()
        .find(|id| id.eq_ignore_ascii_case(wanted_leaf.trim()))
        .unwrap_or(first_leaf);
    let leaf_dir = top_dir.join(&leaf_id);
    Some(CurrentPaths {
        entry_dir: top_dir,
        leaf_dir,
        leaf_id,
    })
}

fn current_paths() -> Option<CurrentPaths> {
    let root = shape_code_dir()?;
    current_paths_in(&root)
}

/// 当前方案的字根字体（见 [`root_font_in`]）。
pub fn current_root_font() -> Option<(String, PathBuf)> {
    let scheme_dir = current_paths()?.leaf_dir;
    let text = std::fs::read_to_string(scheme_dir.join(SCHEME_FILE)).ok()?;
    let root: toml::Value = toml::from_str(&text).ok()?;
    root_font_in(&scheme_dir, &root)
}

/// 当前形码方案的键位映射参考（字根）。方案没声明 `KeyMap` 或没字根表就是 `None`。
///
/// 有 `[Shape] RootFont` 且字体文件在、`RootsPua` 也读得出来时用 PUA 字根（配合字根字体）；
/// 否则退回普通汉字的 `Roots`。
pub fn current_key_map_layout() -> Option<KeyMapLayout> {
    let scheme_dir = current_paths()?.leaf_dir;
    let text = std::fs::read_to_string(scheme_dir.join(SCHEME_FILE)).ok()?;
    let root: toml::Value = toml::from_str(&text).ok()?;
    if !capabilities(&root).key_map {
        return None;
    }
    let shape = section(&root, "Shape").ok();
    // 一级简码：右上角显示那个字（`[Shape] LevelOne`，缺省 level1.tsv；读不出来就是空）
    let level_one_name = shape
        .and_then(|shape| optional(shape, "LevelOne"))
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_LEVEL_ONE.to_owned());
    let level_one = std::fs::read_to_string(scheme_dir.join(level_one_name.trim()))
        .map(|source| load_level_one_map(&source))
        .unwrap_or_default();
    if root_font_in(&scheme_dir, &root).is_some() {
        let pua_name = shape
            .and_then(|shape| optional(shape, "RootsPua"))
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_ROOTS_PUA.to_owned());
        if let Ok(source) = std::fs::read_to_string(scheme_dir.join(pua_name.trim())) {
            let mut roots = BTreeMap::new();
            let problems = load_pua_roots(&source, &mut roots);
            if !problems.is_empty() {
                tracing::warn!(
                    path = %scheme_dir.join(pua_name.trim()).display(),
                    skipped = problems.len(),
                    first = %problems[0],
                    "PUA 字根表有格式不对的行，已跳过"
                );
            }
            if !roots.is_empty() {
                return Some(shape_key_map_layout(&roots, &level_one, true));
            }
        }
    }
    let roots_name = shape
        .and_then(|shape| optional(shape, "Roots"))
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_ROOTS.to_owned());
    let source = std::fs::read_to_string(scheme_dir.join(roots_name.trim())).ok()?;
    let mut roots = BTreeMap::new();
    load_roots(&source, &mut roots);
    if roots.is_empty() {
        return None;
    }
    Some(shape_key_map_layout(&roots, &level_one, false))
}

/// 读一级简码表：一行 `键<TAB>字`（`z` 不占一级简码，跳过；格式不对的行忽略）。
fn load_level_one_map(source: &str) -> BTreeMap<char, String> {
    let mut map = BTreeMap::new();
    for raw in source.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, text)) = line.split_once('\t') else {
            continue;
        };
        let mut chars = key.trim().chars();
        let (Some(key), None) = (chars.next(), chars.next()) else {
            continue;
        };
        if !key.is_ascii_lowercase() || key == 'z' {
            continue;
        }
        let text = text.trim();
        if !text.is_empty() {
            map.insert(key, text.to_owned());
        }
    }
    map
}

/// **当前方案**：根 `.cfg` 指定顶层方案（声笔输入再按 `shengbi/config.toml` 选飞单 / 飞天）；
/// 指不到（没写 / 指错了）就取按目录名升序的**第一个可用方案**，并把配置重建过来。
pub fn current() -> Option<ShapeScheme> {
    let dir = shape_code_dir()?;
    let entries = list(&dir);
    let current = resolve_current(&dir, &entries)?;
    let entry = entries
        .into_iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(&current))?;
    let leaf_id = resolve_leaf_current(&entry.dir, &entry)?;
    let leaf = entry
        .leaves
        .into_iter()
        .find(|leaf| leaf.id.eq_ignore_ascii_case(&leaf_id))?;
    match leaf.scheme {
        Ok(scheme) => Some(scheme),
        Err(error) => {
            tracing::warn!(id = %leaf.id, %error, "形码方案读不出来，这一轮退回全键拼音");
            None
        }
    }
}

/// **当前叶子方案 id**（如 `wubi` / `shengbi-feidan`）：用户词与导入词库按它分家。
///
/// 声笔输入返回选中的子方案 id（`shengbi-feidan` / `shengbi-feitian`），保持旧的用户词路径不变。
pub fn current_id() -> Option<String> {
    current_paths().map(|paths| paths.leaf_id)
}

/// 当前方案的学习用户词文件：**安装目录** `WordBank\ShapeCode\<方案>\user-words.tsv`。
///
/// 与拼音自造词库分开：五笔 / 声笔各学各的，切换方案不串词。仓颉速成模式用
/// `cangjie-quick\user-words.tsv`，与标准仓颉的码表编码分开存。
pub fn current_user_words_path() -> Option<PathBuf> {
    let root = crate::resources::bundled_root()?;
    let paths = current_paths()?;
    let quick = read_capabilities(&paths.leaf_dir).cangjie_mode
        && read_options(&paths.entry_dir).cangjie_quick;
    let id = if quick {
        format!("{}-quick", paths.leaf_id)
    } else {
        paths.leaf_id
    };
    Some(
        root.join("WordBank")
            .join("ShapeCode")
            .join(id)
            .join("user-words.tsv"),
    )
}

/// 当前叶子方案的导入词库目录（`InputSchemes\ShapeCode\<方案>\banks` 或声笔子目录下的 `banks`）。
pub fn current_banks_dir() -> Option<PathBuf> {
    Some(banks_dir(&current_paths()?.leaf_dir))
}

/// **当前方案**的码表（Server / CLI 挂到 Engine 上）；没有可用方案为 `None`（退回全键拼音）。
pub fn current_table() -> Option<Table> {
    let scheme = current()?;
    tracing::info!(
        name = %scheme.name,
        version = %scheme.version,
        rows = scheme.table.len(),
        path = %scheme.table_path.display(),
        "形码方案已加载"
    );
    Some(scheme.table)
}

/// **当前方案**的 extended 4 码前缀表（飞单大写词）；没有就是 `None`。
pub fn current_extended() -> Option<ExtendedTable> {
    current()?.extended
}

/// 形码方案的一次装配结果：基础表 + extended + 反查 + 笔画 + 提示。
pub type ShapeData = (
    Table,
    Option<ExtendedTable>,
    Option<ReverseTable>,
    Option<Table>,
    Option<HintTable>,
);

/// **当前方案**的码表 + extended + 反查表：启动 / 热加载一次读完，避免把方案读两遍。
pub fn current_table_and_extended() -> Option<ShapeData> {
    let scheme = current()?;
    tracing::info!(
        name = %scheme.name,
        version = %scheme.version,
        rows = scheme.table.len(),
        extended = scheme.extended.as_ref().map_or(0, ExtendedTable::len),
        reverse = scheme.reverse.as_ref().map_or(0, ReverseTable::len),
        strokes = scheme.strokes.as_ref().map_or(0, Table::len),
        hints = scheme.hints.as_ref().map_or(0, HintTable::len),
        path = %scheme.table_path.display(),
        "形码方案已加载"
    );
    Some((
        scheme.table,
        scheme.extended,
        scheme.reverse,
        scheme.strokes,
        scheme.hints,
    ))
}

/// 读方案目录 `config.toml` 里的形码开关；没写就是 [`ShapeOptions::default`]。
///
/// `dir` 是顶层方案目录（`wubi/` 或 `shengbi/`），不是根 `ShapeCode/`。
pub fn read_options(dir: &Path) -> ShapeOptions {
    let table = config_table(dir);
    let flag = |key: &str, default: bool| {
        table
            .as_ref()
            .map_or(default, |table| config_bool(table, key, default))
    };
    let z_auto_learn_weight = match table
        .as_ref()
        .and_then(|table| table_value(table, KEY_Z_AUTO_LEARN_WEIGHT))
    {
        Some(toml::Value::Integer(number)) => {
            u32::try_from(*number).unwrap_or(DEFAULT_Z_AUTO_LEARN_WEIGHT)
        }
        Some(toml::Value::String(text)) => text
            .trim()
            .parse::<u32>()
            .unwrap_or(DEFAULT_Z_AUTO_LEARN_WEIGHT),
        _ => DEFAULT_Z_AUTO_LEARN_WEIGHT,
    }
    .clamp(10, 65535);
    ShapeOptions {
        mixture_input: flag(KEY_MIXTURE_INPUT, false),
        unique_commit: flag(KEY_UNIQUE_COMMIT, true),
        fifth_key_commit: flag(KEY_FIFTH_KEY_COMMIT, true),
        remaining_codes: flag(KEY_REMAINING_CODES, true),
        z_auto_learn: flag(KEY_Z_AUTO_LEARN, false),
        z_auto_learn_weight,
        extended_chars: flag(KEY_EXTENDED_CHARS, false),
        cangjie_quick: table
            .as_ref()
            .and_then(|table| table_value(table, KEY_CANGJIE_MODE))
            .is_some_and(|value| match value {
                toml::Value::String(text) => is_quick_mode(text),
                _ => false,
            }),
    }
}

fn is_quick_mode(text: &str) -> bool {
    matches!(
        text.trim().to_ascii_lowercase().as_str(),
        "quick" | "quick5" | "速成"
    )
}

/// 当前形码方案目录的开关（没有安装目录 / 没有方案目录就是缺省值）。
///
/// **只返回当前方案支持的那几项**：方案没有声明 `[Options]` 里的能力时一律按关处理，
/// 切到仓颉 / 声笔时五笔特有的三项不会偷偷生效。
pub fn current_options() -> ShapeOptions {
    let Some(paths) = current_paths() else {
        return ShapeOptions::default();
    };
    let mut options = read_options(&paths.entry_dir);
    let capabilities = read_capabilities(&paths.leaf_dir);
    options.mixture_input &= capabilities.mixture_input;
    options.unique_commit &= capabilities.unique_commit;
    options.fifth_key_commit &= capabilities.fifth_key_commit;
    options.remaining_codes &= capabilities.remaining_codes;
    options.z_auto_learn &= capabilities.z_auto_learn;
    options.extended_chars &= capabilities.extended_chars;
    options.cangjie_quick &= capabilities.cangjie_mode;
    options
}

/// 改仓颉模式：`quick = true` 写 `mode = "quick"`，否则写 `mode = "standard"`。
pub fn set_cangjie_mode(dir: &Path, quick: bool) -> std::io::Result<()> {
    set_config_value(
        dir,
        KEY_CANGJIE_MODE,
        if quick { "quick" } else { "standard" },
    )
}

/// 写「Z 模式自动造词默认权重」一项（10–65535），写进方案目录的 `config.toml`。
pub fn set_z_auto_learn_weight(dir: &Path, weight: u32) -> std::io::Result<()> {
    set_config_value(
        dir,
        KEY_Z_AUTO_LEARN_WEIGHT,
        i64::from(weight.clamp(10, 65535)),
    )
}

/// 当前方案声明支持哪些用户级开关（只读 `scheme.toml`，不加载码表）。
pub fn current_capabilities() -> ShapeCapabilities {
    current_paths()
        .map(|paths| read_capabilities(&paths.leaf_dir))
        .unwrap_or_default()
}

/// 改一项开关（`mixture_input` / `unique_commit` / `fifth_key_commit`），写方案目录的 `config.toml`。
pub fn set_option(dir: &Path, key: &str, on: bool) -> std::io::Result<()> {
    set_config_flag(dir, key, on)
}

/// 换当前顶层方案：根目录 `use_input_scheme.cfg` 只记 `scheme` 一行。
pub fn set_current(dir: &Path, id: &str) -> std::io::Result<()> {
    write_current(dir, id)
}

/// 换分组里的子方案（声笔输入）：写分组目录的 `config.toml` 的 `scheme` 键。
pub fn set_leaf_current(dir: &Path, id: &str) -> std::io::Result<()> {
    set_config_value(dir, KEY_SCHEME, id.to_owned())
}

/// 改形码方案的「键位映射参考」显示方式（写方案目录 `config.toml`）。
pub fn set_key_map_reference(dir: &Path, mode: super::KeyMapReference) -> std::io::Result<()> {
    set_config_value(dir, KEY_MAP_REFERENCE, mode.key())
}

/// 改形码方案的「键位映射参考组合键」（写方案目录 `config.toml`）。
pub fn set_key_map_hotkey(dir: &Path, hotkey: super::KeyMapHotkey) -> std::io::Result<()> {
    set_config_value(dir, KEY_MAP_HOTKEY, hotkey.value())
}

/// 读方案目录 `config.toml` 的「键位映射参考」显示方式；没写就是关闭。
pub fn read_key_map_reference(dir: &Path) -> super::KeyMapReference {
    config_string(dir, KEY_MAP_REFERENCE).map_or(super::KeyMapReference::Off, |value| {
        super::KeyMapReference::of(&value)
    })
}

/// 读方案目录 `config.toml` 的「键位映射参考组合键」；没写就是 `Ctrl + F1`。
pub fn read_key_map_hotkey(dir: &Path) -> super::KeyMapHotkey {
    config_string(dir, KEY_MAP_HOTKEY).map_or_else(super::KeyMapHotkey::default, |value| {
        super::KeyMapHotkey::of(&value)
    })
}

/// 当前方案的「键位映射参考」显示方式（读顶层方案目录 `config.toml`；拿不到就是关闭）。
pub fn current_key_map_reference() -> super::KeyMapReference {
    current_paths().map_or(super::KeyMapReference::Off, |paths| {
        read_key_map_reference(&paths.entry_dir)
    })
}

/// 当前方案的「键位映射参考组合键」；拿不到就是 `Ctrl + F1`。
pub fn current_key_map_hotkey() -> super::KeyMapHotkey {
    current_paths().map_or_else(super::KeyMapHotkey::default, |paths| {
        read_key_map_hotkey(&paths.entry_dir)
    })
}

/// 定下当前顶层方案：`.cfg` 里指得到的就用它；否则取**第一个读得出来的**方案并**重建** `.cfg`。
/// 一个方案都没有 → `None`。
pub fn resolve_current(dir: &Path, entries: &[ShapeEntry]) -> Option<String> {
    let first = entries
        .iter()
        .find(|entry| entry.is_usable())
        .or_else(|| entries.first())?;
    let wanted = super::read_current(dir).unwrap_or_default();
    match entries
        .iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(wanted.trim()))
    {
        Some(entry) => Some(entry.id.clone()),
        None => {
            if let Err(error) = write_current(dir, &first.id) {
                tracing::warn!(%error, "重建形码方案的 use_input_scheme.cfg 失败");
            }
            Some(first.id.clone())
        }
    }
}

/// 定下分组方案里的子方案：`config.toml` 里指得到的就用它；否则取第一个可用的并写回配置。
/// 独立方案直接返回它自己的 id；没有叶子方案 → `None`。
pub fn resolve_leaf_current(dir: &Path, entry: &ShapeEntry) -> Option<String> {
    let first = entry
        .leaves
        .iter()
        .find(|leaf| leaf.scheme.is_ok())
        .or_else(|| entry.leaves.first())?;
    if !entry.grouped {
        return Some(first.id.clone());
    }
    let wanted = config_string(dir, KEY_SCHEME).unwrap_or_default();
    match entry
        .leaves
        .iter()
        .find(|leaf| leaf.id.eq_ignore_ascii_case(wanted.trim()))
    {
        Some(leaf) => Some(leaf.id.clone()),
        None => {
            if let Err(error) = set_leaf_current(dir, &first.id) {
                tracing::warn!(%error, "重建形码方案 config.toml 的 scheme 失败");
            }
            Some(first.id.clone())
        }
    }
}

/// 把当前顶层方案写进根目录 `use_input_scheme.cfg`：只保留说明与 `scheme` 一行。
fn write_current(dir: &Path, id: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(super::CURRENT_FILE);
    let body = format!(
        "# 当前使用的形码方案：scheme = 方案目录名（wubi / shengbi），改这一行即可换方案。\n\
         scheme = {id}\n"
    );
    cloudime_core::storage::write_atomic_str(&path, &body)
}

/// 取 `[名字]` 节（节名大小写不敏感）。
fn section<'a>(root: &'a toml::Value, name: &str) -> Result<&'a toml::Table, ShapeSchemeError> {
    let table = root
        .as_table()
        .and_then(|table| {
            table
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value)
        })
        .and_then(toml::Value::as_table);
    table.ok_or(ShapeSchemeError::Missing(if name == "Info" {
        "[Info] 节"
    } else {
        "[Shape] 节"
    }))
}

/// 取节里的字符串值（键名大小写不敏感）；不是字符串就当没写。
fn optional(table: &toml::Table, key: &str) -> Option<String> {
    table
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .and_then(|(_, value)| match value {
            toml::Value::String(text) => Some(text.clone()),
            toml::Value::Boolean(flag) => Some(flag.to_string()),
            toml::Value::Integer(number) => Some(number.to_string()),
            _ => None,
        })
}

/// 取必填的字符串值；没写 / 不是字符串都算缺失。
fn required(table: &toml::Table, key: &'static str) -> Result<String, ShapeSchemeError> {
    optional(table, key).ok_or(ShapeSchemeError::Missing(match key {
        "Name" => "[Info] Name",
        "Version" => "[Info] Version",
        _ => key,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("cloudime-shape-code-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn write_scheme(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join(SCHEME_FILE),
            format!(
                "[Info]\nName = \"{name}\"\nVersion = \"1.0\"\nAuthor = \"测试\"\n\n[Shape]\nTable = \"table.tsv\"\nMaxCodeLength = 4\n"
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("table.tsv"),
            "a\t工\t20\naaaa\t工\t10\nggll\t一\t20\n",
        )
        .unwrap();
    }

    #[test]
    fn a_scheme_directory_is_scanned_and_loaded() {
        let root = temp_dir("scan");
        write_scheme(&root.join("wubi"), "五笔86");
        std::fs::create_dir_all(root.join("cangjie")).unwrap();
        std::fs::write(root.join("readme.txt"), "不是方案").unwrap();

        let entries = list(&root);
        assert_eq!(entries.len(), 1, "只有带 scheme.toml 的目录才算方案");
        assert_eq!(entries[0].id, "wubi");
        assert!(!entries[0].grouped);
        assert_eq!(entries[0].label(), "五笔86");
        assert_eq!(entries[0].leaves.len(), 1);
        assert_eq!(entries[0].leaves[0].problems(), "");
        let scheme = entries[0].leaves[0].scheme.as_ref().unwrap();
        assert_eq!(scheme.version, "1.0");
        assert_eq!(scheme.author, "测试");
        assert_eq!(scheme.max_code_length, 4);
        assert_eq!(scheme.table.len(), 3);
        assert_eq!(
            scheme.options.alphabet.as_str(),
            DEFAULT_CODE_ALPHABET,
            "没写 CodeAlphabet 时是五笔的 a-z"
        );
        assert!(scheme.options.z_modes);
        assert!(scheme.options.wildcard);
        assert!(!scheme.options.digits_as_code);
        assert!(scheme.options.name_plate);
        assert!(!scheme.options.pinyin_v_mode_shortcuts);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn imported_banks_are_merged_into_the_table() {
        let root = temp_dir("banks");
        let scheme_dir = root.join("wubi");
        write_scheme(&scheme_dir, "五笔86");
        let banks = banks_dir(&scheme_dir);
        std::fs::create_dir_all(&banks).unwrap();
        std::fs::write(banks.join("自定义词.tsv"), "ggll\t云朵\t900\n").unwrap();
        std::fs::write(banks.join("ignore.md"), "ggll\t不要\t999\n").unwrap();

        let scheme = load(&scheme_dir).unwrap();
        assert_eq!(scheme.imported_banks, vec!["自定义词.tsv".to_owned()]);
        // 导入词库跟 table.tsv 一起进码表：ggll 下「云朵」权重比原来的一高
        let entry = scheme
            .table
            .exact("ggll")
            .iter()
            .find(|entry| entry.text.as_ref() == "云朵")
            .expect("导入的词要能查到");
        assert_eq!(entry.weight, 900);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shape_options_and_symbol_alphabet_are_read() {
        let root = temp_dir("shengbi-options");
        let dir = root.join("shengbi-feidan");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(SCHEME_FILE),
            "[Info]\nName = \"声笔飞单\"\nVersion = \"11.0\"\n\n\
             [Shape]\nTable = \"table.tsv\"\nMaxCodeLength = 4\n\
             CodeAlphabet = \"ab';,0123456789\"\nZModes = false\nWildcard = false\n\
             DigitsAsCode = true\nNamePlate = false\nPinyinVModeShortcuts = true\n",
        )
        .unwrap();
        std::fs::write(dir.join("table.tsv"), "b'\t巴\t1\nb,\t百\t1\n").unwrap();

        let scheme = load(&dir).unwrap();
        assert_eq!(scheme.options.alphabet.as_str(), "ab';,0123456789");
        assert!(!scheme.options.z_modes);
        assert!(!scheme.options.wildcard);
        assert!(scheme.options.digits_as_code);
        assert!(!scheme.options.name_plate);
        assert!(scheme.options.pinyin_v_mode_shortcuts);
        assert_eq!(scheme.table.len(), 2);
        assert_eq!(scheme.table.candidates("b", 10).len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_invalid_code_alphabet_is_rejected() {
        let root = temp_dir("bad-alphabet");
        let dir = root.join("bad");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(SCHEME_FILE),
            "[Info]\nName = \"坏方案\"\nVersion = \"1.0\"\n\n\
             [Shape]\nTable = \"table.tsv\"\nCodeAlphabet = \"ab*\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("table.tsv"), "a\t工\t1\n").unwrap();

        let error = load(&dir).unwrap_err().to_string();
        assert!(error.contains("CodeAlphabet"), "{error}");
        assert!(error.contains('*'), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn phrase_abbreviation_is_a_scheme_option() {
        let root = temp_dir("phrase-abbreviation");
        let dir = root.join("wubi");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(SCHEME_FILE),
            "[Info]\nName = \"五笔86\"\nVersion = \"1.0\"\n\n\
             [Shape]\nTable = \"table.tsv\"\n\n\
             [Options]\nPhraseAbbreviation = true\n",
        )
        .unwrap();
        std::fs::write(dir.join("table.tsv"), "a\t工\t1\n").unwrap();
        let scheme = load(&dir).unwrap();
        assert!(scheme.options.phrase_abbreviation);
        assert!(scheme.table.phrase_abbreviation());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn immediate_top_lengths_are_read_from_the_top_section() {
        let root = temp_dir("top-immediate");
        let dir = root.join("shengbi");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(SCHEME_FILE),
            "[Info]\nName = \"声笔飞单\"\nVersion = \"11.0\"\n\n\
             [Shape]\nTable = \"table.tsv\"\n\n\
             [Top]\nImmediate = [2, 3, 4]\n",
        )
        .unwrap();
        std::fs::write(dir.join("table.tsv"), "a\t工\t1\n").unwrap();
        let scheme = load(&dir).unwrap();
        assert_eq!(scheme.options.top_immediate, [2, 3, 4]);
        assert!(scheme.table.tops_immediately(2));
        assert!(scheme.table.tops_immediately(4));
        assert!(!scheme.table.tops_immediately(1));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn extended_top_table_is_loaded_when_present() {
        let root = temp_dir("extended");
        let dir = root.join("shengbi");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(SCHEME_FILE),
            "[Info]\nName = \"声笔飞单\"\nVersion = \"11.0\"\n\n\
             [Shape]\nTable = \"table.tsv\"\n\n\
             [Top]\nImmediate = [2, 3, 4]\nExtended = \"extended.tsv\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("table.tsv"), "a\t工\t1\n").unwrap();
        std::fs::write(
            dir.join("extended.tsv"),
            "jsjm\t计算机\t44\njsjm\t计算\t20\n",
        )
        .unwrap();
        let scheme = load(&dir).unwrap();
        let extended = scheme.extended.as_ref().unwrap();
        assert_eq!(extended.len(), 2);
        assert_eq!(extended.candidates("jsjm", 2, Some(3), 10)[0].0, "计算机");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_bundled_feitian_scheme_loads() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../InputSchemes/ShapeCode/shengbi/shengbi-feitian");
        let scheme = load(&dir).unwrap();
        assert_eq!(scheme.name, "声笔飞天");
        assert_eq!(scheme.max_code_length, 10);
        assert_eq!(
            scheme.options.alphabet.as_str(),
            "abcdefghijklmnopqrstuvwxyz0123456789;'"
        );
        assert!(scheme.options.top_delayed);
        assert!(scheme.options.extended_always);
        assert!(scheme.options.name_plate, "飞天也接 v# 取名 / v@ 车牌");
        assert_eq!(scheme.options.filter_strength, 4, "飞天过滤强度");
        assert_eq!(scheme.table.len(), 44_922);
        let extended = scheme.extended.as_ref().expect("extended.tsv 应随方案加载");
        assert_eq!(extended.len(), 1_066_637);
        assert_eq!(scheme.table.candidates("d", 10)[0].text.as_ref(), "的");
        let reverse = scheme.reverse.as_ref().expect("reverse.tsv 应随方案加载");
        assert_eq!(reverse.len(), 21_143);
        assert_eq!(scheme.strokes.as_ref().expect("strokes.tsv").len(), 21_181);
        assert_eq!(scheme.hints.as_ref().expect("hints.tsv").len(), 40_147);
    }

    #[test]
    fn the_bundled_shengbi_scheme_loads() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../InputSchemes/ShapeCode/shengbi/shengbi-feidan");
        let scheme = load(&dir).unwrap();
        assert_eq!(scheme.name, "声笔飞单");
        assert_eq!(scheme.version, "11.0");
        assert_eq!(scheme.table.len(), 48_161);
        assert_eq!(
            scheme.options.alphabet.as_str(),
            "abcdefghijklmnopqrstuvwxyz';,./0123456789"
        );
        assert!(!scheme.options.z_modes);
        assert!(!scheme.options.wildcard);
        assert!(scheme.options.digits_as_code);
        assert!(scheme.options.name_plate, "声笔也接 v# 取名 / v@ 车牌");
        assert_eq!(scheme.options.filter_strength, 6, "飞单过滤强度");
        assert!(scheme.options.pinyin_v_mode_shortcuts);
        assert!(
            !scheme.options.phrase_abbreviation,
            "长码缩写是五笔功能，声笔不声明"
        );
        assert_eq!(scheme.options.top_immediate, [2, 3, 4]);
        let extended = scheme.extended.as_ref().expect("extended.tsv 应随方案加载");
        assert_eq!(extended.len(), 1_066_641);
        assert_eq!(
            scheme.table.candidates("b'a", 10)[0].text.as_ref(),
            "边缘",
            "符号编码能查到"
        );
        let reverse = scheme.reverse.as_ref().expect("reverse.tsv 应随方案加载");
        assert_eq!(reverse.len(), 21_143);
        assert_eq!(scheme.strokes.as_ref().expect("strokes.tsv").len(), 21_181);
        assert_eq!(scheme.hints.as_ref().expect("hints.tsv").len(), 43_283);
    }

    #[test]
    fn the_bundled_cangjie_scheme_loads() {
        let dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../InputSchemes/ShapeCode/cangjie");
        let scheme = load(&dir).unwrap();
        assert_eq!(scheme.name, "仓颉五代");
        assert_eq!(scheme.max_code_length, 5);
        assert!(scheme.options.z_modes, "仓颉以 z 开头进入 z 模式");
        assert!(!scheme.options.wildcard, "仓颉的 z 不作通配");
        assert!(!scheme.options.candidate_dedup);
        assert!(scheme.options.cangjie);
        assert!(scheme.options.cangjie_sentence);
        assert!(!scheme.options.cangjie_quick);
        assert!(!read_options(&dir).extended_chars, "扩展区缺省关闭");
        assert!(!read_options(&dir).cangjie_quick, "仓颉模式缺省标准");
        assert!(!read_options(&dir).z_auto_learn, "仓颉 Z 自动造词缺省关");
        assert_eq!(read_options(&dir).z_auto_learn_weight, 2000);
        assert!(
            dir.join(CONFIG_FILE).is_file(),
            "仓颉应有独立的 config.toml"
        );
        assert!(scheme.capabilities.extended_chars);
        assert!(scheme.capabilities.cangjie_mode);
        assert!(scheme.capabilities.z_auto_learn);
        assert_eq!(scheme.table.len(), 236_729);
        let hits = scheme.table.candidates("shik", 10);
        assert_eq!(
            hits.iter()
                .filter(|entry| entry.text.as_ref() == "髮")
                .count(),
            2,
            "同一字多码不去重：{hits:?}"
        );
        let phrase = scheme.table.candidates("haetu", 10);
        assert!(
            phrase.iter().any(|entry| entry.text.as_ref() == "香港"),
            "短语码表应随方案加载：{phrase:?}"
        );
        assert!(
            scheme
                .table
                .encode_cangjie_phrase("香港")
                .iter()
                .any(|code| code == "haetu"),
            "自动造词码应与短语表一致"
        );
        let sentence = scheme.table.cangjie_sentences("shikeshike");
        assert_eq!(sentence.len(), 1);
        assert_eq!(sentence[0].text, "髮髮");
    }

    #[test]
    fn cangjie_mode_config_selects_the_quick_table_and_phrases() {
        let dir = temp_dir("cangjie-mode");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(SCHEME_FILE),
            "[Info]\nName = \"仓颉五代\"\nVersion = \"1.0\"\n\n\
             [Shape]\nTable = \"table.tsv\"\nMaxCodeLength = 5\nCodeAlphabet = \"abcdefghijklmnopqrstuvwxyz\"\n\
             ZModes = false\nWildcard = false\nCandidateDedup = false\nPhraseEncoding = \"cangjie5\"\nSentence = true\n\n\
             [Quick]\nTable = \"quick-table.tsv\"\nPhrases = \"quick-phrases.tsv\"\nMaxCodeLength = 10\n\
             CodeAlphabet = \"abcdefghijklmnopqrstuvwxyz';\"\nCandidateDedup = true\nPhraseEncoding = \"quick5\"\n\n\
             [Options]\nExtendedChars = true\nCangjieMode = true\n",
        )
        .unwrap();
        std::fs::write(dir.join("table.tsv"), "abcd\t日\t1\n").unwrap();
        std::fs::write(dir.join("quick-table.tsv"), "a\t日\t1\n").unwrap();
        std::fs::write(dir.join("quick-phrases.tsv"), "a'b\t日月\t1\n").unwrap();

        let standard = load(&dir).unwrap();
        assert!(!standard.options.cangjie_quick);
        assert!(!standard.table.candidates("abcd", 1).is_empty());
        assert!(standard.table.candidates("a'b", 1).is_empty());

        set_cangjie_mode(&dir, true).unwrap();
        let quick = load(&dir).unwrap();
        assert!(quick.options.cangjie_quick);
        assert_eq!(quick.max_code_length, 10);
        assert!(
            quick
                .table
                .candidates("a'b", 1)
                .iter()
                .any(|entry| entry.text.as_ref() == "日月")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_bundled_cangjie_quick_mode_loads() {
        let dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../InputSchemes/ShapeCode/cangjie");
        let scheme = load_for_mode(&dir, Some(true)).unwrap();
        assert!(scheme.options.cangjie);
        assert!(scheme.options.cangjie_quick);
        assert!(scheme.options.candidate_dedup);
        assert!(scheme.options.z_modes, "速成也沿用 z 模式");
        assert!(!scheme.options.wildcard);
        assert_eq!(scheme.max_code_length, 10);
        assert!(scheme.options.alphabet.accepts('\''));
        assert!(scheme.options.alphabet.accepts(';'));
        let hits = scheme.table.candidates("haeu", 10);
        assert!(
            hits.iter().any(|entry| entry.text.as_ref() == "香港"),
            "速成短语表应随方案加载：{hits:?}"
        );
        let codes = scheme.table.encode_cangjie_phrase("中国");
        assert!(codes.iter().any(|code| code == "l'wi"), "{codes:?}");
        assert!(codes.iter().any(|code| code == "lwi"), "{codes:?}");
    }

    #[test]
    fn the_bundled_shape_code_has_wubi_and_shengbi_group() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../InputSchemes/ShapeCode");
        let entries = list(&root);
        let ids: Vec<&str> = entries.iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(ids, ["cangjie", "shengbi", "wubi"]);
        let shengbi = &entries[1];
        assert!(shengbi.grouped);
        assert_eq!(shengbi.label(), "声笔输入");
        let leaf_ids: Vec<&str> = shengbi.leaves.iter().map(|leaf| leaf.id.as_str()).collect();
        assert_eq!(leaf_ids, ["shengbi-feidan", "shengbi-feitian"]);
        assert_eq!(
            config_string(&shengbi.dir, KEY_SCHEME).as_deref(),
            Some("shengbi-feidan")
        );
        assert_eq!(entries[2].label(), "五笔86");
        assert!(
            read_key_map_reference(&entries[2].dir) == super::super::KeyMapReference::Always,
            "wubi/config.toml 应带键位映射参考设置"
        );
        let cfg = std::fs::read_to_string(root.join(super::super::CURRENT_FILE)).unwrap();
        assert!(cfg.contains("scheme = wubi"), "{cfg}");
    }

    #[test]
    fn the_current_file_points_at_a_scheme_and_is_rebuilt_when_missing() {
        let root = temp_dir("current");
        write_scheme(&root.join("wubi"), "五笔86");
        let entries = list(&root);

        // 没写 .cfg：取第一个，并把它写进去
        assert_eq!(resolve_current(&root, &entries).as_deref(), Some("wubi"));
        assert_eq!(super::super::read_current(&root).as_deref(), Some("wubi"));

        // 指错了：回到第一个并重建
        std::fs::write(root.join(super::super::CURRENT_FILE), "scheme = 没有这个\n").unwrap();
        assert_eq!(resolve_current(&root, &entries).as_deref(), Some("wubi"));
        assert_eq!(super::super::read_current(&root).as_deref(), Some("wubi"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_current_file_only_keeps_the_scheme() {
        let root = temp_dir("keep");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join(super::super::CURRENT_FILE),
            "# 注释\nscheme = old\nother = 1\nmixture_input = on\n",
        )
        .unwrap();
        write_current(&root, "wubi").unwrap();
        let text = std::fs::read_to_string(root.join(super::super::CURRENT_FILE)).unwrap();
        assert!(!text.contains("other = 1"), "{text}");
        assert!(!text.contains("mixture_input"), "{text}");
        assert!(text.contains("scheme = wubi"), "{text}");
        assert!(!text.contains("scheme = old"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_or_broken_scheme_files_are_reported() {
        let root = temp_dir("broken");
        std::fs::create_dir_all(root.join("bad")).unwrap();
        std::fs::write(
            root.join("bad").join(SCHEME_FILE),
            "[Info]\nName = \"缺版本\"\n",
        )
        .unwrap();
        let entries = list(&root);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].label(), "bad", "读不出来就用目录名兜底");
        assert!(
            entries[0].leaves[0].problems().contains("Version"),
            "{}",
            entries[0].leaves[0].problems()
        );

        // 码表不在：也算读不出来
        let root = temp_dir("no-table");
        let dir = root.join("wubi");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(SCHEME_FILE),
            "[Info]\nName = \"五笔86\"\nVersion = \"1.0\"\n",
        )
        .unwrap();
        let entries = list(&root);
        assert!(
            entries[0].leaves[0].problems().contains("table.tsv"),
            "{}",
            entries[0].leaves[0].problems()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_table_name_and_max_code_length_can_be_written() {
        let root = temp_dir("options");
        let dir = root.join("wubi");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(SCHEME_FILE),
            "[info]\nname = \"五笔86\"\nversion = \"1.0\"\n\n[shape]\ntable = \"custom.tsv\"\nmaxcodelength = 3\n",
        )
        .unwrap();
        std::fs::write(dir.join("custom.tsv"), "abc\t字\t1\nabcd\t太长\t1\n").unwrap();
        let scheme = load(&dir).unwrap();
        assert_eq!(scheme.name, "五笔86", "节名 / 键名大小写不敏感");
        assert_eq!(scheme.max_code_length, 3);
        assert_eq!(scheme.table.len(), 1, "超过 3 位的编码被跳过");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn level_one_is_loaded_with_the_scheme() {
        let root = temp_dir("level-one");
        let dir = root.join("wubi");
        write_scheme(&dir, "五笔86");
        std::fs::write(
            dir.join(SCHEME_FILE),
            "[Info]\nName = \"五笔86\"\nVersion = \"1.0\"\n\n[Shape]\nTable = \"table.tsv\"\nLevelOne = \"level1.tsv\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("level1.tsv"), "g\t一\nf\t地\n").unwrap();
        let scheme = load(&dir).unwrap();
        assert_eq!(scheme.table.level_one('g'), Some("一"));
        assert_eq!(scheme.table.level_one('f'), Some("地"));
        assert_eq!(scheme.table.level_one('a'), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn capabilities_come_from_the_scheme_options_section() {
        let root = temp_dir("capabilities");
        let dir = root.join("wubi");
        write_scheme(&dir, "五笔86");
        std::fs::write(
            dir.join(SCHEME_FILE),
            "[Info]\nName = \"五笔86\"\nVersion = \"1.0\"\n\n[Shape]\nTable = \"table.tsv\"\n\n[options]\nMixtureInput = true\nUniqueCommit = false\nKeyMap = true\nEnglishCorrection = true\nRemainingCodes = true\n",
        )
        .unwrap();
        let scheme = load(&dir).unwrap();
        assert!(scheme.capabilities.mixture_input);
        assert!(!scheme.capabilities.unique_commit);
        assert!(!scheme.capabilities.fifth_key_commit, "没写就是不支持");
        assert!(scheme.capabilities.key_map);
        assert!(scheme.capabilities.english_correction);
        assert!(scheme.capabilities.remaining_codes);

        // 没有 [Options] 的方案：三项都不支持（设置页不显示这些五笔专属开关）
        std::fs::write(
            dir.join(SCHEME_FILE),
            "[Info]\nName = \"五笔86\"\nVersion = \"1.0\"\n\n[Shape]\nTable = \"table.tsv\"\n",
        )
        .unwrap();
        let scheme = load(&dir).unwrap();
        assert!(scheme.capabilities.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn roots_are_loaded_and_turned_into_a_key_map() {
        let root = temp_dir("roots");
        let dir = root.join("wubi");
        write_scheme(&dir, "五笔86");
        std::fs::write(
            dir.join(SCHEME_FILE),
            "[Info]\nName = \"五笔86\"\nVersion = \"1.0\"\n\n[Shape]\nTable = \"table.tsv\"\nRoots = \"roots.tsv\"\n\n[Options]\nKeyMap = true\n",
        )
        .unwrap();
        std::fs::write(dir.join("roots.tsv"), "g\t王 一 五 戋\nf\t土 士\n").unwrap();
        let scheme = load(&dir).unwrap();
        assert_eq!(
            scheme
                .roots
                .get(&'g')
                .map(|roots| roots.join(" "))
                .as_deref(),
            Some("王 一 五 戋")
        );

        // 一级简码放在单元格右上角（`initial`），`z` 不占
        let mut level_one = BTreeMap::new();
        level_one.insert('g', "一".to_owned());
        let layout = shape_key_map_layout(&scheme.roots, &level_one, false);
        assert_eq!(layout.rows.len(), 3);
        assert!(layout.zero_initials.is_empty(), "五笔没有零声母表");
        // 第二排 asdfghjkl：g 在第五格
        assert_eq!(layout.rows[1][4].initial, "一");
        assert!(layout.rows[2][0].initial.is_empty(), "z 没有一级简码");
        assert_eq!(layout.rows[1][4].key, "G");
        assert_eq!(layout.rows[1][4].mapping, "王一五戋");
        // z 是通配键
        assert_eq!(layout.rows[2][0].key, "Z");
        assert_eq!(layout.rows[2][0].mapping, "通配");

        // 一个字根超过 8 个时排成 3 行（每行 4 个）
        let mut many = BTreeMap::new();
        many.insert(
            'g',
            "王 龶 一 五 戋 丰 土 士 二"
                .split(' ')
                .map(str::to_owned)
                .collect(),
        );
        let layout = shape_key_map_layout(&many, &BTreeMap::new(), false);
        let mapping = &layout.rows[1][4].mapping;
        assert_eq!(mapping.lines().count(), 3, "{mapping:?}");
        assert_eq!(mapping.lines().last(), Some("二"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pua_roots_are_read_as_code_points_and_drawn_with_the_root_font() {
        let mut roots = BTreeMap::new();
        let problems = load_pua_roots("g\tE001 E000 U+E005\nf\toops\n", &mut roots);
        assert_eq!(
            roots.get(&'g'),
            Some(&vec![
                '\u{e001}'.to_string(),
                '\u{e000}'.to_string(),
                '\u{e005}'.to_string()
            ])
        );
        // `f` 那行没有可用码位，整行跳过并报出来
        assert!(!problems.is_empty(), "{problems:?}");
        assert!(!roots.contains_key(&'f'));

        let layout = shape_key_map_layout(&roots, &BTreeMap::new(), true);
        assert!(layout.roots_pua, "有字根字体时渲染器要换字族");
        assert_eq!(layout.rows[1][4].mapping, "\u{e001}\u{e000}\u{e005}");
    }

    #[test]
    fn the_shape_options_round_trip_in_config_toml_and_keep_other_keys() {
        let dir = temp_dir("shape-options");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(CONFIG_FILE),
            "# 注释\nmixture_input = false\nother = 1\n",
        )
        .unwrap();

        let options = read_options(&dir);
        assert!(!options.mixture_input, "英文混输缺省关");
        assert!(options.unique_commit, "四码唯一缺省开");
        assert!(options.fifth_key_commit, "第五码顶字缺省开");
        assert!(options.remaining_codes, "剩余编码缺省开");
        assert!(!options.extended_chars, "仓颉扩展区缺省关");
        assert!(!options.cangjie_quick, "仓颉模式缺省标准");
        assert_eq!(options.z_auto_learn_weight, 2000);

        set_option(&dir, "mixture_input", true).unwrap();
        set_option(&dir, "fifth_key_commit", false).unwrap();
        set_option(&dir, "extended_chars", true).unwrap();
        set_cangjie_mode(&dir, true).unwrap();
        set_z_auto_learn_weight(&dir, 1234).unwrap();
        set_key_map_reference(&dir, super::super::KeyMapReference::Always).unwrap();
        let hotkey = super::super::KeyMapHotkey {
            modifiers: super::super::KeyMapModifiers::CtrlAlt,
            key: super::super::KeyMapKey::F9,
        };
        set_key_map_hotkey(&dir, hotkey).unwrap();
        let options = read_options(&dir);
        assert!(options.mixture_input);
        assert!(options.unique_commit);
        assert!(!options.fifth_key_commit);
        assert!(options.extended_chars);
        assert!(options.cangjie_quick);
        assert_eq!(options.z_auto_learn_weight, 1234);
        assert_eq!(
            read_key_map_reference(&dir),
            super::super::KeyMapReference::Always
        );
        assert_eq!(read_key_map_hotkey(&dir), hotkey);

        let text = std::fs::read_to_string(dir.join(CONFIG_FILE)).unwrap();
        assert!(text.contains("other = 1"), "{text}");
        assert!(text.contains("mixture_input = true"), "{text}");
        assert!(text.contains("fifth_key_commit = false"), "{text}");
        assert!(text.contains("extended_chars = true"), "{text}");
        assert!(text.contains("mode = \"quick\""), "{text}");
        assert!(text.contains("z_auto_learn_weight = 1234"), "{text}");
        assert!(text.contains("key_map_reference = \"always\""), "{text}");
        assert!(text.contains("key_map_hotkey = \"ctrl+alt+f9\""), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scheme_config_files_are_independent() {
        let root = temp_dir("independent-config");
        let wubi = root.join("wubi");
        let cangjie = root.join("cangjie");
        std::fs::create_dir_all(&wubi).unwrap();
        std::fs::create_dir_all(&cangjie).unwrap();
        std::fs::write(
            wubi.join(CONFIG_FILE),
            "z_auto_learn = true\nz_auto_learn_weight = 1111\n",
        )
        .unwrap();
        std::fs::write(
            cangjie.join(CONFIG_FILE),
            "mode = \"quick\"\nextended_chars = true\nz_auto_learn = false\nz_auto_learn_weight = 2222\n",
        )
        .unwrap();

        let wubi_options = read_options(&wubi);
        let cangjie_options = read_options(&cangjie);
        assert!(wubi_options.z_auto_learn);
        assert_eq!(wubi_options.z_auto_learn_weight, 1111);
        assert!(!wubi_options.cangjie_quick);
        assert!(!cangjie_options.z_auto_learn);
        assert_eq!(cangjie_options.z_auto_learn_weight, 2222);
        assert!(cangjie_options.cangjie_quick);
        assert!(cangjie_options.extended_chars);

        set_option(&cangjie, KEY_Z_AUTO_LEARN, true).unwrap();
        set_z_auto_learn_weight(&cangjie, 3333).unwrap();
        let cangjie_after = read_options(&cangjie);
        assert!(cangjie_after.z_auto_learn);
        assert_eq!(cangjie_after.z_auto_learn_weight, 3333);
        assert!(cangjie_after.cangjie_quick, "写其它键不改模式");
        let wubi_after = read_options(&wubi);
        assert!(wubi_after.z_auto_learn, "仓颉开关不动五笔");
        assert_eq!(wubi_after.z_auto_learn_weight, 1111);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shengbi_children_are_grouped_under_one_entry() {
        let root = temp_dir("group");
        write_scheme(&root.join("wubi"), "五笔86");
        let group = root.join("shengbi");
        write_scheme(&group.join("shengbi-feidan"), "声笔飞单");
        write_scheme(&group.join("shengbi-feitian"), "声笔飞天");
        std::fs::write(
            group.join(CONFIG_FILE),
            "name = \"声笔输入\"\nscheme = \"shengbi-feidan\"\n",
        )
        .unwrap();

        let entries = list(&root);
        let ids: Vec<&str> = entries.iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(ids, ["shengbi", "wubi"]);
        let shengbi = &entries[0];
        assert!(shengbi.grouped);
        assert_eq!(shengbi.label(), "声笔输入");
        let leaf_ids: Vec<&str> = shengbi.leaves.iter().map(|leaf| leaf.id.as_str()).collect();
        assert_eq!(leaf_ids, ["shengbi-feidan", "shengbi-feitian"]);
        assert_eq!(
            resolve_leaf_current(&shengbi.dir, shengbi).as_deref(),
            Some("shengbi-feidan")
        );
        assert_eq!(current_paths_in(&root).unwrap().leaf_id, "shengbi-feidan");

        set_leaf_current(&shengbi.dir, "shengbi-feitian").unwrap();
        assert_eq!(
            config_string(&shengbi.dir, KEY_SCHEME).as_deref(),
            Some("shengbi-feitian")
        );
        assert_eq!(current_paths_in(&root).unwrap().leaf_id, "shengbi-feitian");
        let text = std::fs::read_to_string(group.join(CONFIG_FILE)).unwrap();
        assert!(text.contains("name = \"声笔输入\""), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_layout_is_moved_and_old_options_are_moved_to_wubi_config() {
        let root = temp_dir("legacy");
        write_scheme(&root.join("wubi"), "五笔86");
        write_scheme(&root.join("shengbi-feidan"), "声笔飞单");
        write_scheme(&root.join("shengbi-feitian"), "声笔飞天");
        std::fs::write(
            root.join(super::super::CURRENT_FILE),
            "scheme = shengbi-feidan\nmixture_input = on\nunique_commit = off\nfifth_key_commit = on\nkey_map_reference = hotkey\n",
        )
        .unwrap();

        let entries = list(&root);
        assert!(root.join("shengbi/shengbi-feidan").is_dir());
        assert!(root.join("shengbi/shengbi-feitian").is_dir());
        assert!(!root.join("shengbi-feidan").exists());
        assert_eq!(entries.len(), 2);
        assert_eq!(
            super::super::read_current(&root).as_deref(),
            Some("shengbi")
        );
        assert_eq!(
            config_string(&root.join("shengbi"), KEY_SCHEME).as_deref(),
            Some("shengbi-feidan")
        );
        let cfg = std::fs::read_to_string(root.join(super::super::CURRENT_FILE)).unwrap();
        assert!(!cfg.contains("mixture_input"), "{cfg}");
        assert!(cfg.contains("scheme = shengbi"), "{cfg}");

        let options = read_options(&root.join("wubi"));
        assert!(options.mixture_input);
        assert!(!options.unique_commit);
        assert_eq!(
            read_key_map_reference(&root.join("wubi")),
            super::super::KeyMapReference::Hotkey
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_banks_are_merged_when_the_new_directory_already_exists() {
        let root = temp_dir("legacy-banks");
        write_scheme(&root.join("shengbi/shengbi-feidan"), "声笔飞单");
        write_scheme(&root.join("shengbi-feidan"), "声笔飞单");
        let old_banks = banks_dir(&root.join("shengbi-feidan"));
        std::fs::create_dir_all(&old_banks).unwrap();
        std::fs::write(old_banks.join("导入.tsv"), "aa\t词\t10\n").unwrap();

        let _ = list(&root);
        assert!(
            root.join("shengbi/shengbi-feidan/banks/导入.tsv").is_file(),
            "升级安装后旧目录里的导入词库要搬进新目录"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
