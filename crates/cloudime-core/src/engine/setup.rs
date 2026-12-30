//! 注入与开关：词库、模糊音、学习 / 整句重打分等 trait 实现的挂接，以及相应的只读访问。

use super::*;

impl Engine {
    /// 设置中文模式的标点转换。
    pub fn set_full_width_punctuation(&mut self, enabled: bool) {
        self.full_width_punctuation = enabled;
    }

    /// 使用简拼（配置 `[input] use_jian_pin`，缺省开）。关掉只认完整音节与末尾没打完的前缀。
    pub fn set_use_jian_pin(&mut self, on: bool) {
        if self.use_jian_pin != on {
            // 切分变了，整句格子缓存一起作废
            self.forget_span_cache();
        }
        self.use_jian_pin = on;
    }

    pub fn use_jian_pin(&self) -> bool {
        self.use_jian_pin
    }

    /// 双键拼音：挂上当前方案的键位表（`None` = 用全键拼音）。换表等于换一套切分，格子缓存一起作废。
    pub fn set_shuangpin(&mut self, table: Option<crate::shuangpin::Table>) {
        if self.shuangpin != table {
            self.forget_span_cache();
        }
        self.shuangpin = table;
    }

    /// 当前挂着的双键拼音键位表（`None` = 全键拼音）。
    pub fn shuangpin(&self) -> Option<&crate::shuangpin::Table> {
        self.shuangpin.as_ref()
    }

    /// 形码输入：挂上当前方案的码表（`None` = 不是形码输入）。换表等于换一套编码，格子缓存一起作废。
    pub fn set_shape(&mut self, table: Option<crate::shape::Table>) {
        if self.shape.is_some() != table.is_some() {
            self.forget_span_cache();
        }
        if table.is_none() {
            self.shape_extended = None;
            self.shape_reverse = None;
            self.shape_strokes = None;
            self.shape_hints = None;
        }
        self.shape = table;
    }

    /// 当前挂着的形码码表（`None` = 不是形码输入）。
    pub fn shape(&self) -> Option<&crate::shape::Table> {
        self.shape.as_ref()
    }

    /// 挂上形码方案的可选 4 码前缀表（飞单大写词）；`None` = 没有 extended。
    pub fn set_shape_extended(&mut self, extended: Option<crate::shape::ExtendedTable>) {
        self.shape_extended = extended;
    }

    pub fn shape_extended(&self) -> Option<&crate::shape::ExtendedTable> {
        self.shape_extended.as_ref()
    }

    /// 挂上声笔反查表；`None` = `a` 拼音反查不可用。
    pub fn set_shape_reverse(&mut self, reverse: Option<crate::shape::ReverseTable>) {
        self.shape_reverse = reverse;
    }

    pub fn shape_reverse(&self) -> Option<&crate::shape::ReverseTable> {
        self.shape_reverse.as_ref()
    }

    /// 挂上笔画反查表；`None` = 笔画反查不可用。
    pub fn set_shape_strokes(&mut self, strokes: Option<crate::shape::Table>) {
        self.shape_strokes = strokes;
    }

    pub fn shape_strokes(&self) -> Option<&crate::shape::Table> {
        self.shape_strokes.as_ref()
    }

    /// 挂上提示表；`None` = 候选不显示提示码。
    pub fn set_shape_hints(&mut self, hints: Option<crate::shape::HintTable>) {
        self.shape_hints = hints;
    }

    pub fn shape_hints(&self) -> Option<&crate::shape::HintTable> {
        self.shape_hints.as_ref()
    }

    /// u / i 模式：形码 / 双拼里 `u`、`i` 也是正常按键，但这两模式下的串得按拼音 / 英文查，
    /// 不能走形码表 / 双拼表。
    pub fn set_panel_mode(&mut self, on: bool) {
        if self.panel_mode != on {
            self.forget_span_cache();
        }
        self.panel_mode = on;
    }

