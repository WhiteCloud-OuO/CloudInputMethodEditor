//! 配置热加载：空闲时看 `config.toml` 的 mtime，改了就重读并应用。
//! 便宜的设置无条件重设；附加词库也检查文件增删与更新。热加载状态在 [`ConfigReload`]。

mod state;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use cloudime_dictionary::DictDb;
use cloudime_platform::{Config, PhraseStore};

pub(super) use self::state::ConfigReload;
pub use self::state::DataDirs;

/// 看配置文件 mtime 的最短间隔；工人循环空闲时按它等，重排的短节拍来得更勤时按这个节流。
pub(super) const CONFIG_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// 检查更新的结果文件名，在用户数据目录下（见 `cloudime-update::UpdateState`）。
const UPDATE_STATE_FILE: &str = "update.json";

use super::{Router, RouterConfig};

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
}

/// 脚本目录快照：每个脚本文件夹根部的 `.lua` 与 `shared\*.lua`（`saved\` 里的脚本数据不算）。
fn script_files_snapshot(dir: Option<&Path>) -> Vec<(PathBuf, Option<SystemTime>, u64)> {
    let Some(dir) = dir else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    let mut files = Vec::new();
    for folder in folders {
        let mut lua = Vec::new();
        for path in [folder.clone(), folder.join("shared")] {
            let Ok(entries) = std::fs::read_dir(&path) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file()
                    && path
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("lua"))
                {
                    lua.push(path);
                }
            }
        }
        lua.sort();
        for path in lua {
            let meta = std::fs::metadata(&path).ok();
            files.push((
                path,
                meta.as_ref().and_then(|meta| meta.modified().ok()),
                meta.map(|meta| meta.len()).unwrap_or(0),
            ));
        }
    }
    files
}

impl Router {
    /// 检查更新查到了要提示的新版本（开关关着、本地开发包都不算）。
    pub(super) fn update_available(&self) -> bool {
        self.reload.as_ref().is_some_and(|reload| {
            reload
                .updates
                .as_ref()
                .is_some_and(|updates| updates.available(&reload.update).is_some())
        })
    }

    /// `config.toml` 路径；没开热加载（测试）时为 `None`。
    pub(super) fn config_path(&self) -> Option<&Path> {
        self.reload
            .as_ref()
            .map(|reload| reload.config_path.as_path())
    }

    /// 开启热加载：记下路径与当前已应用的词库快照，
    /// 以及启动用的那批数据目录。目录必须与启动同款语义（WordBank），热加载才找得到文件。
    pub fn watch_config(&mut self, config: &Config, config_path: PathBuf, dirs: DataDirs) {
        let last_mtime = mtime(&config_path);
        let dictionary_files = dirs.dict_snapshot();
        let phrase_files = dirs.phrase_snapshot();
        let glossary_files = cloudime_platform::dirs::local_dictionary_snapshot();
        let updates = dirs.user_root.as_deref().map(|dir| {
            cloudime_update::Checker::new(dir.join(UPDATE_STATE_FILE), env!("CARGO_PKG_VERSION"))
        });
        let smart_symbol_mtime = dirs
            .user_root
            .as_deref()
            .map(|dir| mtime(&super::key::smart_symbol::rules_path(dir)))
            .unwrap_or(None);
        let script_files = script_files_snapshot(self.config.scripts_dir.as_deref());
        self.reload = Some(ConfigReload {
            config_path,
            last_check: Instant::now(),
            dirs,
            last_mtime,
            dictionary_files,
            phrase_files,
            glossary_files,
            smart_symbol_mtime,
            script_files,
            update: config.update.clone(),
            use_default_phrases: config.phrase.use_default_phrases,
            updates,
        });
    }

