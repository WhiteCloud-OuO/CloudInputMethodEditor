//! 平台层共用的、与具体窗口系统无关的部分：配置文件，以及将来 Core 与壳之间的协议类型。
//!
//! 这里的类型必须可序列化：Windows 上 Core 在独立 Server 进程，同一套类型两边都用。

mod config;
pub mod dirs;
mod error;
pub mod input_schemes;
pub mod logs;
pub mod migrate;
pub mod phrase;
pub mod protocol;
pub mod resources;
pub mod smart_symbol;
mod theme;
pub mod word_bank;

pub use theme::{
    BarTheme, CandidateTheme, DEFAULT_THEME_FILE, THEMES_DIR, ThemeColor, ThemeEntry, ThemeError,
    ThemeFile, TipTheme, find_theme, list_themes, theme_dirs,
};

pub use config::{
    CONFIG_VERSION, CandidateConfig, Config, DEFAULT_CANDIDATE_BOX_MINIMUM_WIDTH,
    DEFAULT_CURR_THEME, DEFAULT_FAMILY, DEFAULT_HOST_DRAWN_CANDIDATES, DEFAULT_IN_PROCESS_PROGRAMS,
    DEFAULT_PUNCTUATION_MAPPING, DEFAULT_SENTENCE_DELAY_MS, DEFAULT_USER_WORD_BANK_FILE,
    DEFAULT_ZHIYI_THREADS, DebuggingConfig, FontChoice, GeneralConfig, InputConfig, InputScheme,
    ItemNumberStyle, LayoutMode, LocalModelMode, LogLevel, MAX_ASSOCIATION_COUNTS,
    MAX_CANDIDATE_COUNT, MAX_NEED_TIMES, MAX_PAGE_SIZE, MAX_ZHIYI_THREADS, MIN_ASSOCIATION_COUNTS,
    MIN_CANDIDATE_COUNT, MIN_NEED_TIMES, MIN_ZHIYI_THREADS, MO_HU_YIN_BITS, MouseWordSelection,
    PAIRWISE_COMPLETION_BITS, PUNCTUATION_MAPPING_BITS, PhraseConfig, PreeditMode, PunctuationMode,
    SENTENCE_DELAY_STEP_MS, SENTENCE_DELAY_STEPS, SimpTrad, StatusTipMode, SwitchKey, SwitchKeys,
    SwitchShiftSide, ThemeConfig, TranslateConfig, UpdateChannel, UpdateConfig, WordBankConfig,
    ZhiyiTier, combination_modifiers_help, combination_name, fuzzy_bits, is_reserved_combination,
    key_display_name, pair_bit, pair_open, pairwise_completion, parse_combination_modifiers,
    parse_key_combination, parse_key_name,
};
pub use error::ConfigError;
pub use migrate::Migration;
pub use phrase::{PhraseError, PhraseStore};
pub use word_bank::{WORD_BANK_DIR, WordBank, WordBankFile};
