//! 组句的展示状态：缓冲变化时重查候选并重建 [`Composed`]，高亮 / 翻页，按状态生成给 DLL 的帧。

mod state;

use std::time::Instant;

use cloudime_core::{Candidate, CandidateKind, CandidateLayout, CandidateList, Query};
use cloudime_platform::LayoutMode;
use cloudime_platform::PreeditMode;
use cloudime_platform::protocol::{Frame, PreeditKind, PreeditSegment, TipChoices, VHelp};

pub(super) use self::state::Composed;
use super::Router;
use super::u_mode::UModeKind;
use crate::dispatch::{UModeHelp, VModeScheme};
use crate::ui::v_mode::{HelpMode, help_content};

/// 展开「更多候选项」时一屏几列（竖排）；横排用的列数就是候选项个数（也就是一屏 5 行）。
const EXPAND_COLUMNS: usize = 5;

impl Router {
    /// 一页几个候选：没展开就是设置里的候选项个数（脚本可以用
    /// `cloudime.candidate.set_page_size` 在本组句内改它）；展开「更多候选项」时是一整屏
    /// （竖排 5 列、横排 5 行，都是 5 × 候选项个数）。
    pub(super) fn page_size(&self) -> usize {
        let base = self
            .config
            .script_page_size
            .unwrap_or(self.config.page_size);
        if self.show_more {
            base * EXPAND_COLUMNS
        } else {
            base
        }
    }

    /// 展开「更多候选项」时一行排几格；`0` = 没展开，渲染器按竖排 / 横排画。
    /// 竖排展开成 5 列（行数就是候选项个数），横排展开成 5 行（列数就是候选项个数）。
    pub(super) fn grid_columns(&self) -> usize {
        if !self.show_more {
            return 0;
        }
        match self.config.layout {
            LayoutMode::Vertical => EXPAND_COLUMNS,
            LayoutMode::Horizontal => self.config.page_size,
        }
    }