    /// 空闲时调；一秒内只真正看一次。配置文件或词库目录变了就重装；
    /// 解析失败保持原配置，mtime 照记（不每秒重试同一个坏文件）。
    pub fn poll_config_reload(&mut self) {
        let Some(reload) = &mut self.reload else {
            return;
        };
        if reload.last_check.elapsed() < CONFIG_POLL_INTERVAL {
            return;
        }
        reload.last_check = Instant::now();
        if let Some(updates) = &reload.updates {
            updates.poll(&reload.update);
        }
        // 词库目录文件增删、同名更新：与配置改动无关，下一拍就生效
        let files = reload.dirs.dict_snapshot();
        if files != reload.dictionary_files {
            // 配置损坏也继续使用上次有效的词库开关；文件变化不触发配置重试。
            self.engine
                .set_extra_dictionaries(reload.load_dictionaries());
            reload.dictionary_files = files;
        }
        // 短语库改了（「设置 → 短语」页存过）：重读短语，配置没动也能生效
        let phrases = reload.dirs.phrase_snapshot();
        let phrases_changed = phrases != reload.phrase_files;
        if phrases_changed {
            reload.phrase_files = phrases;
        }
        // 设置页下载 / 替换 / 删除用户释义表：当前词典按新文件重开，配置不动
        let glossaries = cloudime_platform::dirs::local_dictionary_snapshot();
        if glossaries != reload.glossary_files {
            reload.glossary_files = glossaries;
            self.translate.reload();
        }
        // 智能符号的用户规则改了（设置页点「修改配置」编辑过）：重读一份。
        let smart_symbol_rules = {
            let current = reload
                .dirs
                .user_root
                .as_deref()
                .map(|dir| mtime(&super::key::smart_symbol::rules_path(dir)))
                .unwrap_or(None);
            let changed = current != reload.smart_symbol_mtime;
            reload.smart_symbol_mtime = current;
            changed
        };
        let config_changed = {
            let current = mtime(&reload.config_path);
            let changed = current != reload.last_mtime;
            reload.last_mtime = current;
            changed
        };
        let path = reload.config_path.clone();
        if config_changed {
            match Config::load(&path) {
                Ok(config) => {
                    self.apply_config(&config);
                    tracing::info!("配置已热加载");
                }
                Err(error) => tracing::error!(%error, "配置热加载解析失败，保持原配置"),
            }
        }
        let script_files = script_files_snapshot(self.config.scripts_dir.as_deref());
        let script_files_changed = match &mut self.reload {
            Some(reload) => {
                let changed = script_files != reload.script_files;
                reload.script_files = script_files;
                changed
            }
            None => false,
        };
        if script_files_changed {
            self.reload_scripts_from_disk();
            tracing::info!("脚本文件变化，已热加载");
        }
        if phrases_changed {
            self.reload_phrases();
        }
        if smart_symbol_rules {
            let dir = self
                .reload
                .as_ref()
                .and_then(|reload| reload.dirs.user_root.clone());
            if let Some(dir) = dir {
                self.load_smart_symbol_rules(&dir);
                tracing::info!("智能符号规则已热加载");
            }
        }
    }

    /// 脚本目录 / 禁用名单变化后重新装载脚本（主运行时 + 自动触发后台实例）。
    pub(super) fn reload_scripts_from_disk(&mut self) {
        let Some(dir) = self.config.scripts_dir.clone() else {
            return;
        };
        let disabled = self.config.script_disabled.clone();
        self.install_scripts(Some(dir.clone()), &disabled);
        let script_files = script_files_snapshot(Some(&dir));
        if let Some(reload) = &mut self.reload {
            reload.script_files = script_files;
        }
        tracing::info!(dir = %dir.display(), "脚本已热加载");
    }

    /// 状态条右键菜单切换输入方案：写回配置并立即重读应用，不等 1 秒轮询。
    pub(super) fn switch_input_scheme(&mut self, scheme: cloudime_platform::InputScheme) {
        if self.config.input_scheme == scheme {
            return;
        }
        self.persist("input", "input_schemes", scheme.key());
        let Some(path) = self.config_path().map(Path::to_path_buf) else {
            // 没有配置文件（测试）：至少更新内存里的方案字段，让状态条 / 菜单状态立即跟着变。
            self.config.input_scheme = scheme;
            self.config.full_pinyin = scheme == cloudime_platform::InputScheme::FullPinyin;
            self.config.character_input = matches!(
                scheme,
                cloudime_platform::InputScheme::FullPinyin
                    | cloudime_platform::InputScheme::DualKeyPinyin
                    | cloudime_platform::InputScheme::ShapeCode
            );
            return;
        };
        if let Some(reload) = &mut self.reload {
            reload.last_mtime = mtime(&path);
        }
        match Config::load(&path) {
            Ok(config) => self.apply_config(&config),
            Err(error) => {
                tracing::error!(%error, path = %path.display(), "切换输入方案后重新读取配置失败")
            }
        }
    }

