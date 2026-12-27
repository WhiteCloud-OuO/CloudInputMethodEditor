//! MCP Server 的安装目录 / 用户目录定位，以及与正在运行的输入法服务的少量交互。

mod ipc;
mod user_word_error;

use std::path::{Path, PathBuf};

use cloudime_platform::protocol::DEFAULT_PIPE_NAME;
use cloudime_platform::{Config, PhraseStore, WordBank};

pub use user_word_error::UserWordError;

/// 当前进程操作的一组目录与管道名；命令行参数可覆盖，测试用临时目录。
#[derive(Debug, Clone)]
pub struct Workspace {
    /// 随包根（安装目录）：其下有 `WordBank\`、`InputSchemes\`、`Phrases\`、`LocalDictionary\`。
    pub root: PathBuf,

    /// 用户数据目录 `%APPDATA%\CloudIME`：配置文件与用户主题在这里。
    pub user_dir: PathBuf,

    /// 用户下载的本地词典目录 `%LOCALAPPDATA%\CloudIME\LocalDictionary`。
    pub local_dictionary_dir: PathBuf,

    /// 第三方词库目录（缺省 `root\WordBank`，`--word-bank` 可覆盖）。
    pub word_bank_dir: PathBuf,

    /// 正在运行的输入法服务命名管道名。
    pub pipe_name: String,
}

impl Workspace {
    /// 按显式覆盖值或缺省环境变量定位所有目录。
    pub fn resolve(
        root: Option<PathBuf>,
        user_dir: Option<PathBuf>,
        local_dictionary_dir: Option<PathBuf>,
        word_bank_dir: Option<PathBuf>,
        pipe_name: Option<String>,
    ) -> Self {
        let user_dir = user_dir
            .or_else(cloudime_platform::dirs::user_dir)
            .or_else(|| {
                cloudime_platform::dirs::config_path()
                    .and_then(|path| path.parent().map(Path::to_path_buf))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        let root = root
            .or_else(cloudime_platform::resources::bundled_root)
            .unwrap_or_else(|| user_dir.clone());
        let local_dictionary_dir = local_dictionary_dir
            .or_else(cloudime_platform::dirs::local_dictionary_dir)
            .unwrap_or_else(|| user_dir.join("LocalDictionary"));
        let word_bank_dir = word_bank_dir.unwrap_or_else(|| root.join("WordBank"));
        let pipe_name = pipe_name.unwrap_or_else(|| DEFAULT_PIPE_NAME.to_owned());
        Self {
            root,
            user_dir,
            local_dictionary_dir,
            word_bank_dir,
            pipe_name,
        }
    }

    /// `config.toml` 的路径。
    pub fn config_path(&self) -> PathBuf {
        self.user_dir.join("config.toml")
    }

    /// 双键拼音方案目录。
    pub fn double_keys_dir(&self) -> PathBuf {
        self.root.join("InputSchemes").join("DoubleKeysPinyin")
    }

    /// 形码方案目录。
    pub fn shape_code_dir(&self) -> PathBuf {
        self.root.join("InputSchemes").join("ShapeCode")
    }

    /// 短语库。
    pub fn phrase_store(&self) -> PhraseStore {
        PhraseStore::locate(&self.root)
    }

    /// 词库目录。
    pub fn word_bank(&self) -> WordBank {
        WordBank {
            dir: self.word_bank_dir.clone(),
        }
    }

    /// 用户自造词库的路径（按 `[word_bank] user_file` 解析）。
    pub fn user_word_path(&self, config: &Config) -> PathBuf {
        WordBank::locate(&self.root).user_file(&config.word_bank)
    }

    /// 读配置；解析失败返回原因。
    pub fn load_config(&self) -> Result<Config, String> {
        Config::load(&self.config_path()).map_err(|error| format!("读取配置失败：{error}"))
    }

    /// 把 `[input] input_schemes` 原样再写一次，触发 Server 的配置热加载重读方案文件。
    pub fn touch_input_scheme(&self) -> Result<(), String> {
        let config = self.load_config()?;
        Config::set_value(
            &self.config_path(),
            "input",
            "input_schemes",
            config.input.input_schemes.key(),
        )
        .map_err(|error| format!("写配置失败：{error}"))
    }

    /// 请正在跑的 Server 把学习数据（尤其用户自造词库）落盘；服务没在跑时忽略。
    pub fn flush_learning(&self) {
        ipc::flush_learning_on(&self.pipe_name);
    }

    /// 请正在跑的 Server 重启；服务没在跑或连不上时返回原因。
    pub fn restart_server(&self) -> Result<(), String> {
        ipc::restart_on(&self.pipe_name)
    }

    /// 经 IPC 改 / 删一条用户自造词。
    pub fn user_word(&self, text: &str, weight: Option<f64>) -> Result<(), UserWordError> {
        ipc::user_word_on(&self.pipe_name, text, weight)
    }
}

/// 配置备份用的目录约定（与 [`cloudime_backup::Paths`] 对齐）。
pub fn backup_paths(workspace: &Workspace) -> cloudime_backup::Paths {
    cloudime_backup::Paths {
        root: workspace.root.clone(),
        user_dir: workspace.user_dir.clone(),
        local_dictionary_dir: workspace.local_dictionary_dir.clone(),
    }
}