    /// 缓冲变化后：按 Engine 状态重建 [`Composed`]，归零高亮。
    pub(super) fn recompose(&mut self) {
        // 额外内容是「这一屏候选」的：重算先清掉，脚本在 `candidates` 事件或异步回调里重新写，
        // 避免旧拼音的云候选继续挂在候选窗上。
        self.extra.clear();
        if self.i_mode && self.recompose_i_mode() {
            return;
        }
        if self.word_locate.is_some() {
            if self.engine.composition().is_empty() {
                self.word_locate = None;
            } else {
                self.recompose_word_locate();
                return;
            }
        }
        // 鼠标正指着高亮那一格时不归零：用户是拿鼠标点着那一格在打字，拉回页首之后高亮条还会补一段
        // 从页首滑到鼠标那儿的动画，看着像它自己跑过去。保持不动就是「钉在鼠标上」（收起态同理）。
        let page_size = self.page_size();
        let pinned = self
            .hover_cell
            .is_some_and(|cell| self.highlight % page_size == cell);
        if !pinned {
            self.highlight = 0;
        }
        self.navigated = false;
        if self.engine.composition().is_empty() {
            // 候选窗口要收起来了：逐字输入模式只在窗口显示期间有效，跟着一起关。
            self.engine.set_character_input(false);
            self.composed = None;
            self.candidate_weights.clear();
            self.mark_script_candidates_dirty();
            self.stop_rescoring();
            // 这次组句完了：下一段拼音的候选窗从收起来的样子出现（展开只活在一次组句里）
            self.show_more = false;
            self.hover_cell = None;
            if self.u_mode.take().is_some() {
                self.candidates.set_symbol_aux(None);
            }
            self.word_locate = None;
            return;
        }
        if let Some((items, preedit_text)) = self
            .u_mode
            .as_ref()
            .filter(|u_mode| u_mode.is_input())
            .map(|u_mode| (u_mode.input_candidates(), u_mode.preedit_text()))
        {
            self.highlight = 0;
            self.navigated = false;
            self.candidate_weights.clear();
            self.stop_rescoring();
            self.show_more = false;
            self.hover_cell = None;
            let cursor = preedit_text.chars().count();
            self.composed = Some(Composed::Candidates {
                preedit: vec![PreeditSegment {
                    text: preedit_text,
                    kind: PreeditKind::Typed,
                }],
                cursor,
                layout: CandidateLayout::new(items, page_size),
            });
            self.mark_script_candidates_dirty();
            return;
        }
        if let Some((highlight, items)) = self
            .u_mode
            .as_ref()
            .filter(|u_mode| u_mode.is_symbol())
            .map(|u_mode| (u_mode.category_index(), u_mode.candidates()))
        {
            self.highlight = highlight;
            self.navigated = false;
            self.composed = Some(Composed::Candidates {
                preedit: vec![PreeditSegment {
                    text: "u".to_owned(),
                    kind: PreeditKind::Typed,
                }],
                cursor: 1,
                layout: CandidateLayout::new(items, page_size),
            });
            self.mark_script_candidates_dirty();
            return;
        }
        self.attach_loaded_model();
        // 只有脚本可能要看 Core 的排序数字时才把权重留一份（没脚本就完全不多花这一步）
        let wants_weights = self.has_candidate_scripts()
            || self.scripts.has_pending_requests()
            || self.script_pool.has_running_background();
        let query_started = Instant::now();
        let query = self.engine.query().ok();
        if crate::timing::enabled() {
            if let Some(query) = &query {
                tracing::info!(
                    target: "cloudime_timing",
                    parse_us = query.timings.parse.as_micros() as u64,
                    lookup_us = query.timings.lookup.as_micros() as u64,
                    rank_us = query.timings.rank.as_micros() as u64,
                    total_us = query_started.elapsed().as_micros() as u64,
                    candidates = query.candidates.items.len(),
                    "候选查询"
                );
            } else {
                tracing::info!(
                    target: "cloudime_timing",
                    total_us = query_started.elapsed().as_micros() as u64,
                    "候选查询失败"
                );
            }
        }
        let built = query.map(|query| {
            let character_shape = self.engine.character_input() && self.engine.shape().is_some();
            let (preedit, cursor) = marked_parts(
                &query,
                self.engine.character_input(),
                character_shape,
                self.engine.composition().last_selected_is_letters(),
                self.config.correction_display,
            );
            (
                query.candidates.items.clone(),
                wants_weights.then(|| query.weights.clone()),
                preedit,
                cursor,
            )
        });
        self.composed = Some(match built {
            Some((items, weights, preedit, cursor)) => {
                // Core 的排名权重跟着候选一起留着：脚本的 `candidates` 载荷要用（按文本查）
                self.candidate_weights = weights.unwrap_or_default();
                let layout = CandidateLayout::new(items, page_size);
                Composed::Candidates {
                    preedit,
                    cursor,
                    layout,
                }
            }
            None => {
                self.candidate_weights.clear();
                // 查询失败也带上已选文本（`云朵shurufa` 里拼音段切不动时仍在组句）。
                let raw = self.engine.raw_preedit();
                let cursor = raw.text[..raw.cursor_bytes].chars().count();
                Composed::Raw {
                    text: raw.text,
                    cursor,
                }
            }
        });
        self.mark_script_candidates_dirty();
        if pinned {
            // 新候选可能比刚才少，钉住的下标夹回去
            let count = self.candidate_count();
            self.highlight = self.highlight.min(count.saturating_sub(1));
        }
        self.schedule_rescoring();
        self.schedule_sentence();
        // 引擎排完了：交给脚本看一眼能不能改候选顺序 / 显示（没人登记就什么都不做）
        if self.has_candidate_scripts() {
            self.let_scripts_reorder_candidates();
        }
        // 双键拼音开着辅助码、又敲了大写辅助码却一个候选都没剩下：给一行提示。
        // 脚本这一拍给过 `notice` 就以脚本的为准。
        if self.notice.is_none() {
            self.notice = self.auxiliary_filter_notice();
        }
    }

