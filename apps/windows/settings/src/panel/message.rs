//! 设置窗口的消息类型：导航切换与各页的「改动」，根组件的 `update` 据此落盘。

/// 设置窗口的消息；「改动」消息带控件新值，`update` 据此落盘。
#[derive(Clone)]
pub(crate) enum Message {
    /// 导航切换分节（`None` 是取消选中，忽略）。
    Navigate(Option<String>),

    // 输入页
    /// 输入方案（`InputScheme::ALL` 的下标；`None` 是取消选中，忽略）。
    InputScheme(Option<usize>),
    /// 双键拼音用哪一份方案（`Settings::scheme_entries` 的下标；写 `use_input_scheme.cfg`）。
    DualKeyScheme(Option<usize>),
    /// 重新扫一遍双键拼音方案目录。
    RefreshDualKeySchemes,
    /// 让输入法服务重新读方案文件并重挂（写一遍 `input_schemes`，走配置热加载那条路）。
    ApplyDualKeyScheme,
    /// 打开双键拼音方案目录（不存在就建，空目录先写出内置样例）。
    OpenDualKeySchemeDir,
    /// 双键拼音当前方案用不用辅助码（改方案文件的 `[Auxiliary] UsingAuxiliaryCodes`）。
    AuxiliaryCodes(bool),
    /// 用哪个辅助码方案（`AuxiliaryCodes\` 文件列表的下标；写 `use_input_scheme.cfg`）。
    AuxiliaryScheme(Option<usize>),
    /// 辅助码怎么对（`use_input_scheme.cfg` 的 `auxiliary_mode`；下标对应 `input_schemes::MODES`）。
    AuxiliaryMode(Option<usize>),
    /// 双键拼音的「中英文混合输入」（写 `use_input_scheme.cfg` 的 `mixture_input`，不进 `config.toml`）。
    DualKeyMixtureInput(bool),
    /// 双键拼音的「在候选项显示辅助码」（写 `use_input_scheme.cfg` 的 `candidate_auxiliary`）。
    CandidateAuxiliary(bool),
    /// 形码用哪一份方案（`Settings::shape_entries` 的下标；写形码目录的 `use_input_scheme.cfg`）。
    ShapeScheme(Option<usize>),
    /// 重新扫一遍形码方案目录。
    RefreshShapeSchemes,
    /// 让输入法服务重新读形码方案（写一遍 `input_schemes`，走配置热加载那条路）。
    ApplyShapeScheme,
    /// 打开形码方案目录（不存在就建）。
    OpenShapeSchemeDir,
    /// 形码的「英文混输」（写 `use_input_scheme.cfg` 的 `mixture_input`）。
    ShapeMixtureInput(bool),
    /// 形码的「四码唯一时自动上屏」（写 `use_input_scheme.cfg` 的 `unique_commit`）。
    ShapeUniqueCommit(bool),
    /// 形码的「第五码顶字上屏」（写 `use_input_scheme.cfg` 的 `fifth_key_commit`）。
    ShapeFifthKeyCommit(bool),
    /// 形码的「键位映射参考」显示方式（写 `use_input_scheme.cfg` 的 `key_map_reference`）。
    ShapeKeyMapReference(cloudime_platform::input_schemes::KeyMapReference),
    /// 形码「键位映射参考」组合键的修饰键。
    ShapeKeyMapHotkeyModifiers(cloudime_platform::input_schemes::KeyMapModifiers),
    /// 形码「键位映射参考」组合键的功能键。
    ShapeKeyMapHotkeyKey(cloudime_platform::input_schemes::KeyMapKey),
    /// 什么时候显示键位映射参考（写 `use_input_scheme.cfg` 的 `key_map_reference`）。
    KeyMapReference(cloudime_platform::input_schemes::KeyMapReference),
    /// 键位映射参考的修饰键（写 `use_input_scheme.cfg` 的 `key_map_hotkey`）。
    KeyMapHotkeyModifiers(cloudime_platform::input_schemes::KeyMapModifiers),
    /// 键位映射参考的功能键（同上）。
    KeyMapHotkeyKey(cloudime_platform::input_schemes::KeyMapKey),
    UseJianPin(bool),
    /// 双键拼音下显示原始输入按键（`[input] show_raw_input`）。
    ShowRawInput(bool),
    /// 模糊音位下标（见 `MO_HU_YIN_BITS`）+ 新值。
    MoHuYin(usize, bool),
    SimpTrad(Option<usize>),
    MixtureInput(bool),
    /// 英文纠错档位（`EnglishCorrection::ALL` 的下标；写 `[input] english_correction`）。
    EnglishCorrection(Option<usize>),
    FullHalfPunctuation(Option<usize>),
    /// 智能符号（`[input] smart_symbols`）。
    SmartSymbols(bool),
    /// 打开智能符号的自定义规则文件（`%APPDATA%\CloudIME\intelligent-symbol.json`）。
    OpenSmartSymbols,
    /// 成对补全的位下标（见 `PAIRWISE_COMPLETION_BITS`）+ 新值。
    PairwiseCompletion(usize, bool),
    /// 符号映射的位下标（见 `PUNCTUATION_MAPPING_BITS`）+ 新值。
    PunctuationMapping(usize, bool),
    HalfWideAfterDigit(bool),
    /// 特殊输入模式时造词（`[input] special_input_word`）。
    SpecialInputWord(bool),
    /// 状态切换提示（`[input] show_status_change_tip`，`StatusTipMode::ALL` 的下标）。
    StatusChangeTip(Option<usize>),
    /// 候选窗口显示时 Caps Lock 临时当退格（`[input] caps_lock_as_backspace`）。
    CapsLockAsBackspace(bool),
    VModeTimeSeconds(bool),

