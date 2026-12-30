//! `[input]` 分节：输入相关的开关（简拼、模糊音、简繁、中英混输、标点与符号映射、成对补全）。

use cloudime_core::FuzzyRules;
use cloudime_core::punctuation::Mapping;
use serde::{Deserialize, Serialize};

/// 状态切换提示（`[input] show_status_change_tip`）：关闭 / 只显示被切换的那一项 / 四项全部显示。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusTipMode {
    /// 关闭（缺省）。
    #[default]
    Off,

    /// 只显示被切换的那一项：按下 Shift 只弹中 / 英这颗，别的三项不出现。
    Switched,

    /// 四项状态全部显示（这一项以前是布尔开关，`true` 就是这个效果）。
    All,
}

impl StatusTipMode {
    /// 界面上从左到右的顺序。
    pub const ALL: [Self; 3] = [Self::Off, Self::Switched, Self::All];

    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Switched => "switched",
            Self::All => "all",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "关闭",
            Self::Switched => "仅切换项",
            Self::All => "全部状态",
        }
    }
}

/// 中 / 英切换用哪一侧 Shift（`[input] switch_shift_side`）：左 / 右 / 两侧（缺省）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SwitchShiftSide {
    /// 只认左 Shift。
    Left,

    /// 只认右 Shift。
    Right,

    /// 左右两侧 Shift 都认（缺省，与改动前的行为一致）。
    #[default]
    Both,
}

impl SwitchShiftSide {
    /// 界面上按这个顺序排（左 / 右 / 两侧）。
    pub const ALL: [Self; 3] = [Self::Left, Self::Right, Self::Both];

    /// 配置文件里的写法。
    pub fn key(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Both => "both",
        }
    }

    /// 设置页单选项上的名字。
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "左 Shift",
            Self::Right => "右 Shift",
            Self::Both => "两侧 Shift",
        }
    }

    /// 提示 / 日志里写快捷键的名字；两侧缺省仍写「Shift」，与原来的提示一致。
    pub fn shift_label(self) -> &'static str {
        match self {
            Self::Left => "左 Shift",
            Self::Right => "右 Shift",
            Self::Both => "Shift",
        }
    }
}

/// 老配置里这一项是 `true` / `false`（`true` = 全部状态），配置文件手写字符串也认。
impl<'de> Deserialize<'de> for StatusTipMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct ModeVisitor;

        impl serde::de::Visitor<'_> for ModeVisitor {
            type Value = StatusTipMode;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("true / false 或 \"off\" / \"switched\" / \"all\"")
            }

            fn visit_bool<E: serde::de::Error>(self, on: bool) -> Result<Self::Value, E> {
                Ok(if on {
                    StatusTipMode::All
                } else {
                    StatusTipMode::Off
                })
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                match value {
                    "off" => Ok(StatusTipMode::Off),
                    "switched" => Ok(StatusTipMode::Switched),
                    "all" => Ok(StatusTipMode::All),
                    other => Err(E::unknown_variant(other, &["off", "switched", "all"])),
                }
            }
        }

        deserializer.deserialize_any(ModeVisitor)
    }
}

/// 模糊音各位（`mo_hu_yin_list` 是勾选项数值的和）：**一位一条规则**，按界面顺序 2^0…2^11。
pub const MO_HU_YIN_ZH_Z: u32 = 1 << 0; // zh/z
pub const MO_HU_YIN_CH_C: u32 = 1 << 1; // ch/c
pub const MO_HU_YIN_SH_S: u32 = 1 << 2; // sh/s
pub const MO_HU_YIN_R_L: u32 = 1 << 3; // r/l
pub const MO_HU_YIN_N_L: u32 = 1 << 4; // n/l
pub const MO_HU_YIN_F_H: u32 = 1 << 5; // f/h
pub const MO_HU_YIN_U_V: u32 = 1 << 6; // u/ü
pub const MO_HU_YIN_UO_O: u32 = 1 << 7; // uo/o
pub const MO_HU_YIN_AN_ANG: u32 = 1 << 8; // an/ang
pub const MO_HU_YIN_EN_ENG: u32 = 1 << 9; // en/eng
pub const MO_HU_YIN_IN_ING: u32 = 1 << 10; // in/ing
pub const MO_HU_YIN_WANG_HUANG: u32 = 1 << 11; // wang/huang