    pub fn panel_mode(&self) -> bool {
        self.panel_mode
    }

    /// 当前是不是 v 表达式模式（`Ctrl+Alt+V` / 全拼 `v` 开头）。
    pub fn forced_expression(&self) -> bool {
        self.forced_expression
    }

    /// 形码的「英文混输」（方案目录 `use_input_scheme.cfg` 的 `mixture_input`，缺省关）：
    /// 开着时五笔候选后面追加英文词（按敲的键匹配，不纠错）。
    pub fn set_shape_mixture_input(&mut self, on: bool) {
        if self.shape_mixture_input != on {
            self.forget_span_cache();
        }
        self.shape_mixture_input = on;
    }

    pub fn shape_mixture_input(&self) -> bool {
        self.shape_mixture_input
    }

    /// 形码「在候选项显示剩余编码」（方案目录 `use_input_scheme.cfg` 的 `remaining_codes`，缺省开）。
    pub fn set_shape_remaining_codes(&mut self, on: bool) {
        if self.shape_remaining_codes != on {
            self.forget_span_cache();
        }
        self.shape_remaining_codes = on;
    }

    pub fn shape_remaining_codes(&self) -> bool {
        self.shape_remaining_codes
    }

    /// 仓颉「包括扩展区字符」（方案 `config.toml` 的 `extended_chars`，缺省关）：
    /// 关时只显示 CJK 基本区字符；开着时才含扩展 A–J / 兼容区等。
    pub fn set_shape_include_extended(&mut self, on: bool) {
        if self.shape_include_extended != on {
            self.forget_span_cache();
        }
        self.shape_include_extended = on;
    }

    pub fn shape_include_extended(&self) -> bool {
        self.shape_include_extended
    }

    /// 形码「Z 模式自动造词」与默认权重（方案目录 `use_input_scheme.cfg` 的
    /// `z_auto_learn` / `z_auto_learn_weight`，缺省关 / 2000）。
    pub fn set_shape_z_auto_learn(&mut self, on: bool, weight: u32) {
        self.shape_z_auto_learn = on;
        self.shape_z_auto_learn_weight = weight.clamp(10, 65535);
    }

    pub fn shape_z_auto_learn(&self) -> (bool, u32) {
        (self.shape_z_auto_learn, self.shape_z_auto_learn_weight)
    }

    /// 形码当前是不是 z 模式：挂着形码表、方案启用了 `z` 模式、且作用域以 `z` 开头（临时拼音 + 五笔反查）。
    /// 选中一个词后剩下的拼音已经没有 `z` 前缀，但 `z_session` 还开着，仍算 z 模式。
    pub fn shape_z_mode(&self) -> bool {
        self.shape
            .as_ref()
            .is_some_and(crate::shape::Table::z_modes)
            && !self.forced_expression
            && !self.panel_mode
            && (self.z_session.get() || self.composition.scope().starts_with('z'))
    }

    /// 纯五笔已经敲了几位编码（不含 z 模式与 v 模式）；不是纯五笔就是 `None`。
    ///
    /// 壳用它判断四码是否敲满（四码唯一自动上屏 / 第五码顶字上屏）；`Ctrl+Alt+V` 的 v 模式也返回 `None`，
    /// 否则 `v` 加三个字母就会被当成四码敲满，把表达式面板里的输入顶掉。
    pub fn shape_code_len(&self) -> Option<usize> {
        let table = self.shape.as_ref()?;
        if self.shape_z_mode() || self.panel_mode || self.forced_expression {
            return None;
        }
        Some(
            self.composition
                .scope()
                .chars()
                .filter(|c| table.alphabet().accepts(*c))
                .count(),
        )
    }

    /// 当前形码方案的最长编码长度（五笔 4）；不是形码输入就是 `None`。
    pub fn shape_max_code_length(&self) -> Option<usize> {
        self.shape
            .as_ref()
            .map(crate::shape::Table::max_code_length)
    }

