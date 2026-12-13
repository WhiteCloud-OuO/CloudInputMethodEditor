use std::path::PathBuf;

use cloudime_platform::WordBank;

use super::LanguageModelFiles;

/// 装配要用的数据文件。除词库外都可选：缺哪个就少哪个功能。
pub struct AssemblySpec {
    /// 主词库 `WordBank\Dict.db`（中文 + 英文合一份）；也可以是旧格式 `.db` 或 TSV。
    pub dict: PathBuf,

    /// 语言模型；没有就退化成一元词频整句。
    pub language_model: Option<LanguageModelFiles>,

    /// 车牌对照表 `data/plates.qj`；没有就少 `@` 车牌候选。
    pub plates: Option<PathBuf>,

    /// 英文误拼表 `data/generated/english-typos.tsv`；没有就只剩精确词与前缀补全。
    pub typos: Option<PathBuf>,

    /// 中文音节纠错表 `data/proofreading/中文音节纠错.tsv`；没有就不做音节纠错。
    pub proofreading: Option<PathBuf>,

    /// 取名用的姓氏 / 名字表（安装目录 `data\` 下两份 TSV）；缺一个就都不装。
    pub names: Option<NameFiles>,

    /// 词库目录（WordBank）：用户导入的附加词库从它读，主词库那一份跳过。
    pub word_bank: Option<WordBank>,

    /// 用户数据目录（`%APPDATA%\CloudIME`）；没有就都只在内存。
    pub user_dir: Option<PathBuf>,

    /// 用户自造词库路径（`[word_bank] user_file` 解析结果）；没有时退回与词频文件同目录。
    pub user_word_bank: Option<PathBuf>,

    /// 当前形码方案的学习用户词文件（`WordBank\ShapeCode\<方案>\user-words.tsv`）；
    /// 不是形码模式时 `None`（退回旧布局：与词频文件同目录的 `user-shape-words.tsv`）。
    pub shape_words: Option<PathBuf>,

    /// 是否写输入日志（`[general] input_log`）。
    pub input_log: bool,

    /// 启动时是否读入稀有组（`[word_bank] rare_items`）。关着时只装普通组，
    /// 配置热加载打开开关后再用 [`cloudime_dictionary::DictDb::rare_from_path`] 按需加载。
    pub load_rare: bool,
}

impl AssemblySpec {
    pub fn new(dict: impl Into<PathBuf>) -> Self {
        Self {
            dict: dict.into(),
            language_model: None,
            plates: None,
            typos: None,
            proofreading: None,
            names: None,
            word_bank: None,
            user_dir: None,
            user_word_bank: None,
            shape_words: None,
            input_log: false,
            load_rare: true,
        }
    }
}

/// 取名用的两份 TSV（安装目录 `data\姓氏大全.tsv`、`data\名字大全.tsv`）。
#[derive(Debug, Clone)]
pub struct NameFiles {
    /// 姓氏表：汉字、拼音、排名。
    pub surnames: PathBuf,

    /// 名字表：汉字、拼音。
    pub names: PathBuf,
}