/// 模糊音全部可选位，按界面顺序。
pub const MO_HU_YIN_BITS: [(u32, &str); 12] = [
    (MO_HU_YIN_ZH_Z, "zh/z"),
    (MO_HU_YIN_CH_C, "ch/c"),
    (MO_HU_YIN_SH_S, "sh/s"),
    (MO_HU_YIN_R_L, "r/l"),
    (MO_HU_YIN_N_L, "n/l"),
    (MO_HU_YIN_F_H, "f/h"),
    (MO_HU_YIN_U_V, "u/ü"),
    (MO_HU_YIN_UO_O, "uo/o"),
    (MO_HU_YIN_AN_ANG, "an/ang"),
    (MO_HU_YIN_EN_ENG, "en/eng"),
    (MO_HU_YIN_IN_ING, "in/ing"),
    (MO_HU_YIN_WANG_HUANG, "wang/huang"),
];

/// 成对补全各位（`punctuation_marks_pairwise_completion` 是勾选项数值的和），按界面顺序。
/// 位号连续按 2 的幂排列，与界面上的第几项一一对应。
pub const PAIRWISE_COMPLETION_BITS: [(u32, &str, char, char); 10] = [
    (1, "()", '(', ')'),
    (2, "[]", '[', ']'),
    (4, "{}", '{', '}'),
    (8, "\"\"", '"', '"'),
    (16, "（）", '（', '）'),
    (32, "【】", '【', '】'),
    (64, "｛｝", '｛', '｝'),
    (128, "《》", '《', '》'),
    (256, "“”", '“', '”'),
    (512, "‘’", '‘', '’'),
];

/// `open` 在 `mask` 里开了成对补全时，补上的右半边。
pub fn pairwise_completion(mask: u32, open: char) -> Option<char> {
    PAIRWISE_COMPLETION_BITS
        .iter()
        .find(|(bit, _, opening, _)| mask & *bit != 0 && *opening == open)
        .map(|(_, _, _, close)| *close)
}

/// `close` 是某对成对补全的右半边时，对应的左半边。智能引号这类标点是**交替**给出收符号的
/// （`"` 第一次给 `“`、第二次给 `”`），配成对时要靠它把收符号换回开符号。
pub fn pair_open(mask: u32, close: char) -> Option<char> {
    PAIRWISE_COMPLETION_BITS
        .iter()
        .find(|(bit, _, _, closing)| mask & *bit != 0 && *closing == close)
        .map(|(_, _, opening, _)| *opening)
}

/// `(`、`（` 这类左符号对应的位；不在表里返回 `None`。
pub fn pair_bit(open: char) -> Option<u32> {
    PAIRWISE_COMPLETION_BITS
        .iter()
        .find(|(_, _, opening, _)| *opening == open)
        .map(|(bit, ..)| *bit)
}

/// 中文模式符号映射各位（`punctuation_marks_mapping` 是勾选项数值的和），按界面顺序。
/// 只做**单键**替换：敲下来的是这个字符（`{kp}` 前缀 = 小键盘），就直接换成右边那个上屏。
/// 老配置里的 `~=`、`!=`、`<=`、`>=` 这类两键规则已下线（真机上总是失效），不再支持。
pub const PUNCTUATION_MAPPING_BITS: [(u32, &str, &str); 5] = [
    (1, "/", "、"),
    (2, "{kp}/", "÷"),
    (4, "{kp}*", "×"),
    (8, "~", "～"),
    (16, "·", "`"),
];

/// 符号映射的缺省位图。**缺省全关**（新的装机默认值）：要哪几项在「设置 → 输入 → 中文模式下符号映射」里勾。
pub const DEFAULT_PUNCTUATION_MAPPING: u32 = 0;

/// 简体 / 繁体输出。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SimpTrad {
    /// 简体中文（缺省）。
    #[default]
    Simplified,

    /// 繁體中文。
    Traditional,
}

impl SimpTrad {
    /// 界面上按这个顺序排，顺序与配置里的取值无关。
    pub const ALL: [Self; 2] = [Self::Simplified, Self::Traditional];

    pub fn key(self) -> &'static str {
        match self {
            Self::Simplified => "simplified",
            Self::Traditional => "traditional",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Simplified => "简体中文",
            Self::Traditional => "繁體中文",
        }
    }
}