    /// 辅助码表：只筛选候选（不排序）。`None` = 不筛。
    pub fn set_auxiliary_codes(
        &mut self,
        table: Option<Box<dyn crate::shuangpin::AuxiliaryTable>>,
    ) {
        if self.auxiliary_codes.is_some() != table.is_some() {
            self.forget_span_cache();
        }
        self.auxiliary_codes = table;
    }

    /// 当前挂着的辅助码表。
    pub fn auxiliary_codes(&self) -> Option<&dyn crate::shuangpin::AuxiliaryTable> {
        self.auxiliary_codes.as_deref()
    }

    /// 辅助码的匹配方式（`use_input_scheme.cfg` 的 `auxiliary_mode`，缺省逐字）：
    /// 半字那三种只认整段末尾那串大写、按首尾字推两位（见 [`crate::auxiliary`]）。
    pub fn set_auxiliary_mode(&mut self, mode: crate::auxiliary::AuxiliaryMode) {
        if self.auxiliary_mode != mode {
            self.forget_span_cache();
        }
        self.auxiliary_mode = mode;
    }

    /// 当前的辅助码匹配方式。
    pub fn auxiliary_mode(&self) -> crate::auxiliary::AuxiliaryMode {
        self.auxiliary_mode
    }

    /// 双键拼音下「显示原始输入按键」（缺省 `true`）：拼音行显示敲的按键（`ypdo`）、
    /// 未选候选回车也上屏原始按键；`false` 时显示 / 上屏展开后的完整拼音（`yun'duo`）。
    pub fn set_show_raw_input(&mut self, on: bool) {
        self.show_raw_input = on;
    }

    /// 见 [`Self::set_show_raw_input`]。
    pub fn show_raw_input(&self) -> bool {
        self.show_raw_input
    }

    /// 中英混合输入（配置 `[input] mixture_input`，缺省开）：关掉中文模式不再出英文词与英文补全。
    pub fn set_mixture_input(&mut self, on: bool) {
        if self.mixture_input != on {
            self.forget_span_cache();
        }
        self.mixture_input = on;
    }

    pub fn mixture_input(&self) -> bool {
        self.mixture_input
    }

    /// 双键拼音下的「中英混合输入」（`use_input_scheme.cfg` 的 `mixture_input`，缺省开）：
    /// 开着才按敲的**原始按键**匹配英文词（整段英文词 + 前缀补全，不纠错）；关掉一律不匹配。
    /// 与全键拼音那份（[`Self::set_mixture_input`]）互不相干 —— 这一项在方案目录的 `.cfg` 里，
    /// **不进 `config.toml`**（见 `docs/design/input-schemes.md` §4）。
    pub fn set_shuangpin_mixture_input(&mut self, on: bool) {
        if self.shuangpin_mixture_input != on {
            self.forget_span_cache();
        }
        self.shuangpin_mixture_input = on;
    }

    /// 见 [`Self::set_shuangpin_mixture_input`]。
    pub fn shuangpin_mixture_input(&self) -> bool {
        self.shuangpin_mixture_input
    }

    /// 英文候选当前的大小写档位。
    pub fn english_case(&self) -> EnglishCase {
        self.english_case
    }

    /// 反引号：英文候选轮换到下一档大小写（全小写 → 全大写 → 首字母大写）。
    pub fn cycle_english_case(&mut self) -> EnglishCase {
        self.english_case = self.english_case.next();
        self.english_case
    }

    /// 停键多久之后才出整句候选（`[candidate] sentence_delay_ms`；`0` 立刻出）。
    pub fn set_sentence_delay(&mut self, delay: Duration) {
        self.sentence_delay = delay;
    }

    pub fn sentence_delay(&self) -> Duration {
        self.sentence_delay
    }