    /// i 模式的候选：只有 `i` 时列脚本；中英混输下超过一个字母时只查英文词。
    ///
    /// 返回 `false` 表示不归 i 模式管（例如缓冲区非空却被清掉），调用方继续走普通重算。
    fn recompose_i_mode(&mut self) -> bool {
        let text = self.engine.composition().text().to_owned();
        if text.is_empty() {
            self.set_i_mode(false);
            return false;
        }
        let page_size = self.page_size();
        if text.chars().count() <= 1 {
            let items: Vec<Candidate> = self
                .scripts
                .script_infos()
                .iter()
                .filter(|info| info.i_mode)
                .map(|info| Candidate {
                    text: info.id.clone(),
                    display: Some(info.name.clone()),
                    kind: CandidateKind::Shortcut,
                    syllables: Vec::new(),
                    reading: None,
                    auxiliary: None,
                    auxiliary_typed: None,
                    syllable_correction: None,
                })
                .collect();
            self.highlight = self.highlight.min(items.len().saturating_sub(1));
            self.candidate_weights.clear();
            self.stop_rescoring();
            self.show_more = false;
            self.hover_cell = None;
            self.composed = Some(Composed::Candidates {
                preedit: vec![PreeditSegment {
                    text: "i".to_owned(),
                    kind: PreeditKind::Typed,
                }],
                cursor: 1,
                layout: CandidateLayout::new(items, page_size),
            });
            self.mark_script_candidates_dirty();
            return true;
        }
        if !self.mixture_enabled() {
            return false;
        }
        let query = self.engine.query_english_words();
        let (preedit, cursor) =
            marked_parts(&query, false, false, false, self.config.correction_display);
        self.candidate_weights = query.weights;
        self.stop_rescoring();
        self.show_more = false;
        self.hover_cell = None;
        self.composed = Some(Composed::Candidates {
            preedit,
            cursor,
            layout: CandidateLayout::new(query.candidates.items, page_size),
        });
        self.mark_script_candidates_dirty();
        true
    }

    /// 双键拼音带辅助码时，敲了大写辅助码却筛到一个候选都不剩 → 「辅助码对不上」。
    /// 没开双拼 / 没开辅助码 / 没敲大写 / 还有候选 → `None`。
    fn auxiliary_filter_notice(&self) -> Option<String> {
        let table = self.engine.shuangpin()?;
        if !table.auxiliary {
            return None;
        }
        self.engine.auxiliary_codes()?;
        if !self.engine.composition().has_shifted() {
            return None;
        }
        (self.candidate_count() == 0).then(|| "辅助码对不上，没有候选".to_owned())
    }

    /// 高亮移动 `delta`，夹在 `[0, 末尾]`，到页边自然换页。收起态的方向键用它。
    pub(super) fn move_highlight(&mut self, delta: isize) {
        let count = self.candidate_count();
        if count == 0 {
            self.highlight = 0;
            return;
        }
        let next = (self.highlight as isize + delta).clamp(0, count as isize - 1) as usize;
        self.navigated |= next != self.highlight;
        self.highlight = next;
    }

    /// 展开态的方向键：高亮在网格里上下移 `rows` 行 / 左右移 `columns` 列（本行内），
    /// 走到这一屏的边上就不动。返回是否真动了。
    pub(super) fn move_highlight_in_grid(&mut self, rows: isize, columns: isize) -> bool {
        let grid = self.grid_columns();
        let page_size = self.page_size();
        if grid == 0 || page_size == 0 {
            return false;
        }
        let count = self.candidate_count();
        let page_start = self.highlight / page_size * page_size;
        // 一屏里实际有几个：最后一屏可能不满
        let page_len = (count - page_start).min(page_size);
        if page_len == 0 {
            return false;
        }
        let index = self.highlight - page_start;
        let target = if rows != 0 {
            let row = index / grid;
            let target_row = row as isize + rows;
            if target_row < 0 || target_row as usize >= page_len.div_ceil(grid) {
                return false;
            }
            target_row as usize * grid + index % grid
        } else {
            let target = index as isize + columns;
            // 左右不越过本行：末行不满时走到这一行最后一个就停
            if target < 0 || target as usize / grid != index / grid {
                return false;
            }
            target as usize
        };
        if target >= page_len || target == index {
            return false;
        }
        self.navigated = true;
        self.highlight = page_start + target;
        true
    }

    /// 展开 / 收起「更多候选项」（组句里的 Tab）。没有候选（查询失败）时什么也不做。
    pub(super) fn toggle_show_more(&mut self) {
        if !matches!(self.composed, Some(Composed::Candidates { .. })) {
            return;
        }
        self.show_more = !self.show_more;
        self.navigated = true;
        // 一页的格数跟着变（展开后一屏 = 5 × 候选项个数），布局按新的页大小重排；
        // 高亮是跨页下标，还指着同一个候选，页码跟着重算。
        let page_size = self.page_size();
        if let Some(Composed::Candidates { layout, .. }) = self.composed.as_mut() {
            layout.set_page_size(page_size);
        }
    }