    /// 应用新配置。
    fn apply_config(&mut self, config: &Config) {
        let script_disabled_changed = self.config.script_disabled != config.script.disabled;
        let scripts_dir = self.config.scripts_dir.clone();
        // 脚本的 `cloudime.get_curr_config()` 跟着换成新配置
        self.set_script_config(config);
        self.engine.set_fuzzy(config.input.fuzzy_rules());
        self.engine.set_use_jian_pin(config.input.use_jian_pin);
        // 双键拼音：换配置时一并重挂（切走就把表清掉）
        self.engine.set_shuangpin(
            (config.input.input_schemes == cloudime_platform::InputScheme::DualKeyPinyin)
                .then(cloudime_platform::input_schemes::current_table)
                .flatten(),
        );
        self.engine.set_auxiliary_codes(
            (config.input.input_schemes == cloudime_platform::InputScheme::DualKeyPinyin)
                .then(cloudime_platform::input_schemes::current_auxiliary_boxed)
                .flatten(),
        );
        self.engine
            .set_auxiliary_mode(cloudime_platform::input_schemes::current_auxiliary_mode());
        self.engine.set_show_raw_input(config.input.show_raw_input);
        // 双键拼音单独一份「中英混合输入」（`use_input_scheme.cfg`，不进 `config.toml`）
        self.engine
            .set_shuangpin_mixture_input(cloudime_platform::input_schemes::mixture_input());
        // 形码输入：换配置时一并重挂码表（切走就把表清掉）
        if let Some((table, extended, reverse, strokes, hints)) = (config.input.input_schemes
            == cloudime_platform::InputScheme::ShapeCode)
            .then(cloudime_platform::input_schemes::current_shape_table_and_extended)
            .flatten()
        {
            self.engine.set_shape(Some(table));
            self.engine.set_shape_extended(extended);
            self.engine.set_shape_reverse(reverse);
            self.engine.set_shape_strokes(strokes);
            self.engine.set_shape_hints(hints);
        } else {
            self.engine.set_shape(None);
        }
        // 形码用户词跟着方案走：切方案 / 切回拼音时读对应方案的那份文件
        if config.input.input_schemes == cloudime_platform::InputScheme::ShapeCode
            && let Some(path) = cloudime_platform::input_schemes::current_shape_user_words_path()
        {
            self.engine.learner_mut().set_shape_words_path(&path);
        }
        // 形码的英文混输（方案目录 `.cfg` 的 `mixture_input`）
        self.engine.set_shape_mixture_input(
            config.input.input_schemes == cloudime_platform::InputScheme::ShapeCode
                && cloudime_platform::input_schemes::current_shape_options().mixture_input,
        );
        // 形码候选右侧显示剩余编码（方案目录 `.cfg` 的 `remaining_codes`，缺省开）
        self.engine.set_shape_remaining_codes(
            config.input.input_schemes == cloudime_platform::InputScheme::ShapeCode
                && cloudime_platform::input_schemes::current_shape_options().remaining_codes,
        );
        let shape_options = cloudime_platform::input_schemes::current_shape_options();
        self.engine.set_shape_include_extended(
            config.input.input_schemes == cloudime_platform::InputScheme::ShapeCode
                && shape_options.extended_chars,
        );
        self.engine.set_shape_z_auto_learn(
            config.input.input_schemes == cloudime_platform::InputScheme::ShapeCode
                && shape_options.z_auto_learn,
            shape_options.z_auto_learn_weight,
        );
        // 方案换了：「辅助窗口」的键位映射参考也跟着换一份（内容）
        self.candidates
            .set_auxiliary(cloudime_platform::input_schemes::key_map_layout_for(
                config.input.input_schemes,
            ));
        self.engine.set_mixture_input(config.input.mixture_input);
        self.engine
            .set_character_input_word(config.input.character_input_word);
        self.engine
            .set_v_mode_name_word(config.input.v_mode_name_word);
        self.engine
            .set_punctuation_mapping(config.input.punctuation_mapping());
        self.engine
            .set_half_wide_after_digit(config.input.use_half_wide_punctuation_marks_after_digital);
        self.engine
            .set_association_counts(config.candidate.association_counts());
        // 停键多久之后才出整句候选（`[candidate] sentence_delay_ms`，缺省 500ms）
        self.engine
            .set_sentence_delay(std::time::Duration::from_millis(
                config.candidate.sentence_delay_ms,
            ));
        self.engine.set_traditional_mode(
            config.input.simp_trad_chinese_chars_toggle == cloudime_platform::SimpTrad::Traditional,
        );
        self.engine
            .set_v_mode_time_seconds(config.input.v_mode_time_seconds);
        self.engine
            .set_english_correction(config.input.english_correction);
        self.engine.set_learning(config.general.learning);
        self.engine
            .set_vocabulary_enabled(config.general.vocabulary);
        self.engine
            .set_context_memory(config.candidate.context_memory_seconds);
        if config.word_bank.rare_items {
            self.load_rare_if_needed();
        } else {
            self.engine.clear_rare();
        }
        self.engine.set_rare_enabled(config.word_bank.rare_items);
        // 标点全 / 半角是会话内状态（状态条可切、不进配置文件）：重建配置时沿用当前值，用户刚切的不被热加载冲掉；
        // 但设置页的「中文 / 西文标点」选项本身变了时，要按新选项重置中文 / 英文两份状态。
        let punctuation_mode = config.input.punctuation_mode();
        let punctuation_mode_changed = self.config.punctuation_mode != punctuation_mode;
        let full_width_punctuation = self.config.full_width_punctuation;
        let english_full_width_punctuation = self.config.english_full_width_punctuation;
        let full_width_chars = self.config.full_width_chars;
        // 脚本设的候选窗尺寸（本组句内有效）也一样，别被热加载冲掉
        let script_min_width = self.config.script_min_width;
        let script_page_size = self.config.script_page_size;
        let script_scale = self.config.script_scale;
        // 脚本换的主题也是会话内状态（这次运行一直有效），别被热加载抹掉
        let script_theme = self.config.script_theme.clone();
        self.config = RouterConfig::from(config);
        // `scripts_dir` 不在 `RouterConfig::from` 里（测试缺省不读真实脚本目录），热加载保留启动时那份。
        self.config.scripts_dir = scripts_dir;
        // 后台脚本池线程数也可热加载：增线程立刻生效，缩线程在实例空闲后退出。
        self.script_workers
            .reconfigure(self.config.script_worker_threads);
        if script_disabled_changed {
            self.reload_scripts_from_disk();
        }
        // 候选窗 Caps Lock 退格开关跟着配置热加载走
        self.candidates
            .set_caps_lock_backspace(self.config.caps_lock_as_backspace);
        // 换成不支持逐字输入模式的方案（声笔等）时，把已经开着的模式关掉。
        if !self.character_input_supported() {
            self.engine.set_character_input(false);
        }
        // 本地词典 / 学习状态跟着配置走：换词典、重置学习内容都在这里落地
        self.translate.configure(
            &self.config.translate_dictionary,
            self.config.translate_reset_counter,
        );
        // 脚本设的候选窗尺寸也是会话内状态（组句结束才清）：热加载时别把它抹掉
        self.config.script_min_width = script_min_width;
        self.config.script_page_size = script_page_size;
        self.config.script_scale = script_scale;
        self.config.script_theme = script_theme;
        self.config.full_width_punctuation = full_width_punctuation;
        self.config.english_full_width_punctuation = english_full_width_punctuation;
        self.config.full_width_chars = full_width_chars;
        if punctuation_mode_changed {
            self.config.full_width_punctuation = punctuation_mode.full_width(false);
            self.config.english_full_width_punctuation = punctuation_mode.full_width(true);
        }
        self.refresh_theme_name();
        // 「辅助窗口」的显示方式跟着新配置走（`use_input_scheme.cfg` 的 `key_map_reference`）：
        // 换成「始终跟随候选窗口」时这会儿就把资产带上，不用等下一次组句。
        self.candidates
            .set_auxiliary_mode(self.config.key_map_reference);
        let settings = self.config.render_settings();
        // 别拿 `settings != previous` 当门：那种 `previous` 是拿**此刻磁盘上的主题文件**读出来的，主题文件
        // 先被「确认保存」改过时它已经是新主题，两边相等就把「重新应用同一个主题」吞掉（只有换主题才生效）。
        // 真正「当前生效的设置」只有 painter 知道，交给 `Painter::configure` 比对（没变它自己会跳过）。
        self.candidates.configure(settings.clone());
        // 脚本的量尺也跟上：字体设置变了它自己会重建渲染器
        *self
            .script_render_settings
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = settings;
        self.reconcile_status();
        if punctuation_mode_changed {
            // 设置页切了标点全 / 半角：与状态条点击一样，开着状态切换提示时也弹一次。
            self.check_status_tip();
        }
        self.apply_model_config(
            config.candidate.resolved_local_model(),
            config.candidate.zhiyi_tier.choice_tier(),
            config.candidate.zhiyi_threads(),
        );

        let Some(reload) = &mut self.reload else {
            return;
        };
        reload.update = config.update.clone();
        reload.use_default_phrases = config.phrase.use_default_phrases;
        // 短语库固定在安装目录；自带短语开关可能变了，重新定位并从短语库重读一遍
        if let Some(root) = self
            .reload
            .as_ref()
            .and_then(|reload| reload.dirs.root.clone())
        {
            if let Some(reload) = &mut self.reload {
                reload.dirs.phrase = Some(PhraseStore::locate(&root));
                reload.phrase_files = reload.dirs.phrase_snapshot();
            }
            self.reload_phrases();
        }
    }