    // 候选页
    /// 本地模型模式（`[candidate] local_model` 的下标，见 `LocalModelMode::ALL`）。
    LocalModel(Option<usize>),
    /// 候选项排布方向（`LayoutMode::ALL` 的下标）。
    Arrangement(Option<usize>),
    /// 竖排时在光标上方自动反向排列。
    AutoReverseCandidates(bool),
    /// 横排时使用更紧凑的两行布局。
    CompactCandidates(bool),
    /// 候选项个数（滑轨）。
    CandidateCount(f64),
    /// 联想候选项目上限（滑轨）。
    AssociationCounts(f64),
    /// 停键时再整句（滑轨：0 = 直接出整句，1–5 = 停键 100–500 ms 后出，`[candidate] sentence_delay_ms`）。
    SentenceDelay(f64),
    /// 点了某个字体的「字体…」按钮：弹系统字体对话框。
    PickFont(super::pages::candidates::FontRole),
    /// 选 u 模式符号窗口的补充字体（只取字族名）。
    PickSupplementFont(super::pages::candidates::SupplementFont),
    /// 候选项序号样式（`ItemNumberStyle::ALL` 的下标）。
    ItemNumberStyle(Option<usize>),
    /// 候选框最小宽度（物理像素）。
    CandidateBoxMinimumWidth(Option<f64>),
    /// 展示更多候选项（功能暂未实现，只落配置）。
    ShowMoreCandidates(bool),
    /// 使用鼠标选词（`MouseWordSelection::ALL` 的下标）。
    MouseWordSelection(Option<usize>),
    /// 展开后每个候选项的最大宽度（物理像素，0 表示不限）。
    CandidateItemMaximumWidth(Option<f64>),
    /// 请正在跑的输入法服务重启（脚本改动生效用，与任务栏右键「重启输入法服务」同一条路）。
    RestartServer,
    /// 「不显示候选框」程序名单的输入框。
    ProgramQuery(String),
    /// 把输入框里的程序名加进名单。
    ProgramAdd,
    /// 从名单里移除一个程序。
    ProgramRemove(String),
    /// 拼音显示位置。
    Preedit(Option<usize>),

    // 词库页
    /// 把一个词库挪进 `removed\`。
    RemoveWordBank(String),
    /// 从词库中查询生僻项条目（`[word_bank] rare_items`）。
    RareItems(bool),
    ImportDictionary,

    // 短语页
    /// 启用软件自带短语（`[phrase] use_default_phrases`）。
    UseDefaultPhrases(bool),
    /// 表单里触发字母串的输入。
    PhraseCode(String),
    /// 表单里短语内容的输入。
    PhraseText(String),
    /// 表单里候选显示内容（title）的输入。
    PhraseTitle(String),
    /// 表单里候选位置的输入。
    PhrasePosition(Option<f64>),
    /// 添加一条 / 保存修改中的那条。
    PhraseSave,
    /// 取消编辑，清空表单。
    PhraseCancel,
    /// 把第 `index` 条填进表单。
    PhraseEdit(usize),
    /// 删除第 `index` 条。
    PhraseRemove(usize),
    /// 短语表格上一页。
    PhrasePagePrev,
    /// 短语表格下一页。
    PhrasePageNext,