    /// 把停键延时按「已经等够」处理：下一次 [`Self::query`] 就带上整句候选。
    /// 反引号这种「要看当前候选里有没有英文词才决定干什么」的键用它——用户常常敲完
    /// 最后一个字母马上按，否则会落在延时里，看着像这一键失灵。
    pub fn flush_sentence_delay(&mut self) {
        if let Some(earlier) = Instant::now().checked_sub(self.sentence_delay) {
            self.last_key = earlier;
        }
    }

    /// 整句还在等停键：组句里、设了延时、且最后一键到现在还不够久。
    /// 这段时间内 [`Self::query`] 只出词级候选，壳到点再查一次补上整句。
    pub fn sentence_delay_pending(&self) -> bool {
        !self.composition.is_empty()
            && !self.sentence_delay.is_zero()
            && self.last_key.elapsed() < self.sentence_delay
    }

    /// 联想候选项目上限（配置 `[candidate] candidate_association_counts`，0–4）：候选列表里
    /// 「比读法更长的词」（联想）最多留几条；`0` 表示不显示联想候选。
    pub fn set_association_counts(&mut self, count: usize) {
        self.association_counts = count.min(MAX_ASSOCIATION_COUNTS);
    }

    pub fn association_counts(&self) -> usize {
        self.association_counts
    }

    /// 中文模式下的符号映射（配置 `[input] punctuation_marks_mapping`）。
    pub fn set_punctuation_mapping(&mut self, mapping: crate::punctuation::Mapping) {
        self.punctuation.set_mapping(mapping);
    }

    /// 数字后标点是否保持半角（配置 `[input] use_half_wide_punctuation_marks_after_digital`，缺省开）。
    pub fn set_half_wide_after_digit(&mut self, on: bool) {
        self.punctuation.set_half_after_digit(on);
    }

    /// 原子更新自定义短语，非法规则保持旧值。`title` 在这里统一去掉首尾空白、空串归一成 `None`。
    pub fn set_custom_phrases(
        &mut self,
        mut phrases: Vec<crate::CustomPhrase>,
    ) -> Result<(), String> {
        crate::custom_phrase::normalize_phrases(&mut phrases);
        crate::custom_phrase::validate_phrases(&phrases)?;
        self.custom_phrases = phrases;
        Ok(())
    }

    /// 学习开关（`[general] learning`）：关掉后不再记词频、用户词、个人 n-gram 与敲错表，已学的照常参与排序；
    /// 私密输入是另一个独立的开关（[`Self::set_private`]）。
    pub fn set_learning(&mut self, enabled: bool) {
        self.learner.set_disabled(!enabled);
    }

    /// 生词本开关（`[general] vocabulary`，缺省开）：关掉后不再记候选曝光与上屏词汇，译文与候选照常显示。
    pub fn set_vocabulary_enabled(&mut self, enabled: bool) {
        self.vocabulary_enabled = enabled;
    }

    /// 設置是否啟用繁體輸出模式。
    pub fn set_traditional_mode(&mut self, on: bool) {
        self.traditional = on;
        if on && self.opencc.is_none() {
            match ferrous_opencc::OpenCC::from_config(ferrous_opencc::config::BuiltinConfig::S2tw) {
                Ok(opencc) => self.opencc = Some(opencc),
                Err(error) => tracing::warn!(%error, "繁体转换器初始化失败，候选仍是简体"),
            }
        }
    }

    /// V 模式里 `sj` / `xz` 的时间候选是否带秒（设置页「V 模式的时间显示秒数」）。
    pub fn set_v_mode_time_seconds(&mut self, on: bool) {
        self.v_mode_time_seconds = on;
    }

    /// 换上脚本注册的 V 模式前缀 / 候选（传空表就是关闭）。查询只读这份快照。
    pub fn set_script_v_mode(&mut self, entries: Vec<crate::shortcut::ScriptVMode>) {
        self.script_v_mode = crate::shortcut::ScriptVModeSet::new(entries);
    }