    /// 滚轮翻页：只换**这一页的内容**，高亮条**留在窗口的同一格**（原来在第几格，翻完还在第几格），
    /// 与「编辑拼音不把高亮拉回页首」是同一个意思。键盘翻页仍走 [`Self::page`]（落到新页第一个）。
    pub(super) fn scroll(&mut self, step: isize) {
        let page_size = self.page_size().max(1);
        let count = self.candidate_count();
        if count == 0 {
            return;
        }
        let current = self.highlight / page_size;
        let cell = self.highlight % page_size;
        let last = (count - 1) / page_size;
        let target = (current as isize + step).clamp(0, last as isize) as usize;
        if target == current {
            return;
        }
        // 目标页可能不满（最后一页）：格号夹到这一页的最后一个
        let page_len = (count - target * page_size).min(page_size);
        self.highlight = target * page_size + cell.min(page_len - 1);
        self.navigated = true;
        self.engine.note_page_turn();
    }

    /// 翻 `step` 页，高亮落到目标页第一个候选。
    pub(super) fn page(&mut self, step: isize) {
        let current = self.highlight / self.page_size().max(1);
        let target = (current as isize + step).max(0) as usize;
        self.goto_page(target);
    }

    /// 跳到第 `page` 页（从 0 起），高亮落到页首；越界夹到最后一页。
    pub(super) fn goto_page(&mut self, page: usize) {
        let count = self.candidate_count();
        let page_size = self.page_size();
        if count == 0 || page_size == 0 {
            self.highlight = 0;
            return;
        }
        let target = page.min((count - 1) / page_size);
        if target != self.highlight / page_size {
            self.navigated = true;
            self.engine.note_page_turn();
        }
        self.highlight = (target * page_size).min(count - 1);
    }

    pub(super) fn candidate_count(&self) -> usize {
        match &self.composed {
            Some(Composed::Candidates { layout, .. }) => layout.len(),
            _ => 0,
        }
    }

    /// 候选布局里第 `index` 个（跨页下标）。
    pub(super) fn layout_candidate(&self, index: usize) -> Option<Candidate> {
        match &self.composed {
            Some(Composed::Candidates { layout, .. }) => layout.candidate(index).cloned(),
            _ => None,
        }
    }

    /// 选中第 `index` 个候选：候选把整段转换完时返回要上屏的文本，只吃一部分时返回 `None`
    /// （这一选择并进组句，壳重画预编辑即可）。没有这一格也返回 `None`。
    pub(super) fn commit_index(&mut self, index: usize) -> Option<String> {
        if self.word_locate.is_some() {
            return self.word_commit_candidate(index);
        }
        if let Some(mut u_mode) = self.u_mode.clone().filter(|u_mode| u_mode.is_symbol()) {
            if index < 6 {
                u_mode.set_category(index);
                self.u_mode = Some(u_mode);
                self.highlight = index;
                self.update_u_aux();
            }
            return None;
        }
        let candidate = self.layout_candidate(index)?;
        // 取名模式里选中还没带名字的姓氏（`v#wang` → `v#王`）、或者逐个取的名字字
        // （`v#戴shi` → `v#戴石`）：留在组句里，下一屏再接着取。
        if self.engine.name_selection_keeps_composing(&candidate.text) {
            self.engine.select_name_part(&candidate.text);
            return None;
        }
        let commit = if self.u_mode.as_ref().is_some_and(|u_mode| u_mode.is_input()) {
            // 拆字 / 码点候选只查字，不记词频 / 选择学习，也不触发删词撤回。
            self.engine.commit_without_retraction(&candidate)?
        } else {
            self.engine.commit(&candidate)?
        };
        Some(self.apply_candidate_spacing(&candidate, commit))
    }

    /// 宿主 UIElement 的 `SetSelection`：页内下标落到当前页的绝对高亮。
    pub(super) fn ui_element_select(&mut self, index: usize) {
        let count = self.candidate_count();
        let page_size = self.page_size().max(1);
        if count == 0 {
            return;
        }
        let page_start = (self.highlight / page_size) * page_size;
        let page_len = (count - page_start).min(page_size);
        if index < page_len {
            self.highlight = page_start + index;
            self.navigated = true;
        }
    }

    /// 宿主 UIElement 的 `Finalize`：提交当前高亮；整段提交时返回空帧 + 上屏文本。
    pub(super) fn ui_element_finalize(&mut self) -> (Frame, Option<String>) {
        let index = self.highlight;
        let text = (self.candidate_count() > 0)
            .then(|| self.commit_index(index))
            .flatten();
        if text.is_some() {
            self.reset_composition();
            (Frame::default(), text)
        } else {
            self.recompose();
            (self.current_frame(), None)
        }
    }