/// 中文 / 西文标点：中文模式输出中文全角标点，西文模式输出半角标点。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PunctuationMode {
    /// 跟随中文 / 英文模式：中文用中文标点、英文用西文标点（缺省）。
    #[default]
    Follow,

    /// 一律中文标点（全角）。
    Chinese,

    /// 一律西文标点（半角）。
    Western,
}

impl<'de> Deserialize<'de> for PunctuationMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        match value.trim().to_ascii_lowercase().as_str() {
            "follow" => Ok(Self::Follow),
            // `full` / `half` 是旧配置里的取值，读老配置时兼容。
            "chinese" | "full" => Ok(Self::Chinese),
            "western" | "half" => Ok(Self::Western),
            other => Err(serde::de::Error::unknown_variant(
                other,
                &["follow", "chinese", "western"],
            )),
        }
    }
}

impl PunctuationMode {
    /// 界面上按这个顺序排。
    pub const ALL: [Self; 3] = [Self::Follow, Self::Chinese, Self::Western];

    pub fn key(self) -> &'static str {
        match self {
            Self::Follow => "follow",
            Self::Chinese => "chinese",
            Self::Western => "western",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Follow => "跟随中文 / 英文模式",
            Self::Chinese => "中文标点",
            Self::Western => "西文标点",
        }
    }

    /// `english` 是当前模式；「跟随」时中文用中文标点（全角）、英文用西文标点（半角）。
    pub fn full_width(self, english: bool) -> bool {
        match self {
            Self::Follow => !english,
            Self::Chinese => true,
            Self::Western => false,
        }
    }
}

/// 输入方案。
///
/// 全键拼音、双键拼音、形码输入（五笔 86）各一套；形码的方案文件与码表见
/// `docs/design/shape-code.md`（`InputSchemes\ShapeCode\<方案>`），设置页那块面板还没做。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputScheme {
    /// 全拼：一个音节按字母一个个敲（`yunduo` → 云朵）—— 缺省。
    #[default]
    FullPinyin,

    /// 双键拼音：每个音节固定两键。
    DualKeyPinyin,

    /// 形码输入：按字形拆分的编码。
    ShapeCode,
}

impl InputScheme {
    /// 界面上按这个顺序排（顺序与配置里的取值无关）。
    pub const ALL: [Self; 3] = [Self::FullPinyin, Self::DualKeyPinyin, Self::ShapeCode];

    /// 配置文件里的写法。
    pub fn key(self) -> &'static str {
        match self {
            Self::FullPinyin => "full_pinyin",
            Self::DualKeyPinyin => "dual_key_pinyin",
            Self::ShapeCode => "shape_code",
        }
    }

    /// 界面上的名字。
    pub fn label(self) -> &'static str {
        match self {
            Self::FullPinyin => "全键拼音",
            Self::DualKeyPinyin => "双键拼音",
            Self::ShapeCode => "形码输入",
        }
    }
}