    /// 稀有组启动时未读、配置又打开了 `rare_items`：这时才从主词库补齐。
    /// 已经挂着就不重复读；读失败只告警，普通组与本次输入照常可用。
    fn load_rare_if_needed(&mut self) {
        if self.engine.rare_dictionary().is_some() {
            return;
        }
        let Some(path) = self
            .reload
            .as_ref()
            .and_then(|reload| reload.dirs.main_dict.clone())
        else {
            tracing::warn!("稀有词库未加载：没有主词库路径");
            return;
        };
        let started = Instant::now();
        match DictDb::rare_from_path(&path) {
            Ok(rare) if !rare.is_empty() => {
                let words = rare.len();
                self.engine.set_rare(rare);
                tracing::info!(
                    path = %path.display(),
                    words,
                    load_ms = started.elapsed().as_millis(),
                    "稀有词库已按需加载"
                );
            }
            Ok(_) => tracing::warn!(path = %path.display(), "主词库里没有可加载的稀有组"),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "稀有词库按需加载失败")
            }
        }
    }

    /// 从短语库重装短语；读不出来或内容不合法时保持原短语。
    pub(super) fn reload_phrases(&mut self) {
        let Some(reload) = self.reload.as_ref() else {
            return;
        };
        let Some(store) = reload.dirs.phrase.clone() else {
            return;
        };
        let use_default = reload.use_default_phrases;
        match store.load(use_default) {
            Ok(phrases) => {
                if let Err(error) = self.engine.set_custom_phrases(phrases) {
                    tracing::warn!(%error, "短语库内容不合法，保持原短语");
                }
            }
            Err(error) => tracing::warn!(%error, "短语库读不出来，保持原短语"),
        }
    }
}