    /// 按当前状态生成一帧：没在组句给空帧；否则给高亮所在的那一页。
    ///
    /// **特殊候选窗口**（TSF 进程内自绘）没有 Server 侧的渲染数据，角标与翻译 Tip 也随这一帧下发；
    /// 普通 DLL 会忽略这两个字段，行为不变。
    pub(super) fn current_frame(&self) -> Frame {
        let mut frame = self.raw_frame();
        if !frame.is_empty() {
            frame.badges = self.candidate_badges(&frame);
            if self.word_locate.is_none()
                && !self.apply_choices(&mut frame)
                && self.config.translate_enabled
            {
                frame.tip = self.translate.tip(&self.highlighted_text());
            }
        }
        self.decorate_frame(&mut frame);
        frame
    }

    /// 自绘候选窗用的帧：多释义选择时整屏换成释义，否则在底部那一行补上翻译 Tip。
    /// 特殊候选窗口按同一份帧画（不再有“DLL 用不上”的字段）。
    pub(super) fn self_drawn_frame(&self) -> Frame {
        let mut frame = self.raw_frame();
        if self.word_locate.is_none() && self.apply_choices(&mut frame) {
            return frame;
        }
        if self.config.translate_enabled && self.word_locate.is_none() {
            frame.tip = self.translate.tip(&self.highlighted_text());
        }
        self.decorate_frame(&mut frame);
        frame
    }

    /// 多释义选择（`Ctrl + 反引号`）：整屏换成「词条 + 各条释义」。
    /// 返回 `true` 表示这一帧是释义屏，调用方不用再补翻译 Tip。
    fn apply_choices(&self, frame: &mut Frame) -> bool {
        let Some(choices) = self.translate.choices() else {
            return false;
        };
        frame.tip = None;
        // 释义选择不是候选页那一屏：高亮是「第几条释义」，页码由壳那边按 `tip_choices` 去掉
        frame.highlight = choices.highlight;
        // 展开态（Tab）下临时收回单列 / 单行：这一屏是释义列表，不该按候选网格铺
        frame.columns = 0;
        frame.tip_choices = Some(TipChoices {
            word: choices.word.clone(),
            senses: choices.senses.clone(),
        });
        true
    }

    /// 当前 u 模式是否要显示辅助说明窗口（裸 `u` 字母输入 / `u@` 拆字 / `u#` 码点）。
    pub(super) fn u_help_mode(&self) -> Option<UModeHelp> {
        let u_mode = self.u_mode.as_ref()?;
        match u_mode.kind() {
            UModeKind::Letter if self.engine.composition().text() == "u" => Some(UModeHelp::Letter),
            UModeKind::Chaizi => Some(UModeHelp::Chaizi),
            UModeKind::Unicode => Some(UModeHelp::Unicode),
            _ => None,
        }
    }

    /// 帧上只影响「画」的附加内容：u 模式提示、表达式面板藏序号、在线翻译行。
    fn decorate_frame(&self, frame: &mut Frame) {
        // u 模式：拼音串只有裸 `u` / `u@` / `u#` 时隐藏翻译 Tip（提示本身改在辅助说明窗口显示）；
        // 多打出字母（up / undo…）就恢复普通 Tip 与页码，英文单词和符号输入互不打扰。
        if let Some(u_mode) = self.u_mode.as_ref() {
            match u_mode.kind() {
                UModeKind::Chaizi | UModeKind::Unicode => {
                    frame.tip = None;
                }
                UModeKind::Letter if self.engine.composition().text() == "u" => {
                    frame.tip = None;
                }
                UModeKind::Symbol if self.mixture_enabled() => {
                    frame.tip = Some(hint_tip("按空格退出符号输入"));
                }
                _ => {}
            }
        }
        // 以词定字模式：拼音行在候选窗和目标窗口都暂时隐藏，翻译 Tip 与在线翻译行一并屏蔽；
        // 原先翻译 Tip 的位置显示模式名（候选项文本色），额外内容区显示关闭 / 退出提示。
        let word_locate = self.word_locate.is_some();
        if word_locate {
            frame.tip = None;
            frame.tip_label = Some("以词定字模式".to_owned());
            frame.hints = vec![
                "按Ctrl+主键盘/关闭".to_owned(),
                "按Escape退出输入".to_owned(),
            ];
            frame.hint_badges = vec![None, None];
        } else if !self.extra.is_empty() {
            frame.hints = self.extra.iter().map(|line| line.text.clone()).collect();
            frame.hint_badges = self.extra.iter().map(|line| line.badge.clone()).collect();
        }
        // 表达式计算面板：只有一条「结果」候选，不画序号
        frame.hide_index = self.engine.calculator();
        // 在线翻译那一行（`Ctrl+T`）与本地 Tip 无关：单独看它自己的状态
        frame.online = if word_locate {
            None
        } else {
            self.online.line()
        };
        // u 模式符号窗口：键位映射面板随帧下发（特殊候选窗口把它并在右侧；常规窗口仍用辅助窗口）。
        frame.symbol_aux = self
            .u_mode
            .as_ref()
            .filter(|u_mode| u_mode.is_symbol())
            .map(|u_mode| {
                u_mode.symbol_layout(&self.config.symbol_font, &self.config.japanese_font)
            });
        // 说明面板（u 模式提示 / V 模式 / 高级计算）：同样并到特殊候选窗口右侧，常规窗口仍用独立辅助窗口。
        frame.v_help = self.help_panel();
    }