/// `[input]` 分节。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputConfig {
    /// 输入方案：全拼 / 双键拼音 / 形码输入。
    pub input_schemes: InputScheme,

    /// 双键拼音下**显示原始输入按键**（缺省开）：拼音行显示敲的按键（`ypdo`）、
    /// 未选候选回车也上屏原始按键；关掉则显示 / 上屏展开后的完整拼音（`yun'duo`）。
    pub show_raw_input: bool,

    /// 使用简拼：`yd` 也能出「云朵」，不必打全 `yunduo`。关掉只认完整音节。
    pub use_jian_pin: bool,

    /// 中 / 英切换用哪一侧 Shift：left 左 / right 右 / both 两侧（缺省）。
    pub switch_shift_side: SwitchShiftSide,

    /// 模糊音列表：见 [`MO_HU_YIN_BITS`]，勾选项数值累加。
    pub mo_hu_yin_list: u32,

    /// 简 / 繁输出。
    pub simp_trad_chinese_chars_toggle: SimpTrad,

    /// 中英混合输入：中文模式下也出英文词与英文补全（`KALAOK` → 卡拉OK / `hello` → hello）。
    pub mixture_input: bool,

    /// 英文单词之间智能插入空格：中英文混合输入开启时，上屏纯英文单词若光标前一个字符是英文字母，
    /// 先补一个半角空格再上屏（`hello|` 选 `world` → `hello world`）。缺省开。
    pub smart_space_between_english_words: bool,

    /// 英文拼写纠错的档位：关闭 / 基本 / 强化。缺省关闭。
    pub english_correction: cloudime_core::english::EnglishCorrection,

    /// 中文 / 西文标点：follow 跟随中文 / 英文模式 / chinese 一律中文标点 / western 一律西文标点。
    pub chinese_western_punctuation_marks_toggle: PunctuationMode,

    /// 旧配置里的键（`full_half_punctuation_marks_toggle`）：只读兼容，不再写回。
    #[serde(
        default,
        rename = "full_half_punctuation_marks_toggle",
        skip_serializing
    )]
    legacy_full_half_punctuation_marks_toggle: Option<PunctuationMode>,

    /// 智能符号：中文模式下没在组句时，空格按光标前一个字换成标点
    /// （单个空格出逗号；1 秒内连按两个空格按前一个字换成 `？` / `！` / `——` / `。`，`说` 后出 `：“`）。
    /// 缺省关（新用户与老配置都按关处理）。
    pub smart_symbols: bool,

    /// 中文模式下的符号映射：见 [`PUNCTUATION_MAPPING_BITS`]，勾选项数值累加。
    /// 只认表里这 5 项固定映射，配置文件里改不出别的花样。
    /// 缺省来自 [`InputConfig::default`]（结构体级的 `#[serde(default)]`）；这里只负责读到老的表时别报错。
    #[serde(deserialize_with = "punctuation_mapping_flags")]
    pub punctuation_marks_mapping: u32,

    /// 符号成对补全：见 [`PAIRWISE_COMPLETION_BITS`]，勾选项数值累加；0 为关闭（缺省）。
    pub punctuation_marks_pairwise_completion: u32,

    /// 数字后标点符号使用半角：`23:06`、`2.36`、`25+9` 里的标点保持半角。
    pub use_half_wide_punctuation_marks_after_digital: bool,

    /// 逐字输入模式时造词：只要这段组句里有字是在逐字输入模式下选的，上屏前把整段收进用户词库。
    /// 缺省关。
    pub character_input_word: bool,

    /// 在中文和英文 / 数字之间插入空格：仅中文输入时有效，如「感谢Panic大佬」上屏成「感谢 Panic 大佬」。
    /// 缺省关。
    pub smart_space_between_chinese_and_western: bool,

    /// 状态切换提示（中 / 英、Caps Lock、全 / 半角字符、中文 / 西文标点、简 / 繁变化时，在输入光标附近
    /// 弹一个停留 1 秒的提示条）：关闭 / 只显示被切换的那一项 / 四项全部显示。
    /// 老配置里这一项是 `true` / `false`，[`StatusTipMode`] 的反序列化仍认（`true` = 全部状态）。
    pub show_status_change_tip: StatusTipMode,

    /// 候选窗口显示时把 Caps Lock 临时当退格用（不切换大写锁定）。缺省关。
    pub caps_lock_as_backspace: bool,

    /// V 模式的时间 / 现在候选是否带秒数（`sj` / `xz`）。缺省关。
    pub v_mode_time_seconds: bool,

    /// V 模式 `#` 人名输入：完整人名上屏时收进用户自造词库。缺省开。
    pub v_mode_name_word: bool,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            input_schemes: InputScheme::FullPinyin,
            show_raw_input: true,
            use_jian_pin: true,
            switch_shift_side: SwitchShiftSide::Both,
            mo_hu_yin_list: 0,
            simp_trad_chinese_chars_toggle: SimpTrad::Simplified,
            mixture_input: true,
            smart_space_between_english_words: true,
            english_correction: cloudime_core::english::EnglishCorrection::Off,
            chinese_western_punctuation_marks_toggle: PunctuationMode::Follow,
            legacy_full_half_punctuation_marks_toggle: None,
            smart_symbols: false,
            punctuation_marks_mapping: DEFAULT_PUNCTUATION_MAPPING,
            punctuation_marks_pairwise_completion: 0,
            use_half_wide_punctuation_marks_after_digital: true,
            character_input_word: false,
            smart_space_between_chinese_and_western: false,
            show_status_change_tip: StatusTipMode::Off,
            caps_lock_as_backspace: false,
            v_mode_time_seconds: false,
            v_mode_name_word: true,
        }
    }
}