    /// 当前脚本 V 模式注册表（测试 / 日志用）。
    pub fn script_v_mode(&self) -> &crate::shortcut::ScriptVModeSet {
        &self.script_v_mode
    }

    /// 挂上车牌对照表（Server 启动时读 `data/plates.qj`）。
    pub fn set_plates(&mut self, plates: cloudime_plate::PlateTable) {
        self.plates = Some(plates);
    }

    /// 当前车牌表条数；没装为 `None`。
    pub fn plate_count(&self) -> Option<usize> {
        self.plates.as_ref().map(cloudime_plate::PlateTable::len)
    }

    /// 挂上取名用的姓氏 / 名字表（Server 启动时读安装目录 `data\` 的两份 TSV）。
    pub fn set_name_tables(&mut self, names: crate::name::NameTables) {
        self.names = Some(names);
    }

    /// 当前取名表（姓氏条数, 名字条数）；没装为 `None`。
    pub fn name_counts(&self) -> Option<(usize, usize)> {
        self.names
            .as_ref()
            .map(|tables| (tables.surname_count(), tables.name_count()))
    }

    /// 光标后剩余拼音的显示形式：能切就按音节用 `'` 连上，切不动就原样。
    pub(super) fn marked_rest(&self, rest: &str) -> String {
        marked_rest(rest, self.use_jian_pin)
    }

    pub fn with_fuzzy(mut self, rules: FuzzyRules) -> Self {
        self.fuzzy = rules;
        self
    }

    /// 换模糊音规则：格子缓存里的代价随写法变，一起作废。
    pub fn set_fuzzy(&mut self, rules: FuzzyRules) {
        if self.fuzzy != rules {
            self.forget_span_cache();
        }
        self.fuzzy = rules;
    }

    pub fn fuzzy(&self) -> FuzzyRules {
        self.fuzzy
    }

    /// 挂上同步的整句重打分器（字级 Transformer，查询里当场打分，评测用）。`weight` 是神经分的权重 λ，
    /// `margin` 是参与重排的路径分门槛（nat），`context` 是给模型看的前文字符数；
    /// `None` 用缺省 [`NEURAL_WEIGHT`] / [`NEURAL_MARGIN`] / [`RESCORE_CONTEXT_CHARS`]。
    pub fn with_sentence_scorer(
        mut self,
        scorer: Box<dyn SentenceScorer>,
        weight: Option<f64>,
        margin: Option<f64>,
        context: Option<usize>,
    ) -> Self {
        self.sentence_scorer = Some(scorer);
        self.rescorer = None;
        self.set_neural_parameters(weight, margin, context);
        self
    }

    /// 挂上异步的整句重打分器：打分在后台线程，查询不等它，壳在停顿后 [`Self::request_rescoring`]、
    /// 结果到了 [`Self::poll_rescoring`] 后再查一次。参数同 [`Self::with_sentence_scorer`]。
    pub fn with_async_sentence_scorer(
        mut self,
        scorer: Box<dyn SentenceScorer>,
        weight: Option<f64>,
        margin: Option<f64>,
        context: Option<usize>,
    ) -> Self {
        self.set_async_sentence_scorer(Some(scorer));
        self.set_neural_parameters(weight, margin, context);
        self
    }

    /// 后台模型（异步重打分、选词模型）每交一次结果就调一下 `wake`：壳拿它叫醒自己的消息循环，不用等下一次轮询。
    /// 模型先接上、后给回调也行。
    pub fn set_rescoring_wake(&self, wake: Option<super::Wake>) {
        self.wake.set(wake);
    }

    /// 运行时换 / 卸异步重打分器（壳里模型在后台加载完才接上，配置关掉就卸）。
    pub fn set_async_sentence_scorer(&mut self, scorer: Option<Box<dyn SentenceScorer>>) {
        self.sentence_scorer = None;
        let wake = self.wake.clone();
        self.rescorer = scorer.map(|scorer| super::rescoring::RescoreWorker::spawn(scorer, wake));
        self.sentence_done.set(0);
        *self.neural_cache.borrow_mut() = super::rescoring::NeuralCache::default();
        self.forget_span_cache();
    }