    /// 说明面板的内容：u 模式提示、V 模式 / 高级计算界面，与 `ui::v_mode` 那扇独立辅助窗口同源，
    /// 只是换成随帧下发的纯文本，由渲染端按自己的字族折行。
    fn help_panel(&self) -> Option<VHelp> {
        let scheme = if self.engine.shape_max_code_length().is_some() {
            VModeScheme::Shape
        } else if self.engine.shuangpin().is_some() {
            VModeScheme::DoublePinyin
        } else {
            VModeScheme::Pinyin
        };
        let mode = match self.u_help_mode() {
            Some(UModeHelp::Letter) => HelpMode::ULetter,
            Some(UModeHelp::Chaizi) => HelpMode::UChaizi,
            Some(UModeHelp::Unicode) => HelpMode::UUnicode,
            None if self.engine.calculator() => HelpMode::Calculator,
            None if self.engine.expression_mode() && self.engine.composition().text() == "v" => {
                HelpMode::VMode
            }
            None => return None,
        };
        let (title, paragraphs, footer) = help_content(mode, scheme);
        Some(VHelp {
            title: title.to_owned(),
            paragraphs: paragraphs
                .iter()
                .filter(|paragraph| !paragraph.is_empty())
                .map(|paragraph| (*paragraph).to_owned())
                .collect(),
            footer: footer.map(str::to_owned),
        })
    }

    /// 当前高亮候选的文本：本地词典按它查词条。
    pub(super) fn highlighted_text(&self) -> String {
        self.layout_candidate(self.highlight)
            .map(|candidate| candidate.text)
            .unwrap_or_default()
    }

    /// 独占全屏或宿主接管候选绘制时候选窗不显示，编码必须留在组合区：不管用户配的是
    /// `both` / `window`，一律 inline。
    fn effective_preedit_mode(&self, configured: PreeditMode) -> PreeditMode {
        preedit_mode_for(
            configured,
            crate::fullscreen::exclusive_cached() || self.ui_suppressed_by_host(),
        )
    }

    fn raw_frame(&self) -> Frame {
        match &self.composed {
            None => Frame::default(),
            Some(Composed::Raw { text, cursor }) => Frame {
                preedit: vec![PreeditSegment {
                    text: text.clone(),
                    kind: PreeditKind::Typed,
                }],
                preedit_mode: self.effective_preedit_mode(self.config.preedit),
                cursor: *cursor,
                candidates: CandidateList { items: Vec::new() },
                badges: Vec::new(),
                // 没有候选时不给 `usize::MAX` 当哨兵：32 位 DLL 的 usize 是 32 位，
                // u64::MAX 会解码失败（表现为按键被放行、组句丢掉），这里给 0 就行（没有候选，谁也不会去索引）
                highlight: 0,
                page: 0,
                page_count: 1,
                layout: self.config.layout,
                columns: 0,
                tip: None,
                tip_label: None,
                online: None,
                hide_index: false,
                tip_choices: None,
                notice: self.notice.clone(),
                hints: Vec::new(),
                hint_badges: Vec::new(),
                hide_page: false,
                symbol_aux: None,
                v_help: None,
            },
            Some(Composed::Candidates {
                preedit,
                cursor,
                layout,
                ..
            }) => {
                let page_size = self.page_size();
                let highlight = self.highlight.min(layout.len().saturating_sub(1));
                let page = highlight / page_size;
                let items: Vec<Candidate> = layout.page(page).to_vec();
                let candidates = CandidateList { items };
                // 符号窗口期间不放行内组句：TSF 的组句会把宿主上下文收成一小段，退格 / 删除
                // 就删不到已经上屏的符号（记事本实测）。当前模式由符号窗口本身提示。
                let preedit_mode = if self.u_mode.as_ref().is_some_and(|u| u.is_symbol()) {
                    self.effective_preedit_mode(PreeditMode::Window)
                } else {
                    self.effective_preedit_mode(self.config.preedit)
                };
                // 以词定字模式：拼音串内容不在候选窗显示，TSF 收到空 preedit 也会把目标窗口
                // 的行内拼音收掉；原拼音另存在 `WordLocate` 里，退出时照旧恢复。
                let hide_preedit = self.word_locate.is_some();
                Frame {
                    preedit: if hide_preedit {
                        Vec::new()
                    } else {
                        preedit.clone()
                    },
                    preedit_mode,
                    cursor: if hide_preedit { 0 } else { *cursor },
                    candidates,
                    badges: Vec::new(),
                    highlight: highlight - page * page_size,
                    page,
                    page_count: layout.pages().max(1),
                    layout: self.config.layout,
                    columns: self.grid_columns(),
                    tip: None,
                    tip_label: None,
                    online: None,
                    hide_index: false,
                    tip_choices: None,
                    notice: self.notice.clone(),
                    hints: Vec::new(),
                    hint_badges: Vec::new(),
                    hide_page: false,
                    symbol_aux: None,
                    v_help: None,
                }
            }
        }
    }
}