impl InputConfig {
    /// 生效的中文 / 西文标点模式：新键优先；新键没写（或仍是缺省 follow）时兼容旧键的值。
    pub fn punctuation_mode(&self) -> PunctuationMode {
        if self.chinese_western_punctuation_marks_toggle != PunctuationMode::Follow {
            return self.chinese_western_punctuation_marks_toggle;
        }
        self.legacy_full_half_punctuation_marks_toggle
            .unwrap_or(self.chinese_western_punctuation_marks_toggle)
    }
}

/// 老配置里 `punctuation_marks_mapping` 是「键 = 文本」的表（还带 `~=` 这类两键规则）。
/// 表已下线、改成一个位图：读到表就退回缺省位图，别让整份配置解析失败（用户在设置页重新勾即可）。
fn punctuation_mapping_flags<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(<u32 as Deserialize>::deserialize(deserializer).unwrap_or(DEFAULT_PUNCTUATION_MAPPING))
}

/// Core 的模糊音规则 → 位图（CLI 的 `--fuzzy` 按规则名开完之后回写配置用）。一位一条，与界面一一对应。
pub fn fuzzy_bits(rules: &FuzzyRules) -> u32 {
    let mut bits = 0;
    for (on, bit) in [
        (rules.z_zh, MO_HU_YIN_ZH_Z),
        (rules.c_ch, MO_HU_YIN_CH_C),
        (rules.s_sh, MO_HU_YIN_SH_S),
        (rules.l_r, MO_HU_YIN_R_L),
        (rules.n_l, MO_HU_YIN_N_L),
        (rules.f_h, MO_HU_YIN_F_H),
        (rules.u_v, MO_HU_YIN_U_V),
        (rules.uo_o, MO_HU_YIN_UO_O),
        (rules.an_ang, MO_HU_YIN_AN_ANG),
        (rules.en_eng, MO_HU_YIN_EN_ENG),
        (rules.in_ing, MO_HU_YIN_IN_ING),
        (rules.wang_huang, MO_HU_YIN_WANG_HUANG),
    ] {
        if on {
            bits |= bit;
        }
    }
    bits
}

impl InputConfig {
    /// 模糊音位图 → Core 的模糊音规则。
    pub fn fuzzy_rules(&self) -> FuzzyRules {
        let bit = |mask: u32| self.mo_hu_yin_list & mask != 0;
        FuzzyRules {
            z_zh: bit(MO_HU_YIN_ZH_Z),
            c_ch: bit(MO_HU_YIN_CH_C),
            s_sh: bit(MO_HU_YIN_SH_S),
            l_r: bit(MO_HU_YIN_R_L),
            n_l: bit(MO_HU_YIN_N_L),
            f_h: bit(MO_HU_YIN_F_H),
            u_v: bit(MO_HU_YIN_U_V),
            uo_o: bit(MO_HU_YIN_UO_O),
            an_ang: bit(MO_HU_YIN_AN_ANG),
            en_eng: bit(MO_HU_YIN_EN_ENG),
            in_ing: bit(MO_HU_YIN_IN_ING),
            wang_huang: bit(MO_HU_YIN_WANG_HUANG),
        }
    }