    /// 换一组个人 n-gram 插值参数（回放调参用）；整句格子缓存作废。
    pub fn set_interpolation(&mut self, interpolation: Interpolation) {
        self.interpolation = interpolation;
        self.forget_span_cache();
    }

    pub fn interpolation(&self) -> Interpolation {
        self.interpolation
    }

    /// 换一组敲错纠正代价（回放调参用）；整句格子缓存作废。
    pub fn set_typo_costs(&mut self, costs: TypoCosts) {
        self.typo_costs = costs;
        self.forget_span_cache();
    }

    pub fn typo_costs(&self) -> TypoCosts {
        self.typo_costs
    }

    /// 整句转换与词级排序用的个人部分：学习器的个人 n-gram 配上当前插值参数。
    pub(super) fn personal(&self) -> Personal<'_> {
        Personal {
            ngram: self.learner.user_ngram(),
            interpolation: self.interpolation,
        }
    }

    /// 神经分的权重 λ（0 到 1）。
    pub fn set_neural_weight(&mut self, weight: f64) {
        self.neural_weight = weight.clamp(0.0, 1.0);
        self.forget_span_cache();
    }

    fn set_neural_parameters(
        &mut self,
        weight: Option<f64>,
        margin: Option<f64>,
        context: Option<usize>,
    ) {
        self.neural_weight = weight.unwrap_or(NEURAL_WEIGHT).clamp(0.0, 1.0);
        self.neural_margin = margin.unwrap_or(NEURAL_MARGIN).max(0.0);
        self.neural_context = context.unwrap_or(RESCORE_CONTEXT_CHARS);
        self.forget_span_cache();
    }

    pub fn with_language_model(mut self, model: Box<dyn LanguageModel>) -> Self {
        self.language_model = model;
        self
    }

    /// 静态语言模型（没接就是 [`NoLanguageModel`]）：评测工具拿它按 [`crate::sentence::segment_text`] 切汉字文本。
    pub fn language_model(&self) -> &dyn LanguageModel {
        &*self.language_model
    }

    pub fn history(&self) -> &InputHistory {
        &self.history
    }

    pub fn history_mut(&mut self) -> &mut InputHistory {
        &mut self.history
    }

    /// 进入 / 离开英文模式。英文模式下 [`Self::query`] 只给英文词表的候选，回车与空格仍由壳原样上屏敲的字母，
    /// 也不把原样上屏记成「不纠这个串」。
    pub fn set_english_mode(&mut self, on: bool) {
        self.english_mode = on;
    }

    pub fn english_mode(&self) -> bool {
        self.english_mode
    }

    pub fn with_english(mut self, words: WordList) -> Self {
        self.english = Some(words);
        self
    }

    /// 挂上英文误拼表（Server 启动时读 `data/generated/english-typos.tsv`）。
    pub fn with_typos(mut self, typos: crate::english::Typos) -> Self {
        self.typos = Some(typos);
        self
    }

    /// 挂上中文音节纠错表（Server 启动时读安装目录 `data/proofreading/中文音节纠错.tsv`）。
    pub fn set_syllable_corrections(
        &mut self,
        corrections: crate::correction::SyllableCorrections,
    ) {
        self.syllable_corrections = corrections;
        self.forget_span_cache();
    }

    /// 音节纠错规则条数（日志 / 测试用）。
    pub fn syllable_correction_count(&self) -> usize {
        self.syllable_corrections.len()
    }

    /// 设置英文拼写纠错档位（配置 `[input] english_correction`）。
    pub fn set_english_correction(&mut self, mode: crate::english::EnglishCorrection) {
        self.english_correction = mode;
    }

    pub fn english_correction(&self) -> crate::english::EnglishCorrection {
        self.english_correction
    }

    /// 当前误拼表条数；没装为 `None`。
    pub fn typo_count(&self) -> Option<usize> {
        self.typos.as_ref().map(crate::english::Typos::len)
    }

    pub fn with_learner(mut self, learner: Box<dyn Learner>) -> Self {
        self.learner.replace(learner);
        self.forget_span_cache();
        self
    }

    pub fn with_input_logger(mut self, logger: Box<dyn InputLogger>) -> Self {
        self.logger.replace(logger);
        self
    }

    /// 运行时换输入日志的落盘方（开关、清空之后）。旧的先 flush。
    pub fn set_input_logger(&mut self, logger: Box<dyn InputLogger>) {
        self.logger.flush();
        self.logger.replace(logger);
    }

    pub fn input_logger_mut(&mut self) -> &mut dyn InputLogger {
        self.logger.inner_mut()
    }

    pub fn with_usage_meter(mut self, meter: Box<dyn UsageMeter>) -> Self {
        self.meter = meter;
        self
    }

    /// 输入统计的汇总（「设置 → 统计」页）。
    pub fn usage_summary(&self) -> UsageSummary {
        self.meter.summary()
    }

    pub fn with_vocabulary_tracker(mut self, tracker: Box<dyn VocabularyTracker>) -> Self {
        self.vocabulary = tracker;
        self
    }

    pub fn dictionary(&self) -> &Dictionary {
        &self.dictionary
    }

    /// 挂上稀有词库（生僻字 / 生僻词，来自 `Dict.db` 的稀有组）。格子缓存随之作废。
    pub fn with_rare(mut self, rare: Dictionary) -> Self {
        self.set_rare(rare);
        self
    }

    /// 运行中补装稀有词库；已经挂着时整体替换，避免按需加载留下旧数据。
    pub fn set_rare(&mut self, rare: Dictionary) {
        self.rare = Some(rare);
        self.forget_span_cache();
    }

    pub fn rare_dictionary(&self) -> Option<&Dictionary> {
        self.rare.as_ref()
    }

    /// 丢掉已挂上的稀有词库，回到“按需再加载”的状态；关掉开关时用来释放内存。
    pub fn clear_rare(&mut self) {
        if self.rare.take().is_some() {
            self.forget_span_cache();
        }
    }

    /// 稀有组开关（缺省关）：打开后整组参与词级查询与整句词图。
    /// `[word_bank] rare_items` 只翻转它，不新增查询路径。
    pub fn set_rare_enabled(&mut self, on: bool) {
        if self.rare_enabled != on {
            self.forget_span_cache();
        }
        self.rare_enabled = on;
    }

    pub fn rare_enabled(&self) -> bool {
        self.rare_enabled
    }

    /// 表达式计算面板开着没有（V 模式里按 Tab 进来）：开着时候选只有结果那一条。
    /// 逐字输入模式：逐音节只出单字候选，选中一个字后自动进入下一个音节。
    pub fn set_character_input(&mut self, on: bool) {
        self.character_input = on;
    }

    pub fn character_input(&self) -> bool {
        self.character_input
    }

    /// 逐字输入模式时造词（设置项，缺省关）。
    pub fn set_character_input_word(&mut self, on: bool) {
        self.character_input_word = on;
    }

    /// V 模式 `#` 人名输入时造词（设置项，缺省开）：完整人名上屏时写进用户自造词库。
    pub fn set_v_mode_name_word(&mut self, on: bool) {
        self.v_mode_name_word = on;
    }

    pub fn calculator(&self) -> bool {
        self.calculator
    }

    /// 进 / 出表达式计算面板（壳在按 Tab / Esc 时调）。组句结束壳要清掉。
    pub fn set_calculator(&mut self, on: bool) {
        self.calculator = on;
    }

    /// 脚本给的加权 / 降权（`词文本 → 系数`：大于 1 加权、小于 1 降权、给 0 就沉底）。**整份替换**，
    /// 空的就是全清；壳（Server 的脚本接口）每次脚本给就调一次，内容没变时什么都不做。
    ///
    /// 系数乘在**词频那一层**：排序规则本身仍在 Core（结构键、读法层级、联想折扣都照旧），脚本只调参 ——
    /// 覆盖字母少的词再重也不会因此跑到覆盖满的词前面（见 `ranking` 的模块文档）。
    /// 空词、非有限 / 负数的系数直接丢掉。
    pub fn set_word_adjustments(&mut self, adjustments: impl IntoIterator<Item = (String, f64)>) {
        let mut next = HashMap::new();
        for (word, factor) in adjustments {
            if word.is_empty() || !factor.is_finite() || factor < 0.0 {
                continue;
            }
            next.insert(word, factor);
        }
        if next == self.word_adjustments {
            return;
        }
        self.word_adjustments = next;
        // 排序变了：整句那边的格子缓存留着只会给出旧顺序
        self.forget_span_cache();
    }

    /// 脚本给过几条加权 / 降权（日志用）。
    pub fn word_adjustment_count(&self) -> usize {
        self.word_adjustments.len()
    }

    /// 换掉全部附加词库（导入、移除、开关之后），**按第三方词库的添加顺序**排列：查词时靠前的优先，
    /// 同一个词靠前命中后后面的不再重复产出。格子缓存随之作废。
    pub fn set_extra_dictionaries(&mut self, dictionaries: Vec<Dictionary>) {
        self.extra_dictionaries = dictionaries;
        self.forget_span_cache();
    }

    pub fn extra_dictionaries(&self) -> &[Dictionary] {
        &self.extra_dictionaries
    }

    /// 查词用的全部词库，按优先级从高到低：用户词、主词库（云朵基础词库）、稀有词库（开着时才含）、
    /// 附加词库（第三方词库，按添加顺序）。同一个词在靠前的词库里命中后，后面的词库不再重复产出（跨词库去重见
    /// [`Self::lookup_across_dictionaries`]）。
    pub(super) fn all_dictionaries(&self) -> Vec<&Dictionary> {
        let mut all = Vec::with_capacity(self.extra_dictionaries.len() + 3);
        if let Some(user) = self.learner.user_words() {
            all.push(user);
        }
        all.push(&self.dictionary);
        if self.rare_enabled
            && let Some(rare) = &self.rare
        {
            all.push(rare);
        }
        all.extend(self.extra_dictionaries.iter());
        all
    }

    /// 全部词库的词频之和，词频归一化成概率时用。
    pub(super) fn total_frequency(&self) -> u64 {
        self.all_dictionaries()
            .iter()
            .map(|d| d.total_frequency())
            .sum()
    }

    /// `text` 是否能在这份音节读法下由非用户词库（主词库 / 稀用词 / 附加词库）给出。
    /// 只出现在用户自造词里的整词不能作为整句生成早退的依据。
    pub(super) fn in_non_user_dictionary(&self, text: &str, syllables: &[String]) -> bool {
        let patterns: Vec<_> = syllables
            .iter()
            .map(|syllable| cloudime_dictionary::SyllablePattern::complete(syllable))
            .collect();
        let known = |dictionary: &Dictionary| {
            dictionary
                .lookup_exact(&patterns)
                .iter()
                .any(|hit| hit.text == text)
        };
        known(&self.dictionary)
            || (self.rare_enabled && self.rare.as_ref().is_some_and(known))
            || self.extra_dictionaries.iter().any(known)
    }

    pub fn learner(&self) -> &dyn Learner {
        self.learner.inner()
    }

    /// 拿到可变的 Learner 就当它要改：格子缓存一起作废。
    pub fn learner_mut(&mut self) -> &mut dyn Learner {
        self.forget_span_cache();
        self.learner.inner_mut()
    }
}