/// 底部那一行的一句提示（表达式模式的用法提示）：借 `Tip` 的 `learned` 拿深灰那个颜色。
fn hint_tip(text: &str) -> cloudime_translate::Tip {
    cloudime_translate::Tip {
        word: String::new(),
        learned: true,
        senses: vec![cloudime_translate::Sense {
            pos: None,
            text: text.to_owned(),
            reading: None,
        }],
    }
}

/// 全屏独占时不管用户怎么配，都强制行内编码，避免候选窗和编码栏同时消失。
fn preedit_mode_for(configured: PreeditMode, exclusive_fullscreen: bool) -> PreeditMode {
    if exclusive_fullscreen {
        PreeditMode::Inline
    } else {
        configured
    }
}

/// 一次查询的拼音行分段与光标。
/// 光标用 Core 的映射：自动补的 `'` 会让显示串比敲的长。
///
/// `rest_from_start`：上一次提交的是原样字母（逐字输入模式里回车输出的 `c`），
/// 剩下的拼音整段画角标色 —— 那一段不再是「当前音节」，用户接着按回车输出的还是字母。
pub(super) fn marked_parts(
    query: &Query,
    character: bool,
    character_shape: bool,
    rest_from_start: bool,
    show_correction: bool,
) -> (Vec<PreeditSegment>, usize) {
    let mut preedit: Vec<PreeditSegment> = query
        .marked_segments_with(show_correction)
        .iter()
        .map(Into::into)
        .collect();
    if character_shape {
        if let Some(index) = preedit
            .iter()
            .rposition(|segment| segment.kind == PreeditKind::Typed)
        {
            split_shape_character_rest(&mut preedit, index, rest_from_start);
        }
    } else if character
        && query.typed_display.is_none()
        && query.displayed_correction(show_correction).is_none()
        && let Some(first) = query
            .segmentations
            .first()
            .and_then(|segmentation| segmentation.syllables.first())
    {
        let first_chars = if rest_from_start {
            0
        } else {
            first.text.chars().count()
        };
        split_character_rest(&mut preedit, first_chars);
    }
    (preedit, query.segments_cursor_with(show_correction))
}

/// 五笔逐字输入模式：当前单字码段（最多 4 个码位或到 `'`）保持普通色，后面的字码段画 `Rest`。
fn split_shape_character_rest(
    segments: &mut Vec<PreeditSegment>,
    index: usize,
    rest_from_start: bool,
) {
    let text = &segments[index].text;
    let chars: Vec<char> = text.chars().collect();
    let mut prefix_chars = 0usize;
    if !rest_from_start {
        let mut positions = 0usize;
        for c in &chars {
            prefix_chars += 1;
            if *c == '\'' {
                break;
            }
            positions += 1;
            if positions >= 4 {
                break;
            }
        }
    }
    if prefix_chars == 0 {
        segments[index].kind = PreeditKind::Rest;
        return;
    }
    if prefix_chars >= chars.len() {
        return;
    }
    let rest: String = chars[prefix_chars..].iter().collect();
    segments[index].text = chars[..prefix_chars].iter().collect();
    segments.insert(
        index + 1,
        PreeditSegment {
            text: rest,
            kind: PreeditKind::Rest,
        },
    );
}