    /// 配置的符号映射位图 → Core 的映射表（只取勾上的那几项固定单键映射）。
    pub fn punctuation_mapping(&self) -> Mapping {
        Mapping::from_pairs(
            PUNCTUATION_MAPPING_BITS
                .iter()
                .filter(|(bit, ..)| self.punctuation_marks_mapping & *bit != 0)
                .map(|(_, key, text)| (*key, *text)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_schemes_round_trip_through_their_keys() {
        for scheme in InputScheme::ALL {
            let text = format!("input_schemes = \"{}\"\n", scheme.key());
            let config: InputConfig = toml::from_str(&text).unwrap();
            assert_eq!(config.input_schemes, scheme);
        }
        // 缺省是全拼（新用户，以及配置里没这一项的老文件）
        assert_eq!(
            InputConfig::default().input_schemes,
            InputScheme::FullPinyin
        );
        assert_eq!(InputScheme::FullPinyin.key(), "full_pinyin");
    }

    #[test]
    fn switch_shift_side_defaults_to_both_and_parses_sides() {
        assert_eq!(
            InputConfig::default().switch_shift_side,
            SwitchShiftSide::Both
        );
        for (key, expected) in [
            ("left", SwitchShiftSide::Left),
            ("right", SwitchShiftSide::Right),
            ("both", SwitchShiftSide::Both),
        ] {
            let config: InputConfig =
                toml::from_str(&format!("switch_shift_side = \"{key}\"\n")).unwrap();
            assert_eq!(config.switch_shift_side, expected);
        }
        let config: InputConfig = toml::from_str("").unwrap();
        assert_eq!(config.switch_shift_side, SwitchShiftSide::Both);
        assert_eq!(
            SwitchShiftSide::ALL.map(SwitchShiftSide::key),
            ["left", "right", "both"]
        );
        assert_eq!(
            SwitchShiftSide::ALL.map(SwitchShiftSide::label),
            ["左 Shift", "右 Shift", "两侧 Shift"]
        );
        assert!(toml::from_str::<InputConfig>("switch_shift_side = \"side\"").is_err());
    }

    #[test]
    fn show_raw_input_defaults_to_on() {
        assert!(InputConfig::default().show_raw_input, "缺省开");
        let config: InputConfig = toml::from_str("show_raw_input = false\n").unwrap();
        assert!(!config.show_raw_input);
        let config: InputConfig = toml::from_str("").unwrap();
        assert!(config.show_raw_input, "配置里没这一项也按缺省");
    }

    #[test]
    fn smart_space_between_chinese_and_western_defaults_to_off() {
        assert!(!InputConfig::default().smart_space_between_chinese_and_western);
        let config: InputConfig =
            toml::from_str("smart_space_between_chinese_and_western = true\n").unwrap();
        assert!(config.smart_space_between_chinese_and_western);
        let config: InputConfig = toml::from_str("").unwrap();
        assert!(!config.smart_space_between_chinese_and_western);
    }

    #[test]
    fn smart_space_between_english_words_defaults_to_on() {
        assert!(
            InputConfig::default().smart_space_between_english_words,
            "缺省开"
        );
        let config: InputConfig =
            toml::from_str("smart_space_between_english_words = false\n").unwrap();
        assert!(!config.smart_space_between_english_words);
        let config: InputConfig = toml::from_str("").unwrap();
        assert!(
            config.smart_space_between_english_words,
            "老配置没这一项也按缺省开"
        );
    }

    #[test]
    fn caps_lock_as_backspace_defaults_to_off() {
        assert!(!InputConfig::default().caps_lock_as_backspace, "缺省关");
        let config: InputConfig = toml::from_str("caps_lock_as_backspace = true\n").unwrap();
        assert!(config.caps_lock_as_backspace);
        let config: InputConfig = toml::from_str("").unwrap();
        assert!(!config.caps_lock_as_backspace, "配置里没这一项也按缺省");
    }

    #[test]
    fn bitmaps_map_to_fuzzy_rules() {
        // 一位一条规则，位与规则一一对应（zh/z、sh/s、in/ing）
        let config = InputConfig {
            mo_hu_yin_list: MO_HU_YIN_ZH_Z | MO_HU_YIN_SH_S | MO_HU_YIN_IN_ING,
            ..InputConfig::default()
        };
        let rules = config.fuzzy_rules();
        assert!(rules.z_zh && rules.s_sh && rules.in_ing);
        assert!(!rules.c_ch && !rules.l_r && !rules.n_l && !rules.f_h);
        assert!(!rules.u_v && !rules.uo_o && !rules.an_ang && !rules.en_eng && !rules.wang_huang);
        // f/h 与 ü/u
        let config = InputConfig {
            mo_hu_yin_list: MO_HU_YIN_F_H | MO_HU_YIN_U_V,
            ..InputConfig::default()
        };
        let rules = config.fuzzy_rules();
        assert!(rules.f_h && rules.u_v && !rules.z_zh);
        // 位图 → 规则 → 位图 是恒等的
        assert_eq!(fuzzy_bits(&rules), MO_HU_YIN_F_H | MO_HU_YIN_U_V);
    }

    #[test]
    fn pairwise_completion_uses_the_selected_pairs() {
        // 16 = （）、256 = “”
        let mask = 16 | 256;
        assert_eq!(pairwise_completion(mask, '（'), Some('）'));
        assert_eq!(pairwise_completion(mask, '“'), Some('”'));
        assert_eq!(pairwise_completion(mask, '('), None);
        assert_eq!(pairwise_completion(0, '('), None);
        assert_eq!(pairwise_completion(mask, '。'), None);
    }
}