    // 翻译页
    /// 启用翻译 Tip（`[translate] enabled`）。
    TranslateEnabled(bool),
    /// 选中的本地词典（清单里的下标）。
    TranslateDictionary(Option<usize>),
    /// 学会所需上屏次数（滑轨）。
    TranslateNeedTimes(f64),
    /// 重置这份词典的学习内容（`[translate] reset_counter` 加 1，Server 见到就清）。
    ResetTranslateLearning,

    // 脚本页
    /// 启用 / 禁用某个脚本（文件夹名，写 `[script] disabled`）。
    ScriptToggle(String, bool),
    /// 删除某个脚本文件夹。
    ScriptRemove(String),
    /// 用记事本打开某个脚本的入口文件。
    ScriptEdit(String),
    /// 打开脚本目录（资源管理器）。
    ScriptOpenDirectory,
    /// 从线上脚本仓库获取列表。
    ScriptRefreshOnline,
    /// 在线列表回来了。
    ScriptOnlineLoaded(Result<cloudime_script_store::Catalog, String>),
    /// 安装在线列表里的第 `index` 个脚本。
    ScriptInstallOnline(usize),
    /// 在线脚本安装结束。
    ScriptInstallFinished(Result<String, String>),
    /// 为脚本提供全局热键（`[script] global_hotkeys`）。
    ScriptGlobalHotkeys(bool),

    // 主题页
    /// 选中的主题（下拉下标；`None` 是取消选中，忽略）。
    ThemeSelect(Option<usize>),
    /// 重新扫描 `Themes\` 两个目录。
    ThemeRefresh,
    /// 从默认主题复制一份到草稿。
    ThemeNew,
    /// 「新建主题」名字框的输入。
    ThemeNewName(String),
    /// 把草稿写到用户目录（只存主题，不换到它）。
    ThemeSave,
    /// 把选中的主题写进 `[theme] curr_theme` 并立刻重启输入法服务（确保换上它）。
    ThemeApply,
    /// 挑一个 `.json` 主题文件导入到用户主题目录，成功后刷新列表。
    ThemeImport,
    /// 把当前主题导出到用户挑的位置。
    ThemeExport,
    /// 点了某个颜色的 `#aarrggbb`：弹颜色对话框改它。
    ThemeColorOpen(super::pages::theme::Slot),
    /// 颜色对话框里改了色。
    ThemeColorChanged(windows_reactor::Color),
    /// 颜色对话框关了（`Primary` 是「确定」）。
    ThemeColorClosed(windows_reactor::ContentDialogResult),

    // 调试页：文件 / 日志 / 学习（原「高级」页）
    VerboseLog(bool),
    InputLog(bool),
    /// 学习输入习惯开关。
    Learning(bool),
    OpenDataDir,
    OpenLogDir,
    /// 日志目录 + config.toml 打成 zip 放桌面。
    ExportLogs,
    ClearInputLog,
    /// 打开项目 GitHub 页面。
    OpenRepository,
    /// 用系统默认程序打开随包的使用手册（`tutorial.md`）。
    OpenTutorial,
    /// 用系统默认程序打开随包的致谢清单（`thanks.md`）。
    OpenThanks,

    // 调试页
    /// 在屏幕上显示悬浮工具栏（`[status_bar] show_status_bar`）。
    ShowStatusBar(bool),
    /// 自动隐藏悬浮工具栏（`[debugging] auto_hide_float_tool_bar`）。
    AutoHideFloatToolBar(bool),
    /// 模型优先使用图形处理器加载（`[debugging] prefer_gpu_model`）。
    PreferGpuModel(bool),
    /// 知意模型最大允许线程数（`[candidate] zhiyi_threads`）。
    ZhiyiThreads(f64),
    /// 不处于输入状态时自动禁用输入法（`[debugging] auto_disable_without_text_input`）。
    AutoDisableWithoutTextInput(bool),
    /// 「组件」入口：功能还没做，只记一条日志。设置里已不显示这个入口、代码留着，所以允许未构造。
    #[allow(dead_code)]
    OpenComponents,
}