/// 逐字输入模式：把拼音行最后一段（未选拼音）按第一个音节切开，
/// 第一个音节保持普通拼音色，其余音节标成 `Rest`（角标色）。
/// `first_chars == 0` 时整段都是 `Rest`（刚提交过原样字母）。
fn split_character_rest(segments: &mut Vec<PreeditSegment>, first_chars: usize) {
    let Some(index) = segments
        .iter()
        .rposition(|segment| segment.kind == PreeditKind::Typed)
    else {
        return;
    };
    let text = &segments[index].text;
    // 最后一段也可能是已选文本（中文）：只切纯拼音段。
    if !text.chars().all(|c| c.is_ascii_alphabetic() || c == '\'') {
        return;
    }
    if first_chars == 0 {
        segments[index].kind = PreeditKind::Rest;
        return;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut split = first_chars.min(chars.len());
    if chars.get(split) == Some(&'\'') {
        split += 1;
    }
    if split >= chars.len() {
        return;
    }
    let rest: String = chars[split..].iter().collect();
    segments[index].text = chars[..split].iter().collect();
    segments.insert(
        index + 1,
        PreeditSegment {
            text: rest,
            kind: PreeditKind::Rest,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_character_preedit_marks_the_rest_characters() {
        let mut segments = vec![PreeditSegment {
            text: "fcu;msu;".to_owned(),
            kind: PreeditKind::Typed,
        }];
        split_shape_character_rest(&mut segments, 0, false);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].text, "fcu;");
        assert_eq!(segments[0].kind, PreeditKind::Typed);
        assert_eq!(segments[1].text, "msu;");
        assert_eq!(segments[1].kind, PreeditKind::Rest);

        let mut segments = vec![PreeditSegment {
            text: "fcu'abcd".to_owned(),
            kind: PreeditKind::Typed,
        }];
        split_shape_character_rest(&mut segments, 0, false);
        assert_eq!(segments[0].text, "fcu'");
        assert_eq!(segments[1].text, "abcd");
        assert_eq!(segments[1].kind, PreeditKind::Rest);

        // 满 4 码自动分段；只有一段时不拆。
        let mut segments = vec![PreeditSegment {
            text: "abcdfcu;".to_owned(),
            kind: PreeditKind::Typed,
        }];
        split_shape_character_rest(&mut segments, 0, false);
        assert_eq!(segments[0].text, "abcd");
        assert_eq!(segments[1].text, "fcu;");
        assert_eq!(segments[1].kind, PreeditKind::Rest);

        let mut segments = vec![PreeditSegment {
            text: "fcu;".to_owned(),
            kind: PreeditKind::Typed,
        }];
        split_shape_character_rest(&mut segments, 0, false);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].kind, PreeditKind::Typed);
    }

    #[test]
    fn character_preedit_marks_the_rest_syllables() {
        let mut segments = vec![PreeditSegment {
            text: "yun'duo".to_owned(),
            kind: PreeditKind::Typed,
        }];
        split_character_rest(&mut segments, 3);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].text, "yun'");
        assert_eq!(segments[0].kind, PreeditKind::Typed);
        assert_eq!(segments[1].text, "duo");
        assert_eq!(segments[1].kind, PreeditKind::Rest);

        // 当前已经是最后一个音节：整段保持普通色。
        let mut segments = vec![PreeditSegment {
            text: "duo".to_owned(),
            kind: PreeditKind::Typed,
        }];
        split_character_rest(&mut segments, 3);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].text, "duo");

        // 刚提交过原样字母（`点脑c` + `pu`）：剩下整段都画角标色，不再高亮下一个音节。
        let mut segments = vec![
            PreeditSegment {
                text: "点脑c".to_owned(),
                kind: PreeditKind::Typed,
            },
            PreeditSegment {
                text: "pu".to_owned(),
                kind: PreeditKind::Typed,
            },
        ];
        split_character_rest(&mut segments, 0);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].kind, PreeditKind::Typed);
        assert_eq!(segments[1].text, "pu");
        assert_eq!(segments[1].kind, PreeditKind::Rest);
    }

    #[test]
    fn exclusive_fullscreen_forces_inline_preedit() {
        assert_eq!(
            preedit_mode_for(PreeditMode::Window, true),
            PreeditMode::Inline
        );
        assert_eq!(
            preedit_mode_for(PreeditMode::Both, true),
            PreeditMode::Inline
        );
        assert_eq!(
            preedit_mode_for(PreeditMode::Window, false),
            PreeditMode::Window
        );
    }
}
