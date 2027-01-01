//! Tab 展开「更多候选项」与分页的三端约定。
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::dispatch::key::codes;
use crate::dispatch::{
    CandidateEvent, CandidateSink, RenderSettings, Router, RouterConfig, UModeHelp,
};
use cloudime_core::{Candidate, CandidateKind, CustomPhrase, Engine, NameTables};
use cloudime_dictionary::{Dictionary, WordList};
use cloudime_platform::LayoutMode;
use cloudime_platform::MouseWordSelection;
use cloudime_platform::PreeditMode;
use cloudime_platform::input_schemes::KeyMapReference;
use cloudime_platform::protocol::{
    ClientMessage, Frame, KeyEvent, KeyModifiers, KeyOutcome, OnlineLine, OnlineState,
    PROTOCOL_VERSION, ScreenRect, ServerMessage, SessionId,
};
use cloudime_translate::Sense;

use crate::speech;

/// 记下每次 `show` 的帧与矩形，验证「位置变了但帧没变」的重画。
#[derive(Default)]
struct Recorded {
    shows: Mutex<Vec<(Frame, ScreenRect)>>,
    /// 「辅助窗口」被开关了几次（`CandidateSink::auxiliary_toggle`）。
    auxiliary_toggles: Mutex<u32>,
    /// 下发给候选窗口的键位映射参考显示方式（`CandidateSink::set_auxiliary_mode`）。
    auxiliary_modes: Mutex<Vec<KeyMapReference>>,
    /// 模拟候选窗当前是不是反向竖排。
    reversed: Mutex<bool>,
    /// u 模式按 Tab 拉起特殊字符输入器的次数（`CandidateSink::open_special_symbols`）。
    special_symbols_opened: Mutex<u32>,
    /// u 模式辅助说明窗口的更新记录（`CandidateSink::set_u_mode_help`）。
    u_mode_help: Mutex<Vec<Option<UModeHelp>>>,
    /// 模拟候选窗当前是否实际可见（`CandidateSink::is_showing`）。
    showing: Mutex<bool>,
}

struct RecordingSink(Arc<Recorded>);

impl CandidateSink for RecordingSink {
    fn show(
        &self,
        frame: Frame,
        _badges: Vec<Option<char>>,
        rect: ScreenRect,
        _sentence_pending: bool,
    ) {
        self.0.shows.lock().unwrap().push((frame, rect));
    }

    fn hide(&self) {}

    fn configure(&self, _settings: RenderSettings) {}

    fn auxiliary_toggle(&self) {
        *self.0.auxiliary_toggles.lock().unwrap() += 1;
    }

    fn set_auxiliary_mode(&self, mode: KeyMapReference) {
        self.0.auxiliary_modes.lock().unwrap().push(mode);
    }

    fn reversed_vertical(&self) -> bool {
        *self.0.reversed.lock().unwrap()
    }

    fn is_showing(&self) -> bool {
        *self.0.showing.lock().unwrap()
    }

    fn open_special_symbols(&self) {
        *self.0.special_symbols_opened.lock().unwrap() += 1;
    }

    fn set_u_mode_help(&self, mode: Option<UModeHelp>) {
        self.0.u_mode_help.lock().unwrap().push(mode);
    }
}

fn router(size: usize) -> Router {
    let mut engine = Engine::new(Dictionary::parse("你\tni\t100\n").unwrap()).with_english(
        WordList::parse("hello\thello\t100\nhelp\thelp\t90\nheld\theld\t80\n").unwrap(),
    );
    engine
        .set_custom_phrases(
            (1..=9)
                .map(|position| CustomPhrase {
                    code: "qq".into(),
                    text: format!("第{position}项"),
                    title: None,
                    position,
                })
                .collect(),
        )
        .unwrap();
    let mut router = Router::new(
        engine,
        RouterConfig {
            page_size: size,
            // 鼠标相关用例要能点 / 悬停；测这条设置本身的用例再单独覆盖。
            mouse_word_selection: MouseWordSelection::Always,
            ..Default::default()
        },
    );
    router.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    router
}
fn name_router() -> Router {
    let mut engine = Engine::new(Dictionary::parse("爨\tcuan\t100\n").unwrap());
    engine.set_name_tables(
        NameTables::from_tsv(
            "王\twang\t1\n汪\twang\t50\n欧阳\tou yang\t401\n",
            "伟\twei\n卫\twei\n建\tjian\n娜\tna\n洋\tyang\n",
        )
        .unwrap(),
    );
    let mut router = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            ..Default::default()
        },
    );
    router.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    router
}

fn yunduo_router() -> Router {
    let engine = Engine::new(
        Dictionary::parse(
            "云\tyun\t1000\n运\tyun\t900\n多\tduo\t1000\n朵\tduo\t800\n云朵\tyun duo\t9000\n",
        )
        .unwrap(),
    );
    let mut router = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            ..Default::default()
        },
    );
    router.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    router
}

fn wubi_character_router() -> Router {
    let (mut table, problems) = cloudime_core::shape::Table::parse(
        "fcu\t云\t100\nfcu\t芸\t80\nmsu\t朵\t100\nabcd\t天\t100\nf\t发\t100\nfcms\t云朵\t90\n",
        4,
    );
    assert!(problems.is_empty(), "{problems:?}");
    assert!(table.load_level_one("f\t发\n").is_empty());
    let mut engine = Engine::new(Dictionary::parse("云\tyun\t100\n").unwrap());
    engine.set_shape(Some(table));
    let mut router = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            input_scheme: cloudime_platform::InputScheme::ShapeCode,
            character_input: true,
            shape_unique_commit: true,
            shape_fifth_key_commit: true,
            ..Default::default()
        },
    );
    router.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    router
}

fn word_locate_router() -> Router {
    let engine = Engine::new(Dictionary::parse("云朵输入法\tyun duo shu ru fa\t9000\n").unwrap());
    let mut router = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            full_width_punctuation: false,
            ..Default::default()
        },
    );
    router.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    router
}

fn read_key_result(message: ServerMessage) -> (KeyOutcome, Option<String>, i16, u16, Frame) {
    match message {
        ServerMessage::KeyResult {
            outcome,
            commit,
            caret_shift,
            delete_before,
            frame,
            ..
        } => (outcome, commit, caret_shift, delete_before, frame),
        _ => panic!("key result"),
    }
}

/// 只发按下这一拍；空格需要看“按下就收起”的场景用它（例如 i 模式跑脚本）。
fn key_down(
    router: &mut Router,
    code: u32,
    character: Option<char>,
    modifiers: KeyModifiers,
) -> (KeyOutcome, Option<String>, Frame) {
    let (outcome, commit, _, _, frame) = read_key_result(
        router
            .handle(ClientMessage::Key {
                session: SessionId(1),
                event: KeyEvent::new(code, character, modifiers),
            })
            .unwrap(),
    );
    (outcome, commit, frame)
}

/// 发一个按键事件；空格额外补一次松开（智能符号现在松开时才出）。
fn send_key(router: &mut Router, event: KeyEvent) -> (KeyOutcome, Option<String>, i16, u16, Frame) {
    let down = read_key_result(
        router
            .handle(ClientMessage::Key {
                session: SessionId(1),
                event,
            })
            .unwrap(),
    );
    if event.virtual_key == 0x20 && event.pressed {
        let up = read_key_result(
            router
                .handle(ClientMessage::Key {
                    session: SessionId(1),
                    event: KeyEvent::key_up(event.virtual_key, event.character, event.modifiers),
                })
                .unwrap(),
        );
        // 空格按下只是吞掉（智能符号），真正上屏在松开那一拍。
        if down.1.is_none() {
            return up;
        }
    }
    down
}

fn key(
    router: &mut Router,
    code: u32,
    character: Option<char>,
    modifiers: KeyModifiers,
) -> (KeyOutcome, Option<String>, Frame) {
    let (outcome, commit, _, _, frame) =
        send_key(router, KeyEvent::new(code, character, modifiers));
    (outcome, commit, frame)
}
fn compose(router: &mut Router, text: &str, modifiers: KeyModifiers) {
    for c in text.chars() {
        key(router, c as u32, Some(c), modifiers);
    }
}

/// 主键盘 `/` 切逐字输入模式；`yun'duo` 先出 `yun` 的单字，选完再出 `duo`。
#[test]
fn slash_toggles_character_input_and_commits_one_character_at_a_time() {
    let normal = KeyModifiers::default();
    let mut r = yunduo_router();
    // 没在组句时不切换（仍是普通标点）。
    key(&mut r, 0xBF, Some('/'), normal);
    assert!(!r.engine.character_input());

    compose(&mut r, "yun'duo", normal);
    let (outcome, commit, _) = key(&mut r, 0xBF, Some('/'), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None, "触发键不当作标点上屏");
    assert!(r.engine.character_input(), "主键盘 / 打开逐字输入模式");
    // 再按一次关掉，第三次再打开；开关本身不改已敲的拼音。
    key(&mut r, 0xBF, Some('/'), normal);
    assert!(!r.engine.character_input());
    key(&mut r, 0xBF, Some('/'), normal);
    assert!(r.engine.character_input());

    let items = r.engine.query().unwrap().candidates.items;
    assert!(
        items
            .iter()
            .all(|candidate| candidate.text.chars().count() == 1),
        "逐字输入模式只出单字：{items:?}"
    );
    let yun = items
        .iter()
        .position(|candidate| candidate.text == "云")
        .expect("yun 的单字候选");
    let (_, commit, frame) = key(
        &mut r,
        0x31 + yun as u32,
        Some(char::from(b'1' + yun as u8)),
        normal,
    );
    assert_eq!(commit, None, "还有 duo 没选");
    let duo = frame
        .candidates
        .items
        .iter()
        .position(|candidate| candidate.text == "多")
        .expect("duo 的单字候选");
    let (_, commit, _) = key(
        &mut r,
        0x31 + duo as u32,
        Some(char::from(b'1' + duo as u8)),
        normal,
    );
    assert_eq!(commit.as_deref(), Some("云多"));
    assert!(
        !r.engine.character_input(),
        "候选窗口销毁后自动关闭逐字输入模式"
    );

    // 小键盘除号与 Ctrl + / 都不是触发键。
    let mut numpad = yunduo_router();
    compose(&mut numpad, "yun'duo", normal);
    key(&mut numpad, 0x6F, Some('/'), normal);
    assert!(!numpad.engine.character_input());
    let mut ctrl = yunduo_router();
    compose(&mut ctrl, "yun'duo", normal);
    key(
        &mut ctrl,
        0xBF,
        Some('/'),
        KeyModifiers {
            ctrl: true,
            ..normal
        },
    );
    assert!(!ctrl.engine.character_input());

    // 形码等不支持逐字输入模式的方案：`/` 仍是普通标点。
    let mut r = yunduo_router();
    r.config.character_input = false;
    compose(&mut r, "yun'duo", normal);
    key(&mut r, 0xBF, Some('/'), normal);
    assert!(!r.engine.character_input());
}

/// 逐字输入模式里回车：当前字母原样输出，剩下的接着匹配——
/// `yun` 里按三次回车依次输出 `y` / `u` / `n`，最后一个字母时整段上屏。
#[test]
fn character_input_enter_outputs_the_current_letter() {
    let normal = KeyModifiers::default();
    let mut r = yunduo_router();
    compose(&mut r, "yun", normal);
    key(&mut r, 0xBF, Some('/'), normal);
    assert!(r.engine.character_input());

    for (selected, scope) in [("y", "un"), ("yu", "n")] {
        let (outcome, commit, _) = key(&mut r, 0x0D, Some('\r'), normal);
        assert_eq!(outcome, KeyOutcome::Consumed);
        assert_eq!(commit, None, "还有字母没输出，先留在组句里");
        assert_eq!(r.engine.composition().selected_text(), selected);
        assert_eq!(r.engine.composition().scope(), scope);
    }

    let (_, commit, _) = key(&mut r, 0x0D, Some('\r'), normal);
    assert_eq!(commit.as_deref(), Some("yun"), "整段选完一起上屏");
    assert!(r.engine.composition().is_empty());
}

/// 旧协议 DLL 仍照常服务，但第一次出候选时提示重启这个应用，且每个会话只提示一次。
#[test]
fn old_dll_session_gets_a_restart_notice_once() {
    let normal = KeyModifiers::default();
    let mut r = yunduo_router();
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: Some("notepad.exe".to_owned()),
        protocol: PROTOCOL_VERSION - 1,
    });
    let frame = key(&mut r, u32::from(b'y'), Some('y'), normal).2;
    assert!(
        frame
            .notice
            .as_deref()
            .is_some_and(|notice| notice.contains("重启") && notice.contains("notepad.exe")),
        "第一次出候选要提示重启：{:?}",
        frame.notice
    );
    let frame = key(&mut r, u32::from(b'u'), Some('u'), normal).2;
    assert!(frame.notice.is_none(), "同一会话只提示一次");
}

/// 逐字输入模式只对全拼 / 双拼开放：`RouterConfig::character_input` 跟着输入方案走。
#[test]
fn character_input_support_follows_the_input_scheme() {
    for (scheme, expected) in [
        (cloudime_platform::InputScheme::FullPinyin, true),
        (cloudime_platform::InputScheme::DualKeyPinyin, true),
        (cloudime_platform::InputScheme::ShapeCode, true),
    ] {
        let mut config = cloudime_platform::Config::default();
        config.input.input_schemes = scheme;
        assert_eq!(
            RouterConfig::from(&config).character_input,
            expected,
            "{scheme:?}"
        );
    }
}

/// 与 [`key`] 相同，但把成对补全的 `caret_shift` 与智能符号的 `delete_before` 也带出来。
fn key_details(
    router: &mut Router,
    code: u32,
    character: Option<char>,
    modifiers: KeyModifiers,
) -> (KeyOutcome, Option<String>, i16, u16) {
    let (outcome, commit, caret_shift, delete_before, _) =
        send_key(router, KeyEvent::new(code, character, modifiers));
    (outcome, commit, caret_shift, delete_before)
}

/// 开了智能符号（`[input] smart_symbols`，缺省关）的 Router。
fn smart_router(size: usize) -> Router {
    let mut router = router(size);
    router.config.smart_symbols = true;
    router
}

/// 模拟 DLL 在按键前送来的光标前文。
fn surrounding(router: &mut Router, text: &str) {
    router.handle(ClientMessage::Surrounding {
        session: SessionId(1),
        text: text.to_owned(),
        document: None,
        context: 0,
    });
}

/// 表达式计算面板里按回车：算得出来上屏「算式=结果」；算不出来照旧原样上屏。
#[test]
fn the_calculator_panel_commits_the_expression_with_its_value() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    compose(&mut r, "v", normal);
    key(&mut r, 0x09, Some('\t'), normal); // 只有 v 时进面板
    compose(&mut r, "2*(3+4)", normal);
    let (outcome, commit, _) = key(&mut r, 0x0D, Some('\r'), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("2*(3+4)=14"));
    assert!(r.engine.composition().is_empty(), "上屏后组句该结束");
    assert!(!r.engine.calculator());

    // 算不出来（`v2*`）：照旧原样上屏
    let mut r = router(9);
    compose(&mut r, "v", normal);
    key(&mut r, 0x09, Some('\t'), normal);
    compose(&mut r, "2*", normal);
    let (_, commit, _) = key(&mut r, 0x0D, Some('\r'), normal);
    assert_eq!(commit.as_deref(), Some("v2*"));

    // 不在面板里（`v` 模式）：回车仍是原样上屏
    let mut r = router(9);
    compose(&mut r, "v2*(3+4)", normal);
    let (_, commit, _) = key(&mut r, 0x0D, Some('\r'), normal);
    assert_eq!(commit.as_deref(), Some("v2*(3+4)"));
}

/// 表达式模式（`v` 开头）不再占底部 Tip 那一行；普通拼音也没有这段提示。
#[test]
fn expression_mode_does_not_add_a_tip() {
    let normal = KeyModifiers::default();
    let mut expression = router(9);
    compose(&mut expression, "v1+2", normal);
    assert!(
        expression.self_drawn_frame().tip.is_none(),
        "V 模式不再往翻译 Tip 里写「输入数字或表达式」"
    );

    let mut plain = router(9);
    compose(&mut plain, "nihao", normal);
    assert!(plain.self_drawn_frame().tip.is_none(), "普通拼音不该有提示");
}

/// V 模式 / 高级计算的说明面板随帧下发（特殊候选窗口并到右侧画）：
/// 只有拼音串是裸 `v`、或进了高级计算界面时才有，普通表达式 / 普通拼音都没有。
#[test]
fn v_mode_ships_its_help_panel_with_the_frame() {
    let normal = KeyModifiers::default();
    let mut v_mode = router(9);
    compose(&mut v_mode, "v", normal);
    let help = v_mode.self_drawn_frame().v_help.expect("V 模式说明");
    assert_eq!(help.title, "V模式");
    assert!(help.paragraphs.iter().any(|line| line.contains("@sua")));
    assert!(help.footer.is_none(), "V 模式说明没有退出提示");

    let mut calc = router(9);
    compose(&mut calc, "v", normal);
    key(&mut calc, 0x09, Some('\t'), normal); // 进高级数学计算界面
    let help = calc.self_drawn_frame().v_help.expect("高级计算说明");
    assert_eq!(help.title, "高级数学计算界面");
    assert!(help.footer.is_some(), "高级计算界面带退出提示");

    let mut expression = router(9);
    compose(&mut expression, "v1+2", normal);
    assert!(
        expression.self_drawn_frame().v_help.is_none(),
        "真正在算式里时不该再占说明面板"
    );

    let mut plain = router(9);
    compose(&mut plain, "nihao", normal);
    assert!(
        plain.self_drawn_frame().v_help.is_none(),
        "普通拼音没有面板"
    );
}

/// V 模式里只有拼音串是 `v` 时按 Tab 才进高级数学计算界面；候选固定成结果那一条、
/// 拼音行显示算式（没有 `v`）、标点按西文进算式；Tab / Esc 退出回 V 模式。
/// `v` 模式的基础算式只到四则 / 取余 / 幂 / 阶乘；函数只在高级面板里。
/// V 模式里主键盘 `=` / `-` 是翻页键，`=>` 进制转换只能在高级界面输入。
#[test]
fn v_mode_basic_expressions_and_radix_conversion() {
    let normal = KeyModifiers::default();

    let mut functions = router(9);
    compose(&mut functions, "vsin(30)", normal);
    assert!(
        functions.self_drawn_frame().candidates.items.is_empty(),
        "V 模式没进高级面板时不出函数结果"
    );

    // V 模式里 `=` / `-` 翻页：不进算式、缓冲区不变
    let mut paging = router(9);
    compose(&mut paging, "v", normal);
    let (outcome, commit, frame) = key(&mut paging, 0xBB, Some('='), normal);
    assert_eq!((outcome, commit), (KeyOutcome::Consumed, None));
    assert_eq!(paging.engine.composition().text(), "v", "`=` 该翻页");
    assert_eq!(preedit(&frame), "v");
    let (outcome, commit, _) = key(&mut paging, 0xBD, Some('-'), normal);
    assert_eq!((outcome, commit), (KeyOutcome::Consumed, None));
    assert_eq!(paging.engine.composition().text(), "v", "`-` 该翻页");

    // 高级界面里 `=` / `-` 不再是翻页键：正常进算式
    let mut radix = router(9);
    compose(&mut radix, "v", normal);
    key(&mut radix, 0x09, Some('\t'), normal); // 进高级界面
    compose(&mut radix, "=>0x33ccff", normal);
    let texts: Vec<String> = radix
        .self_drawn_frame()
        .candidates
        .items
        .into_iter()
        .map(|candidate| candidate.text)
        .collect();
    assert_eq!(texts, ["0b1100111100110011111111", "0o14746377", "3394815"]);

    // 高级界面里 `-` / `=` 也不再翻页：正常进算式
    let mut calc = router(9);
    compose(&mut calc, "v", normal);
    key(&mut calc, 0x09, Some('\t'), normal); // 进高级界面
    compose(&mut calc, "2-1", normal);
    let frame = calc.self_drawn_frame();
    assert_eq!(
        frame
            .candidates
            .items
            .first()
            .map(|candidate| candidate.text.as_str()),
        Some("1"),
        "高级界面里 `-` 该进算式"
    );
    key(&mut calc, 0xBB, Some('='), normal);
    assert_eq!(
        calc.engine.raw_preedit().text,
        "v2-1=",
        "高级界面里 `=` 该进算式"
    );

    // 有算式时 Tab 不进面板；只有 v 才进
    let mut tab = router(9);
    compose(&mut tab, "v1+2", normal);
    key(&mut tab, 0x09, Some('\t'), normal);
    assert!(!tab.engine.calculator());
}

#[test]
fn calculator_supports_functions_after_entering_from_bare_v() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    compose(&mut r, "v", normal);
    key(&mut r, 0x09, Some('\t'), normal);
    compose(&mut r, "sin(30)", normal);
    let frame = r.self_drawn_frame();
    assert_eq!(frame.candidates.items.len(), 1);
    assert_eq!(frame.candidates.items[0].text, "0.5");
}

#[test]
fn tab_enters_and_leaves_the_calculator_panel() {
    let mut r = router(9);
    let normal = KeyModifiers::default();
    compose(&mut r, "v", normal);
    let (outcome, _, _) = key(&mut r, 0x09, Some('\t'), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert!(r.engine.calculator());
    assert_eq!(r.engine.raw_preedit().text, "v");
    compose(&mut r, "2*(3+4)", normal);
    let frame = r.self_drawn_frame();
    assert_eq!(frame.candidates.items.len(), 1, "面板里只有一条候选");
    assert_eq!(frame.candidates.items[0].text, "14");
    assert_eq!(preedit(&frame), "2*(3+4)", "拼音行显示算式本身");

    // 面板里敲 `;` 这类标点也照收（西文标点，不转全角、不结束组句）
    let (_, commit, _) = key(&mut r, 0xBA, Some(';'), normal);
    assert_eq!(commit, None);
    assert_eq!(r.engine.raw_preedit().text, "v2*(3+4);");

    // Tab 退出：回 V 模式（拼音行又带上 `v`）
    let (_, _, frame) = key(&mut r, 0x09, Some('\t'), normal);
    assert!(!r.engine.calculator());
    assert_eq!(preedit(&frame), "v2*(3+4);");

    // 已有算式时 Tab 不再进面板（只有 `v` 才能进）
    let (_, _, _) = key(&mut r, 0x09, Some('\t'), normal);
    assert!(!r.engine.calculator());

    // 清空后重新只输入 v，再进面板测 Esc / 光标 / Delete
    key(&mut r, 0x1B, None, normal); // 清空组句
    compose(&mut r, "v2*(3+4)", normal);
    key(&mut r, 0x09, Some('\t'), normal);
    assert!(!r.engine.calculator(), "已有算式时 Tab 不进面板");
    key(&mut r, 0x1B, None, normal);
    compose(&mut r, "v", normal);
    key(&mut r, 0x09, Some('\t'), normal);
    assert!(r.engine.calculator());
    compose(&mut r, "2*(3+4);", normal);

    // Esc 在面板里也是「退出表达式计算」，不清空组句
    let (outcome, _, _) = key(&mut r, 0x1B, None, normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert!(!r.engine.calculator());
    assert_eq!(r.engine.composition().text(), "v2*(3+4);");

    // 重新进面板：`[` `]` 仍然移拼音光标（不进算式）
    key(&mut r, 0x1B, None, normal);
    compose(&mut r, "v", normal);
    key(&mut r, 0x09, Some('\t'), normal);
    assert!(r.engine.calculator());
    compose(&mut r, "2*(3+4);", normal);
    let before = r.engine.composition().cursor();
    let (_, commit, _) = key(&mut r, 0xDB, Some('['), normal);
    assert_eq!(commit, None);
    assert!(
        r.engine.composition().cursor() < before,
        "`[` 该把光标往左移"
    );
    assert!(
        r.engine.raw_preedit().text.ends_with(';'),
        "`[` 不该进算式：{}",
        r.engine.raw_preedit().text
    );

    // Delete：清空算式与结果（面板留着，结果是 0）
    let (_, _, frame) = key(&mut r, 0x2E, None, normal);
    assert!(r.engine.calculator());
    assert_eq!(r.engine.raw_preedit().text, "v");
    assert_eq!(frame.candidates.items.len(), 1);
    assert_eq!(frame.candidates.items[0].text, "0");

    // 组句结束（空组句那一拍）面板状态要清掉
    key(&mut r, 0x1B, None, normal); // 退出面板
    key(&mut r, 0x1B, None, normal); // 清空组句
    assert!(!r.engine.calculator());
    assert_eq!(r.engine.composition().text(), "");
}

/// 拼音串里的分词符：组句里敲单引号只进缓冲区当隔音符（`xi'an` 得分段），
/// 不上屏、也不会被当成标点走符号映射 / 全角那条路。
#[test]
fn apostrophe_stays_in_the_composition_as_a_separator() {
    let mut router = router(9);
    let normal = KeyModifiers::default();
    compose(&mut router, "xi", normal);

    let (outcome, commit, frame) = key(&mut router, 0xDE, Some('\''), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None, "单引号不该上屏");
    assert_eq!(
        router.engine.raw_preedit().text,
        "xi'",
        "单引号该进缓冲区（键入的原文）"
    );
    assert_eq!(preedit(&frame), "xi'", "拼音串末尾也要看得见这颗隔音符");

    // 隔音符后面还有音节：拼音串必须按它分段（`xi'an` 不能显示成 `xian`）
    key(&mut router, 0x41, Some('a'), normal);
    let frame = key(&mut router, 0x4E, Some('n'), normal).2;
    assert_eq!(router.engine.raw_preedit().text, "xi'an");
    assert_eq!(preedit(&frame), "xi'an", "拼音串该按显式隔音符分段");
}

/// Insert 与 Shift+Enter 都只上屏已经选中的候选，剩余拼音直接丢掉。
#[test]
fn insert_and_shift_enter_commit_only_the_selected_text() {
    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..normal
    };
    let cases = [
        ("Insert", 0x2D, None, normal),
        ("Shift+Enter", 0x0D, Some('\r'), shift),
    ];
    for (name, code, character, modifiers) in cases {
        let mut r = yunduo_router();
        compose(&mut r, "yunduo", normal);
        let frame = r.self_drawn_frame();
        let index = frame
            .candidates
            .items
            .iter()
            .position(|candidate| candidate.text == "云")
            .expect("云候选");
        let (_, commit, _) = key(
            &mut r,
            0x31 + index as u32,
            Some(char::from(b'1' + index as u8)),
            normal,
        );
        assert_eq!(commit, None, "{name}: 选一个字后还剩 duo 没选");
        assert_eq!(r.engine.composition().text(), "duo");
        assert_eq!(r.engine.composition().selected_text(), "云");

        let (outcome, commit, frame) = key(&mut r, code, character, modifiers);
        assert_eq!(outcome, KeyOutcome::Consumed, "{name}");
        assert_eq!(commit.as_deref(), Some("云"), "{name}: 只上屏已选的云");
        assert!(frame.is_empty(), "{name}: 剩余拼音丢弃后收起候选窗");
        assert!(!r.composing(), "{name}: 组句已清空");
    }

    // 没有已选文本时和 Insert 一样只丢拼音、不往文档里写东西，但仍然吃掉这一键。
    let mut r = yunduo_router();
    compose(&mut r, "yunduo", normal);
    let (outcome, commit, frame) = key(
        &mut r,
        0x0D,
        Some('\r'),
        KeyModifiers {
            shift: true,
            ..normal
        },
    );
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert!(frame.is_empty());
    assert!(!r.composing());
}

/// 以词定字模式：Ctrl + 主键盘 `/` 把当前高亮的纯中文候选按字拆开，数字直接上屏单字且候选窗保留；
/// 标点原样上屏、空格按智能符号开关处理，再按 Ctrl + `/` 退出或 Esc 关闭候选窗。
#[test]
fn word_locate_splits_chinese_candidates_and_keeps_window_open() {
    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..normal
    };
    let mut r = word_locate_router();
    compose(&mut r, "yunduoshurufa", normal);
    r.online.set(
        OnlineLine {
            text: "online".to_owned(),
            state: OnlineState::Done,
        },
        "云朵输入法".to_owned(),
    );
    let before = r.self_drawn_frame();
    assert!(
        before
            .candidates
            .items
            .iter()
            .any(|candidate| candidate.text == "云朵输入法"),
        "普通候选里有云朵输入法：{:?}",
        before
            .candidates
            .items
            .iter()
            .map(|candidate| candidate.text.as_str())
            .collect::<Vec<_>>()
    );
    assert!(before.online.is_some());
    assert!(!before.preedit.is_empty());

    let (outcome, commit, frame) = key(&mut r, 0xBF, Some('/'), ctrl);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert!(r.word_locate.is_some(), "进入以词定字模式");
    let texts: Vec<&str> = frame
        .candidates
        .items
        .iter()
        .map(|candidate| candidate.text.as_str())
        .collect();
    assert_eq!(texts, ["云", "朵", "输", "入", "法"]);
    assert!(frame.preedit.is_empty(), "以词定字模式隐藏拼音串");
    assert_eq!(frame.cursor, 0);
    assert!(frame.online.is_none(), "以词定字模式屏蔽在线翻译行");
    assert_eq!(frame.tip_label.as_deref(), Some("以词定字模式"));
    assert!(frame.tip.is_none());
    assert_eq!(
        frame.hints,
        ["按Ctrl+主键盘/关闭", "按Escape退出输入"],
        "额外内容区显示关闭与退出提示"
    );
    assert!(r.self_drawn_frame().preedit.is_empty());
    assert_eq!(
        r.self_drawn_frame().tip_label.as_deref(),
        Some("以词定字模式")
    );
    assert!(r.current_frame().preedit.is_empty());
    assert_eq!(r.current_frame().tip_label.as_deref(), Some("以词定字模式"));

    // 以词定字模式期间鼠标右键 / 中键的翻译操作也不响应。
    r.online.set(
        OnlineLine {
            text: "cloud".to_owned(),
            state: OnlineState::Done,
        },
        "云".to_owned(),
    );
    r.handle_candidate_event(CandidateEvent::Translate(Some(0)));
    r.handle_candidate_event(CandidateEvent::Speak);
    assert!(r.pending_commit.is_none());
    assert!(r.translate.choices().is_none());
    assert!(r.word_locate.is_some());
    assert!(r.self_drawn_frame().online.is_none());

    // 数字 2 直接上屏朵，原拼音组句与候选窗都保留。
    let (_, commit, frame) = key(&mut r, 0x32, Some('2'), normal);
    assert_eq!(commit.as_deref(), Some("朵"));
    assert!(r.word_locate.is_some());
    assert!(r.composing());
    assert_eq!(r.engine.composition().text(), "yunduoshurufa");
    assert_eq!(frame.candidates.items.len(), 5);
    assert!(!frame.is_empty(), "候选窗保留");
    assert!(frame.preedit.is_empty(), "候选窗继续隐藏拼音串");

    // 标点原样上屏、不关闭候选窗。
    let (_, commit, frame) = key(&mut r, 0xBC, Some(','), normal);
    assert_eq!(commit.as_deref(), Some(","));
    assert!(r.word_locate.is_some());
    assert!(!frame.is_empty());

    // 没有开智能符号：空格直接上屏空格，候选窗仍在。
    let (_, commit, frame) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some(" "));
    assert!(r.word_locate.is_some());
    assert!(!frame.is_empty());

    // 再按 Ctrl + / 退出，回原来的拼音候选，拼音与在线翻译行恢复。
    let (_, commit, frame) = key(&mut r, 0xBF, Some('/'), ctrl);
    assert_eq!(commit, None);
    assert!(r.word_locate.is_none());
    assert!(
        frame
            .candidates
            .items
            .iter()
            .any(|candidate| candidate.text == "云朵输入法")
    );
    assert!(!frame.preedit.is_empty());
    assert!(frame.online.is_some());
    assert!(frame.tip_label.is_none());
    assert!(frame.hints.is_empty());

    // 再进入后 Esc 直接关闭整个候选窗。
    key(&mut r, 0xBF, Some('/'), ctrl);
    assert!(r.word_locate.is_some());
    let (outcome, commit, frame) = key(&mut r, 0x1B, None, normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert!(r.word_locate.is_none());
    assert!(!r.composing());
    assert!(frame.is_empty());
}

/// 以词定字模式只拆当前高亮的纯中文候选，不把其它候选里的汉字混进来；
/// 高亮候选不是纯中文时不进入模式。
#[test]
fn word_locate_only_uses_the_highlighted_pure_chinese_candidate() {
    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..normal
    };
    let open = |dict: &str| {
        let engine = Engine::new(Dictionary::parse(dict).unwrap());
        let mut r = Router::new(
            engine,
            RouterConfig {
                page_size: 9,
                ..Default::default()
            },
        );
        r.handle(ClientMessage::OpenSession {
            session: SessionId(1),
            app: None,
            protocol: PROTOCOL_VERSION,
        });
        r
    };
    let highlight_text = |r: &mut Router, text: &str| {
        let frame = r.self_drawn_frame();
        let index = frame
            .candidates
            .items
            .iter()
            .position(|candidate| candidate.text == text)
            .unwrap_or_else(|| panic!("候选里没有 {text}"));
        for _ in 0..index {
            key(r, 0x28, None, normal);
        }
        assert_eq!(
            r.self_drawn_frame().candidates.items[r.highlight].text,
            text
        );
    };

    // 多候选：高亮「云朵输入法」，只拆它的 5 个汉字，不带其它候选的字。
    let mut r = open(
        "云朵\tyun duo\t9000\n云多\tyun duo\t8000\n云朵输入法\tyun duo shu ru fa\t7000\n\
         运毒\tyun duo\t500\n孕肚\tyun duo\t400\n云都\tyun duo\t300\n",
    );
    compose(&mut r, "yunduo", normal);
    highlight_text(&mut r, "云朵输入法");
    let (_, _, frame) = key(&mut r, 0xBF, Some('/'), ctrl);
    let texts: Vec<&str> = frame
        .candidates
        .items
        .iter()
        .map(|candidate| candidate.text.as_str())
        .collect();
    assert_eq!(texts, ["云", "朵", "输", "入", "法"]);
    key(&mut r, 0x1B, None, normal);

    // 高亮非纯中文候选时不进入；移到纯中文候选后只拆该候选。
    let mut r = open("cloud\tyun\t100\n云a\tyun\t90\n云朵\tyun\t80\n");
    compose(&mut r, "yun", normal);
    let (_, _, frame) = key(&mut r, 0xBF, Some('/'), ctrl);
    assert!(r.word_locate.is_none(), "高亮不是纯中文不进入");
    assert!(
        frame
            .candidates
            .items
            .iter()
            .any(|candidate| candidate.text == "cloud")
    );

    highlight_text(&mut r, "云朵");
    let (_, _, frame) = key(&mut r, 0xBF, Some('/'), ctrl);
    let texts: Vec<&str> = frame
        .candidates
        .items
        .iter()
        .map(|candidate| candidate.text.as_str())
        .collect();
    assert_eq!(texts, ["云", "朵"]);
}

/// 高亮候选只是单个汉字时不进入以词定字模式（至少要是两个字的词）。
#[test]
fn word_locate_does_not_enter_on_single_han_candidate() {
    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..normal
    };
    let engine = Engine::new(Dictionary::parse("云\tyun\t100\n").unwrap());
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    compose(&mut r, "yun", normal);
    assert_eq!(r.self_drawn_frame().candidates.items[0].text, "云");
    let (outcome, commit, frame) = key(&mut r, 0xBF, Some('/'), ctrl);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert!(r.word_locate.is_none(), "单个汉字候选不进入");
    assert!(!frame.is_empty());
    assert_eq!(frame.candidates.items[0].text, "云");
    assert!(frame.tip_label.is_none());
}

/// 以词定字模式里退格 / 删除 / 回车保持原有文本编辑功能，且不关闭候选窗、不动原拼音组句。
#[test]
fn word_locate_keeps_backspace_delete_and_enter_editing() {
    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..normal
    };
    let mut r = word_locate_router();
    compose(&mut r, "yunduoshurufa", normal);
    key(&mut r, 0xBF, Some('/'), ctrl);
    assert!(r.word_locate.is_some());

    // Backspace：删文本光标前一个字符。
    let (outcome, commit, frame) = key(&mut r, 0x08, None, normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert_eq!(r.delete_before, 1);
    assert_eq!(r.delete_after, 0);
    assert!(r.word_locate.is_some());
    assert_eq!(frame.candidates.items.len(), 5);
    assert!(!frame.is_empty());
    assert_eq!(r.engine.composition().text(), "yunduoshurufa");

    // Delete：删文本光标后一个字符。
    let (outcome, commit, frame) = key(&mut r, 0x2E, None, normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert_eq!(r.delete_before, 0);
    assert_eq!(r.delete_after, 1);
    assert!(r.word_locate.is_some());
    assert_eq!(frame.candidates.items.len(), 5);
    assert!(!frame.is_empty());
    assert_eq!(r.engine.composition().text(), "yunduoshurufa");

    // Enter：在文本光标处插入回车换行符。
    let (outcome, commit, frame) = key(&mut r, 0x0D, Some('\r'), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("\r\n"));
    assert!(r.word_locate.is_some());
    assert_eq!(frame.candidates.items.len(), 5);
    assert!(!frame.is_empty());
    assert!(frame.preedit.is_empty());
    assert_eq!(r.engine.composition().text(), "yunduoshurufa");
}

/// 以词定字模式里开启智能符号：空格按智能符号规则变成标点（前一个字是汉字时出逗号）。
#[test]
fn word_locate_space_uses_smart_symbols_when_enabled() {
    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..normal
    };
    let mut r = word_locate_router();
    r.config.smart_symbols = true;
    compose(&mut r, "yunduoshurufa", normal);
    key(&mut r, 0xBF, Some('/'), ctrl);
    let (_, commit, _) = key(&mut r, 0x31, Some('1'), normal);
    assert_eq!(commit.as_deref(), Some("云"));
    let (_, commit, frame) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("，"), "智能符号把空格换成逗号");
    assert!(r.word_locate.is_some());
    assert!(!frame.is_empty(), "空格上屏后候选窗仍保留");
}

/// 候选窗口显示时的 Menu 快速定位：数字（主键盘 / 小键盘）只挪高亮、不上屏；
/// 字母把输入字母串光标移到对应字母之后，改变作用域后重算候选。
#[test]
fn menu_digits_move_highlight_and_letters_move_cursor() {
    let normal = KeyModifiers::default();
    let menu = KeyModifiers {
        menu: true,
        ..normal
    };
    let mut r = yunduo_router();
    compose(&mut r, "yun'duo", normal);
    assert!(r.candidate_count() >= 3, "至少三个候选");
    let before = r.self_drawn_frame();
    assert_eq!(before.candidates.items[0].text, "云朵");

    // 主键盘 2：高亮第 2 个，候选与组句不动
    let (outcome, commit, frame) = key(&mut r, 0x32, Some('2'), menu);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert_eq!(frame.highlight, 1);
    assert_eq!(r.engine.composition().text(), "yun'duo");
    // 小键盘 3：高亮第 3 个
    let (_, commit, frame) = key(&mut r, 0x63, Some('3'), menu);
    assert_eq!(commit, None);
    assert_eq!(frame.highlight, 2);
    // 这一页没有这一格：仍是吃掉，但高亮不动
    let (_, _, frame) = key(&mut r, 0x39, Some('9'), menu);
    assert_eq!(frame.highlight, 2);

    // 字母 y：光标移到 y 后面，拼音串仍是整段
    let mut r = yunduo_router();
    compose(&mut r, "yun'duo'shu'ru'fa", normal);
    let end_cursor = r.self_drawn_frame().cursor;
    let (outcome, commit, frame) = key(&mut r, 0x59, Some('y'), menu);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert_eq!(frame.cursor, 1, "y|un'duo'shu'ru'fa");
    assert_ne!(frame.cursor, end_cursor);
    let preedit: String = frame
        .preedit
        .iter()
        .map(|segment| segment.text.as_str())
        .collect();
    assert_eq!(
        preedit, "y'un'duo'shu'ru'fa",
        "光标后的剩余拼音前由显示层补一颗音节分隔符"
    );
    assert_eq!(r.engine.composition().text(), "yun'duo'shu'ru'fa");
    // u：从 y 后面继续往右找到第一个 u，光标落在它后面
    let (_, _, frame) = key(&mut r, 0x55, Some('u'), menu);
    assert_eq!(frame.cursor, 2);
}

/// 快速定位的禁用范围：展开更多候选项、逐字输入 / 以词定字 / 翻译 Tip 释义选择 / v 模式都不响应；
/// 这些按键仍被输入法吃掉（Menu 已被 TSF 吞掉，不能漏进应用）。
#[test]
fn menu_shortcuts_are_disabled_in_expanded_and_special_modes() {
    let normal = KeyModifiers::default();
    let menu = KeyModifiers {
        menu: true,
        ..normal
    };
    let ctrl = KeyModifiers {
        ctrl: true,
        ..normal
    };

    // 展开更多候选项：数字与字母都不动
    let mut r = yunduo_router();
    r.config.show_more_candidate_items = true;
    compose(&mut r, "yun'duo", normal);
    let cursor = key(&mut r, 0x23, None, normal).2.cursor; // End
    let expanded = key(&mut r, 9, None, normal).2;
    assert_eq!(expanded.columns, 5);
    let highlight = expanded.highlight;
    let (outcome, commit, frame) = key(&mut r, 0x32, Some('2'), menu);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert_eq!(frame.highlight, highlight);
    let (outcome, _, frame) = key(&mut r, 0x59, Some('y'), menu);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(frame.cursor, cursor);

    // 逐字输入模式
    let mut r = yunduo_router();
    compose(&mut r, "yun'duo", normal);
    key(&mut r, 0xBF, Some('/'), normal);
    assert!(r.engine.character_input());
    let before = r.self_drawn_frame();
    let (outcome, commit, frame) = key(&mut r, 0x32, Some('2'), menu);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert_eq!(frame.highlight, before.highlight);
    assert_eq!(frame.cursor, before.cursor);

    // 以词定字模式：Menu+数字 不能上屏单字，Menu+[ 不能取首字
    let mut r = word_locate_router();
    compose(&mut r, "yunduoshurufa", normal);
    key(&mut r, 0xBF, Some('/'), ctrl);
    assert!(r.word_locate.is_some());
    let (outcome, commit, frame) = key(&mut r, 0x31, Some('1'), menu);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert!(r.word_locate.is_some());
    assert!(!frame.is_empty());
    let (outcome, commit, _) = key(&mut r, 0xDB, Some('['), menu);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert!(r.word_locate.is_some());

    // 翻译 Tip 释义选择界面：Menu+数字 不能选释义
    let mut r = router(5);
    compose(&mut r, "ni", normal);
    r.translate.begin_choices(
        0,
        "你".to_owned(),
        vec![
            Sense {
                pos: Some("pron.".to_owned()),
                text: "you".to_owned(),
                reading: None,
            },
            Sense {
                pos: Some("n.".to_owned()),
                text: "others".to_owned(),
                reading: None,
            },
        ],
    );
    let (outcome, commit, _) = key(&mut r, 0x32, Some('2'), menu);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert!(r.translate.choices().is_some(), "释义选择界面保留");
    assert_eq!(r.self_drawn_frame().highlight, 0);

    // v 模式（表达式）
    let mut r = router(5);
    compose(&mut r, "v1+2", normal);
    let text = r.engine.composition().text().to_owned();
    let (outcome, commit, _) = key(&mut r, 0x32, Some('2'), menu);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert_eq!(r.engine.composition().text(), text);
}

/// Menu + `[` / `]`：纯中文候选取第一个 / 最后一个字上屏，拼音按候选本身消耗。
#[test]
fn menu_brackets_commit_first_or_last_chinese_character() {
    let normal = KeyModifiers::default();
    let menu = KeyModifiers {
        menu: true,
        ..normal
    };
    let mut r = word_locate_router();
    compose(&mut r, "yunduoshurufa", normal);
    assert!(
        r.self_drawn_frame()
            .candidates
            .items
            .iter()
            .any(|candidate| candidate.text == "云朵输入法")
    );
    let (outcome, commit, frame) = key(&mut r, 0xDB, Some('['), menu);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("云"));
    assert!(frame.is_empty());
    assert!(!r.composing(), "整个候选的拼音都消耗完了");

    let mut r = word_locate_router();
    compose(&mut r, "yunduoshurufa", normal);
    let (outcome, commit, frame) = key(&mut r, 0xDD, Some(']'), menu);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("法"));
    assert!(frame.is_empty());
    assert!(!r.composing());

    // 单个汉字候选也有效：首字 = 尾字
    let engine = Engine::new(Dictionary::parse("云\tyun\t100\n").unwrap());
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    compose(&mut r, "yun", normal);
    let (_, commit, _) = key(&mut r, 0xDD, Some(']'), menu);
    assert_eq!(commit.as_deref(), Some("云"));
}

/// 快速以词定字跳过自定义短语，也跳过混有英文 / 数字 / 符号的候选；跳过时吞掉按键、不动组句。
#[test]
fn menu_brackets_skip_custom_phrases_and_non_chinese_candidates() {
    let normal = KeyModifiers::default();
    let menu = KeyModifiers {
        menu: true,
        ..normal
    };
    // 自定义短语即使是纯中文也跳过
    let engine = Engine::new(Dictionary::parse("云朵\tyun duo\t9000\n").unwrap());
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    r.engine_mut()
        .set_custom_phrases(vec![CustomPhrase {
            code: "yun".into(),
            text: "云朵".into(),
            title: None,
            position: 1,
        }])
        .unwrap();
    compose(&mut r, "yun", normal);
    assert_eq!(r.self_drawn_frame().candidates.items[0].text, "云朵");
    let (outcome, commit, frame) = key(&mut r, 0xDB, Some('['), menu);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert_eq!(frame.candidates.items[0].text, "云朵");
    assert_eq!(r.engine.composition().text(), "yun");

    // 非纯中文候选跳过
    let engine = Engine::new(Dictionary::parse("云a\tyun\t100\n").unwrap());
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    compose(&mut r, "yun", normal);
    assert_eq!(r.self_drawn_frame().candidates.items[0].text, "云a");
    let (outcome, commit, frame) = key(&mut r, 0xDD, Some(']'), menu);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert_eq!(frame.candidates.items[0].text, "云a");
    assert_eq!(r.engine.composition().text(), "yun");
}

/// 候选设置「输入字母串纠错显示」缺省关闭按原样显示；开启后按纠正后的拼音显示并把原错误字母标成
/// `Corrected`（错误字母用删除线 / 额外内容色）。
#[test]
fn correction_display_setting_controls_struck_original_letters() {
    let normal = KeyModifiers::default();
    let router = |show: bool| {
        let engine = Engine::new(
            Dictionary::parse(
                "你好吗\tni hao ma\t5000\n你好\tni hao\t9000\n你\tni\t90000\n好\thao\t80000\n吗\tma\t70000\n",
            )
            .unwrap(),
        );
        let mut r = Router::new(
            engine,
            RouterConfig {
                page_size: 9,
                correction_display: show,
                ..Default::default()
            },
        );
        r.handle(ClientMessage::OpenSession {
            session: SessionId(1),
            app: None,
            protocol: PROTOCOL_VERSION,
        });
        compose(&mut r, "nihoama", normal);
        r
    };

    let off = router(false).self_drawn_frame();
    assert!(
        off.preedit
            .iter()
            .all(|segment| segment.kind != cloudime_platform::protocol::PreeditKind::Corrected),
        "缺省关闭时不画删除线：{:?}",
        off.preedit
    );

    let on = router(true).self_drawn_frame();
    assert!(
        on.preedit.iter().any(|segment| {
            segment.kind == cloudime_platform::protocol::PreeditKind::Corrected
                && segment.text == "oa"
        }),
        "开启后换位前的错误字母 oa 标为 Corrected：{:?}",
        on.preedit
    );
    let visible: String = on
        .preedit
        .iter()
        .filter(|segment| segment.kind != cloudime_platform::protocol::PreeditKind::Corrected)
        .map(|segment| segment.text.as_str())
        .collect();
    assert_eq!(visible, "ni'hao'ma");
}

/// 退格撤回已选候选时，拼音串光标要回到整串最右侧（不是停在撤回段的末尾）。
#[test]
fn backspace_retracting_a_selection_moves_the_cursor_to_the_end() {
    let normal = KeyModifiers::default();
    let engine = Engine::new(
        Dictionary::parse(
            "云朵\tyun duo\t9000\n输入法\tshu ru fa\t1000\n云\tyun\t100\n朵\tduo\t100\n",
        )
        .unwrap(),
    );
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    compose(&mut r, "yunduoshurufa", normal);
    let frame = r.self_drawn_frame();
    let index = frame
        .candidates
        .items
        .iter()
        .position(|candidate| candidate.text == "云朵")
        .expect("云朵候选");
    let (_, commit, _) = key(
        &mut r,
        0x31 + index as u32,
        Some(char::from(b'1' + index as u8)),
        normal,
    );
    assert_eq!(commit, None);
    assert_eq!(r.engine.composition().text(), "shurufa");

    let (_, commit, frame) = key(&mut r, 0x08, None, normal);
    assert_eq!(commit, None);
    assert_eq!(r.engine.composition().text(), "yunduoshurufa");
    assert_eq!(
        r.engine.composition().cursor(),
        "yunduoshurufa".len(),
        "撤回后光标回到整串最右侧"
    );
    let preedit_len: usize = frame
        .preedit
        .iter()
        .map(|segment| segment.text.chars().count())
        .sum();
    assert_eq!(frame.cursor, preedit_len);
}

/// 隔音符真在起作用：同一串字母，敲不敲 `'` 决定分段（`xian` 出「先」，`xi'an` 出「西安」）。
#[test]
fn apostrophe_forces_the_boundary_in_candidates() {
    let normal = KeyModifiers::default();
    let texts = |frame: &Frame| -> Vec<String> {
        frame
            .candidates
            .items
            .iter()
            .map(|candidate| candidate.text.clone())
            .collect()
    };
    let typed = |router: &mut Router, text: &str| -> Frame {
        let mut last = None;
        for c in text.chars() {
            let vk = if c == '\'' { 0xDE } else { c as u32 };
            last = Some(key(router, vk, Some(c), normal).2);
        }
        last.expect("typed at least one key")
    };
    let fresh = || {
        let mut router = Router::new(
            Engine::new(Dictionary::parse("西安\txi an\t100\n先\txian\t100\n").unwrap()),
            RouterConfig {
                page_size: 9,
                ..Default::default()
            },
        );
        router.handle(ClientMessage::OpenSession {
            session: SessionId(1),
            app: None,
            protocol: PROTOCOL_VERSION,
        });
        router
    };

    let plain = texts(&typed(&mut fresh(), "xian"));
    assert!(plain.contains(&"先".to_owned()), "{plain:?}");

    let bounded = texts(&typed(&mut fresh(), "xi'an"));
    assert!(bounded.contains(&"西安".to_owned()), "{bounded:?}");
    assert!(
        !bounded.contains(&"先".to_owned()),
        "隔音符该挡住整音节 xian：{bounded:?}"
    );
}

/// 帧里拼接起来的拼音串（各段首尾相接）。
fn preedit(frame: &Frame) -> String {
    frame.preedit.iter().map(|s| s.text.as_str()).collect()
}

#[test]
fn page_keys_move_by_page_and_boundaries_hold() {
    for size in [1, 4, 5, 9] {
        let mut router = router(size);
        let normal = KeyModifiers::default();
        // 没在组句：翻页键交给应用
        assert_eq!(
            key(&mut router, 0x22, None, normal).0,
            KeyOutcome::Passthrough
        );
        assert_eq!(
            key(&mut router, 0x21, None, normal).0,
            KeyOutcome::Passthrough
        );
        compose(&mut router, "qq", normal);
        assert_eq!(key(&mut router, 0x21, None, normal).2.page, 0);
        let last = 9_usize.div_ceil(size) - 1;
        for page in 1..=last {
            let result = key(&mut router, 0x22, None, normal);
            assert_eq!(result.0, KeyOutcome::Consumed);
            assert_eq!((result.2.page, result.2.highlight), (page, 0));
        }
        // 到底了再往下不动
        let frame = key(&mut router, 0x22, None, normal).2;
        assert_eq!(frame.page, last);
        let expected = frame.candidates.items[0].text.clone();
        assert_eq!(
            key(&mut router, b'1' as u32, Some('1'), normal).1,
            Some(expected)
        );
        // 新一段组句：上一页回到第一页
        compose(&mut router, "qq", normal);
        key(&mut router, 0x22, None, normal);
        assert_eq!(key(&mut router, 0x21, None, normal).2.page, 0);
    }
}

/// 反向竖排时上下键要跟视觉方向一致：UP 往序号大的方向走，DOWN 往序号小的方向走；
/// 展开成网格后上下键也按「从下往上」的视觉行反一下。
#[test]
fn reverse_vertical_flips_up_and_down_keys() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    let recorded = Arc::new(Recorded::default());
    *recorded.reversed.lock().unwrap() = true;
    r.set_candidate_sink(Box::new(RecordingSink(recorded)));
    r.config.show_more_candidate_items = true;
    compose(&mut r, "qq", normal);
    assert_eq!(r.self_drawn_frame().highlight, 0);

    // 收起态：UP 往序号大的方向（视觉上往上），DOWN 回来。
    assert_eq!(key(&mut r, 0x26, None, normal).2.highlight, 1);
    assert_eq!(key(&mut r, 0x28, None, normal).2.highlight, 0);

    // 展开网格：视觉上一行在序号后面（反向填充），UP 从 0 跳到第 6 个。
    assert_eq!(key(&mut r, 9, None, normal).2.columns, 5);
    assert_eq!(key(&mut r, 0x26, None, normal).2.highlight, 5);
    assert_eq!(key(&mut r, 0x28, None, normal).2.highlight, 0);
}

/// V 模式的日期 / 时间 / 车牌等快捷候选可以用数字键选；只有数学表达式 / 数字转换才把数字收进算式。
#[test]
fn v_mode_shortcuts_accept_digit_selection_but_expressions_do_not() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    compose(&mut r, "vrq", normal);
    let (_, commit, _) = key(&mut r, 0x31, Some('1'), normal);
    assert!(commit.is_some(), "vrq 的第 1 条应该能用主键盘 1 上屏");

    let mut r = router(9);
    compose(&mut r, "vsj", normal);
    let (_, commit, _) = key(&mut r, 0x61, Some('1'), normal);
    assert!(commit.is_some(), "vsj 的第 1 条应该能用小键盘 1 上屏");

    let mut expression = router(9);
    compose(&mut expression, "v1+2", normal);
    let (_, commit, frame) = key(&mut expression, 0x33, Some('3'), normal);
    assert!(commit.is_none(), "表达式里的 3 不能选候选");
    let preedit: String = frame
        .preedit
        .iter()
        .map(|segment| segment.text.as_str())
        .collect();
    assert_eq!(preedit, "v1+23");
}

/// V 模式取名：选中姓氏不直接上屏，留在组句里（`v#王`），接着选名字才整段上屏。
#[test]
fn v_name_surname_keeps_composing_then_commits_the_full_name() {
    let normal = KeyModifiers::default();
    let mut r = name_router();
    compose(&mut r, "v#wang", normal);
    let (outcome, commit, frame) = key(&mut r, 0x31, Some('1'), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert!(commit.is_none(), "姓氏不能直接上屏");
    let preedit: String = frame
        .preedit
        .iter()
        .map(|segment| segment.text.as_str())
        .collect();
    assert_eq!(preedit, "v#王");

    compose(&mut r, "wei", normal);
    let (_, commit, _) = key(&mut r, 0x31, Some('1'), normal);
    assert_eq!(commit.as_deref(), Some("王伟"));
}

/// V 模式取名：双字名一段一段取 —— 选姓后只出第一段的字，选完剩下的拼音留着，最后一段选中就上屏。
#[test]
fn v_name_given_char_keeps_composing_for_the_next_one() {
    let normal = KeyModifiers::default();
    let mut r = name_router();
    compose(&mut r, "v#wang", normal);
    let (_, commit, _) = key(&mut r, 0x31, Some('1'), normal);
    assert!(commit.is_none(), "姓氏留在组句里");

    // 名的两个音节一起打：先只出第一段（`wei`）的字。
    compose(&mut r, "weijian", normal);
    let (outcome, commit, frame) = key(&mut r, 0x31, Some('1'), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert!(commit.is_none(), "还有下一段，先留在组句里");
    let preedit: String = frame
        .preedit
        .iter()
        .map(|segment| segment.text.as_str())
        .collect();
    assert_eq!(preedit, "v#王伟jian");

    let (_, commit, _) = key(&mut r, 0x31, Some('1'), normal);
    assert_eq!(commit.as_deref(), Some("王伟建"));
}

/// 组句里 Tab 展开「更多候选项」：一屏 = 5 × 候选项个数（竖排 5 列），序号不再画，
/// 数字键改成跳页、方向键在格子里走；再按一次收起。
#[test]
fn closing_a_session_clears_candidates() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    compose(&mut r, "ni", normal);
    assert!(r.candidate_count() > 0);
    r.handle_session_closed(SessionId(1));
    assert!(!r.composing());
    assert_eq!(r.candidate_count(), 0);
}

#[test]
fn tab_expands_the_candidate_window() {
    let normal = KeyModifiers::default();
    let mut r = router(5);
    // 「展示更多候选项」缺省关，这里显式打开来测展开。
    r.config.show_more_candidate_items = true;
    compose(&mut r, "qq", normal);
    // 收起时一页 5 个、没有网格
    let expanded = key(&mut r, 9, None, normal).2;
    assert_eq!(expanded.columns, 5);
    // 一屏 5 × 5 = 25 格，9 个短语全进来了（不再分页）
    assert_eq!(expanded.candidates.items.len(), 9);
    assert_eq!((expanded.page, expanded.page_count), (0, 1));
    // 左→右、上→下铺：第 6 个在第二行第一格
    assert_eq!(expanded.candidates.items[5].text, "第6项");
    // 数字键改成跳页：没有第 3 页就夹到最后一页，仍然吃掉这一键
    assert_eq!(key(&mut r, 0x33, Some('3'), normal).0, KeyOutcome::Consumed);
    assert_eq!(key(&mut r, 0x30, Some('0'), normal).2.page, 0);
    // 展开时序号没了，Ctrl + 数字不再杀词，交还应用
    let ctrl = KeyModifiers {
        ctrl: true,
        ..normal
    };
    assert_eq!(
        key(&mut r, 0x31, Some('\u{1}'), ctrl).0,
        KeyOutcome::Passthrough
    );
    // 方向键在网格里走：高亮 0 往下是同一列下一格（第 1 个 → 第 6 个）
    assert_eq!(key(&mut r, 0x28, None, normal).2.highlight, 5);
    // 再按 Tab 收起：又回到一页 5 个，高亮落在它现在那一页（第 6 个 → 第 2 页首格）
    let collapsed = key(&mut r, 9, None, normal).2;
    assert_eq!(collapsed.columns, 0);
    assert_eq!((collapsed.page, collapsed.highlight), (1, 0));
    assert_eq!(collapsed.page_count, 2);
    assert_eq!(collapsed.candidates.items.len(), 4);
}

/// `[` `]` 挪拼音光标：展开态与两种收起态都一样（方向键在候选窗里让给了高亮与翻页）。
#[test]
fn brackets_move_the_preedit_cursor_in_every_state() {
    let normal = KeyModifiers::default();
    let cursor_after_brackets = |r: &mut Router| {
        let end = key(r, 0x23, None, normal).2.cursor; // End：光标到末尾
        let left = key(r, 0xDB, Some('['), normal);
        assert_eq!(left.0, KeyOutcome::Consumed);
        assert_eq!(left.1, None, "`[` 是挪光标、不上屏标点");
        assert_ne!(left.2.cursor, end, "`[` 把拼音光标往左挪");
        assert_eq!(key(r, 0xDD, Some(']'), normal).2.cursor, end, "`]` 挪回来");
    };

    // 展开态
    let mut r = router(5);
    compose(&mut r, "ni'hao", normal);
    key(&mut r, 9, None, normal);
    cursor_after_brackets(&mut r);

    // 竖排收起
    let mut r = router(5);
    compose(&mut r, "ni'hao", normal);
    cursor_after_brackets(&mut r);

    // 横排收起
    let mut r = router(5);
    r.config.layout = LayoutMode::Horizontal;
    compose(&mut r, "ni'hao", normal);
    cursor_after_brackets(&mut r);
}
/// `[candidate] candidate_brackets_page = true`：`-` / `=` 改成移拼音光标，`[` / `]` 改成翻页。
#[test]
fn candidate_brackets_page_swaps_page_and_cursor_keys() {
    let normal = KeyModifiers::default();
    let mut r = router(5);
    compose(&mut r, "ni'hao", normal);
    r.config.candidate_brackets_page = true;

    let end = key(&mut r, 0x23, None, normal).2.cursor; // End：光标到末尾
    let left = key(&mut r, 0xBD, Some('-'), normal);
    assert_eq!(left.0, KeyOutcome::Consumed);
    assert_eq!(left.1, None, "`-` 改成移光标、不上屏标点");
    assert_ne!(left.2.cursor, end, "`-` 把拼音光标往左挪");
    assert_eq!(
        key(&mut r, 0xBB, Some('='), normal).2.cursor,
        end,
        "`=` 挪回来"
    );

    let bracket = key(&mut r, 0xDB, Some('['), normal);
    assert_eq!(bracket.0, KeyOutcome::Consumed);
    assert_eq!(bracket.1, None);
    assert_eq!(bracket.2.cursor, end, "`[` 改成翻页、不挪拼音光标");
}

/// 鼠标点在候选窗上：**收起态与展开态都能点着上屏、都能悬停跟手**。
#[test]
fn mouse_click_and_hover_work_in_both_states() {
    let normal = KeyModifiers::default();
    let poll_commit = |r: &mut Router| match r
        .handle(ClientMessage::Poll {
            session: SessionId(1),
        })
        .unwrap()
    {
        ServerMessage::Update { frame, commit, .. } => (frame, commit),
        _ => panic!("update"),
    };

    // 收起态：点第 2 格 → 上屏「第2项」，组句结束
    let mut r = router(5);
    compose(&mut r, "qq", normal);
    r.handle_candidate_event(CandidateEvent::Commit(1));
    let (frame, commit) = poll_commit(&mut r);
    assert_eq!(commit.as_deref(), Some("第2项"));
    assert!(frame.is_empty());

    // 展开态：点第 7 格（5 列网格的第二行第二格）
    let mut r = router(5);
    compose(&mut r, "qq", normal);
    key(&mut r, 9, None, normal);
    r.handle_candidate_event(CandidateEvent::Commit(6));
    assert_eq!(poll_commit(&mut r).1.as_deref(), Some("第7项"));

    // 悬停：收起态与展开态都跟手
    let mut r = router(5);
    compose(&mut r, "qq", normal);
    r.handle_candidate_event(CandidateEvent::Hover(3));
    assert_eq!(poll_commit(&mut r).0.highlight, 3);
    key(&mut r, 9, None, normal);
    r.handle_candidate_event(CandidateEvent::Hover(1));
    assert_eq!(poll_commit(&mut r).0.highlight, 1);
}

/// `[candidate] mouse_word_selection`：关闭时悬停 / 点选都不理会；「仅更多候选项时」只有展开成网格
/// 才点得着、悬停才跟手。
#[test]
fn mouse_word_selection_gates_clicking_and_hover() {
    let normal = KeyModifiers::default();
    let poll_commit = |r: &mut Router| match r
        .handle(ClientMessage::Poll {
            session: SessionId(1),
        })
        .unwrap()
    {
        ServerMessage::Update { commit, .. } => commit,
        _ => panic!("update"),
    };
    let poll_highlight = |r: &mut Router| match r
        .handle(ClientMessage::Poll {
            session: SessionId(1),
        })
        .unwrap()
    {
        ServerMessage::Update { frame, .. } => frame.highlight,
        _ => panic!("update"),
    };

    // 关闭：点第 2 格不理会，组句还在（Poll 没有要上屏的文本）
    let mut r = router(5);
    r.config.mouse_word_selection = MouseWordSelection::Off;
    compose(&mut r, "qq", normal);
    r.handle_candidate_event(CandidateEvent::Commit(1));
    assert_eq!(poll_commit(&mut r), None);

    // 「仅更多候选项时」：收起态点不着、悬停也不跟手；按 Tab 展开成网格后点得着、悬停跟手
    let mut r = router(5);
    r.config.mouse_word_selection = MouseWordSelection::MoreCandidates;
    r.config.show_more_candidate_items = true;
    compose(&mut r, "qq", normal);
    let before = poll_highlight(&mut r);
    r.handle_candidate_event(CandidateEvent::Hover(3));
    assert_eq!(
        poll_highlight(&mut r),
        before,
        "收起态悬停不该让高亮跟着鼠标跑"
    );
    r.handle_candidate_event(CandidateEvent::Commit(1));
    assert_eq!(poll_commit(&mut r), None);
    key(&mut r, 9, None, normal);
    r.handle_candidate_event(CandidateEvent::Hover(3));
    assert_eq!(poll_highlight(&mut r), 3, "展开后悬停要跟手");
    r.handle_candidate_event(CandidateEvent::Commit(6));
    assert_eq!(poll_commit(&mut r).as_deref(), Some("第7项"));

    // 「全部开启」（`router` 的缺省）：收起态直接点得着
    let mut r = router(5);
    compose(&mut r, "qq", normal);
    r.handle_candidate_event(CandidateEvent::Commit(1));
    assert_eq!(poll_commit(&mut r).as_deref(), Some("第2项"));
}

/// 鼠标指着某一格、高亮也在那一格时，再编辑拼音不把高亮拉回第 1 格（收起态与展开态一样）。
/// 鼠标移出候选窗后恢复原样。
#[test]
fn typing_keeps_the_highlight_under_the_mouse() {
    let normal = KeyModifiers::default();
    let poll_highlight = |r: &mut Router| match r
        .handle(ClientMessage::Poll {
            session: SessionId(1),
        })
        .unwrap()
    {
        ServerMessage::Update { frame, .. } => frame.highlight,
        _ => panic!("update"),
    };
    // 六个「ni」候选：鼠标指第 4 格，退格后候选还在（`n` 也出这几个），能看出高亮有没有被拉回去
    let make = || {
        let engine = Engine::new(
            Dictionary::parse(
                "你\tni\t100\n拟\tni\t90\n尼\tni\t80\n呢\tni\t70\n泥\tni\t60\n倪\tni\t50\n",
            )
            .unwrap(),
        );
        let mut r = Router::new(
            engine,
            RouterConfig {
                page_size: 5,
                mouse_word_selection: MouseWordSelection::Always,
                ..Default::default()
            },
        );
        r.handle(ClientMessage::OpenSession {
            session: SessionId(1),
            app: None,
            protocol: PROTOCOL_VERSION,
        });
        r
    };

    for expanded in [false, true] {
        let mut r = make();
        compose(&mut r, "ni", normal);
        if expanded {
            key(&mut r, 9, None, normal);
        }
        r.handle_candidate_event(CandidateEvent::Hover(3));
        assert_eq!(poll_highlight(&mut r), 3, "展开={expanded}");
        // 编辑拼音（退格）：高亮钉在鼠标那一格
        assert_eq!(key(&mut r, 0x08, None, normal).2.highlight, 3);
        // 鼠标移出候选窗：不再钉着，编辑拼音照常归零
        r.handle_candidate_event(CandidateEvent::HoverLeft);
        assert_eq!(key(&mut r, 0x49, Some('i'), normal).2.highlight, 0);
    }
}

#[test]
fn right_click_does_nothing_without_a_dictionary() {
    let normal = KeyModifiers::default();
    let poll = |r: &mut Router| match r
        .handle(ClientMessage::Poll {
            session: SessionId(1),
        })
        .unwrap()
    {
        ServerMessage::Update { frame, commit, .. } => (frame, commit),
        _ => panic!("update"),
    };
    let make = |enabled: bool| {
        let engine = Engine::new(Dictionary::parse("你\tni\t100\n").unwrap());
        let mut r = Router::new(
            engine,
            RouterConfig {
                page_size: 5,
                translate_enabled: enabled,
                mouse_word_selection: MouseWordSelection::Always,
                ..Default::default()
            },
        );
        r.handle(ClientMessage::OpenSession {
            session: SessionId(1),
            app: None,
            protocol: PROTOCOL_VERSION,
        });
        r
    };
    // 右键 = Ctrl + 反引号：这里既没选词典、词条也查不到，两条路径都该什么都不做（不 panic、不动组句）
    for enabled in [false, true] {
        let mut r = make(enabled);
        compose(&mut r, "ni", normal);
        r.handle_candidate_event(CandidateEvent::Translate(Some(0)));
        r.handle_candidate_event(CandidateEvent::Translate(Some(99)));
        r.handle_candidate_event(CandidateEvent::Translate(None));
        let (frame, commit) = poll(&mut r);
        assert_eq!(commit, None, "enabled={enabled}");
        assert_eq!(frame.candidates.items.len(), 1, "enabled={enabled}");
        assert_eq!(frame.highlight, 0, "enabled={enabled}");
    }
}

/// 释义选择那一屏（`Ctrl + 反引号` / 右键之后）：方向键挪高亮、空格选高亮那条上屏、
/// 数字选第几条、Esc 退出。真机上要一份真词典才进得去，这里直接把选择界面摆进 Router。
#[test]
fn the_sense_chooser_moves_with_arrows_and_picks_with_space() {
    let normal = KeyModifiers::default();
    let sense = |pos: &str, text: &str| Sense {
        pos: Some(pos.to_owned()),
        text: text.to_owned(),
        reading: None,
    };
    let chooser = || {
        let mut r = router(5);
        compose(&mut r, "ni", normal);
        r.translate.begin_choices(
            0,
            "你".to_owned(),
            vec![
                sense("adj.", "sad"),
                sense("n.", "sorrow"),
                sense("v.", "grieve"),
            ],
        );
        r
    };
    let highlight = |r: &Router| r.self_drawn_frame().highlight;

    // 一进选择界面：高亮在第一条，自绘帧换成释义（Tip 没了、页码没了、展开态也收回一列）
    let mut r = chooser();
    key(&mut r, 9, None, normal);
    let frame = r.self_drawn_frame();
    assert_eq!((frame.highlight, frame.columns), (0, 0));
    assert!(frame.tip.is_none());
    assert_eq!(frame.tip_choices.as_ref().unwrap().senses.len(), 3);

    // 方向键：四个方向都挪高亮，到两头就不动
    assert_eq!(key(&mut r, 0x28, None, normal).0, KeyOutcome::Consumed);
    assert_eq!(highlight(&r), 1);
    assert_eq!(key(&mut r, 0x27, None, normal).0, KeyOutcome::Consumed);
    assert_eq!(highlight(&r), 2);
    assert_eq!(key(&mut r, 0x28, None, normal).0, KeyOutcome::Consumed);
    assert_eq!(highlight(&r), 2);
    assert_eq!(key(&mut r, 0x26, None, normal).0, KeyOutcome::Consumed);
    assert_eq!(key(&mut r, 0x25, None, normal).0, KeyOutcome::Consumed);
    assert_eq!(highlight(&r), 0);

    // 空格：上屏高亮那条，选择界面跟着关掉
    key(&mut r, 0x28, None, normal);
    let result = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(result.0, KeyOutcome::Consumed);
    assert_eq!(result.1.as_deref(), Some("sorrow"));
    assert!(r.translate.choices().is_none());

    // 数字键照旧直接选第几条
    let mut r = chooser();
    assert_eq!(
        key(&mut r, 0x33, Some('3'), normal).1.as_deref(),
        Some("grieve")
    );

    // Esc 退出，什么也不上屏
    let mut r = chooser();
    assert_eq!(key(&mut r, 0x1B, None, normal).0, KeyOutcome::Consumed);
    assert!(r.translate.choices().is_none());
    assert!(r.self_drawn_frame().tip_choices.is_none());
}

/// 特殊候选窗口直接读 `current_frame`：在线翻译、u 模式提示、多释义屏也要随这一帧下发。
#[test]
fn current_frame_carries_the_special_window_extras() {
    let normal = KeyModifiers::default();

    // 在线翻译那一行
    let mut r = router(5);
    compose(&mut r, "ni", normal);
    r.online.set(
        OnlineLine {
            text: "hello".to_owned(),
            state: OnlineState::Done,
        },
        "你".to_owned(),
    );
    let frame = r.current_frame();
    assert_eq!(
        frame.online.as_ref().map(|line| line.text.as_str()),
        Some("hello")
    );

    // u 模式裸 u：提示放到辅助说明窗口（与 V 模式相同），不再走额外内容区
    let mut r = router(9);
    key(&mut r, 0x55, Some('u'), normal);
    let frame = r.current_frame();
    assert!(!frame.hide_page);
    assert!(frame.hints.is_empty());
    let help = frame.v_help.expect("U 模式说明");
    assert_eq!(help.title, "U模式");
    assert_eq!(help.paragraphs.len(), 4);
    assert!(help.paragraphs.iter().any(|line| line.contains("u@")));
    assert!(help.paragraphs.iter().any(|line| line.contains("u#")));

    // u 模式符号窗口：右侧键位映射面板随帧下发（特殊窗口把辅助窗口合进来）
    key(&mut r, 0x20, Some(' '), normal);
    let frame = r.current_frame();
    assert!(frame.v_help.is_none());
    let aux = frame.symbol_aux.expect("符号窗口键位映射");
    assert!(aux.symbol);
    assert_eq!(aux.rows.len(), 4);
    assert_eq!(aux.rows[0].len(), 12);

    // 多释义屏：词条 + 释义 + 高亮
    let sense = |pos: &str, text: &str| Sense {
        pos: Some(pos.to_owned()),
        text: text.to_owned(),
        reading: None,
    };
    let mut r = router(5);
    compose(&mut r, "ni", normal);
    r.translate.begin_choices(
        0,
        "你".to_owned(),
        vec![sense("adj.", "sad"), sense("n.", "sorrow")],
    );
    let frame = r.current_frame();
    let choices = frame.tip_choices.expect("释义屏");
    assert_eq!(choices.senses.len(), 2);
    assert_eq!(frame.columns, 0);
}

/// 脚本能改候选窗尺寸（`cloudime.candidate.set_page_size` 等）：**只在本次组句内有效**，
/// 组句结束回配置值（这里用 9 条 `qq` 短语候选看「一页几个」的变化）。
#[test]
fn a_script_can_resize_the_candidate_window() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-candidate-size");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(&dir, "size.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl', keys = { 'z' }, budget = 1000000, timeout = 10000, \
         sync = false, handover = 'callback', on_error = false }\n\
         cloudime.on('key', function(event)\n\
             if event.ctrl and event.vk == 90 then cloudime.candidate.set_page_size(6) end\n\
         end)\n",
    )
    .unwrap();

    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();
    compose(&mut r, "qq", normal);
    assert_eq!(r.self_drawn_frame().candidates.items.len(), 9);

    // 脚本把一页改成 6：`Ctrl+Z` 触发（不碰拼音，9 条 `qq` 短语还在）
    let ctrl = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::default()
    };
    key(&mut r, 0x5A, Some('\u{1a}'), ctrl);
    assert_eq!(
        r.self_drawn_frame().candidates.items.len(),
        6,
        "脚本设的 page_size 应当生效（当前脚本值：{:?}）",
        r.config.script_page_size
    );

    // Esc 结束组句：回配置值
    key(&mut r, 0x1B, None, normal);
    compose(&mut r, "qq", normal);
    assert_eq!(r.self_drawn_frame().candidates.items.len(), 9);
}

/// `cloudime.candidate.cancel()`：默认取消本次组句并关闭候选窗口，已选文本也不上屏。
#[test]
fn script_can_cancel_the_candidate_window() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-candidate-cancel");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "cancel.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl', keys = { 'z', 'x' }, \
         budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('key', function(event)\n\
             if event.vk == 90 then cloudime.candidate.cancel() end\n\
             if event.vk == 88 then cloudime.candidate.cancel(false) end\n\
             return {}\n\
         end)\n",
    )
    .unwrap();

    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::default()
    };
    for (vk, char) in [(0x5A, 'z'), (0x58, 'x')] {
        let mut r = yunduo_router();
        r.set_scripts_for_tests(&dir, &[]);
        compose(&mut r, "yunduo", normal);
        let index = r
            .self_drawn_frame()
            .candidates
            .items
            .iter()
            .position(|candidate| candidate.text == "云")
            .expect("云候选");
        key(
            &mut r,
            0x31 + index as u32,
            Some(char::from(b'1' + index as u8)),
            normal,
        );
        assert_eq!(r.engine.composition().selected_text(), "云");
        let (outcome, commit, frame) = key(&mut r, vk, Some(char), ctrl);
        assert_eq!(outcome, KeyOutcome::Consumed, "{char}");
        assert_eq!(commit, None, "{char}：取消不上屏已选文本");
        assert!(frame.is_empty(), "{char}：候选窗应关闭");
        assert!(!r.composing(), "{char}：组句应清空");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `cloudime.candidate.cancel(true)`：当前态支持 Insert 时只上屏已选文本并关窗；不支持时回退到取消。
#[test]
fn script_can_cancel_the_candidate_window_keeping_selected_input() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-candidate-cancel-keep");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "keep.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl', keys = { 'z' }, \
         budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('key', function(event)\n\
             if event.vk == 90 then cloudime.candidate.cancel(true) end\n\
             return {}\n\
         end)\n",
    )
    .unwrap();

    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::default()
    };
    let mut r = yunduo_router();
    r.set_scripts_for_tests(&dir, &[]);
    compose(&mut r, "yunduo", normal);
    let index = r
        .self_drawn_frame()
        .candidates
        .items
        .iter()
        .position(|candidate| candidate.text == "云")
        .expect("云候选");
    key(
        &mut r,
        0x31 + index as u32,
        Some(char::from(b'1' + index as u8)),
        normal,
    );
    let (outcome, commit, frame) = key(&mut r, 0x5A, Some('z'), ctrl);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("云"), "只上屏已选的云");
    assert!(frame.is_empty());
    assert!(!r.composing());

    // 没有已选文本：和 Insert 一样丢弃全部拼音、不上屏，也关闭候选窗。
    let mut r = yunduo_router();
    r.set_scripts_for_tests(&dir, &[]);
    compose(&mut r, "yunduo", normal);
    let (outcome, commit, frame) = key(&mut r, 0x5A, Some('z'), ctrl);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert!(frame.is_empty());
    assert!(!r.composing());

    // 不支持 Insert 的候选窗状态（以词定字 / 多释义选择 / u 模式非字母态）：回退到取消，
    // 不会把已选文本上屏，也会把组句与模式一起清掉。
    let mut r = word_locate_router();
    compose(&mut r, "yunduoshurufa", normal);
    let slash = KeyEvent::new(0xBF, Some('/'), ctrl);
    r.apply_key(&slash);
    assert!(r.word_locate.is_some());
    assert_eq!(r.cancel_composition(true), None);
    assert!(r.word_locate.is_none());
    assert!(!r.composing());
    assert!(r.self_drawn_frame().is_empty());

    let mut r = yunduo_router();
    compose(&mut r, "ni", normal);
    r.translate.begin_choices(
        0,
        "你".to_owned(),
        vec![Sense {
            pos: Some("pron.".to_owned()),
            text: "you".to_owned(),
            reading: None,
        }],
    );
    assert!(r.translate.choices().is_some());
    assert_eq!(r.cancel_composition(true), None);
    assert!(r.translate.choices().is_none());
    assert!(!r.composing());
    assert!(r.self_drawn_frame().is_empty());

    // u 模式非字母态（符号 / 拆字 / 码点输入）：Insert 被吞掉，回退取消。
    let mut r = router(5);
    key(&mut r, 0x55, Some('u'), normal);
    if r.u_mode.as_ref().is_some_and(|u| u.is_letter()) {
        key(&mut r, 0x20, Some(' '), normal);
    }
    assert!(r.u_mode.as_ref().is_some_and(|u| !u.is_letter()));
    assert_eq!(r.cancel_composition(true), None);
    assert!(r.u_mode.is_none());
    assert!(!r.composing());

    // i 模式脚本列表（缓冲区只剩 `i`）：Insert 被吞掉，回退取消。
    let mut r = router(5);
    r.enter_i_mode();
    assert!(r.i_mode && r.engine.composition().text() == "i");
    assert_eq!(r.cancel_composition(true), None);
    assert!(!r.i_mode);
    assert!(!r.composing());
    assert!(r.self_drawn_frame().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 候选脚本在 `candidates` 事件里调 `cancel(true)`：已选文本不进这一拍的按键结果，
/// 而是放进 `pending_commit`，等下一次 `Poll` 拼进 `Update::commit` 交给应用。
#[test]
fn a_candidate_script_can_cancel_and_keep_selected_text_for_the_next_poll() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-candidate-cancel-poll");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "cancel_poll.lua",
        "cloudime.script{ api = 2, trigger_condition = 'candidate_context', candidate_pinyin = '云duo', \
         budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('candidates', function(list)\n\
             cloudime.candidate.cancel(true)\n\
         end)\n",
    )
    .unwrap();

    let normal = KeyModifiers::default();
    let mut r = yunduo_router();
    r.set_scripts_for_tests(&dir, &[]);
    compose(&mut r, "yunduo", normal);
    let index = r
        .self_drawn_frame()
        .candidates
        .items
        .iter()
        .position(|candidate| candidate.text == "云")
        .expect("云候选");
    key(
        &mut r,
        0x31 + index as u32,
        Some(char::from(b'1' + index as u8)),
        normal,
    );
    assert!(!r.composing(), "候选脚本取消后组句清空");
    assert!(r.self_drawn_frame().is_empty());
    assert_eq!(r.pending_commit.as_deref(), Some("云"));
    match r.handle(ClientMessage::Poll {
        session: SessionId(1),
    }) {
        Some(ServerMessage::Update { commit, frame, .. }) => {
            assert_eq!(commit.as_deref(), Some("云"));
            assert!(frame.is_empty());
        }
        other => panic!("expected Update, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// 云输入脚本：同时收候选更新与云输入上屏键，候选显示在「额外内容」并带角标；
/// `commit_with_selected` 把组句里已选文本接在前面一起上屏。缺省快捷键 Alt+Enter。
#[test]
fn cloud_input_shows_extra_with_badge_and_commits_with_selected() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-cloud-input");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "cloud.lua",
        "cloudime.script{ api = 2, trigger_condition = 'cloud_input', \
         combination_modifiers = 'alt', keys = { 'enter' }, \
         budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         local current = nil\n\
         cloudime.on('candidates', function(list)\n\
             current = list.pinyin\n\
             return { extra = { text = '云候选：' .. list.pinyin, badge = '云' } }\n\
         end)\n\
         cloudime.on('key', function(event)\n\
             if event.cloud_commit and current then return { commit_with_selected = '输入法' } end\n\
         end)\n",
    )
    .unwrap();

    let normal = KeyModifiers::default();
    let alt = KeyModifiers {
        alt: true,
        ..normal
    };
    let mut r = yunduo_router();
    r.set_scripts_for_tests(&dir, &[]);
    // DLL 下发的云输入快捷键来自脚本清单：示例里的 Alt+Enter。
    match r.handle(ClientMessage::SyncMode {
        session: SessionId(1),
        in_text_input: true,
        caps: false,
    }) {
        Some(ServerMessage::ModeSync { input, .. }) => {
            assert_eq!(input.cloud_hotkeys[0].modifiers, 0b0010);
            assert_eq!(input.cloud_hotkeys[0].key, 0x0D);
        }
        other => panic!("expected ModeSync, got {other:?}"),
    }

    compose(&mut r, "yunduo", normal);
    let frame = r.self_drawn_frame();
    assert_eq!(
        frame.hints,
        vec!["云候选：yunduo".to_owned()],
        "云候选显示在额外内容"
    );
    assert_eq!(frame.hint_badges, vec![Some("云".to_owned())]);
    // 选「云」进入已选文本，组句还剩 duo；候选更新后额外内容重新给出。
    let index = frame
        .candidates
        .items
        .iter()
        .position(|candidate| candidate.text == "云")
        .expect("云候选");
    key(
        &mut r,
        0x31 + index as u32,
        Some(char::from(b'1' + index as u8)),
        normal,
    );
    assert_eq!(r.engine.composition().selected_text(), "云");
    assert_eq!(
        r.self_drawn_frame().hints,
        vec!["云候选：云duo".to_owned()],
        "选词后重算也更新额外内容"
    );

    let (outcome, commit, frame) = key(&mut r, 0x0D, None, alt);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("云输入法"), "已选「云」+ 云候选");
    assert!(frame.is_empty());
    assert!(!r.composing(), "云候选上屏后组句结束");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 云输入快捷键完全由脚本清单定义（示例建议 Alt+Enter）；与其他脚本快捷键冲突时不响应云候选上屏。
#[test]
fn cloud_input_key_comes_from_the_manifest_and_conflicts_do_not_fire() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-cloud-key-manifest");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "cloud.lua",
        "cloudime.script{ api = 2, trigger_condition = 'cloud_input', \
         combination_modifiers = 'alt', keys = { 'k' }, \
         budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('candidates', function()\n\
             return { extra = { text = '云候选', badge = '☁️' } }\n\
         end)\n\
         cloudime.on('key', function(event)\n\
             if event.cloud_commit then return { commit = '云上屏' } end\n\
         end)\n",
    )
    .unwrap();

    let normal = KeyModifiers::default();
    let alt = KeyModifiers {
        alt: true,
        ..normal
    };
    let control = KeyModifiers {
        ctrl: true,
        ..normal
    };

    // 脚本自定义成 Alt+K：Alt+Enter 不上屏，Alt+K 上屏。
    let mut r = yunduo_router();
    r.set_scripts_for_tests(&dir, &[]);
    match r.handle(ClientMessage::SyncMode {
        session: SessionId(1),
        in_text_input: true,
        caps: false,
    }) {
        Some(ServerMessage::ModeSync { input, .. }) => {
            assert_eq!(input.cloud_hotkeys[0].modifiers, 0b0010);
            assert_eq!(input.cloud_hotkeys[0].key, 0x4B);
        }
        other => panic!("expected ModeSync, got {other:?}"),
    }
    compose(&mut r, "yun", normal);
    assert_eq!(
        r.self_drawn_frame().hint_badges,
        vec![Some("☁️".to_owned())]
    );
    let (_, commit, _) = key(&mut r, 0x0D, None, alt);
    assert_eq!(commit, None, "不是脚本声明的快捷键");
    assert!(r.composing());
    let (outcome, commit, _) = key(&mut r, 0x4B, Some('k'), alt);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("云上屏"));

    // 与别的脚本快捷键冲突（同一个 Alt+Enter）：云候选不响应，由那个脚本接管。
    let both = std::env::temp_dir().join("cloudime-key-tests-cloud-key-both");
    let _ = std::fs::remove_dir_all(&both);
    std::fs::create_dir_all(&both).unwrap();
    write_script(
        &both,
        "cloud.lua",
        "cloudime.script{ api = 2, trigger_condition = 'cloud_input', \
         combination_modifiers = 'alt', keys = { 'enter' }, \
         budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('candidates', function() return { extra = '云候选' } end)\n\
         cloudime.on('key', function() return { commit = '云上屏' } end)\n",
    )
    .unwrap();
    write_script(
        &both,
        "other.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'alt', keys = { 'enter' }, \
         budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('key', function() return { commit = '别的脚本' } end)\n",
    )
    .unwrap();
    let mut r = yunduo_router();
    r.set_scripts_for_tests(&both, &[]);
    compose(&mut r, "yun", normal);
    let (_, commit, _) = key(&mut r, 0x0D, None, alt);
    assert_eq!(commit.as_deref(), Some("别的脚本"));

    // 与输入法保留键冲突（Ctrl+Enter）：脚本判无效（加载期按既有规则拒绝），Ctrl+Enter 仍原样上屏拼音。
    let reserved = std::env::temp_dir().join("cloudime-key-tests-cloud-key-reserved");
    let _ = std::fs::remove_dir_all(&reserved);
    std::fs::create_dir_all(&reserved).unwrap();
    write_script(
        &reserved,
        "cloud.lua",
        "cloudime.script{ api = 2, trigger_condition = 'cloud_input', \
         combination_modifiers = 'ctrl', keys = { 'enter' }, \
         budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('candidates', function() return { extra = '云候选' } end)\n\
         cloudime.on('key', function() return { commit = '云上屏' } end)\n",
    )
    .unwrap();
    let mut r = yunduo_router();
    r.set_scripts_for_tests(&reserved, &[]);
    compose(&mut r, "yun", normal);
    assert!(r.self_drawn_frame().hints.is_empty(), "保留键脚本不加载");
    let (_, commit, _) = key(&mut r, 0x0D, None, control);
    assert_eq!(
        commit.as_deref(),
        Some("yun"),
        "Ctrl+Enter 仍原样上屏，不走云输入"
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&both);
    let _ = std::fs::remove_dir_all(&reserved);
}

/// `cloudime.get_curr_config()` 那张表：整份配置（键名与 `config.toml` 一致）+ `theme.available`。
#[test]
fn the_script_config_table_mirrors_the_config_file() {
    let lua = cloudime_script::mlua::Lua::new();
    let config = cloudime_platform::Config::default();
    let table = crate::dispatch::script::config_table(&lua, &config).unwrap();

    // 分节与配置文件同名
    for section in [
        "candidate",
        "input",
        "general",
        "theme",
        "translate",
        "status_bar",
        "debugging",
        "script",
    ] {
        assert!(
            table
                .get::<Option<cloudime_script::mlua::Table>>(section)
                .unwrap()
                .is_some(),
            "{section} 那一节缺了"
        );
    }
    // 候选那一节的几项对得上
    let candidate: cloudime_script::mlua::Table = table.get("candidate").unwrap();
    assert_eq!(
        candidate.get::<i64>("candidate_count").unwrap(),
        config.candidate.candidate_count() as i64
    );
    // 主题：当前用的是哪份 + 可选列表（后者不在配置文件里，读主题目录）
    let theme: cloudime_script::mlua::Table = table.get("theme").unwrap();
    assert_eq!(
        theme.get::<String>("curr_theme").unwrap(),
        config.theme.curr_theme
    );
    // 可选列表从主题目录读（单测环境里那个目录未必找得到，所以只验证它是张字符串表）
    let _available: Vec<String> = theme.get("available").unwrap();
}

/// 脚本能换主题：动作表里的 `theme` 与 `cloudime.apply_theme(...)` 都落到 `RouterConfig.script_theme`
/// （本次运行立刻换上；真跑时还会写配置 + 重启输入法服务，测试里没配置路径就不写、也不重启）。
#[test]
fn a_script_can_switch_the_theme() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-theme");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(&dir, "theme.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl', keys = { 'z', 'x', 'c' }, budget = 1000000, timeout = 10000, \
         sync = false, handover = 'callback', on_error = false }\n\
         cloudime.on('key', function(event)\n\
             if event.ctrl and event.vk == 90 then cloudime.apply_theme('Panic') end\n\
             if event.ctrl and event.vk == 88 then return { theme = 'Default.json' } end\n\
             if event.ctrl and event.vk == 67 then return { theme = false } end\n\
         end)\n",
    )
    .unwrap();

    let mut r = router(5);
    r.set_scripts_for_tests(&dir, &[]);
    let ctrl = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::default()
    };
    assert_eq!(r.config.script_theme, None, "一开始用配置里的主题");

    // 方法：`cloudime.apply_theme('Panic')`
    key(&mut r, 0x5A, Some('\u{1a}'), ctrl);
    assert_eq!(r.config.script_theme.as_deref(), Some("Panic"));

    // 动作表：`{ theme = 'Default.json' }` 盖过它
    key(&mut r, 0x58, Some('\u{18}'), ctrl);
    assert_eq!(r.config.script_theme.as_deref(), Some("Default.json"));

    // 清掉：去掉这次设的主题（`false` 回本进程启动时那份）
    key(&mut r, 0x43, Some('\u{3}'), ctrl);
    assert_eq!(r.config.script_theme, None);
}

/// 候选窗开着时脚本换主题要**等它关掉**再生效（不打断正在看候选的人）。
#[test]
fn a_script_theme_waits_until_the_candidate_window_closes() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-theme-deferred");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(&dir, "theme.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl', keys = { 'z' }, budget = 1000000, \
         timeout = 10000, sync = false, handover = 'callback', on_error = false }\n\
         cloudime.on('key', function(event)\n\
             if event.ctrl and event.vk == 90 then cloudime.apply_theme('Panic') end\n\
         end)\n",
    )
    .unwrap();

    let mut r = router(5);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::default()
    };
    // 组句起来，候选窗开着
    compose(&mut r, "ni", normal);
    assert!(r.composing(), "应该正在组句");

    // 脚本换主题：候选窗还开着 → 先挂起
    key(&mut r, 0x5A, Some('\u{1a}'), ctrl);
    assert!(r.composing(), "Ctrl+Z 不吃组句");
    assert_eq!(
        r.config.script_theme, None,
        "候选窗还开着：主题先不换（等它关掉）"
    );

    // Esc 结束组句、候选窗关掉 → 补上
    key(&mut r, 0x1B, None, normal);
    assert!(!r.composing());
    assert_eq!(
        r.config.script_theme.as_deref(),
        Some("Panic"),
        "候选窗关掉之后才换"
    );
}

/// `Ctrl + 反引号` 也认「在线翻译那一行」：脚本给**当前**高亮候选翻好的那条会一起上屏 ——
/// 只有它一条就直接上屏；换过候选之后（陈旧）不认。
#[test]
fn ctrl_backquote_also_commits_the_online_translation() {
    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..Default::default()
    };
    let line = OnlineLine {
        text: "hello".to_owned(),
        state: OnlineState::Done,
    };

    // 给**当前**高亮候选写的那一行：直接上屏它（本地词典里「你」没有释义，所以只有这一条）
    let mut r = router(5);
    compose(&mut r, "ni", normal);
    r.online.set(line.clone(), "你".to_owned());
    let result = key(&mut r, 0xC0, None, ctrl);
    assert_eq!(result.0, KeyOutcome::Consumed);
    assert_eq!(result.1.as_deref(), Some("hello"));

    // 给**别的**候选写的那一行（陈旧）：不认它，本地又没释义 → 什么都不上屏
    let mut r = router(5);
    compose(&mut r, "ni", normal);
    r.online.set(line, "别的词".to_owned());
    let result = key(&mut r, 0xC0, None, ctrl);
    assert_eq!(result.1, None, "陈旧的那一行不该被上屏");
}

/// 一条释义直接念、多条不念（多条要进选择界面里一条条念）。
#[test]
fn only_a_single_sense_is_spoken_outside_the_chooser() {
    let sense = |text: &str| Sense {
        pos: None,
        text: text.to_owned(),
        reading: None,
    };
    let one = [sense("sorrow")];
    let many = [sense("sad"), sense("sorrow")];
    assert_eq!(
        crate::dispatch::translate::single_sense(Some(&one)),
        Some("sorrow")
    );
    assert_eq!(crate::dispatch::translate::single_sense(Some(&many)), None);
    assert_eq!(crate::dispatch::translate::single_sense(Some(&[])), None);
    assert_eq!(crate::dispatch::translate::single_sense(None), None);
}

/// `Shift + 反引号` 发音：念高亮候选的译文。一条释义直接念；多条要进选择界面后念高亮那条；
/// 没有译文就没动作；关掉翻译 Tip 时这一键不认，照旧打 `~`。
#[test]
fn shift_backquote_speaks_the_sense() {
    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..normal
    };
    let sense = |text: &str| Sense {
        pos: None,
        text: text.to_owned(),
        reading: None,
    };
    let make = |enabled: bool| {
        let mut r = Router::new(
            Engine::new(Dictionary::parse("你\tni\t100\n").unwrap()),
            RouterConfig {
                page_size: 5,
                translate_enabled: enabled,
                mouse_word_selection: MouseWordSelection::Always,
                ..Default::default()
            },
        );
        r.handle(ClientMessage::OpenSession {
            session: SessionId(1),
            app: None,
            protocol: PROTOCOL_VERSION,
        });
        r
    };

    // 没有译文（这里根本没选词典）：吃掉这一键，什么也不念、也不上屏
    let mut r = make(true);
    compose(&mut r, "ni", normal);
    speech::take_recorded();
    let result = key(&mut r, 0xC0, Some('~'), shift);
    assert_eq!(result.0, KeyOutcome::Consumed);
    assert_eq!(result.1, None);
    assert_eq!(speech::take_recorded(), None);

    // 多条释义：候选窗里不念，进了选择界面才念高亮那条
    r.translate.begin_choices(
        0,
        "你".to_owned(),
        vec![sense("sad"), sense("sorrow"), sense("grieve")],
    );
    assert_eq!(key(&mut r, 0xC0, Some('~'), shift).0, KeyOutcome::Consumed);
    assert_eq!(speech::take_recorded().as_deref(), Some("sad"));
    key(&mut r, 0x28, None, normal);
    key(&mut r, 0xC0, Some('~'), shift);
    assert_eq!(speech::take_recorded().as_deref(), Some("sorrow"));
    // 发音只是念，不选也不退出选择界面
    assert!(r.translate.choices().is_some());

    // 关掉翻译 Tip：这一键不认，与不按 Shift 打 `~` 的结果一样
    let mut plain_router = make(false);
    compose(&mut plain_router, "ni", normal);
    let plain = key(&mut plain_router, 0xC0, Some('~'), normal).1;
    let mut shifted_router = make(false);
    compose(&mut shifted_router, "ni", normal);
    assert_eq!(key(&mut shifted_router, 0xC0, Some('~'), shift).1, plain);
    assert_eq!(speech::take_recorded(), None);
}

/// 鼠标中键 = `Shift + 反引号`：念高亮候选的译文。没有译文、或关掉翻译 Tip 时都不出声；
/// 在释义选择界面里念高亮那条（不选、不退出）。
#[test]
fn middle_click_speaks_like_shift_backquote() {
    let normal = KeyModifiers::default();
    let sense = |text: &str| Sense {
        pos: None,
        text: text.to_owned(),
        reading: None,
    };
    let make = |enabled: bool| {
        let mut r = Router::new(
            Engine::new(Dictionary::parse("你\tni\t100\n").unwrap()),
            RouterConfig {
                page_size: 5,
                translate_enabled: enabled,
                mouse_word_selection: MouseWordSelection::Always,
                ..Default::default()
            },
        );
        r.handle(ClientMessage::OpenSession {
            session: SessionId(1),
            app: None,
            protocol: PROTOCOL_VERSION,
        });
        r
    };

    // 没有译文：不出声，也没动组句（候选还在）
    let mut r = make(true);
    compose(&mut r, "ni", normal);
    speech::take_recorded();
    r.handle_candidate_event(CandidateEvent::Speak);
    assert_eq!(speech::take_recorded(), None);
    assert_eq!(r.self_drawn_frame().candidates.items.len(), 1);

    // 释义选择界面里：念高亮那条，且不选、不退出（悬停挪高亮后再念就是新的那条）
    let mut r = make(true);
    compose(&mut r, "ni", normal);
    r.translate.begin_choices(
        0,
        "你".to_owned(),
        vec![sense("sad"), sense("sorrow"), sense("grieve")],
    );
    r.handle_candidate_event(CandidateEvent::Speak);
    assert_eq!(speech::take_recorded().as_deref(), Some("sad"));
    r.handle_candidate_event(CandidateEvent::Hover(1));
    r.handle_candidate_event(CandidateEvent::Speak);
    assert_eq!(speech::take_recorded().as_deref(), Some("sorrow"));
    assert!(r.translate.choices().is_some());

    // 关掉翻译 Tip：中键什么也不做
    let mut r = make(false);
    compose(&mut r, "ni", normal);
    r.handle_candidate_event(CandidateEvent::Speak);
    assert_eq!(speech::take_recorded(), None);
}

/// 滚轮翻页：不带修饰键翻页（下滚下一页、上滚上一页），且**高亮条留在窗口同一格**（不像键盘翻页
/// 那样回到页首）；到头就停；释义选择界面里不翻页。
/// （Ctrl + 滚轮是缩放窗口，在窗口里就地处理，不走 Router。）
#[test]
fn wheel_pages_keeping_the_highlight_cell() {
    let normal = KeyModifiers::default();
    let mut r = router(5);
    compose(&mut r, "qq", normal);
    // 9 条短语：一页 5 个、共两页。先把高亮挪到页内第 3 格
    key(&mut r, 0x28, None, normal);
    key(&mut r, 0x28, None, normal);
    assert_eq!(r.self_drawn_frame().highlight, 2);

    r.handle_candidate_event(CandidateEvent::Page(1));
    let frame = r.self_drawn_frame();
    // 帧里的 `highlight` 是**页内**格号：翻页后它不变，就是「高亮条没动」
    assert_eq!(
        (frame.page, frame.highlight),
        (1, 2),
        "翻到第二页，仍在页内第 3 格"
    );
    // 到头了再往下滚不动（第二页就是最后一页）
    r.handle_candidate_event(CandidateEvent::Page(1));
    assert_eq!(r.self_drawn_frame().page, 1);
    r.handle_candidate_event(CandidateEvent::Page(-1));
    let frame = r.self_drawn_frame();
    assert_eq!((frame.page, frame.highlight), (0, 2));

    // 最后一页不满 5 个时格号夹到最后一个：页内第 5 格翻到只剩 4 个的第二页 → 落到最后一格
    let mut r = router(5);
    compose(&mut r, "qq", normal);
    r.handle_candidate_event(CandidateEvent::Hover(4));
    assert_eq!(r.self_drawn_frame().highlight, 4);
    r.handle_candidate_event(CandidateEvent::Page(1));
    let frame = r.self_drawn_frame();
    assert_eq!((frame.page, frame.highlight), (1, 3));

    // 键盘翻页（PageDown / `=`）照旧：高亮落到新页第一个
    let mut r = router(5);
    compose(&mut r, "qq", normal);
    key(&mut r, 0x28, None, normal);
    let frame = key(&mut r, 0x22, None, normal).2;
    assert_eq!((frame.page, frame.highlight), (1, 0));

    // 释义选择界面里没有翻页这回事：滚轮什么也不做
    let sense = |text: &str| Sense {
        pos: None,
        text: text.to_owned(),
        reading: None,
    };
    r.translate
        .begin_choices(0, "你".to_owned(), vec![sense("sad"), sense("sorrow")]);
    r.handle_candidate_event(CandidateEvent::Page(1));
    assert!(r.translate.choices().is_some());
}

/// 收起态的方向键分工：**沿着列表方向的那个轴挪高亮、另一个轴翻页**（竖排是上下挪高亮 / 左右翻页，
/// 横排是左右挪高亮 / 上下翻页）；拼音光标两种收起态都由 `[` `]` 挪。
#[test]
fn collapsed_arrows_follow_the_list_direction() {
    let normal = KeyModifiers::default();
    let make = |layout: LayoutMode, text: &str| {
        let mut r = router(5);
        r.config.layout = layout;
        compose(&mut r, text, normal);
        r
    };

    // 竖排：上下挪高亮、左右翻页（9 条短语、一页 5 个）
    let mut r = make(LayoutMode::Vertical, "qq");
    assert_eq!(
        key(&mut r, 0x28, None, normal).2.highlight,
        1,
        "竖排 ↓ 挪高亮"
    );
    assert_eq!(
        key(&mut r, 0x26, None, normal).2.highlight,
        0,
        "竖排 ↑ 挪高亮"
    );
    let frame = key(&mut r, 0x27, None, normal).2;
    assert_eq!((frame.page, frame.highlight), (1, 0), "竖排 → 翻下一页");
    assert_eq!(key(&mut r, 0x25, None, normal).2.page, 0, "竖排 ← 翻上一页");

    // 横排：左右挪高亮、上下翻页
    let mut r = make(LayoutMode::Horizontal, "qq");
    assert_eq!(
        key(&mut r, 0x27, None, normal).2.highlight,
        1,
        "横排 → 挪高亮"
    );
    assert_eq!(
        key(&mut r, 0x25, None, normal).2.highlight,
        0,
        "横排 ← 挪高亮"
    );
    let frame = key(&mut r, 0x28, None, normal).2;
    assert_eq!((frame.page, frame.highlight), (1, 0), "横排 ↓ 翻下一页");
    assert_eq!(key(&mut r, 0x26, None, normal).2.page, 0, "横排 ↑ 翻上一页");

    // 两种收起态：`[` `]` 都是挪拼音光标（不组句时才是 `【】`）
    for layout in [LayoutMode::Vertical, LayoutMode::Horizontal] {
        let mut r = make(layout, "ni'hao");
        let end = key(&mut r, 0x23, None, normal).2.cursor;
        let left = key(&mut r, 0xDB, Some('['), normal);
        assert_eq!(left.0, KeyOutcome::Consumed, "{layout:?}");
        assert_eq!(left.1, None, "{layout:?}：`[` 挪光标、不上屏标点");
        assert_ne!(left.2.cursor, end, "{layout:?}：`[` 往左挪");
        assert_eq!(
            key(&mut r, 0xDD, Some(']'), normal).2.cursor,
            end,
            "{layout:?}"
        );
    }
}

#[test]
fn tab_with_raw_input_and_no_candidates_is_consumed_without_commit() {
    let mut router = router(5);
    compose(&mut router, "zzzz", KeyModifiers::default());
    let result = key(&mut router, 9, None, KeyModifiers::default());
    assert_eq!(result.0, KeyOutcome::Consumed);
    assert_eq!(result.1, None);
    assert_eq!(result.2.page, 0);
}

#[test]
fn punctuation_commits_the_highlighted_candidate_first() {
    let normal = KeyModifiers::default();
    // 逗号：先上屏高亮候选 你，再上屏逗号（中文模式转全角）
    let mut r = router(5);
    compose(&mut r, "ni", normal);
    let result = key(&mut r, 0xBC, Some(','), normal);
    assert_eq!(result.0, KeyOutcome::Consumed);
    assert_eq!(result.1.as_deref(), Some("你，"));

    // 拼音分隔符 `'` 仍进缓冲区，不上屏候选
    let mut r = router(5);
    compose(&mut r, "ni", normal);
    assert_eq!(key(&mut r, 0xDE, Some('\''), normal).1, None);

    // 翻页键 `-` / `=`：只翻页，不上屏
    let mut r = router(5);
    compose(&mut r, "ni", normal);
    assert_eq!(key(&mut r, 0xBD, Some('-'), normal).1, None);
    assert_eq!(key(&mut r, 0xBB, Some('='), normal).1, None);

    // 上档的 `_` / `+`：沿用英文直输段，仍进缓冲区
    let mut r = router(5);
    compose(&mut r, "ni", normal);
    let shift = KeyModifiers {
        shift: true,
        ..normal
    };
    assert_eq!(key(&mut r, 0xBD, Some('_'), shift).1, None);
    assert_eq!(key(&mut r, 0xBB, Some('+'), shift).1, None);
}

#[test]
fn smart_space_after_a_committed_candidate_becomes_comma_then_period() {
    let normal = KeyModifiers::default();
    let mut r = smart_router(5);
    compose(&mut r, "ni", normal);
    // 空格先把高亮候选「你」上屏；智能符号的本地前文也跟着变成「你」。
    let (_, commit, _, _) = key_details(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("你"));
    // 上屏之后才到的「上屏前」前文（异步编辑会话的先后不保证）：不能把刚记下的「你」冲掉。
    surrounding(&mut r, "hello");

    // 单个空格 → 全角逗号。
    let (outcome, commit, caret_shift, delete_before) =
        key_details(&mut r, 0x20, Some(' '), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("，"));
    assert_eq!((caret_shift, delete_before), (0, 0));

    // 紧接着再按一次 → 「你」不在特殊名单里，换成句号；先删掉刚才的逗号。
    let (outcome, commit, caret_shift, delete_before) =
        key_details(&mut r, 0x20, Some(' '), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("。"));
    assert_eq!((caret_shift, delete_before), (0, 1));
}

#[test]
fn double_space_after_say_opens_a_quote_and_follows_pairwise_completion() {
    let normal = KeyModifiers::default();
    let mut r = smart_router(5);
    r.focused = Some(SessionId(1));
    r.config.pairwise_completion = 256; // 「“”」那一项
    surrounding(&mut r, "他说");

    assert_eq!(
        key_details(&mut r, 0x20, Some(' '), normal).1.as_deref(),
        Some("，")
    );
    let (outcome, commit, caret_shift, delete_before) =
        key_details(&mut r, 0x20, Some(' '), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("：“”"));
    assert_eq!(caret_shift, -1, "光标停在两个引号中间");
    assert_eq!(delete_before, 1, "删掉第一击的逗号");
}

/// 用户规则（`intelligent-symbol.json`）：按光标前**一整句**匹配，逗号不断句。
#[test]
fn user_rules_match_the_whole_sentence_before_the_caret() {
    let normal = KeyModifiers::default();
    let dir = smart_rules_dir(
        "whole-sentence",
        r#"[{ "symbol": "！", "trigger": ["吧$"] }]"#,
    );
    let mut r = smart_router(5);
    r.focused = Some(SessionId(1));
    r.load_smart_symbol_rules(&dir);
    // 中间有逗号，仍算一句：`吧$` 命中，出用户配置的「！」而不是内置的「。」。
    surrounding(&mut r, "明天下雨天，干脆不出门了吧");
    assert_eq!(
        key_details(&mut r, 0x20, Some(' '), normal).1.as_deref(),
        Some("，"),
        "第一击仍是逗号"
    );
    let (_, commit, _, delete_before) = key_details(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("！"));
    assert_eq!(delete_before, 1);
}

/// 用户规则没命中时走内置规则；内置规则最后兜底句号。
#[test]
fn user_rules_fall_back_to_the_builtin_symbols() {
    let normal = KeyModifiers::default();
    let dir = smart_rules_dir("fallback", r#"[{ "symbol": "……", "trigger": ["吧$"] }]"#);
    for (before, expected) in [("好吗", "？"), ("好", "。")] {
        let mut r = smart_router(5);
        r.focused = Some(SessionId(1));
        r.load_smart_symbol_rules(&dir);
        surrounding(&mut r, before);
        key_details(&mut r, 0x20, Some(' '), normal);
        let (_, commit, _, _) = key_details(&mut r, 0x20, Some(' '), normal);
        assert_eq!(commit.as_deref(), Some(expected), "{before}");
    }
}

/// 光标前的句子从最后一个句末标点之后算起：上一句里的字不参与匹配。
#[test]
fn user_rules_only_see_the_current_sentence() {
    let normal = KeyModifiers::default();
    let dir = smart_rules_dir("sentence", r#"[{ "symbol": "！", "trigger": ["吧$"] }]"#);
    let mut r = smart_router(5);
    r.focused = Some(SessionId(1));
    r.load_smart_symbol_rules(&dir);
    surrounding(&mut r, "干脆不出门了吧。今天天气不错");
    key_details(&mut r, 0x20, Some(' '), normal);
    let (_, commit, _, _) = key_details(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("。"), "上一句的「吧」不算数");
}

/// 缺省规则：单独一个中文数字（一～十）双击空格出顿号；`三四` / `五个` / `第六` 这种不算，仍出句号。
#[test]
fn the_default_rules_turn_a_lone_numeral_into_an_enumeration_comma() {
    let normal = KeyModifiers::default();
    let dir = smart_rules_dir(
        "numeral",
        cloudime_platform::smart_symbol::SMART_SYMBOL_TEMPLATE,
    );
    for (before, expected) in [
        ("一", "、"),
        ("二", "、"),
        ("十", "、"),
        ("三四", "。"),
        ("五个", "。"),
        ("第六", "。"),
    ] {
        let mut r = smart_router(5);
        r.focused = Some(SessionId(1));
        r.load_smart_symbol_rules(&dir);
        surrounding(&mut r, before);
        key_details(&mut r, 0x20, Some(' '), normal);
        let (_, commit, _, delete_before) = key_details(&mut r, 0x20, Some(' '), normal);
        assert_eq!(commit.as_deref(), Some(expected), "{before}");
        assert_eq!(delete_before, 1, "{before}");
    }
}

/// 组句里敲的拼音字母不算光标前文：`san` 选「三」后整句是「三」，而不是 `san三`。
#[test]
fn composing_letters_do_not_pollute_the_sentence() {
    let normal = KeyModifiers::default();
    let dir = smart_rules_dir(
        "composing",
        cloudime_platform::smart_symbol::SMART_SYMBOL_TEMPLATE,
    );
    let engine = Engine::new(Dictionary::parse("三\tsan\t100\n").unwrap());
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            smart_symbols: true,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    r.focused = Some(SessionId(1));
    r.load_smart_symbol_rules(&dir);

    compose(&mut r, "san", normal);
    let (_, committed, _) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(committed.as_deref(), Some("三"), "空格选第一个候选");
    // 两次空格：整句就是「三」，命中数字规则出顿号（拼音字母没混进前文）。
    key(&mut r, 0x20, Some(' '), normal);
    let (_, commit, _, delete_before) = key_details(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("、"));
    assert_eq!(delete_before, 1);
}

/// 一份临时的用户规则文件（目录里放的 `intelligent-symbol.json`）。
fn smart_rules_dir(name: &str, json: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("cloudime-smart-symbol-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(cloudime_platform::smart_symbol::SMART_SYMBOL_FILE),
        json,
    )
    .unwrap();
    dir
}

#[test]
fn double_space_picks_the_symbol_after_the_right_character() {
    let normal = KeyModifiers::default();
    for (before, expected) in [
        ("好吗", "？"),
        ("好呢", "？"),
        ("好嘛", "？"),
        ("好呀", "！"),
        ("好哇", "！"),
        ("轰呜", "——"),
        ("吱", "——"),
        ("好", "。"),
    ] {
        let mut r = smart_router(5);
        r.focused = Some(SessionId(1));
        surrounding(&mut r, before);
        assert_eq!(
            key_details(&mut r, 0x20, Some(' '), normal).1.as_deref(),
            Some("，"),
            "{before}"
        );
        let (_, commit, _, delete_before) = key_details(&mut r, 0x20, Some(' '), normal);
        assert_eq!(commit.as_deref(), Some(expected), "{before}");
        assert_eq!(delete_before, 1, "{before}");
    }
}

#[test]
fn smart_space_double_only_works_within_one_second() {
    let normal = KeyModifiers::default();
    let mut r = smart_router(5);
    r.focused = Some(SessionId(1));
    surrounding(&mut r, "好");
    assert_eq!(
        key_details(&mut r, 0x20, Some(' '), normal).1.as_deref(),
        Some("，")
    );
    // 把第一击的时间拨回 1.1 秒前：第二击按普通空格处理，刚才的逗号留着。
    if let Some(pending) = r.smart_space.as_mut() {
        pending.at = Instant::now() - Duration::from_millis(1100);
    }
    let (outcome, commit, caret_shift, delete_before) =
        key_details(&mut r, 0x20, Some(' '), normal);
    assert_eq!(
        outcome,
        KeyOutcome::Consumed,
        "按下那一拍已经吞掉，松开要补一个普通空格"
    );
    assert_eq!(commit.as_deref(), Some(" "));
    assert_eq!((caret_shift, delete_before), (0, 0));
}

#[test]
fn smart_symbols_off_leaves_space_alone() {
    let normal = KeyModifiers::default();
    let mut r = router(5);
    r.focused = Some(SessionId(1));
    surrounding(&mut r, "好");
    let (outcome, commit, caret_shift, delete_before) =
        key_details(&mut r, 0x20, Some(' '), normal);
    assert_eq!(outcome, KeyOutcome::Passthrough);
    assert_eq!(commit, None);
    assert_eq!((caret_shift, delete_before), (0, 0));
}

#[test]
fn full_width_chars_turn_plain_space_into_ideographic_space() {
    let normal = KeyModifiers::default();
    let mut r = router(5);
    r.focused = Some(SessionId(1));
    r.config.full_width_chars = true;
    let (outcome, commit, _) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("\u{3000}"), "中文模式空格转全角");

    let english = KeyModifiers {
        english_mode: true,
        ..normal
    };
    let (outcome, commit, _) = key(&mut r, 0x20, Some(' '), english);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("\u{3000}"), "英文模式空格转全角");
}

#[test]
fn full_width_chars_turn_smart_symbol_plain_space_into_ideographic_space() {
    let normal = KeyModifiers::default();
    let mut r = smart_router(5);
    r.focused = Some(SessionId(1));
    r.config.full_width_chars = true;
    surrounding(&mut r, "hello");
    let (outcome, commit, _, delete_before) = key_details(&mut r, 0x20, Some(' '), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(
        commit.as_deref(),
        Some("\u{3000}"),
        "智能符号没命中时补全角空格"
    );
    assert_eq!(delete_before, 0);
}

#[test]
fn smart_space_leaves_non_chinese_text_alone() {
    let normal = KeyModifiers::default();
    let mut r = smart_router(5);
    r.focused = Some(SessionId(1));
    surrounding(&mut r, "hello");
    for _ in 0..2 {
        let (outcome, commit, _, delete_before) = key_details(&mut r, 0x20, Some(' '), normal);
        assert_eq!(outcome, KeyOutcome::Consumed);
        assert_eq!(commit.as_deref(), Some(" "), "没有可换的符号就补普通空格");
        assert_eq!(delete_before, 0);
    }
}

#[test]
fn smart_space_double_needs_the_second_space_right_after_the_first() {
    let normal = KeyModifiers::default();
    let caps = KeyModifiers {
        caps: true,
        ..normal
    };
    let mut r = smart_router(5);
    r.focused = Some(SessionId(1));
    surrounding(&mut r, "好");
    assert_eq!(
        key_details(&mut r, 0x20, Some(' '), normal).1.as_deref(),
        Some("，")
    );
    // 中间插了一个交给应用的字母：下一空格不再按双击规则换标点。
    key_details(&mut r, u32::from(b'A'), Some('a'), caps);
    let (outcome, commit, _, delete_before) = key_details(&mut r, 0x20, Some(' '), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(
        commit.as_deref(),
        Some(" "),
        "中间隔了别的键，双击作废后补普通空格"
    );
    assert_eq!(delete_before, 0);
}

#[test]
fn ctrl_digit_kills_the_slot_and_command_keys_stay_passthrough() {
    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..normal
    };
    // 组句中 Ctrl+1：吃掉这一键、杀掉第一位候选（你），并重排（拼音还在）
    let mut r = router(5);
    compose(&mut r, "ni", normal);
    let result = key(&mut r, 0x31, Some('\u{1}'), ctrl);
    assert_eq!(result.0, KeyOutcome::Consumed);
    assert_eq!(result.1, None);
    assert_eq!(result.2.candidates.items[0].text, "你");
    assert!(result.2.notice.is_some());

    // 没有这一格（只有 1 个候选）时交还应用
    let mut r = router(5);
    compose(&mut r, "ni", normal);
    assert_eq!(
        key(&mut r, 0x32, Some('\u{2}'), ctrl).0,
        KeyOutcome::Passthrough
    );

    // 没在组句、或带 Alt 的组合：归应用
    let mut r = router(5);
    assert_eq!(
        key(&mut r, 0x31, Some('\u{1}'), ctrl).0,
        KeyOutcome::Passthrough
    );
    let mut r = router(5);
    compose(&mut r, "ni", normal);
    let alt = KeyModifiers { alt: true, ..ctrl };
    assert_eq!(
        key(&mut r, 0x31, Some('\u{1}'), alt).0,
        KeyOutcome::Passthrough
    );
}

#[test]
fn ctrl_digit_commits_a_custom_phrase_instead_of_killing() {
    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..normal
    };
    let mut r = router(5);
    compose(&mut r, "qq", normal);
    // 第一位是短语「第1项」：Ctrl+1 直接上屏，而不是「杀」
    let result = key(&mut r, 0x31, Some('\u{1}'), ctrl);
    assert_eq!(result.0, KeyOutcome::Consumed);
    assert_eq!(result.1.as_deref(), Some("第1项"));
    // 整段输入被短语吃掉，组句结束
    assert!(result.2.candidates.items.is_empty());
}

#[test]
fn ctrl_enter_commits_the_raw_letters() {
    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..normal
    };
    // 组句中 Ctrl+回车：原样上屏敲的字母并结束组句
    let mut r = router(5);
    compose(&mut r, "ni", normal);
    let result = key(&mut r, 0x0D, None, ctrl);
    assert_eq!(result.0, KeyOutcome::Consumed);
    assert_eq!(result.1.as_deref(), Some("ni"));
    assert!(result.2.candidates.items.is_empty());

    // 没在组句：归应用
    let mut r = router(5);
    assert_eq!(key(&mut r, 0x0D, None, ctrl).0, KeyOutcome::Passthrough);
}

fn test_english_candidate(text: &str, kind: CandidateKind) -> Candidate {
    Candidate {
        text: text.to_owned(),
        display: None,
        kind,
        syllables: Vec::new(),
        reading: None,
        auxiliary: None,
        auxiliary_typed: None,
        syllable_correction: None,
    }
}

/// 英文单词之间智能插入空格：光标前是英文字母时，选中的纯英文候选前面补一个半角空格。
#[test]
fn smart_space_is_inserted_before_english_word_after_ascii_letter() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    // 第一键让会话聚焦，随后 DLL 送来组句前的光标前文 `hello|`（和真机起组句时的时序一致）。
    let _ = key(&mut r, 0x48, Some('h'), normal);
    surrounding(&mut r, "hello");
    compose(&mut r, "elp", normal);
    let index = r
        .engine
        .query()
        .unwrap()
        .candidates
        .items
        .iter()
        .position(|candidate| candidate.kind == CandidateKind::English && candidate.text == "help")
        .expect("应有英文候选 help");
    assert!(index < 9);
    let (outcome, commit, _) = key(
        &mut r,
        0x31 + index as u32,
        Some(char::from(b'1' + index as u8)),
        normal,
    );
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some(" help"));
}

/// 光标前不是英文字母（中文 / 空格 / 标点 / 空）时不补空格。
#[test]
fn smart_space_is_not_inserted_after_non_ascii_letter() {
    let normal = KeyModifiers::default();
    for before in ["你好", "hello ", "hello.", ""] {
        let mut r = router(9);
        let _ = key(&mut r, 0x48, Some('h'), normal);
        surrounding(&mut r, before);
        compose(&mut r, "elp", normal);
        let index = r
            .engine
            .query()
            .unwrap()
            .candidates
            .items
            .iter()
            .position(|candidate| {
                candidate.kind == CandidateKind::English && candidate.text == "help"
            })
            .expect("应有英文候选 help");
        assert!(index < 9);
        let (_, commit, _) = key(
            &mut r,
            0x31 + index as u32,
            Some(char::from(b'1' + index as u8)),
            normal,
        );
        assert_eq!(commit.as_deref(), Some("help"), "{before:?}");
    }
}

/// 回车原样上屏的内容全部是英文时，同样适用智能插入空格。
#[test]
fn smart_space_applies_to_enter_committed_all_english_text() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    let _ = key(&mut r, 0x57, Some('w'), normal);
    surrounding(&mut r, "hello");
    compose(&mut r, "orld", normal);
    let (outcome, commit, _) = key(&mut r, 0x0D, None, normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some(" world"));
}

/// 回车待上屏文本包含中文（选中中文 + 剩余英文、中英混合整句等）时跳过插入空格。
#[test]
fn smart_space_skips_enter_committed_text_containing_chinese() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    let _ = key(&mut r, 0x4E, Some('n'), normal);
    surrounding(&mut r, "hello");
    compose(&mut r, "iworld", normal);
    let index = r
        .engine
        .query()
        .unwrap()
        .candidates
        .items
        .iter()
        .position(|candidate| candidate.kind == CandidateKind::Chinese && candidate.text == "你")
        .expect("应有中文候选 你");
    assert!(index < 9);
    let (_, commit, _) = key(
        &mut r,
        0x31 + index as u32,
        Some(char::from(b'1' + index as u8)),
        normal,
    );
    assert_eq!(commit, None, "还有 world 留在组句里");
    let (_, commit, _) = key(&mut r, 0x0D, None, normal);
    assert_eq!(commit.as_deref(), Some("你world"));

    assert_eq!(
        r.apply_english_word_space_to_text("Json文件".into()),
        "Json文件"
    );
    assert_eq!(
        r.apply_english_word_space_to_text("电脑CPU".into()),
        "电脑CPU"
    );
    assert_eq!(
        r.apply_english_word_space_to_text("JsonFile".into()),
        " JsonFile"
    );
}

/// 新换输入框（TSF 上下文变了）时，不能沿用上一框的光标前文：新开的空白记事本开头不补空格。
#[test]
fn smart_space_does_not_reuse_previous_input_box_text() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    let _ = key(&mut r, 0x48, Some('h'), normal);
    r.handle(ClientMessage::Surrounding {
        session: SessionId(1),
        text: "hello".to_owned(),
        document: None,
        context: 11,
    });
    assert_eq!(r.smart_text, "hello");
    // 上一处组句散掉，换到新输入框：新框光标前为空。
    let _ = key(&mut r, 0x1B, None, normal);
    r.handle(ClientMessage::Surrounding {
        session: SessionId(1),
        text: String::new(),
        document: None,
        context: 12,
    });
    assert!(
        r.smart_text.is_empty(),
        "换输入框要清掉上一处的本地光标前文"
    );

    compose(&mut r, "help", normal);
    let index = r
        .engine
        .query()
        .unwrap()
        .candidates
        .items
        .iter()
        .position(|candidate| candidate.kind == CandidateKind::English && candidate.text == "help")
        .expect("应有英文候选 help");
    assert!(index < 9);
    let (_, commit, _) = key(
        &mut r,
        0x31 + index as u32,
        Some(char::from(b'1' + index as u8)),
        normal,
    );
    assert_eq!(commit.as_deref(), Some("help"), "空白新输入框开头不补空格");
}

/// 用户在输入框里清空 / 移动光标等非输入法按键操作后，本地维护的前文要作废，不能拿旧末尾继续补空格。
#[test]
fn smart_space_clears_after_non_ime_edit() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    compose(&mut r, "hello", normal);
    let (_, commit, _) = key(&mut r, 0x0D, None, normal);
    assert_eq!(commit.as_deref(), Some("hello"));
    assert_eq!(r.smart_text, "hello");

    // TSF 侧发现没被吃掉的按键（清空文本、方向键、命令组合等）改动了文档 / 光标。
    r.handle(ClientMessage::CaretChanged {
        session: SessionId(1),
        context: 0,
        virtual_key: 0,
    });
    assert!(r.smart_text.is_empty());

    compose(&mut r, "hello", normal);
    let (_, commit, _) = key(&mut r, 0x0D, None, normal);
    assert_eq!(
        commit.as_deref(),
        Some("hello"),
        "清空后再次输入开头不补空格"
    );
}

/// 刚补完一对后按了退格（TSF 走保留键、不经过 Server 的按键分派）：CaretChanged 要清掉待跳过的右半边，
/// 否则下一次真敲右半边会被误判成快速连敲而跳过。
#[test]
fn caret_changed_clears_pending_pair_close() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    r.focused = Some(SessionId(1));
    r.config.full_width_punctuation = false;
    r.config.pairwise_completion = 1; // `()`
    let (_, commit, caret_shift, _) = key_details(&mut r, 0x39, Some('('), normal);
    assert_eq!(commit.as_deref(), Some("()"));
    assert_eq!(caret_shift, -1);
    assert_eq!(r.pending_close, Some(')'));

    r.handle(ClientMessage::CaretChanged {
        session: SessionId(1),
        context: 0,
        virtual_key: 0,
    });
    assert_eq!(r.pending_close, None);
    let (outcome, commit, caret_shift, _) = key_details(&mut r, 0x30, Some(')'), normal);
    assert_eq!(outcome, KeyOutcome::Passthrough);
    assert_eq!((commit, caret_shift), (None, 0));
}

/// 光标 / 退格变化（TSF 以 CaretChanged 带虚拟键码告知）：数字后的 `.` 只认紧挨光标前的数字，
/// 退格删掉一个数字后按剩下的算，方向键等导航则清空。
#[test]
fn caret_changed_updates_digit_context_for_periods() {
    let mut r = router(9);
    r.focused = Some(SessionId(1));
    r.engine.note_passthrough('3');
    r.engine.note_passthrough('5');
    r.handle(ClientMessage::CaretChanged {
        session: SessionId(1),
        context: 0,
        virtual_key: 0x08, // VK_BACK
    });
    assert_eq!(
        r.engine.punctuate('.'),
        None,
        "退格后还剩一个数字，. 仍保持半角"
    );
    r.engine.note_passthrough('3');
    r.handle(ClientMessage::CaretChanged {
        session: SessionId(1),
        context: 0,
        virtual_key: 0x25, // VK_LEFT
    });
    assert_eq!(
        r.engine.punctuate('.').as_deref(),
        Some("。"),
        "方向键移走光标后 . 恢复句号"
    );
}

/// 在中文和英文 / 数字之间插入空格：缺省关；打开后仅中文输入状态生效，候选内部与边界都补，
/// 自定义短语 / 快捷候选按原文上屏，英文模式不生效。
#[test]
fn chinese_western_space_respects_switch_mode_and_candidate_kind() {
    let mut r = router(9);
    let normal = KeyModifiers::default();
    // 第一键让会话聚焦，随后 DLL 送来组句前的光标前文 `hello|`。
    let _ = key(&mut r, 0x48, Some('h'), normal);
    // 缺省关：中文与英文 / 数字交界不补空格。
    surrounding(&mut r, "hello");
    assert_eq!(
        r.apply_chinese_western_space_to_text("感谢Panic大佬".into()),
        "感谢Panic大佬"
    );

    r.config.smart_space_between_chinese_and_western = true;
    // 候选内部与光标前文边界都补；没有前文时只在内部补。
    assert_eq!(
        r.apply_chinese_western_space_to_text("感谢Panic大佬".into()),
        " 感谢 Panic 大佬"
    );
    r.clear_smart_text();
    assert_eq!(
        r.apply_chinese_western_space_to_text("感谢Panic大佬".into()),
        "感谢 Panic 大佬"
    );

    let sentence = test_english_candidate("感谢Panic大佬", CandidateKind::Sentence);
    assert_eq!(
        r.apply_candidate_spacing(&sentence, "感谢Panic大佬".into()),
        "感谢 Panic 大佬"
    );
    let custom = test_english_candidate("感谢Panic大佬", CandidateKind::Custom);
    assert_eq!(
        r.apply_candidate_spacing(&custom, "感谢Panic大佬".into()),
        "感谢Panic大佬"
    );
    let shortcut = test_english_candidate("C盘", CandidateKind::Shortcut);
    assert_eq!(r.apply_candidate_spacing(&shortcut, "C盘".into()), "C盘");

    // 仅中文输入状态有效：英文模式与禁用状态不补。
    r.clear_smart_text();
    r.smart_text = "中文".to_owned();
    r.mode = cloudime_platform::protocol::InputMode::English;
    assert_eq!(
        r.apply_chinese_western_space_to_text("感谢Panic大佬".into()),
        "感谢Panic大佬"
    );
    r.mode = cloudime_platform::protocol::InputMode::Disabled;
    assert_eq!(
        r.apply_chinese_western_space_to_text("感谢Panic大佬".into()),
        "感谢Panic大佬"
    );
    r.mode = cloudime_platform::protocol::InputMode::Chinese;
    r.config.smart_space_between_chinese_and_western = false;
    assert_eq!(
        r.apply_chinese_western_space_to_text("感谢Panic大佬".into()),
        "感谢Panic大佬"
    );
}

/// 中文上屏后直接敲半角数字：中文模式补前导空格并由输入法插入，数字后的数字仍直通；
/// 英文模式保持直通不补空格。
#[test]
fn chinese_western_space_is_inserted_before_digit_only_in_chinese_mode() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    r.config.smart_space_between_chinese_and_western = true;
    compose(&mut r, "ni", normal);
    let (_, commit, _) = key(&mut r, 0x31, Some('1'), normal);
    assert_eq!(commit.as_deref(), Some("你"));

    let (outcome, commit, _) = key(&mut r, 0x33, Some('3'), normal);
    assert_eq!(
        (outcome, commit.as_deref()),
        (KeyOutcome::Consumed, Some(" 3"))
    );
    assert_eq!(r.smart_text, "你 3");
    // 数字后面的数字不补空格，仍直通给应用。
    let (outcome, commit, _) = key(&mut r, 0x34, Some('4'), normal);
    assert_eq!(
        (outcome, commit.as_deref()),
        (KeyOutcome::Passthrough, None)
    );
    assert_eq!(r.smart_text, "你 34");

    let mut r = router(9);
    r.config.smart_space_between_chinese_and_western = true;
    r.mode = cloudime_platform::protocol::InputMode::English;
    surrounding(&mut r, "中文");
    let english = KeyModifiers {
        english_mode: true,
        ..normal
    };
    let (outcome, commit, _) = key(&mut r, 0x33, Some('3'), english);
    assert_eq!(
        (outcome, commit.as_deref()),
        (KeyOutcome::Passthrough, None)
    );
}

/// 回车原样上屏也走同一套：中文后原样上屏英文补前导空格，混合文本内部补空格。
#[test]
fn chinese_western_space_applies_to_raw_enter_commits() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    r.config.smart_space_between_chinese_and_western = true;
    compose(&mut r, "ni", normal);
    let (_, commit, _) = key(&mut r, 0x31, Some('1'), normal);
    assert_eq!(commit.as_deref(), Some("你"));

    compose(&mut r, "hello", normal);
    let (outcome, commit, _) = key(&mut r, 0x0D, None, normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some(" hello"));
}

/// 开关关闭、对应方案的中英文混合输入关闭、英文模式、非纯英文候选（如中英混合整句）都不补空格。
#[test]
fn smart_space_respects_its_switch_mixture_input_and_candidate_kind() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    let _ = key(&mut r, 0x41, Some('a'), normal);
    surrounding(&mut r, "hello");
    let english = test_english_candidate("help", CandidateKind::English);
    assert_eq!(r.apply_english_word_space(&english, "help".into()), " help");

    let mixed_sentence = test_english_candidate("help", CandidateKind::Sentence);
    assert_eq!(
        r.apply_english_word_space(&mixed_sentence, "help".into()),
        "help"
    );
    assert_eq!(
        r.apply_english_word_space(&english, "hello世界".into()),
        "hello世界"
    );

    r.config.smart_space_between_english_words = false;
    assert_eq!(r.apply_english_word_space(&english, "help".into()), "help");
    r.config.smart_space_between_english_words = true;

    r.engine.set_mixture_input(false);
    assert_eq!(r.apply_english_word_space(&english, "help".into()), "help");
    r.engine.set_mixture_input(true);

    r.config.input_scheme = cloudime_platform::InputScheme::DualKeyPinyin;
    r.engine.set_shuangpin_mixture_input(false);
    assert_eq!(r.apply_english_word_space(&english, "help".into()), "help");
    r.engine.set_shuangpin_mixture_input(true);
    assert_eq!(r.apply_english_word_space(&english, "help".into()), " help");

    r.config.input_scheme = cloudime_platform::InputScheme::FullPinyin;
    r.mode = cloudime_platform::protocol::InputMode::English;
    assert_eq!(r.apply_english_word_space(&english, "help".into()), "help");
}

#[test]
fn backtick_cycles_english_candidate_case() {
    let normal = KeyModifiers::default();
    let english = |frame: &Frame| {
        frame
            .candidates
            .items
            .iter()
            .find(|c| c.kind == CandidateKind::English)
            .map(|c| c.text.clone())
    };
    let mut r = router(9);
    compose(&mut r, "hello", normal);
    // 反引号：原样 → 全大写 → 首字母大写 → 原样，三轮都不上屏
    for expected in ["HELLO", "Hello", "hello"] {
        let result = key(&mut r, 0xC0, Some('`'), normal);
        assert_eq!(result.0, KeyOutcome::Consumed);
        assert_eq!(result.1, None);
        assert_eq!(english(&result.2).as_deref(), Some(expected));
    }
}

/// 方向键之后，同一次按键的异步编辑会话补报的组句矩形也会让候选窗重画一遍：
/// 帧（含高亮）一模一样，只有矩形变了。壳侧 `set_content` 会收到这个「高亮没变」的帧，
/// 曾经的实现会顺手把正在跑的高亮滑动清掉，这正是「第一次按方向键不动画」的来源。
#[test]
fn a_later_candidate_rect_resends_an_identical_frame() {
    let rect = |right| ScreenRect {
        left: 100,
        top: 100,
        right,
        bottom: 120,
    };
    let mut r = router(9);
    let recorded = Arc::new(Recorded::default());
    r.set_candidate_sink(Box::new(RecordingSink(recorded.clone())));
    let normal = KeyModifiers::default();
    compose(&mut r, "qq", normal);
    // 光标矩形还没报来时窗口不显示；报来后画出高亮第 0 项。
    let position = |r: &mut Router, right| {
        r.handle(ClientMessage::PositionCandidates {
            session: SessionId(1),
            rect: rect(right),
        });
    };
    position(&mut r, 140);
    assert_eq!(recorded.shows.lock().unwrap().len(), 1);
    // 第一次方向键：高亮 0 → 1。宿主每键都补报光标，窗口等那一拍再画（不再用上一键的矩形画一遍）。
    assert_eq!(key(&mut r, 0x28, None, normal).2.highlight, 1);
    assert_eq!(
        recorded.shows.lock().unwrap().len(),
        1,
        "按键先不画，等光标"
    );
    // 上一次按键补报的组句矩形：位置变了、帧一模一样。
    position(&mut r, 160);
    // 再来一拍「只挪位置、帧没变」：壳侧照样要收到一模一样的那帧，动画才不会被清掉。
    position(&mut r, 180);
    let shows = recorded.shows.lock().unwrap();
    assert_eq!(shows.len(), 3);
    assert_eq!(shows[1].0, shows[2].0);
    assert_ne!(shows[1].1, shows[2].1);
}

/// 按键不再先用上一键的光标矩形画一遍：等宿主补报位置，每键只画一次。
#[test]
fn typing_waits_for_the_caret_rect_instead_of_rendering_twice() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    let recorded = Arc::new(Recorded::default());
    r.set_candidate_sink(Box::new(RecordingSink(recorded.clone())));
    let position = |r: &mut Router, right| {
        r.handle(ClientMessage::PositionCandidates {
            session: SessionId(1),
            rect: ScreenRect {
                left: 100,
                top: 100,
                right,
                bottom: 120,
            },
        });
    };
    compose(&mut r, "qq", normal);
    assert_eq!(recorded.shows.lock().unwrap().len(), 0, "还没量到光标");
    position(&mut r, 140);
    assert_eq!(recorded.shows.lock().unwrap().len(), 1);

    key(&mut r, 0x71, Some('q'), normal);
    assert_eq!(
        recorded.shows.lock().unwrap().len(),
        1,
        "等宿主补报光标再画，不再用旧矩形先画一遍"
    );
    position(&mut r, 160);
    assert_eq!(recorded.shows.lock().unwrap().len(), 2, "光标到了画一次");
}

/// 从不补报光标的宿主（老壳 / 量不到插入点）：仍旧每键立即重画，不能指望那一拍。
#[test]
fn hosts_that_never_report_the_caret_still_redraw_each_key() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    let recorded = Arc::new(Recorded::default());
    r.set_candidate_sink(Box::new(RecordingSink(recorded.clone())));
    // 先组句、再报一次光标（真实 DLL 的编辑会话就是这样），窗口显示出来。
    key(&mut r, 0x4E, Some('n'), normal);
    r.handle(ClientMessage::PositionCandidates {
        session: SessionId(1),
        rect: ScreenRect {
            left: 100,
            top: 100,
            right: 140,
            bottom: 120,
        },
    });
    assert_eq!(recorded.shows.lock().unwrap().len(), 1);
    // 之后不再补报：第一键等了一拍（跳过），后面的键立即画。
    key(&mut r, 0x49, Some('i'), normal);
    let after_first = recorded.shows.lock().unwrap().len();
    assert_eq!(after_first, 1, "这一键还在等光标");
    key(&mut r, 0x4E, Some('n'), normal);
    assert!(
        recorded.shows.lock().unwrap().len() > after_first,
        "没补报光标时按键要自己重画"
    );
}

/// 双键拼音 + 辅助码的 Router：`l` = ai、`a` = a，开发 = K + F。
fn shuangpin_router() -> Router {
    use std::collections::BTreeMap;

    use cloudime_core::shuangpin::{AuxiliaryTable, KeyMapping, Table};

    let mut remapping: BTreeMap<char, KeyMapping> = BTreeMap::new();
    for (key, final_) in [('l', "ai"), ('a', "a")] {
        remapping.insert(
            key,
            KeyMapping {
                initials: Vec::new(),
                finals: vec![final_.to_owned()],
            },
        );
    }
    let table = Table {
        zero_initials: BTreeMap::new(),
        remapping,
        exchange: Vec::new(),
        auxiliary: true,
    };

    struct Codes(BTreeMap<String, Vec<String>>);
    impl AuxiliaryTable for Codes {
        fn codes(&self, word: &str) -> Option<&[String]> {
            self.0.get(word).map(Vec::as_slice)
        }
    }
    let codes = Codes(BTreeMap::from([("开发".to_owned(), vec!["KF".to_owned()])]));

    let mut engine = Engine::new(Dictionary::parse("开发\tkai fa\t9000\n").unwrap());
    engine.set_shuangpin(Some(table));
    engine.set_auxiliary_codes(Some(Box::new(codes)));
    let mut router = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            ..Default::default()
        },
    );
    router.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    router
}

/// 双键拼音开着辅助码、敲了大写辅助码却一个候选都没剩：候选窗里给一行提示。
#[test]
fn auxiliary_filter_without_hits_shows_a_notice() {
    let normal = KeyModifiers::default();

    // `klfa` 展开成 kai'fa → 开发；再敲 X 当辅助码（开发是 KF）→ 筛空
    let mut r = shuangpin_router();
    compose(&mut r, "klfa", normal);
    let (_, _, frame) = key(&mut r, 'X' as u32, Some('X'), normal);
    assert!(frame.candidates.items.is_empty(), "辅助码对不上：没有候选");
    assert_eq!(frame.notice.as_deref(), Some("辅助码对不上，没有候选"));

    // 敲对了（F）→ 有候选、没有提示
    let mut r = shuangpin_router();
    compose(&mut r, "klfa", normal);
    let (_, _, frame) = key(&mut r, 'F' as u32, Some('F'), normal);
    assert!(
        frame
            .candidates
            .items
            .iter()
            .any(|candidate| candidate.text == "开发"),
        "{:?}",
        frame.candidates.items
    );
    assert!(frame.notice.is_none());
}

/// 「键位映射参考」组合键的路由：只有显示方式选了「按下组合键时」、**在组句里**、且**精确**按中
/// 配置的那套修饰键 + 那个功能键时才开关辅助窗口；别的键、别的修饰键、别的显示方式都不动它。
#[test]
fn the_key_map_hotkey_toggles_the_auxiliary_window() {
    use cloudime_platform::input_schemes::{
        KeyMapHotkey, KeyMapKey, KeyMapModifiers, KeyMapReference,
    };

    let normal = KeyModifiers::default();
    let hotkey = KeyMapHotkey {
        modifiers: KeyMapModifiers::AltShift,
        key: KeyMapKey::F7,
    };
    let alt_shift = KeyModifiers {
        alt: true,
        shift: true,
        ..normal
    };
    let hotkey_router = |mode: KeyMapReference| {
        let recorded = Arc::new(Recorded::default());
        let mut router = Router::new(
            Engine::new(Dictionary::parse("你\tni\t100\n").unwrap()),
            RouterConfig {
                page_size: 9,
                key_map_reference: mode,
                key_map_hotkey: hotkey,
                ..Default::default()
            },
        );
        router.set_candidate_sink(Box::new(RecordingSink(recorded.clone())));
        router.handle(ClientMessage::OpenSession {
            session: SessionId(1),
            app: None,
            protocol: PROTOCOL_VERSION,
        });
        (router, recorded)
    };
    let toggles = |recorded: &Arc<Recorded>| *recorded.auxiliary_toggles.lock().unwrap();

    // 「按下组合键时」+ 组句里 + 正好是那套组合键 → 开关一次
    let (mut router, recorded) = hotkey_router(KeyMapReference::Hotkey);
    compose(&mut router, "ni", normal);
    key(&mut router, 0x76, Some('\u{1}'), alt_shift); // VK_F7
    assert_eq!(toggles(&recorded), 1, "精确命中 → 开关辅助窗口");
    // 修饰键多按一个（Alt+Shift+Ctrl）不算
    let ctrl_alt_shift = KeyModifiers {
        ctrl: true,
        ..alt_shift
    };
    key(&mut router, 0x76, Some('\u{1}'), ctrl_alt_shift);
    assert_eq!(toggles(&recorded), 1, "修饰键对不上 → 不动");
    // 别的功能键不算
    key(&mut router, 0x70, Some('\u{1}'), alt_shift);
    assert_eq!(toggles(&recorded), 1, "别的键 → 不动");

    // 显示方式不是「按下组合键时」：同一个组合键不动它
    for mode in [KeyMapReference::Off, KeyMapReference::Always] {
        let (mut router, recorded) = hotkey_router(mode);
        compose(&mut router, "ni", normal);
        key(&mut router, 0x76, Some('\u{1}'), alt_shift);
        assert_eq!(toggles(&recorded), 0, "{mode:?} 下组合键不该动它");
    }

    // 没在组句里：也不动（组合键是打字过程中用的）
    let (mut router, recorded) = hotkey_router(KeyMapReference::Hotkey);
    key(&mut router, 0x76, Some('\u{1}'), alt_shift);
    assert_eq!(toggles(&recorded), 0, "没组句 → 不动");
}

/// 双拼下 `v` 只是普通方案键：候选窗左下角（翻译 Tip 那行）不该出现「输入数字或表达式」。
#[test]
fn shuangpin_does_not_show_the_expression_hint() {
    let normal = KeyModifiers::default();
    let mut r = shuangpin_router();
    compose(&mut r, "vh", normal);
    let (_, _, frame) = key(&mut r, 'g' as u32, Some('g'), normal);
    assert!(frame.tip.is_none(), "{:?}", frame.tip);
}

/// 脚本窗口：`cloudime.window.*` 的请求经 [`ScriptWindowSink`] 交给 UI 线程。
///
/// `startup` 在 `Router::new` 里就派发（早于输出端装上）—— 那一拍建窗口的请求先攒着，`set_script_window_sink`
/// 一装上立刻补发；按键处理函数里产出的请求在同一拍结束前送到。
#[test]
fn script_window_requests_reach_the_ui_sink_in_order() {
    struct RequestSink(std::sync::mpsc::Sender<cloudime_script::WindowRequest>);
    impl crate::dispatch::ScriptWindowSink for RequestSink {
        fn script_window(&self, request: cloudime_script::WindowRequest) {
            let _ = self.0.send(request);
        }
    }

    let dir = std::env::temp_dir().join("cloudime-key-tests-script-window");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(&dir, "win.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'w' }, \
         budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         local win\n\
         cloudime.on('startup', function()\n\
             win = cloudime.window.create{ name = '测试', width = 120, height = 60, interactive = true }\n\
             win:show{ x = 10, y = 10 }\n\
         end)\n\
         cloudime.on('key', function(event)\n\
             if event.vk == 0x57 then\n\
                 win:set_text('field', 'updated')\n\
             end\n\
         end)\n",
    )
    .unwrap();

    let engine = Engine::new(Dictionary::parse("你\tni\t100\n").unwrap());
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            scripts_dir: Some(dir),
            ..Default::default()
        },
    );
    let (sender, receiver) = std::sync::mpsc::channel();
    r.set_script_window_sink(Box::new(RequestSink(sender)));

    // 输出端一装上，`startup` 那一拍攒下的「建窗口 + 显示」就补发过来
    //（自动触发脚本跑在后台脚本池里，窗口编号用后台高号段，不再固定是 1）。
    let startup: Vec<_> = receiver.try_iter().collect();
    assert_eq!(startup.len(), 2, "startup：create + show");
    let id = match &startup[0] {
        cloudime_script::WindowRequest::Create(id, _) => *id,
        other => panic!("第一条应是建窗口：{other:?}"),
    };
    assert!(matches!(
        &startup[1],
        cloudime_script::WindowRequest::Show(got, Some(_)) if *got == id
    ));

    // 按键处理函数里换内容：这一拍结束前送到
    let normal = KeyModifiers::default();
    key(&mut r, 0x57, Some('w'), normal);
    let requests: Vec<_> = receiver.try_iter().collect();
    assert_eq!(requests.len(), 1);
    assert!(matches!(
        &requests[0],
        cloudime_script::WindowRequest::SetText { id: got, .. } if *got == id
    ));
}

/// 同一个应用里的**另一个会话**问 `SyncMode` 不该把正在进行的组句清掉。
///
/// 真机：资源管理器里重命名文件夹，每按一键候选窗闪一下就没 —— 资源管理器每个窗口 / UI 线程
/// 各是一条连接（不同 `SessionId`、同一个 `explorer.exe`），它们各自发 `SyncMode`；
/// 以前无条件 `ensure_focus` 会在键与键之间来回切会话、顺手 `reset_composition`。
#[test]
fn a_second_session_of_the_same_app_does_not_reset_the_composition() {
    let mut r = router(5);
    let normal = KeyModifiers::default();
    compose(&mut r, "ni", normal);
    assert!(r.composing(), "先起一段组句");
    let before = r.self_drawn_frame().candidates.items.len();
    assert!(before > 0);

    // 同一个应用的另一个会话（测试里两个会话的 app 都是 None）
    r.handle(ClientMessage::OpenSession {
        session: SessionId(2),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    r.handle(ClientMessage::SyncMode {
        session: SessionId(2),
        in_text_input: true,
        caps: false,
    });
    assert!(r.composing(), "同应用的另一个会话不该清组句");
    assert_eq!(r.self_drawn_frame().candidates.items.len(), before);
}

/// 组句中收到**另一个应用**的 `SyncMode` 时先不切会话：后台应用（尤其旧 DLL）的轮询
/// 不该把前台正在输入的组句清掉、把候选窗收起来。组句结束（失焦 `Commit`）后再切。
#[test]
fn a_sync_mode_from_another_app_does_not_steal_an_active_composition() {
    let mut r = router(5);
    compose(&mut r, "ni", KeyModifiers::default());
    assert!(r.composing());
    r.handle(ClientMessage::OpenSession {
        session: SessionId(2),
        app: Some("notepad.exe".to_owned()),
        protocol: PROTOCOL_VERSION,
    });
    r.handle(ClientMessage::SyncMode {
        session: SessionId(2),
        in_text_input: true,
        caps: false,
    });
    assert!(
        r.composing(),
        "组句中另一个应用的 SyncMode 不该清组句 / 收候选窗"
    );

    // 失焦 Commit 结束组句后，下一拍 SyncMode 才能改焦点。
    r.handle(ClientMessage::Commit {
        session: SessionId(1),
    });
    assert!(!r.composing());
    r.handle(ClientMessage::SyncMode {
        session: SessionId(2),
        in_text_input: true,
        caps: false,
    });
    assert!(!r.composing());
}

/// u 模式：全拼裸 u 进六类符号候选，第二个字母退出符号窗口接普通混输。
#[test]
fn full_pinyin_u_starts_in_letter_mode_and_space_toggles_symbols() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    let (outcome, commit, _) = key(&mut r, 0x55, Some('u'), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert!(
        !r.u_mode.as_ref().expect("进了 u 模式").is_symbol(),
        "默认字母输入"
    );
    let frame = r.self_drawn_frame();
    assert!(frame.tip.is_none(), "裸 u 不显示翻译 Tip");
    assert!(!frame.hide_page, "提示不再挤占额外内容区，恢复页码");
    assert!(frame.hints.is_empty(), "提示移到辅助说明窗口");
    let help = frame.v_help.expect("U 模式说明");
    assert_eq!(help.title, "U模式");
    assert_eq!(help.paragraphs[0], "按空格进入快速符号输入");
    assert_eq!(help.paragraphs[1], "按Tab打开特殊字符输入器");
    assert!(help.paragraphs[2].contains("u@mumu"));
    assert!(help.paragraphs[3].contains("u#20113"));
    assert!(help.paragraphs[3].contains("u#0x4e91"));
    assert!(help.footer.is_none());

    // Space：切到符号输入，六类候选且不带序号。
    let (_, _, frame) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(frame.candidates.items.len(), 6);
    assert_eq!(frame.candidates.items[0].text, "常用符号");
    assert!(r.u_mode.as_ref().expect("还在 u 模式").is_symbol());
    let frame = r.self_drawn_frame();
    let tip = frame.tip.expect("符号输入提示");
    assert_eq!(tip.joined(), "按空格退出符号输入");
    assert!(frame.hints.is_empty());
    assert!(frame.v_help.is_none(), "符号输入不用 U 模式提示");
    assert!(!frame.hide_page);
    let (_, commit, _) = key(&mut r, 0x51, Some('q'), normal);
    assert_eq!(commit.as_deref(), Some("◰"), "符号输入里字母按符号表上屏");

    // 再按 Space：回字母输入。
    let (_, _, _) = key(&mut r, 0x20, Some(' '), normal);
    assert!(!r.u_mode.as_ref().expect("还在 u 模式").is_symbol());

    let (_, _, frame) = key(&mut r, 0x4E, Some('n'), normal);
    assert_eq!(frame.preedit[0].text, "un");
    assert!(r.u_mode.is_some(), "字母输入仍留在 u 模式");
    let frame = r.self_drawn_frame();
    assert!(frame.hints.is_empty(), "多出字母后不再显示按键提示");
    assert!(frame.v_help.is_none(), "多出字母后收起 U 模式说明");
    assert!(!frame.hide_page, "多出字母后恢复页码");
}

/// u 模式裸 `u` 时按 Tab 打开特殊字符输入器并收掉候选窗；多出字母后 Tab 回到普通行为。
#[test]
fn tab_in_bare_u_opens_the_special_symbols_inserter() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    let recorded = Arc::new(Recorded::default());
    r.set_candidate_sink(Box::new(RecordingSink(recorded.clone())));

    key(&mut r, 0x55, Some('u'), normal);
    let (outcome, commit, frame) = key(&mut r, 0x09, None, normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert_eq!(*recorded.special_symbols_opened.lock().unwrap(), 1);
    assert!(r.u_mode.is_none(), "打开特殊字符输入器后退出 u 模式");
    assert!(r.composed.is_none(), "候选窗要收掉");
    assert!(frame.is_empty(), "返回空帧让 DLL 销毁候选窗");

    // 已经打出别的字母：Tab 不再拉起输入器。
    let mut r = router(9);
    let recorded = Arc::new(Recorded::default());
    r.set_candidate_sink(Box::new(RecordingSink(recorded.clone())));
    key(&mut r, 0x55, Some('u'), normal);
    key(&mut r, 0x4E, Some('n'), normal);
    key(&mut r, 0x09, None, normal);
    assert_eq!(*recorded.special_symbols_opened.lock().unwrap(), 0);
}

/// u 模式反向竖排：候选从下往上排，上下键要跟着翻过来。
#[test]
fn u_mode_arrows_follow_reversed_vertical_candidates() {
    let normal = KeyModifiers::default();
    for (reversed, up, down) in [(false, 0, 1), (true, 1, 0)] {
        let mut r = router(9);
        r.config.layout = LayoutMode::Vertical;
        let recorded = Arc::new(Recorded::default());
        *recorded.reversed.lock().unwrap() = reversed;
        r.set_candidate_sink(Box::new(RecordingSink(recorded)));

        key(&mut r, 0x55, Some('u'), normal);
        key(&mut r, 0x20, Some(' '), normal);
        key(&mut r, 0x26, None, normal);
        let category = r.u_mode.as_ref().expect("u 模式").category_index();
        assert_eq!(category, up, "reversed={reversed} 时 UP 应到第 {up} 类");
        key(&mut r, 0x28, None, normal);
        let category = r.u_mode.as_ref().expect("u 模式").category_index();
        assert_eq!(
            category, down,
            "reversed={reversed} 时 DOWN 应回第 {down} 类"
        );
    }
}

/// u 模式符号窗口里按退格：消费这一键并让 DLL 删光标前字符，不能把组句里的 `u` 删掉，
/// 否则 TSF 结束组句、候选窗口提前关闭。
#[test]
fn u_mode_backspace_keeps_the_symbol_window_and_deletes_one_char() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    key(&mut r, 0x55, Some('u'), normal);
    key(&mut r, 0x20, Some(' '), normal);
    let (outcome, commit, frame) = key(&mut r, 0x08, None, normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert_eq!(frame.candidates.items.len(), 6, "符号候选仍在");
    assert_eq!(
        frame.preedit_mode,
        PreeditMode::Window,
        "符号窗口不放行内组句"
    );
    assert!(r.u_mode.as_ref().expect("u 模式不该退出").is_symbol());
    assert_eq!(r.delete_before, 1, "由 DLL 删光标前一个字");
    let (outcome, _, _) = key(&mut r, 0x2E, None, normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(r.delete_after, 1, "Delete 由 DLL 删光标后一个字");
}

/// 拼音串一旦不只是 `u`，Space 就是普通选词 / 上屏，切不到符号输入。
#[test]
fn space_after_more_letters_commits_instead_of_toggling_symbols() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    key(&mut r, 0x55, Some('u'), normal);
    key(&mut r, 0x4E, Some('n'), normal);
    let (outcome, _, frame) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_ne!(frame.candidates.items.len(), 6, "不能切进六类符号");
    assert!(!r.u_mode.as_ref().is_some_and(|u| u.is_symbol()));
}

/// 真实英文词 `undo`：空格走普通上屏，不切符号。
#[test]
fn space_commits_undo_as_a_word() {
    let normal = KeyModifiers::default();
    let mut r = Router::new(
        Engine::new(Dictionary::parse("你\tni\t100\n").unwrap())
            .with_english(WordList::parse("undo\tundo\t100\n").unwrap()),
        RouterConfig::default(),
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    compose(&mut r, "undo", normal);
    let (outcome, commit, frame) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("undo"));
    assert_ne!(frame.candidates.items.len(), 6, "不能切进六类符号");
}

/// Space 在字母 / 符号之间切换时，候选窗仍按同一光标位置继续显示。
#[test]
fn u_mode_space_switch_keeps_the_candidate_window_shown() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    let recorded = Arc::new(Recorded::default());
    r.set_candidate_sink(Box::new(RecordingSink(recorded.clone())));
    // 宿主每键都补报同一位置（真实 DLL 的编辑会话就是这么做的），窗口才会跟着换内容。
    let position = |r: &mut Router| {
        r.handle(ClientMessage::PositionCandidates {
            session: SessionId(1),
            rect: ScreenRect {
                left: 10,
                top: 20,
                right: 30,
                bottom: 40,
            },
        })
    };
    key(&mut r, 0x55, Some('u'), normal);
    position(&mut r);
    key(&mut r, 0x20, Some(' '), normal); // 切到符号输入
    position(&mut r);
    key(&mut r, 0x20, Some(' '), normal); // 切回字母输入
    position(&mut r);
    let shows = recorded.shows.lock().unwrap();
    assert!(shows.len() >= 3, "切模式也要显示候选窗");
    assert_eq!(shows.last().unwrap().0.preedit[0].text, "u");
    assert!(!r.u_mode.as_ref().expect("还在 u 模式").is_symbol());
    let help = recorded.u_mode_help.lock().unwrap();
    assert!(
        help.contains(&Some(UModeHelp::Letter)) && help.contains(&None),
        "常规候选窗的 U 模式说明要随模式切换开 / 关：{help:?}"
    );
}

/// 不支持中英混输时直接进符号输入，字母键按符号表上屏。
#[test]
fn u_mode_without_mixture_input_goes_straight_to_symbols() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    r.engine.set_mixture_input(false);
    key(&mut r, 0x55, Some('u'), normal);
    assert!(r.self_drawn_frame().tip.is_none(), "没有混输不显示切换提示");
    let (_, commit, frame) = key(&mut r, 0x4E, Some('n'), normal);
    assert_eq!(commit.as_deref(), Some("≠"));
    assert!(r.u_mode.as_ref().expect("还在 u 模式").is_symbol());
    assert_eq!(frame.candidates.items.len(), 6);
    assert_eq!(frame.preedit[0].text, "u");
}

/// u 模式方向键按排布方向换分类，Esc 关符号窗与候选窗。
#[test]
fn u_mode_moves_the_category_and_escape_closes_it() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    key(&mut r, 0x55, Some('u'), normal);
    key(&mut r, 0x20, Some(' '), normal); // 切到符号输入
    let (_, _, frame) = key(&mut r, 0x28, None, normal);
    assert_eq!(frame.highlight, 1);
    let (_, _, frame) = key(&mut r, 0x1B, None, normal);
    assert!(frame.is_empty());
    assert!(r.u_mode.is_none());
}

/// 全拼的裸 u 只在空组句时进模式；`nu` 里的 u 仍是拼音。
#[test]
fn u_inside_a_pinyin_syllable_is_not_a_mode_key() {
    let normal = KeyModifiers::default();
    let mut r = router(9);
    compose(&mut r, "n", normal);
    let (_, _, frame) = key(&mut r, 0x55, Some('u'), normal);
    assert!(r.u_mode.is_none());
    assert_eq!(frame.preedit[0].text, "nu");
}

/// 非全拼用 Ctrl+Alt+U；全拼不抢这个组合。
#[test]
fn ctrl_alt_u_and_v_enter_modes_in_both_schemes() {
    let hotkey = KeyModifiers {
        ctrl: true,
        alt: true,
        ..KeyModifiers::default()
    };
    let normal = KeyModifiers::default();
    let mut full = router(9);
    key(&mut full, 0x55, Some('\u{15}'), hotkey);
    assert!(full.u_mode.is_some(), "全拼也能用 Ctrl+Alt+U");
    key(&mut full, 0x1B, None, normal);
    key(&mut full, 0x56, Some('\u{16}'), hotkey);
    assert!(full.engine.expression_mode(), "全拼 Ctrl+Alt+V 进 v 模式");

    let mut dual = Router::new(
        Engine::new(Dictionary::parse("你\tni\t100\n").unwrap()),
        RouterConfig {
            full_pinyin: false,
            ..Default::default()
        },
    );
    dual.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    key(&mut dual, 0x55, Some('\u{15}'), hotkey);
    assert!(dual.u_mode.is_some(), "非全拼 Ctrl+Alt+U");
    key(&mut dual, 0x1B, None, normal);
    key(&mut dual, 0x56, Some('\u{16}'), hotkey);
    assert!(dual.engine.expression_mode(), "非全拼 Ctrl+Alt+V");
}

/// `u#` Unicode 码点：十进制 `u#20113` → 云，数字始终是码点串而不是选词数字。
#[test]
fn u_sharp_decimal_unicode_input_commits_the_character() {
    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };
    let mut r = router(9);
    key(&mut r, 0x55, Some('u'), normal);
    let (outcome, commit, frame) = key(&mut r, 0x33, Some('#'), shift);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert_eq!(frame.preedit[0].text, "u#");
    assert!(!frame.hide_page, "码点提示改在辅助窗口后保留页码");
    let help = frame.v_help.expect("u# 辅助说明");
    assert_eq!(help.title, "U模式");
    assert_eq!(
        help.paragraphs,
        ["输入十进制或 0x 十六进制 Unicode 码点，空格上屏"]
    );
    assert!(frame.hints.is_empty());
    for c in "20113".chars() {
        let (_, commit, frame) = key(&mut r, c as u32, Some(c), normal);
        assert_eq!(commit, None, "输入码点数字时不选词");
        assert!(frame.candidates.items.len() <= 1, "{c}: {frame:?}");
    }
    let frame = r.self_drawn_frame();
    assert_eq!(frame.preedit[0].text, "u#20113");
    let candidate = &frame.candidates.items[0];
    assert_eq!(candidate.text, "云");
    assert_eq!(candidate.display.as_deref(), Some("云 U+4E91"));
    assert_eq!(candidate.kind, CandidateKind::Shortcut);
    assert!(candidate.syllables.is_empty(), "拆字 / 码点不记学习");

    // 数字仍然是码点串的一部分，再按 1 不会把候选选走。
    let (_, commit, frame) = key(&mut r, 0x31, Some('1'), normal);
    assert_eq!(commit, None);
    assert_eq!(frame.preedit[0].text, "u#201131");

    // Backspace 删一位；删空后回到裸 u 的字母输入态。
    let (_, _, frame) = key(&mut r, 0x08, None, normal);
    assert_eq!(frame.preedit[0].text, "u#20113");
    for _ in 0..5 {
        key(&mut r, 0x08, None, normal);
    }
    let (_, _, frame) = key(&mut r, 0x08, None, normal);
    assert_eq!(frame.preedit[0].text, "u");
    assert!(r.u_mode.as_ref().is_some_and(|u| u.is_letter()));

    // Enter 也能上屏，且不记词频 / 选择学习。
    for c in "#20113".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    let (_, commit, frame) = key(&mut r, 0x0D, None, normal);
    assert_eq!(commit.as_deref(), Some("云"));
    assert!(frame.is_empty());
    assert!(r.u_mode.is_none());
    assert_eq!(r.engine.learner().weight("云"), 0);
    assert_eq!(r.engine.learner().choice_weight("u", "云"), 0);

    // 代理区和越界码点都不出候选。
    key(&mut r, 0x55, Some('u'), normal);
    key(&mut r, 0x33, Some('#'), shift);
    for c in "55296".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    assert!(r.self_drawn_frame().candidates.items.is_empty());
    let (_, commit, _) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit, None, "没有候选时 Space 不上屏");
    key(&mut r, 0x1B, None, normal);
    assert!(r.u_mode.is_none());
    assert!(!r.composing());
}

/// `u#` 十六进制 Unicode 码点：`u#0x4e91` → 云；前缀大小写与十六进制字母都接受。
#[test]
fn u_sharp_hex_unicode_input_commits_the_character() {
    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };
    let mut r = router(9);
    key(&mut r, 0x55, Some('u'), normal);
    key(&mut r, 0x33, Some('#'), shift);
    assert!(r.u_mode.is_some());
    for c in "0x4e91".chars() {
        let (_, commit, _) = key(&mut r, c as u32, Some(c), normal);
        assert_eq!(commit, None);
    }
    let frame = r.self_drawn_frame();
    assert_eq!(frame.preedit[0].text, "u#0x4e91");
    let candidate = &frame.candidates.items[0];
    assert_eq!(candidate.text, "云");
    assert_eq!(candidate.display.as_deref(), Some("云 U+4E91"));
    assert_eq!(candidate.kind, CandidateKind::Shortcut);
    let (_, commit, frame) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("云"));
    assert!(frame.is_empty());
    assert!(r.u_mode.is_none());
    assert_eq!(r.engine.learner().weight("云"), 0);

    // 大写前缀与大小写十六进制字母都认；非法字符不进入查询串。
    key(&mut r, 0x55, Some('u'), normal);
    key(&mut r, 0x33, Some('#'), shift);
    for c in "0X4E91".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    let frame = r.self_drawn_frame();
    assert_eq!(frame.preedit[0].text, "u#0X4E91");
    assert_eq!(frame.candidates.items[0].text, "云");

    key(&mut r, 0x1B, None, normal);
    key(&mut r, 0x55, Some('u'), normal);
    key(&mut r, 0x33, Some('#'), shift);
    for c in "0xg".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    assert_eq!(r.self_drawn_frame().preedit[0].text, "u#0x");
    assert!(r.self_drawn_frame().candidates.items.is_empty());
    key(&mut r, 0x1B, None, normal);
    assert!(r.u_mode.is_none());
}

/// `u@` 部件拆字：`u@mumu` → 林，支持隔音符、混输笔画与数字选字。
#[test]
fn u_at_chaizi_finds_and_commits_characters() {
    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };
    let mut r = router(9);
    key(&mut r, 0x55, Some('u'), normal);
    let (_, commit, frame) = key(&mut r, 0x32, Some('@'), shift);
    assert_eq!(commit, None);
    assert_eq!(frame.preedit[0].text, "u@");
    assert!(frame.candidates.items.is_empty());
    let help = frame.v_help.expect("u@ 辅助说明");
    assert_eq!(help.title, "U模式");
    assert_eq!(
        help.paragraphs,
        [
            "输入笔画（横和提h / 竖和竖勾s / 撇p / 捺和点n / 折z），如“u@hhzn”",
            "输入部件，如“u@ji'mu”"
        ]
    );
    assert!(frame.hints.is_empty());
    assert!(!frame.hide_page);

    for c in "mumu".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    let frame = r.self_drawn_frame();
    assert_eq!(frame.preedit[0].text, "u@mumu");
    let lin = &frame.candidates.items[0];
    assert_eq!(lin.text, "林");
    assert_eq!(lin.display.as_deref(), Some("林 lin"));
    assert_eq!(lin.kind, CandidateKind::Shortcut);
    assert!(lin.syllables.is_empty(), "只做拆字查询，不记学习");
    assert!(frame.candidates.items.iter().any(|c| c.text == "森"));

    // 数字键选候选：1 选林并退出 u 模式。
    let (outcome, commit, frame) = key(&mut r, 0x31, Some('1'), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("林"));
    assert!(frame.is_empty());
    assert!(r.u_mode.is_none());

    assert_eq!(r.engine.learner().weight("林"), 0);
    assert_eq!(r.engine.learner().choice_weight("u", "林"), 0);

    // 隔音符手动切分部件 → 森；笔画混输 hes zh → 和。
    key(&mut r, 0x55, Some('u'), normal);
    key(&mut r, 0x32, Some('@'), shift);
    for c in "mu'mu'mu".chars() {
        key(
            &mut r,
            if c == '\'' { 0xDE } else { c as u32 },
            Some(c),
            normal,
        );
    }
    assert_eq!(r.self_drawn_frame().candidates.items[0].text, "森");
    let (_, commit, _) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("森"));

    // 部件别名 koumu → 困；整字笔顺 hspn → 木；弱匹配不出候选。
    for (query, expected) in [("mu'mu", "林"), ("koumu", "困"), ("hspn", "木")] {
        key(&mut r, 0x55, Some('u'), normal);
        key(&mut r, 0x32, Some('@'), shift);
        for c in query.chars() {
            key(
                &mut r,
                if c == '\'' { 0xDE } else { c as u32 },
                Some(c),
                normal,
            );
        }
        let frame = r.self_drawn_frame();
        assert_eq!(frame.candidates.items[0].text, expected, "{query}");
        key(&mut r, 0x1B, None, normal);
    }
    for query in ["deadbeef", "mumuxing"] {
        key(&mut r, 0x55, Some('u'), normal);
        key(&mut r, 0x32, Some('@'), shift);
        for c in query.chars() {
            key(&mut r, c as u32, Some(c), normal);
        }
        assert!(
            r.self_drawn_frame().candidates.items.is_empty(),
            "{query} 不该出候选"
        );
        key(&mut r, 0x1B, None, normal);
    }

    // 方向键移动高亮后 Space 上屏；`u@yanshe` → 话 / 谢。
    let (_, _, frame) = key(&mut r, 0x1B, None, normal);
    assert!(frame.is_empty());
    key(&mut r, 0x55, Some('u'), normal);
    key(&mut r, 0x32, Some('@'), shift);
    for c in "heszh".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    assert_eq!(r.self_drawn_frame().candidates.items[0].text, "和");
    key(&mut r, 0x1B, None, normal);

    key(&mut r, 0x55, Some('u'), normal);
    key(&mut r, 0x32, Some('@'), shift);
    for c in "yanshe".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    let frame = r.self_drawn_frame();
    assert_eq!(frame.candidates.items[0].text, "话");
    assert_eq!(frame.candidates.items[1].text, "谢");
    let (_, _, frame) = key(&mut r, 0x27, None, normal);
    assert_eq!(frame.highlight, 1);
    let (_, commit, _) = key(&mut r, 0x0D, None, normal);
    assert_eq!(commit.as_deref(), Some("谢"));

    // Backspace 把查询串删空后回到字母输入态，Esc 退出。
    key(&mut r, 0x55, Some('u'), normal);
    key(&mut r, 0x32, Some('@'), shift);
    key(&mut r, 0x4D, Some('m'), normal);
    let (_, _, frame) = key(&mut r, 0x08, None, normal);
    assert_eq!(frame.preedit[0].text, "u@", "先删掉查询串的 m");
    let (_, _, frame) = key(&mut r, 0x08, None, normal);
    assert_eq!(frame.preedit[0].text, "u", "再退格回到裸 u");
    assert!(r.u_mode.as_ref().is_some_and(|u| u.is_letter()));
    key(&mut r, 0x1B, None, normal);
    assert!(r.u_mode.is_none());
    assert!(!r.composing());
}

/// 关闭混输直接进符号态时，裸 `u` 后紧跟 `@` / `#` 仍能进入拆字 / 码点模式。
#[test]
fn u_input_modes_work_when_mixture_input_is_off() {
    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };
    let mut r = router(9);
    r.engine.set_mixture_input(false);
    key(&mut r, 0x55, Some('u'), normal);
    assert!(r.u_mode.as_ref().is_some_and(|u| u.is_symbol()));
    assert!(r.self_drawn_frame().symbol_aux.is_some());
    key(&mut r, 0x32, Some('@'), shift);
    assert!(
        r.self_drawn_frame().symbol_aux.is_none(),
        "拆字模式不再挂符号窗"
    );
    for c in "mumu".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    assert_eq!(r.self_drawn_frame().candidates.items[0].text, "林");
    // 查询串删空 → 回到符号输入态，符号窗口重新出现。
    for _ in 0..4 {
        key(&mut r, 0x08, None, normal);
    }
    let (_, _, frame) = key(&mut r, 0x08, None, normal);
    assert_eq!(frame.preedit[0].text, "u");
    assert!(frame.symbol_aux.is_some());
    key(&mut r, 0x1B, None, normal);

    let mut r = router(9);
    r.engine.set_mixture_input(false);
    key(&mut r, 0x55, Some('u'), normal);
    key(&mut r, 0x33, Some('#'), shift);
    for c in "20113".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    assert_eq!(r.self_drawn_frame().candidates.items[0].text, "云");
}

/// 写一个脚本文件：`dir` 是 `Scripts\` 根目录，入口文件放进 `<文件名去后缀>/` 文件夹。
fn write_script(dir: &std::path::Path, file: &str, source: impl AsRef<str>) -> std::io::Result<()> {
    let stem = std::path::Path::new(file)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| file.to_owned());
    let folder = dir.join(stem);
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join(file), source.as_ref().as_bytes())
}

fn write_i_script(dir: &std::path::Path, file: &str, name: &str, description: &str, commit: &str) {
    let source = format!(
        "cloudime.script{{ api = 2, trigger_condition = 'manual', name = '{name}', description = '{description}', budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }}\ncloudime.on('manual', function(event) return {{ commit = '{commit}' }} end)\n"
    );
    write_script(dir, file, source).unwrap();
}

fn i_mode_scripts(dir: &std::path::Path) {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    write_i_script(dir, "a.lua", "脚本甲", "甲的介绍", "运行甲");
    write_i_script(dir, "b.lua", "脚本乙", "乙的介绍", "运行乙");
}

/// 非 manual 的脚本即使有 manual 处理函数也不进 i 模式候选。
fn write_non_manual_script(dir: &std::path::Path) {
    write_script(dir, "c.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl+alt', keys = { 'f3' }, name = '组合键脚本', budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\ncloudime.on('manual', function(event) return { commit = '不应运行' } end)\n",
    )
    .unwrap();
}

/// i 模式按文件顺序列脚本；只有 i 时 Enter 上屏字面量 i 并收起候选。
#[test]
fn i_mode_lists_scripts_by_file_and_enter_commits_i() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-i-mode-list");
    i_mode_scripts(&dir);
    write_non_manual_script(&dir);
    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();

    let (outcome, commit, frame) = key(&mut r, 0x49, Some('i'), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert_eq!(
        frame
            .candidates
            .items
            .iter()
            .map(|candidate| candidate.display_text())
            .collect::<Vec<_>>(),
        ["脚本甲", "脚本乙"]
    );
    assert!(r.i_mode);

    let (outcome, commit, frame) = key(&mut r, 0x0D, None, normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("i"));
    assert!(!r.i_mode);
    assert!(frame.candidates.items.is_empty());
}

/// 双拼下 `i` 是声母键，不直接进 i 模式；`Ctrl+Alt+I` 进入后收起键位映射参考。
#[test]
fn double_pinyin_i_stays_an_initial_and_i_mode_hides_key_map_reference() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-i-mode-double-pinyin");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_i_script(&dir, "a.lua", "双拼脚本", "", "");
    let engine = Engine::new(Dictionary::parse("你\tni\t100\n").unwrap())
        .with_english(WordList::parse("if\tif\t100\n").unwrap());
    let mut r = Router::new(
        engine,
        RouterConfig {
            full_pinyin: false,
            key_map_reference: KeyMapReference::Always,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    r.set_scripts_for_tests(&dir, &[]);
    let recorded = Arc::new(Recorded::default());
    r.set_candidate_sink(Box::new(RecordingSink(recorded.clone())));
    let normal = KeyModifiers::default();
    let hotkey = KeyModifiers {
        ctrl: true,
        alt: true,
        ..KeyModifiers::default()
    };

    key(&mut r, 0x49, Some('i'), normal);
    assert!(!r.i_mode, "双拼的 i 是声母，不进 i 模式");
    assert_eq!(r.engine.composition().text(), "i");
    key(&mut r, 0x1B, None, normal);
    assert!(!r.composing());

    key(&mut r, 0x49, Some('\u{9}'), hotkey);
    assert!(r.i_mode, "Ctrl+Alt+I 仍能进 i 模式");
    assert_eq!(
        recorded.auxiliary_modes.lock().unwrap().last().copied(),
        Some(KeyMapReference::Off),
        "i 模式不应显示键位映射参考"
    );
    key(&mut r, 0x1B, None, normal);
    assert!(!r.i_mode);
    assert_eq!(
        recorded.auxiliary_modes.lock().unwrap().last().copied(),
        Some(KeyMapReference::Always),
        "退出 i 模式恢复用户配置"
    );
}

/// 全拼没有双拼键位映射参考，i 模式不该去动它的显示方式。
#[test]
fn full_pinyin_i_mode_leaves_key_map_reference_untouched() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-i-mode-full-pinyin-map");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_i_script(&dir, "a.lua", "全拼脚本", "", "");
    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let recorded = Arc::new(Recorded::default());
    r.set_candidate_sink(Box::new(RecordingSink(recorded.clone())));
    recorded.auxiliary_modes.lock().unwrap().clear();
    let normal = KeyModifiers::default();
    let hotkey = KeyModifiers {
        ctrl: true,
        alt: true,
        ..KeyModifiers::default()
    };

    key(&mut r, 0x49, Some('\u{9}'), hotkey);
    assert!(r.i_mode);
    assert!(
        recorded.auxiliary_modes.lock().unwrap().is_empty(),
        "全拼不碰映射参考"
    );
    key(&mut r, 0x1B, None, normal);
    assert!(!r.i_mode);
    assert!(recorded.auxiliary_modes.lock().unwrap().is_empty());
}

/// 空格运行高亮脚本；脚本返回的 commit 直接上屏，i 模式收起。
#[test]
fn i_mode_space_runs_the_highlighted_script() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-i-mode-space");
    i_mode_scripts(&dir);
    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();

    key(&mut r, 0x49, Some('i'), normal);
    let (outcome, commit, _) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("运行甲"));
    assert!(!r.i_mode);
    assert!(!r.composing());
}

/// 脚本没有返回 commit 也要收起候选窗口（脚本自己的窗口不受影响）。
#[test]
fn i_mode_run_without_commit_closes_the_candidate_window() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-i-mode-no-commit");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_i_script(&dir, "a.lua", "无返回脚本", "", "");
    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();

    key(&mut r, 0x49, Some('i'), normal);
    let (outcome, commit, frame) = key_down(&mut r, 0x20, Some(' '), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert!(!r.i_mode);
    assert!(!r.composing());
    assert!(frame.candidates.items.is_empty());
}

/// 组合键脚本在清单写 `show_in_i_mode = true` 后也能从 i 模式运行：
/// i 模式按它声明的键合成一次 `key` 事件，原来的键处理函数照常跑。
#[test]
fn i_mode_runs_a_combo_script_that_opts_in() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-i-mode-combo");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "combo.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl+alt', keys = { 'y' }, \
         name = '组合键脚本', show_in_i_mode = true, budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('key', function(event)\n\
             if event.ctrl and event.alt and event.vk == 89 then return { commit = '组合键运行' } end\n\
             return {}\n\
         end)\n",
    )
    .unwrap();
    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();

    key(&mut r, 0x49, Some('i'), normal);
    let (outcome, commit, frame) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("组合键运行"));
    assert!(!r.i_mode);
    assert!(frame.candidates.items.is_empty());
}

/// 自动触发脚本即使写了 `show_in_i_mode = true` 也不出现在 i 模式。
#[test]
fn i_mode_ignores_auto_trigger_scripts() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-i-mode-auto");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "auto.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'enter' }, \
         name = '自动脚本', show_in_i_mode = true, budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('key', function() return {} end)\n",
    )
    .unwrap();
    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();

    key(&mut r, 0x49, Some('i'), normal);
    let frame = r.self_drawn_frame();
    assert!(
        frame.candidates.items.is_empty(),
        "自动脚本不该进 i 模式：{frame:?}"
    );
}

/// 数字直接运行对应下标，不是运行当前高亮；Ctrl+数字只写额外内容。
#[test]
fn i_mode_digits_run_the_selected_script_and_ctrl_shows_description() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-i-mode-digit");
    i_mode_scripts(&dir);
    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::default()
    };

    key(&mut r, 0x49, Some('i'), normal);
    key(&mut r, 0x31, Some('\u{1}'), ctrl);
    let frame = r.self_drawn_frame();
    assert_eq!(
        frame.online.as_ref().map(|line| line.text.as_str()),
        Some("甲的介绍")
    );

    let (outcome, commit, _) = key(&mut r, 0x32, Some('2'), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("运行乙"));
}

/// 没开中英混输：字母、退格、删除都吞掉，脚本列表保持。
#[test]
fn i_mode_without_mixture_swallows_letters_and_backspace() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-i-mode-swallow");
    i_mode_scripts(&dir);
    let mut r = router(9);
    r.engine.set_mixture_input(false);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();

    key(&mut r, 0x49, Some('i'), normal);
    let (outcome, commit, frame) = key(&mut r, 0x41, Some('a'), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert_eq!(r.engine.composition().text(), "i");
    assert_eq!(frame.candidates.items.len(), 2);
    assert!(r.i_mode);

    key(&mut r, 0x08, None, normal);
    assert_eq!(r.engine.composition().text(), "i");
    assert!(r.i_mode);
    key(&mut r, 0x2E, None, normal);
    assert_eq!(r.engine.composition().text(), "i");
    assert!(r.i_mode);
}

/// 开了中英混输：i 后面继续打字母只出英文单词，不再列脚本。
#[test]
fn i_mode_with_mixture_matches_english_words_only() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-i-mode-english");
    i_mode_scripts(&dir);
    let engine = Engine::new(Dictionary::parse("你\tni\t100\n").unwrap())
        .with_english(WordList::parse("if\tif\t100\nitem\titem\t90\n").unwrap());
    let mut r = Router::new(
        engine,
        RouterConfig {
            full_pinyin: true,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();

    key(&mut r, 0x49, Some('i'), normal);
    let (_, _, frame) = key(&mut r, 0x46, Some('f'), normal);
    assert_eq!(r.engine.composition().text(), "if");
    assert!(
        frame
            .candidates
            .items
            .iter()
            .all(|candidate| candidate.kind == CandidateKind::English)
    );
    assert_eq!(
        frame.candidates.items.first().map(|c| c.text.as_str()),
        Some("if")
    );
}

/// Shift+数字 在独立线程跑；产生的窗口请求经 mpsc 回到工人线程再交给 UI。
#[test]
fn i_mode_shift_digit_forwards_windows_from_the_single_instance() {
    struct RequestSink(std::sync::mpsc::Sender<cloudime_script::WindowRequest>);
    impl crate::dispatch::ScriptWindowSink for RequestSink {
        fn script_window(&self, request: cloudime_script::WindowRequest) {
            let _ = self.0.send(request);
        }
    }

    let dir = std::env::temp_dir().join("cloudime-key-tests-i-mode-background");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(&dir, "bg.lua",
        "cloudime.script{ api = 2, trigger_condition = 'manual', name = '后台窗口', budget = 1000000, \
         timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('manual', function(event)\n\
             local win = cloudime.window.create{ name = '后台窗口', width = 120, height = 60, interactive = true }\n\
             win:show()\n\
         end)\n",
    )
    .unwrap();

    let mut r = router(9);
    r.config.scripts_dir = Some(dir.clone());
    r.set_scripts_for_tests(&dir, &[]);
    let (sender, receiver) = std::sync::mpsc::channel();
    r.set_script_window_sink(Box::new(RequestSink(sender)));
    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };

    key(&mut r, 0x49, Some('i'), normal);
    key(&mut r, 0x31, Some('!'), shift);
    assert!(!r.i_mode, "运行后台脚本后收起 i 模式");
    assert!(!r.composing(), "候选窗口应关闭");
    let mut requests = Vec::new();
    for _ in 0..100 {
        r.tick();
        requests.extend(receiver.try_iter());
        if !requests.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        requests
            .iter()
            .any(|request| matches!(request, cloudime_script::WindowRequest::Create(_, _))),
        "脚本的建窗请求应回到 UI：{requests:?}"
    );
}

fn write_worker_layout(path: &std::path::Path, title: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let layout = format!(
        r##"{{
            "version": 2,
            "window": {{
                "title": "{title}",
                "size": [120, 60],
                "show_close": true,
                "show_maximize": true,
                "show_minimize": true,
                "allow_resize": true
            }},
            "page": {{
                "layout": {{ "direction": "column" }},
                "children": [
                    {{ "type": "text_edit", "name": "input", "text": "{{{{text}}}}" }}
                ]
            }}
        }}"##
    );
    std::fs::write(path, layout).unwrap();
}

fn script_window_event(
    script_instance: cloudime_script::ScriptInstanceId,
    window: u32,
    action: cloudime_script::WindowAction,
) -> cloudime_script::ScriptWindowEvent {
    cloudime_script::ScriptWindowEvent {
        script_instance,
        window,
        name: "后台窗口".to_owned(),
        action,
        x: 0.0,
        y: 0.0,
        window_x: None,
        window_y: None,
        width: None,
        height: None,
        element: None,
        region: None,
        control: None,
        instance: None,
        index: None,
        item_key: None,
        child_action: None,
        handler: None,
        text: None,
        key: None,
        modifier: None,
        value: None,
        date: None,
        color: None,
        font: None,
        files: Vec::new(),
        path: None,
        message: None,
        delta: None,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

/// 单实例脚本的窗口事件回到同一实例；关掉窗口后实例仍然保留，窗口归属释放。
#[test]
fn single_instance_handles_window_events_and_keeps_the_instance_after_close() {
    struct RequestSink(std::sync::mpsc::Sender<cloudime_script::WindowRequest>);
    impl crate::dispatch::ScriptWindowSink for RequestSink {
        fn script_window(&self, request: cloudime_script::WindowRequest) {
            let _ = self.0.send(request);
        }

        fn text_input_dialog(&self, _request: &cloudime_script::TextInputDialogRequest) -> String {
            "对话框结果".to_owned()
        }
    }

    let root = std::env::temp_dir().join("cloudime-key-tests-i-mode-worker");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Scripts");
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "worker.lua",
        "cloudime.script{ api = 2, trigger_condition = 'manual', name = '后台窗口', budget = 1000000, \
         timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         local win\n\
         local startup_seen = false\n\
         cloudime.on('startup', function() startup_seen = true; return {} end)\n\
         cloudime.every(30, function() return {} end)\n\
         cloudime.on('manual', function(event)\n\
             win = cloudime.window.create{ name = '后台窗口', width = 120, height = 60, interactive = true, \
                 layout = cloudime.layout_path('worker.json') }\n\
             win:show()\n\
             return {}\n\
         end)\n\
         cloudime.on('window', function(event)\n\
             if not win or event.id ~= win.id then return {} end\n\
             if event.action == 'text_changed' and event.control == 'input' then\n\
                 local box = cloudime.ui.measure('abc')\n\
                 local doc = cloudime.text.all()\n\
                 local text = doc and doc.text or ''\n\
                 local dialog = cloudime.window.text_input_dialog{ owner = win, title = '输入', text = '提示', default_text = '默认' }\n\
                 win:set_data{\n\
                     text = event.text or '',\n\
                     app = cloudime.foreground_app() or '',\n\
                     theme_ok = type(cloudime.get_theme()) == 'table',\n\
                     config_ok = type(cloudime.get_curr_config()) == 'table',\n\
                     instance_ok = event.script_instance ~= nil,\n\
                     startup_ok = startup_seen == true,\n\
                     measure_ok = box ~= nil and box.width > 0 and box.height > 0,\n\
                     text_ok = text ~= nil and string.find(text, 'hello', 1, true) ~= nil,\n\
                     context_ok = cloudime.context == 'later',\n\
                     dialog_ok = dialog:show() == '对话框结果',\n\
                 }\n\
             elseif event.handler == 'close' then\n\
                 win:close()\n\
             end\n\
             return {}\n\
         end)\n",
    )
    .unwrap();
    write_worker_layout(&dir.join("worker/layouts/worker.json"), "后台窗口");

    let mut r = router(9);
    r.config.scripts_dir = Some(dir);
    {
        let dir = r.config.scripts_dir.clone().unwrap();
        r.set_scripts_for_tests(&dir, &[]);
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    r.set_script_window_sink(Box::new(RequestSink(sender)));

    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };
    key(&mut r, 0x49, Some('i'), normal);
    key(&mut r, 0x31, Some('!'), shift);
    *r.focused_app_snapshot.lock().unwrap() = Some("demo.exe".to_owned());
    r.handle(ClientMessage::Surrounding {
        session: SessionId(1),
        text: "abc".to_owned(),
        document: Some(cloudime_platform::protocol::DocumentText {
            text: "hello 世界".to_owned(),
            caret: 5,
        }),
        context: 0,
    });
    let mut created = None;
    for _ in 0..100 {
        r.tick();
        for request in receiver.try_iter() {
            if let cloudime_script::WindowRequest::Create(id, spec) = request {
                created = Some((id, spec.script_instance));
            }
        }
        if created.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let (window, instance) = created.expect("后台脚本应建窗口");
    assert!(
        r.script_pool.instance(instance).is_some(),
        "窗口还在时后台实例保持运行"
    );

    // worker 先进入等命令状态，再更新前文：处理窗口事件前必须刷新快照，不能读到旧的 `abc`。
    std::thread::sleep(Duration::from_millis(50));
    r.handle(ClientMessage::Surrounding {
        session: SessionId(1),
        text: "later".to_owned(),
        document: Some(cloudime_platform::protocol::DocumentText {
            text: "hello 世界".to_owned(),
            caret: 5,
        }),
        context: 0,
    });

    let mut edit =
        script_window_event(instance, window, cloudime_script::WindowAction::TextChanged);
    edit.control = Some("input".to_owned());
    edit.text = Some("你好".to_owned());
    r.handle_script_window_event(edit);

    let mut updated = false;
    for _ in 0..100 {
        r.tick();
        for request in receiver.try_iter() {
            if let cloudime_script::WindowRequest::SetData(id, data) = request
                && id == window
                && data["text"] == "你好"
                && data["app"] == "demo.exe"
                && data["theme_ok"] == true
                && data["config_ok"] == true
                && data["instance_ok"] == true
                && data["startup_ok"] == true
                && data["measure_ok"] == true
                && data["text_ok"] == true
                && data["context_ok"] == true
                && data["dialog_ok"] == true
            {
                updated = true;
            }
        }
        if updated {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(updated, "后台 worker 应处理窗口事件并拿到通用能力快照");

    r.handle_script_window_event(script_window_event(
        instance,
        window,
        cloudime_script::WindowAction::Focus,
    ));
    assert_eq!(
        r.focused_script_window.as_ref().map(|(id, _)| *id),
        Some(window)
    );

    let mut close = script_window_event(instance, window, cloudime_script::WindowAction::Clicked);
    close.handler = Some("close".to_owned());
    r.handle_script_window_event(close);
    let mut close_requested = false;
    for _ in 0..100 {
        r.tick();
        for request in receiver.try_iter() {
            if let cloudime_script::WindowRequest::Close(id) = request
                && id == window
            {
                close_requested = true;
            }
        }
        if close_requested {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(close_requested, "后台脚本关闭窗口的请求应回到 UI");

    r.handle_script_window_event(script_window_event(
        instance,
        window,
        cloudime_script::WindowAction::Closed,
    ));
    for _ in 0..100 {
        r.tick();
        if r.script_pool.owner_of_window(window).is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        r.script_pool.owner_of_window(window),
        None,
        "窗口关闭后释放窗口归属"
    );
    assert!(
        r.script_pool.instance(instance).is_some(),
        "每个脚本只有主实例这一份，关窗后实例继续保留"
    );
    assert_eq!(r.script_pool.running_count(), 1, "单实例规则下只有一个实例");
    assert!(
        r.focused_script_window.is_none(),
        "关掉聚焦中的脚本窗口后应清掉焦点记录"
    );
}

/// 单实例脚本在初始事件后持续跑 `cloudime.every`。
#[test]
fn single_instance_runs_timers_after_initial_dispatch() {
    struct RequestSink(std::sync::mpsc::Sender<cloudime_script::WindowRequest>);
    impl crate::dispatch::ScriptWindowSink for RequestSink {
        fn script_window(&self, request: cloudime_script::WindowRequest) {
            let _ = self.0.send(request);
        }
    }

    let root = std::env::temp_dir().join("cloudime-key-tests-i-mode-worker-timer");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Scripts");
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "timer.lua",
        "cloudime.script{ api = 2, trigger_condition = 'manual', name = '定时后台', budget = 1000000, \
         timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         local win\n\
         local count = 0\n\
         cloudime.every(30, function()\n\
             count = count + 1\n\
             if win then win:set_data{ count = count } end\n\
             return {}\n\
         end)\n\
         cloudime.on('manual', function(event)\n\
             win = cloudime.window.create{ name = '定时后台', width = 120, height = 60, interactive = true, \
                 layout = cloudime.layout_path('timer.json') }\n\
             win:show()\n\
             return {}\n\
         end)\n",
    )
    .unwrap();
    write_worker_layout(&dir.join("timer/layouts/timer.json"), "定时后台");

    let mut r = router(9);
    r.config.scripts_dir = Some(dir);
    {
        let dir = r.config.scripts_dir.clone().unwrap();
        r.set_scripts_for_tests(&dir, &[]);
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    r.set_script_window_sink(Box::new(RequestSink(sender)));

    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };
    key(&mut r, 0x49, Some('i'), normal);
    key(&mut r, 0x31, Some('!'), shift);
    let mut window = None;
    let mut timed = false;
    for _ in 0..150 {
        r.tick();
        for request in receiver.try_iter() {
            match request {
                cloudime_script::WindowRequest::Create(id, _) => window = Some(id),
                cloudime_script::WindowRequest::SetData(id, data)
                    if Some(id) == window
                        && data["count"].as_f64().is_some_and(|count| count >= 1.0) =>
                {
                    timed = true;
                }
                _ => {}
            }
        }
        if timed {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(timed, "脚本的周期回调应持续产生窗口更新");
}

/// 定时器 / 异步回调里的候选窗动作（重画、尺寸、排序、显示、提示）在主运行时落地。
#[test]
fn timer_actions_apply_to_the_candidate_window() {
    let root = std::env::temp_dir().join("cloudime-key-tests-background-actions");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Scripts");
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "bgactions.lua",
        "cloudime.script{ api = 2, trigger_condition = 'manual', name = '后台动作', budget = 1000000, \
         timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         local win\n\
         local fired = false\n\
         cloudime.every(200, function()\n\
             if not win or fired then return {} end\n\
             fired = true\n\
             cloudime.candidate.redraw()\n\
             cloudime.candidate.set_page_size(6)\n\
             return { notice = '后台回调', order = { 2, 1 }, display = { [1] = '后台①' } }\n\
         end)\n\
         cloudime.on('manual', function(event)\n\
             win = cloudime.window.create{ name = '后台动作', width = 120, height = 60, interactive = true }\n\
             win:show()\n\
             return {}\n\
         end)\n",
    )
    .unwrap();

    let mut r = router(9);
    r.config.scripts_dir = Some(dir);
    {
        let dir = r.config.scripts_dir.clone().unwrap();
        r.set_scripts_for_tests(&dir, &[]);
    }

    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };
    key(&mut r, 0x49, Some('i'), normal);
    key(&mut r, 0x31, Some('!'), shift);
    // 主运行时先起一组候选（9 项），等后台 worker 的定时回调改这一屏。
    key(&mut r, 0x51, Some('q'), normal);
    let (_, _, frame) = key(&mut r, 0x51, Some('q'), normal);
    assert_eq!(frame.candidates.items.len(), 9);

    let mut applied = false;
    for _ in 0..250 {
        r.tick();
        if r.notice.as_deref() == Some("后台回调") {
            applied = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(applied, "定时回调结果应落到主运行时的状态");

    let frame = r.self_drawn_frame();
    assert_eq!(frame.notice.as_deref(), Some("后台回调"));
    assert_eq!(frame.candidates.items.len(), 6, "set_page_size(6) 应生效");
    assert_eq!(frame.candidates.items[0].text, "第2项", "order 应重排");
    assert_eq!(frame.candidates.items[1].text, "第1项");
    assert_eq!(
        frame.candidates.items[1].display.as_deref(),
        Some("后台①"),
        "display 按原下标改，再跟着 order 一起移动"
    );
}

/// 单实例：脚本窗口拿到焦点后，组合键仍派回同一个脚本实例；重复运行不会多出第二份。
#[test]
fn single_instance_routes_focused_window_key_to_the_same_script() {
    struct RequestSink(std::sync::mpsc::Sender<cloudime_script::WindowRequest>);
    impl crate::dispatch::ScriptWindowSink for RequestSink {
        fn script_window(&self, request: cloudime_script::WindowRequest) {
            let _ = self.0.send(request);
        }
    }

    let root = std::env::temp_dir().join("cloudime-key-tests-background-key");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Scripts");
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "bgkey.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl+alt', \
         keys = { 'n' }, show_in_i_mode = true, name = '按键后台', budget = 1000000, timeout = 10000, \
         sync = true, handover = 'return', on_error = false }\n\
         count = 0\n\
         local win\n\
         cloudime.on('key', function(event)\n\
             count = count + 1\n\
             if not win then\n\
                 win = cloudime.window.create{ name = '按键后台', width = 120, height = 60, interactive = true }\n\
                 win:show()\n\
                 return {}\n\
             end\n\
             return { notice = 'count:' .. count .. ':' .. (event.window or 'none') }\n\
         end)\n",
    )
    .unwrap();

    let mut r = router(9);
    r.config.scripts_dir = Some(dir);
    {
        let dir = r.config.scripts_dir.clone().unwrap();
        r.set_scripts_for_tests(&dir, &[]);
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    r.set_script_window_sink(Box::new(RequestSink(sender)));

    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };
    key(&mut r, 0x49, Some('i'), normal);
    key(&mut r, 0x31, Some('!'), shift);
    let mut created = None;
    for _ in 0..100 {
        r.tick();
        for request in receiver.try_iter() {
            if let cloudime_script::WindowRequest::Create(id, spec) = request {
                created = Some((id, spec.script_instance));
            }
        }
        if created.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let (window, instance) = created.expect("后台副本应建窗口");
    let mut focus = script_window_event(instance, window, cloudime_script::WindowAction::Focus);
    focus.name = "按键后台".to_owned();
    r.handle_script_window_event(focus);

    let ctrl_alt = KeyModifiers {
        ctrl: true,
        alt: true,
        ..KeyModifiers::default()
    };
    key(&mut r, 0x4E, Some('n'), ctrl_alt);
    assert_eq!(r.notice.as_deref(), Some("count:2:按键后台"));
    let main_count = r.main_script_global_i64("count");
    assert_eq!(main_count, 2, "窗口焦点上的组合键仍由同一个主实例处理");
    assert_eq!(r.script_pool.running_count(), 1, "脚本只能有一个运行实例");

    r.handle_script_window_event(script_window_event(
        instance,
        window,
        cloudime_script::WindowAction::Closed,
    ));
    key(&mut r, 0x4E, Some('n'), ctrl_alt);
    let main_count = r.main_script_global_i64("count");
    assert_eq!(main_count, 3, "窗口关闭后同一个脚本实例仍然存在");
}

/// 运行期异常：弹 message dialog、关闭该脚本的窗口并只销毁它，同一运行时里其他脚本照常跑。
#[test]
fn main_script_failure_shows_dialog_closes_windows_and_keeps_other_scripts() {
    struct FailureSink {
        requests: std::sync::mpsc::Sender<cloudime_script::WindowRequest>,
        failures: std::sync::mpsc::Sender<cloudime_script::ScriptFailure>,
    }
    impl crate::dispatch::ScriptWindowSink for FailureSink {
        fn script_window(&self, request: cloudime_script::WindowRequest) {
            let _ = self.requests.send(request);
        }

        fn script_failed(&self, failure: &cloudime_script::ScriptFailure) {
            let _ = self.failures.send(failure.clone());
        }
    }

    let root = std::env::temp_dir().join("cloudime-key-tests-main-script-failure");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Scripts");
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "a-boom.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl+alt', \
         keys = { 'n' }, show_in_i_mode = true, name = '炸脚本', budget = 1000000, timeout = 10000, \
         sync = true, handover = 'return', on_error = false }\n\
         calls = 0\n\
         local win\n\
         cloudime.on('key', function()\n\
             calls = calls + 1\n\
             if calls == 1 then\n\
                 win = cloudime.window.create{ name = '炸脚本窗口', width = 120, height = 60, interactive = true }\n\
                 win:show()\n\
                 return {}\n\
             end\n\
             error('主脚本炸了')\n\
         end)\n",
    )
    .unwrap();
    write_script(
        &dir,
        "b-good.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl+alt', \
         keys = { 'n' }, show_in_i_mode = true, name = '好脚本', budget = 1000000, timeout = 10000, \
         sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('key', function() return { notice = 'still-here' } end)\n",
    )
    .unwrap();

    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let (request_sender, requests) = std::sync::mpsc::channel();
    let (failure_sender, failures) = std::sync::mpsc::channel();
    r.set_script_window_sink(Box::new(FailureSink {
        requests: request_sender,
        failures: failure_sender,
    }));

    let ctrl_alt = KeyModifiers {
        ctrl: true,
        alt: true,
        ..KeyModifiers::default()
    };
    key(&mut r, 0x4E, Some('n'), ctrl_alt);
    let window = requests
        .try_iter()
        .find_map(|request| match request {
            cloudime_script::WindowRequest::Create(id, _) => Some(id),
            _ => None,
        })
        .expect("第一次按键应建窗口");
    assert_eq!(r.script_pool.running_count(), 2);

    key(&mut r, 0x4E, Some('n'), ctrl_alt);
    assert_eq!(
        r.notice.as_deref(),
        Some("still-here"),
        "炸掉的脚本被隔离，另一个脚本同一拍照常返回动作"
    );
    let failure = failures
        .try_recv()
        .expect("应通过 message dialog 提示异常内容");
    assert_eq!(failure.id, "a-boom");
    assert_eq!(failure.name, "炸脚本");
    assert_eq!(failure.event, "key");
    assert!(
        failure.message.contains("主脚本炸了"),
        "{}",
        failure.message
    );
    let closed = requests.try_iter().any(
        |request| matches!(request, cloudime_script::WindowRequest::Close(id) if id == window),
    );
    assert!(closed, "销毁脚本时应关闭它名下的窗口");
    assert_eq!(
        r.script_pool.running_count(),
        1,
        "只从脚本池移除出错的那个脚本"
    );
    assert_eq!(r.scripts.script_infos().len(), 1);
    assert_eq!(r.scripts.script_infos()[0].id, "b-good");
    assert_eq!(r.script_pool.owner_of_window(window), None);

    key(&mut r, 0x4E, Some('n'), ctrl_alt);
    assert_eq!(r.notice.as_deref(), Some("still-here"));
    assert!(failures.try_recv().is_err(), "已销毁的脚本不应再次报错弹窗");
}

/// startup 早于脚本窗口输出端装好时发生的异常也不能丢：装好 sink 后补弹提示。
#[test]
fn startup_script_failure_is_delivered_after_the_sink_is_installed() {
    struct FailureSink(std::sync::mpsc::Sender<cloudime_script::ScriptFailure>);
    impl crate::dispatch::ScriptWindowSink for FailureSink {
        fn script_window(&self, _request: cloudime_script::WindowRequest) {}

        fn script_failed(&self, failure: &cloudime_script::ScriptFailure) {
            let _ = self.0.send(failure.clone());
        }
    }

    let root = std::env::temp_dir().join("cloudime-key-tests-startup-failure");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Scripts");
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "bad.lua",
        "cloudime.script{ api = 2, trigger_condition = 'manual', name = '启动炸脚本', budget = 1000000, \
         timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('startup', function() error('启动就炸') end)\n",
    )
    .unwrap();

    let engine = Engine::new(Dictionary::parse("你\tni\t100\n").unwrap());
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            scripts_dir: Some(dir),
            ..Default::default()
        },
    );
    assert!(
        r.scripts.script_infos().is_empty(),
        "启动失败的脚本也应被销毁"
    );
    let (sender, failures) = std::sync::mpsc::channel();
    r.set_script_window_sink(Box::new(FailureSink(sender)));
    let failure = failures
        .try_recv()
        .expect("sink 装好后应补发启动期异常提示");
    assert_eq!(failure.id, "bad");
    assert!(failure.message.contains("启动就炸"), "{}", failure.message);
}

/// 自动触发脚本运行期异常：worker 销毁该脚本并通知工人线程弹提示，其余自动脚本继续处理按键。
#[test]
fn auto_script_failure_shows_dialog_and_other_auto_script_keeps_running() {
    struct FailureSink(std::sync::mpsc::Sender<cloudime_script::ScriptFailure>);
    impl crate::dispatch::ScriptWindowSink for FailureSink {
        fn script_window(&self, _request: cloudime_script::WindowRequest) {}

        fn script_failed(&self, failure: &cloudime_script::ScriptFailure) {
            let _ = self.0.send(failure.clone());
        }
    }

    let root = std::env::temp_dir().join("cloudime-key-tests-auto-script-failure");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Scripts");
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "a-boom.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', \
         keys = { 'w' }, name = '自动炸脚本', budget = 1000000, timeout = 10000, \
         sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('key', function() error('自动脚本炸了') end)\n",
    )
    .unwrap();
    write_script(
        &dir,
        "b-good.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', \
         keys = { 'w' }, name = '自动好脚本', budget = 1000000, timeout = 10000, \
         sync = true, handover = 'return', on_error = false }\n\
         count = 0\n\
         cloudime.on('key', function() count = count + 1 return { notice = 'good:' .. count } end)\n",
    )
    .unwrap();

    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let (failure_sender, failures) = std::sync::mpsc::channel();
    r.set_script_window_sink(Box::new(FailureSink(failure_sender)));

    let normal = KeyModifiers::default();
    let (_, _, frame) = key(&mut r, 0x57, Some('w'), normal);
    assert_eq!(frame.notice.as_deref(), Some("good:1"));
    let failure = failures.try_recv().expect("自动脚本异常应弹提示");
    assert_eq!(failure.id, "a-boom");
    assert!(
        failure.message.contains("自动脚本炸了"),
        "{}",
        failure.message
    );
    assert_eq!(r.script_pool.running_count(), 1, "只销毁出错的自动脚本");

    let (_, _, frame) = key(&mut r, 0x57, Some('w'), normal);
    assert_eq!(
        frame.notice.as_deref(),
        Some("good:2"),
        "其他自动脚本的 Lua 状态应继续保留"
    );
    assert!(failures.try_recv().is_err());
}

/// 单实例规则：i 模式里 Shift+数字 重复运行同一个脚本时复用已有实例，不再多开。
#[test]
fn i_mode_shift_digit_reuses_the_single_script_instance() {
    let root = std::env::temp_dir().join("cloudime-key-tests-single-instance-shift");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Scripts");
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "inst.lua",
        "cloudime.script{ api = 2, trigger_condition = 'manual', name = '单实例', budget = 1000000, \
         timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         runs = 0\n\
         cloudime.on('manual', function() runs = runs + 1 return {} end)\n",
    )
    .unwrap();

    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };

    key(&mut r, 0x49, Some('i'), normal);
    key(&mut r, 0x31, Some('!'), shift);
    assert_eq!(r.main_script_global_i64("runs"), 1);
    assert_eq!(r.script_pool.running_count(), 1);
    assert!(!r.script_pool.has_running_background());

    key(&mut r, 0x49, Some('i'), normal);
    key(&mut r, 0x31, Some('!'), shift);
    assert_eq!(
        r.main_script_global_i64("runs"),
        2,
        "重复运行走同一个 Lua 状态 / 同一个实例"
    );
    assert_eq!(r.script_pool.running_count(), 1, "脚本实例数始终为 1");
    assert!(!r.script_pool.has_running_background());
}

/// 单实例脚本调用 `cloudime.caret()` 后，按键带 `want_caret`，DLL 回来的光标位置回到同一个实例。
#[test]
fn single_instance_caret_request_round_trips_to_the_script() {
    struct RequestSink(std::sync::mpsc::Sender<cloudime_script::WindowRequest>);
    impl crate::dispatch::ScriptWindowSink for RequestSink {
        fn script_window(&self, request: cloudime_script::WindowRequest) {
            let _ = self.0.send(request);
        }
    }

    let root = std::env::temp_dir().join("cloudime-key-tests-background-caret");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Scripts");
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "bgcaret.lua",
        "cloudime.script{ api = 2, trigger_condition = 'manual', name = '光标后台', budget = 1000000, \
         timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         local win\n\
         cloudime.on('manual', function(event)\n\
             win = cloudime.window.create{ name = '光标后台', width = 120, height = 60, interactive = true, \
                 layout = cloudime.layout_path('bgcaret.json') }\n\
             win:show()\n\
             cloudime.caret()\n\
             return {}\n\
         end)\n\
         cloudime.on('caret', function(pos)\n\
             if win then\n\
                 win:set_data{ caret_ok = pos.left ~= nil and pos.scale ~= nil }\n\
             end\n\
             return {}\n\
         end)\n",
    )
    .unwrap();
    write_worker_layout(&dir.join("bgcaret/layouts/bgcaret.json"), "光标后台");

    let mut r = router(9);
    r.config.scripts_dir = Some(dir);
    {
        let dir = r.config.scripts_dir.clone().unwrap();
        r.set_scripts_for_tests(&dir, &[]);
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    r.set_script_window_sink(Box::new(RequestSink(sender)));

    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };
    key(&mut r, 0x49, Some('i'), normal);
    let message = r
        .handle(ClientMessage::Key {
            session: SessionId(1),
            event: KeyEvent::new(0x31, Some('!'), shift),
        })
        .unwrap();
    let want_caret = match message {
        ServerMessage::KeyResult { want_caret, .. } => want_caret,
        other => panic!("应回 KeyResult：{other:?}"),
    };
    assert!(
        want_caret,
        "脚本在本次按键里请求过光标位置，KeyResult 应带 want_caret"
    );

    let mut created = None;
    for _ in 0..100 {
        r.tick();
        for request in receiver.try_iter() {
            if let cloudime_script::WindowRequest::Create(id, _) = request {
                created = Some(id);
            }
        }
        if created.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let window = created.expect("脚本应建窗口");

    r.handle(ClientMessage::Caret {
        session: SessionId(1),
        rect: ScreenRect {
            left: 100,
            top: 200,
            right: 110,
            bottom: 220,
        },
    });
    let mut caret_ok = false;
    for _ in 0..100 {
        r.tick();
        for request in receiver.try_iter() {
            if let cloudime_script::WindowRequest::SetData(id, data) = request
                && id == window
                && data["caret_ok"] == true
            {
                caret_ok = true;
            }
        }
        if caret_ok {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(caret_ok, "caret 事件应回派给请求过它的脚本实例");
}

/// `key` 处理函数返回的 `order` / `display` 在按键这一拍立刻生效（主运行时和后台副本共用）。
#[test]
fn key_actions_reorder_and_display_candidates() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-key-actions-order");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "key_order.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', \
         keys = { 'down' }, budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('key', function(event)\n\
             return { order = { 2, 1 }, display = { [1] = '脚本①' } }\n\
         end)\n",
    )
    .unwrap();
    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();
    compose(&mut r, "qq", normal);
    let (_, _, frame) = key(&mut r, 0x28, None, normal);
    assert_eq!(frame.candidates.items[0].text, "第2项", "order 应重排");
    assert_eq!(frame.candidates.items[1].text, "第1项");
    assert_eq!(
        frame.candidates.items[1].display.as_deref(),
        Some("脚本①"),
        "display 按原下标改，再跟着 order 移动"
    );
}

/// `caret` 事件返回的 `order` / `display` 同样落到当前候选布局。
#[test]
fn caret_actions_reorder_and_display_candidates() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-caret-actions-order");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "caret_order.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', \
         keys = { 'down' }, budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         local asked = false\n\
         cloudime.on('key', function(event)\n\
             if not asked then asked = true; cloudime.caret() end\n\
             return {}\n\
         end)\n\
         cloudime.on('caret', function(pos)\n\
             return { order = { 2, 1 }, display = { [1] = '光标①' } }\n\
         end)\n",
    )
    .unwrap();
    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();
    compose(&mut r, "qq", normal);
    key(&mut r, 0x28, None, normal);
    r.handle(ClientMessage::Caret {
        session: SessionId(1),
        rect: ScreenRect {
            left: 100,
            top: 200,
            right: 110,
            bottom: 220,
        },
    });
    let started = Instant::now();
    let mut frame = r.self_drawn_frame();
    while frame.candidates.items.first().map(|c| c.text.as_str()) != Some("第2项")
        && started.elapsed() < Duration::from_secs(2)
    {
        std::thread::sleep(Duration::from_millis(10));
        r.tick();
        frame = r.self_drawn_frame();
    }
    assert_eq!(frame.candidates.items[0].text, "第2项", "order 应重排");
    assert_eq!(frame.candidates.items[1].text, "第1项");
    assert_eq!(frame.candidates.items[1].display.as_deref(), Some("光标①"));
}

/// 没有任何可加载脚本时不启动主脚本线程，也不建空 Lua 状态。
#[test]
fn no_scripts_skips_main_script_thread_and_lua_state() {
    let root = std::env::temp_dir().join("cloudime-key-tests-lazy-script-host");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Scripts");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(cloudime_script::TEMPLATE_FILE),
        "cloudime.script{ api = 2, trigger_condition = 'manual', name = '模板', budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("empty")).unwrap();
    write_script(
        &dir,
        "off.lua",
        "cloudime.script{ api = 2, trigger_condition = 'manual', name = '禁用', budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\ncloudime.on('manual', function() return {} end)\n",
    )
    .unwrap();

    let mut r = router(9);
    assert!(!r.scripts.is_active(), "默认没有脚本目录时不建脚本线程");
    let disabled = vec!["off".to_owned()];
    r.set_scripts_for_tests(&dir, &disabled);
    assert!(
        !r.scripts.is_active(),
        "只有模板 / 空文件夹 / 禁用脚本时不应启动主脚本线程"
    );
    assert!(r.scripts.script_infos().is_empty());
    assert!(!r.scripts.has_any_handlers());
    assert!(!r.scripts.has_work());

    write_script(
        &dir,
        "keep.lua",
        "cloudime.script{ api = 2, trigger_condition = 'manual', name = '保留', budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\ncloudime.on('manual', function() return {} end)\n",
    )
    .unwrap();
    r.set_scripts_for_tests(&dir, &disabled);
    assert!(r.scripts.is_active(), "扫描到可加载脚本才启动主脚本线程");
    assert_eq!(r.scripts.script_infos().len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

/// 自动触发脚本只进后台脚本池：没有手动触发脚本时主脚本线程不启动，按键结果仍同步合并回来。
#[test]
fn auto_trigger_scripts_run_in_the_background_pool_not_main_runtime() {
    let root = std::env::temp_dir().join("cloudime-key-tests-auto-pool-only");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Scripts");
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "auto.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = { 'w' }, name = '自动', budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         count = 0\n\
         cloudime.on('key', function(event)\n\
             count = count + 1\n\
             return { notice = 'auto:' .. count }\n\
         end)\n",
    )
    .unwrap();
    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    assert!(
        !r.scripts.is_active(),
        "只有自动触发脚本时不应启动主脚本线程"
    );
    assert!(r.scripts.script_infos().is_empty());
    assert!(r.script_pool.has_running_background());

    let normal = KeyModifiers::default();
    let (_, _, frame) = key(&mut r, 0x57, Some('w'), normal);
    assert_eq!(frame.notice.as_deref(), Some("auto:1"));
    let (_, _, frame) = key(&mut r, 0x57, Some('w'), normal);
    assert_eq!(
        frame.notice.as_deref(),
        Some("auto:2"),
        "同一自动触发实例的 Lua 状态跨按键保留"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// 多个自动触发实例同拍回结果时按 `(priority, 加载顺序)` 合并，大的盖小的。
#[test]
fn auto_trigger_scripts_merge_by_priority() {
    let root = std::env::temp_dir().join("cloudime-key-tests-auto-pool-priority");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Scripts");
    std::fs::create_dir_all(&dir).unwrap();
    for (folder, priority, tag) in [("a-low", 0, "low"), ("b-high", 10, "high")] {
        let script_dir = dir.join(folder);
        std::fs::create_dir_all(&script_dir).unwrap();
        std::fs::write(
            script_dir.join(format!("{folder}.lua")),
            format!(
                "cloudime.script{{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = {{ 'w' }}, priority = {priority}, name = '{folder}', budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }}\n\
                 count = 0\n\
                 cloudime.on('key', function() count = count + 1 return {{ notice = '{tag}:' .. count }} end)\n"
            ),
        )
        .unwrap();
    }
    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();
    let (_, _, frame) = key(&mut r, 0x57, Some('w'), normal);
    assert_eq!(frame.notice.as_deref(), Some("high:1"));
    let (_, _, frame) = key(&mut r, 0x57, Some('w'), normal);
    assert_eq!(
        frame.notice.as_deref(),
        Some("high:2"),
        "两个自动触发实例各有独立 Lua 状态（同名全局 count 不互相影响）"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// 测试替换脚本目录时旧自动触发实例会被停掉并从登记表清走，新目录的自动实例接管。
#[test]
fn replacing_scripts_stops_previous_auto_instances() {
    let root = std::env::temp_dir().join("cloudime-key-tests-auto-pool-replace");
    let _ = std::fs::remove_dir_all(&root);
    let first = root.join("first");
    let second = root.join("second");
    for (dir, tag) in [(&first, "first"), (&second, "second")] {
        std::fs::create_dir_all(dir).unwrap();
        write_script(
            dir,
            "auto.lua",
            format!(
                "cloudime.script{{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'none', keys = {{ 'w' }}, name = '{tag}', budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }}\ncloudime.on('key', function() return {{ notice = '{tag}' }} end)\n"
            ),
        )
        .unwrap();
    }
    let mut r = router(9);
    let normal = KeyModifiers::default();
    r.set_scripts_for_tests(&first, &[]);
    let (_, _, frame) = key(&mut r, 0x57, Some('w'), normal);
    assert_eq!(frame.notice.as_deref(), Some("first"));
    r.set_scripts_for_tests(&second, &[]);
    let (_, _, frame) = key(&mut r, 0x57, Some('w'), normal);
    assert_eq!(frame.notice.as_deref(), Some("second"));
    assert!(
        r.script_pool.has_running_background(),
        "新自动触发实例应仍在后台池里运行"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// 候选快照带脏标记：重算 / 重排 / 改显示 / 清组句后下一次同步才重建，平时 tick 不克隆候选。
#[test]
fn candidate_snapshot_is_rebuilt_only_when_dirty() {
    let root = std::env::temp_dir().join("cloudime-key-tests-candidates-snapshot-dirty");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Scripts");
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "snap.lua",
        "cloudime.script{ api = 2, trigger_condition = 'manual', name = '快照', budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\ncloudime.on('manual', function() return {} end)\n",
    )
    .unwrap();

    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();
    compose(&mut r, "qq", normal);
    assert!(r.script_candidates_dirty, "重算候选后应标记快照脏");
    r.sync_script_snapshot();
    assert!(!r.script_candidates_dirty);
    let snapshot = r.script_candidates_snapshot.lock().unwrap().clone();
    let frame = r.self_drawn_frame();
    assert_eq!(snapshot.candidates.len(), 9);
    assert_eq!(snapshot.candidates[0].text, frame.candidates.items[0].text);
    assert_eq!(snapshot.highlight.as_deref(), Some("第1项"));

    r.tick();
    assert!(!r.script_candidates_dirty, "候选没变时下一拍不重建快照");
    // 高亮挪动不置脏也刷新高亮快照（方向键 / 翻页 / 鼠标悬停走这条）
    r.highlight = 2;
    r.sync_script_snapshot();
    assert!(!r.script_candidates_dirty, "只挪高亮不重建候选列表");
    assert_eq!(
        r.script_candidates_snapshot
            .lock()
            .unwrap()
            .highlight
            .as_deref(),
        Some("第3项"),
        "高亮快照跟着挪"
    );
    r.highlight = 0;

    let page_size = r.page_size();
    let original = snapshot.candidates.clone();
    let actions = crate::dispatch::script::ScriptActions {
        order: vec![2, 1],
        display: vec![(1, "快照①".to_owned())],
        ..Default::default()
    };
    r.apply_candidate_actions(&actions, original, page_size);
    assert!(r.script_candidates_dirty, "重排 / 改显示后应标记快照脏");
    r.sync_script_snapshot();
    let snapshot = r.script_candidates_snapshot.lock().unwrap().clone();
    assert_eq!(snapshot.candidates[0].text, "第2项");
    assert_eq!(snapshot.candidates[1].text, "第1项");
    assert_eq!(snapshot.candidates[1].display.as_deref(), Some("快照①"));
    assert_eq!(snapshot.highlight.as_deref(), Some("快照①"));

    // 高亮改显示文本：只改 display，不改上屏 text；快照的 highlight 跟着变
    let actions = crate::dispatch::script::ScriptActions {
        highlight_text: Some(Some("高亮改显示".to_owned())),
        ..Default::default()
    };
    r.apply_candidate_layout_actions(&actions);
    r.sync_script_snapshot();
    let snapshot = r.script_candidates_snapshot.lock().unwrap().clone();
    assert_eq!(snapshot.candidates[1].display_text(), "高亮改显示");
    assert_eq!(snapshot.candidates[1].text, "第1项");
    assert_eq!(snapshot.highlight.as_deref(), Some("高亮改显示"));

    r.reset_composition();
    assert!(r.script_candidates_dirty, "清组句后应标记快照脏");
    r.sync_script_snapshot();
    assert!(
        r.script_candidates_snapshot
            .lock()
            .unwrap()
            .candidates
            .is_empty()
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// `cloudime.candidate.highlight.get_text()` / `set_text()`：读到高亮候选显示文本、
/// 改显示不改上屏、`set_text(nil)` 恢复默认显示。
#[test]
fn script_can_read_and_replace_the_highlighted_candidates_display_text() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-highlight-text");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "highlight.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl', keys = { 'z', 'x' }, budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('key', function(event)\n\
             if event.ctrl and event.vk == 90 then\n\
                 local text = cloudime.candidate.highlight.get_text()\n\
                 cloudime.candidate.highlight.set_text((text or '') .. '译')\n\
                 return { notice = text or 'nil' }\n\
             end\n\
             if event.ctrl and event.vk == 88 then\n\
                 cloudime.candidate.highlight.set_text(nil)\n\
                 return {}\n\
             end\n\
         end)\n",
    )
    .unwrap();

    let mut r = router(9);
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::default()
    };
    compose(&mut r, "qq", normal);

    let (_, _, frame) = key(&mut r, 0x5A, Some('z'), ctrl);
    assert_eq!(frame.notice.as_deref(), Some("第1项"));
    assert_eq!(frame.candidates.items[0].display_text(), "第1项译");
    assert_eq!(frame.candidates.items[0].text, "第1项", "上屏文本不变");

    // 高亮挪到第二项后 get_text 读到的也是第二项的显示文本
    r.move_highlight(1);
    r.sync_script_snapshot();
    assert_eq!(
        r.script_candidates_snapshot
            .lock()
            .unwrap()
            .highlight
            .as_deref(),
        Some("第2项")
    );

    let (_, commit, _) = key(&mut r, 0x58, Some('x'), ctrl);
    assert_eq!(commit, None);
    assert_eq!(
        r.self_drawn_frame().candidates.items[1].display_text(),
        "第2项",
        "set_text(nil) 恢复默认显示"
    );

    // 再改一次后直接按空格：上屏仍是原来的 word，不是改过的显示文本
    key(&mut r, 0x5A, Some('z'), ctrl);
    assert_eq!(
        r.self_drawn_frame().candidates.items[1].display_text(),
        "第2项译"
    );
    let (_, commit, _) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("第2项"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `cloudime.candidate.is_showing()`：读候选窗实际可见状态（随 sink 的 showing 变化）。
#[test]
fn script_can_query_whether_the_candidate_window_is_showing() {
    let dir = std::env::temp_dir().join("cloudime-key-tests-candidate-showing");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_script(
        &dir,
        "showing.lua",
        "cloudime.script{ api = 2, trigger_condition = 'combination_key', combination_modifiers = 'ctrl', keys = { 'z' }, budget = 1000000, timeout = 10000, sync = true, handover = 'return', on_error = false }\n\
         cloudime.on('key', function(event)\n\
             if event.ctrl and event.vk == 90 then\n\
                 return { notice = cloudime.candidate.is_showing() and 'showing' or 'hidden' }\n\
             end\n\
         end)\n",
    )
    .unwrap();

    let mut r = router(9);
    let recorded = Arc::new(Recorded::default());
    r.set_candidate_sink(Box::new(RecordingSink(recorded.clone())));
    r.set_scripts_for_tests(&dir, &[]);
    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::default()
    };
    compose(&mut r, "qq", normal);

    let (_, _, frame) = key(&mut r, 0x5A, Some('z'), ctrl);
    assert_eq!(frame.notice.as_deref(), Some("hidden"));
    *recorded.showing.lock().unwrap() = true;
    let (_, _, frame) = key(&mut r, 0x5A, Some('z'), ctrl);
    assert_eq!(frame.notice.as_deref(), Some("showing"));
    *recorded.showing.lock().unwrap() = false;
    let (_, _, frame) = key(&mut r, 0x5A, Some('z'), ctrl);
    assert_eq!(frame.notice.as_deref(), Some("hidden"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ui_element_select_and_finalize_drive_the_composition() {
    let mut router = yunduo_router();
    compose(&mut router, "yun", KeyModifiers::default());
    let frame = router.self_drawn_frame();
    assert!(frame.candidates.items.len() >= 2, "至少要有两个候选");
    let expected = frame.candidates.items[1].text.clone();

    router.ui_element_select(1);
    let (frame, commit) = router.ui_element_finalize();
    assert_eq!(commit.as_deref(), Some(expected.as_str()));
    assert!(frame.is_empty(), "整段提交后帧应为空");
}

/// 反引号轮换：中英混合整句里的英文词也跟（Server 这侧的 `has_english_candidate`
/// 要认「整句候选里含 ASCII 字母」，否则反引号会被当成标点）。
/// 敲完最后一个字母**马上**按（整句还在停键延时里）也要能用：真机上就是这一步失灵。
#[test]
fn backtick_cycles_the_case_of_a_mixed_sentence() {
    let mut engine =
        Engine::new(Dictionary::parse("你的\tni de\t100\n电脑\tdian nao\t100\n").unwrap())
            .with_english(WordList::parse("CPU\tcpu\t3720\n").unwrap());
    engine.set_sentence_delay(Duration::from_secs(30));
    let mut router = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            ..Default::default()
        },
    );
    router.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    let normal = KeyModifiers::default();
    compose(&mut router, "nidediannaocpu", normal);
    // 不等 tick：整句还没补，反引号自己要把延时冲掉再查
    let (_, _, frame) = key(&mut router, 0xC0, Some('`'), normal);
    let texts: Vec<&str> = frame
        .candidates
        .items
        .iter()
        .map(|candidate| candidate.text.as_str())
        .collect();
    assert!(
        texts.iter().any(|text| text.contains("CPU")),
        "反引号应把整句里的 cpu 切成大写，实际 {texts:?}"
    );
}

/// 形码测试路由器：码表里 `abcd` 唯一、`wqvb` 有两个候选。
fn shape_router(unique: bool, fifth: bool, mixture: bool) -> Router {
    let table = cloudime_core::shape::Table::parse(
        "a\t工\t20\nabcd\t字\t20\nwqvb\t你好\t20\nwqvb\t您好\t10\n",
        4,
    )
    .0;
    let mut engine = Engine::new(Dictionary::parse("你好\tni hao\t100\n").unwrap());
    engine.set_shape(Some(table));
    engine.set_shape_mixture_input(mixture);
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            shape_unique_commit: unique,
            shape_fifth_key_commit: fifth,
            shape_mixture_input: mixture,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    r
}

/// 声笔飞天测试路由器：基础表 + 42 延迟顶 + 4 码 extended。
fn feitian_router(delayed: bool) -> Router {
    let options = cloudime_core::shape::TableOptions {
        alphabet: cloudime_core::shape::CodeAlphabet::new("abcdefghijklmnopqrstuvwxyz0123456789;'")
            .unwrap(),
        z_modes: false,
        wildcard: false,
        digits_as_code: true,
        name_plate: false,
        pinyin_v_mode_shortcuts: true,
        phrase_abbreviation: false,
        top_immediate: Vec::new(),
        top_delayed: delayed,
        extended_always: true,
        numeric_hints: false,
        filter_strength: 0,
        candidate_dedup: true,
        cangjie: false,
        cangjie_quick: false,
        cangjie_sentence: false,
    };
    let table = cloudime_core::shape::Table::parse_with_options(
        "d\t的\t10\nzr\t作\t20\nw\t为\t10\njsj\t计算机\t30\n",
        10,
        options,
    )
    .0;
    let mut engine = Engine::new(Dictionary::parse("你好\tni hao\t100\n").unwrap());
    engine.set_shape(Some(table));
    let (extended, problems) = cloudime_core::shape::ExtendedTable::parse(
        "jsjm\t计算机\t44\njsjm\t计算\t20\njsjm\t计算机系\t5\njsjm\t计算机科学与技术\t1\n",
    );
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape_extended(Some(extended));
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            shape_unique_commit: false,
            shape_fifth_key_commit: false,
            shape_mixture_input: false,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    r
}

/// 声笔飞单测试路由器：符号 / 数字编码、关闭 z 模式与通配；四码唯一 / 第五码顶字是五笔功能，不启用。
fn shengbi_router() -> Router {
    let options = cloudime_core::shape::TableOptions {
        alphabet: cloudime_core::shape::CodeAlphabet::new(
            "abcdefghijklmnopqrstuvwxyz';,./0123456789",
        )
        .unwrap(),
        z_modes: false,
        wildcard: false,
        digits_as_code: true,
        name_plate: false,
        pinyin_v_mode_shortcuts: true,
        phrase_abbreviation: false,
        top_immediate: vec![2, 3, 4],
        top_delayed: false,
        extended_always: false,
        numeric_hints: false,
        filter_strength: 0,
        candidate_dedup: true,
        cangjie: false,
        cangjie_quick: false,
        cangjie_sentence: false,
    };
    let table = cloudime_core::shape::Table::parse_with_options(
        "d\t的\t1\ny\t一\t1\nb'\t巴\t1\nb'a\t边缘\t1\nb,\t百\t1\nb,a\t报纸\t1\nb,aa\t班级\t1\n0\t零\t1\nz\t走\t1\nbe\t把\t100\nbm\t本\t90\ndy\t调\t80\ndye\t顶\t70\n",
        4,
        options,
    )
    .0;
    let mut engine = Engine::new(Dictionary::parse("你好\tni hao\t100\n").unwrap());
    engine.set_shape(Some(table));
    let (extended, problems) = cloudime_core::shape::ExtendedTable::parse(
        "cmwl\t魑魅魍魉\t5\njsjm\t计算机\t44\njsjm\t计算\t20\n",
    );
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape_extended(Some(extended));
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            shape_unique_commit: false,
            shape_fifth_key_commit: false,
            shape_mixture_input: false,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    r
}

#[test]
fn feitian_42_delayed_top_and_four_code_extended() {
    let normal = KeyModifiers::default();

    // 42 顶：zr 作，输入 w 不顶；再输入 o 顶 作，留下 wo
    let mut r = feitian_router(true);
    for c in "zrw".chars() {
        let (_, commit, _) = key(&mut r, c as u32, Some(c), normal);
        assert_eq!(commit, None, "{c}");
    }
    assert_eq!(r.engine.composition().text(), "zrw");
    let (_, commit, _) = key(&mut r, 0x4F, Some('o'), normal);
    assert_eq!(commit.as_deref(), Some("作"));
    assert_eq!(r.engine.composition().text(), "wo");

    // 四码 extended：jsjm 出计算机
    let mut r = feitian_router(false);
    for c in "jsjm".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    assert!(
        r.engine
            .query()
            .unwrap()
            .candidates
            .items
            .iter()
            .any(|candidate| candidate.text == "计算机")
    );
    let (_, commit, _) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("计算机"));
}

#[test]
fn feitian_uppercase_filters_four_and_multi_char_phrases() {
    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };

    // sssS：第四码大写，只留 4 字词
    let mut r = feitian_router(false);
    for (key_code, c, modifiers) in [
        (0x4A, 'j', normal),
        (0x53, 's', normal),
        (0x4A, 'j', normal),
        (0x4D, 'M', shift),
    ] {
        key(&mut r, key_code, Some(c), modifiers);
    }
    assert_eq!(
        r.engine.query().unwrap().candidates.items[0].text,
        "计算机系"
    );

    // ssSs：第三码大写，只留 5 字及以上
    let mut r = feitian_router(false);
    for (key_code, c, modifiers) in [
        (0x4A, 'j', normal),
        (0x53, 's', normal),
        (0x4A, 'J', shift),
        (0x4D, 'm', normal),
    ] {
        key(&mut r, key_code, Some(c), modifiers);
    }
    assert_eq!(
        r.engine.query().unwrap().candidates.items[0].text,
        "计算机科学与技术"
    );
}

#[test]
fn shengbi_two_and_three_code_top_on_next_consonant() {
    let normal = KeyModifiers::default();

    // 二码：be → 把，按 d 顶上屏，d 成为新一段编码
    let mut r = shengbi_router();
    for c in "be".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    assert_eq!(r.engine.composition().text(), "be");
    assert_eq!(r.engine.query().unwrap().candidates.items[0].text, "把");
    let (_, commit, _) = key(&mut r, 0x44, Some('d'), normal);
    assert_eq!(commit.as_deref(), Some("把"));
    assert_eq!(r.engine.composition().text(), "d");

    // 三码：dye → 顶，按 s 顶上屏
    let mut r = shengbi_router();
    for c in "dye".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    assert_eq!(r.engine.composition().text(), "dye");
    let (_, commit, _) = key(&mut r, 0x53, Some('s'), normal);
    assert_eq!(commit.as_deref(), Some("顶"));
    assert_eq!(r.engine.composition().text(), "s");
}

#[test]
fn shengbi_uppercase_code_does_not_trigger_top() {
    let mut r = shengbi_router();
    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };
    key(&mut r, 0x42, Some('b'), normal);
    key(&mut r, 0x45, Some('E'), shift);
    let (_, commit, _) = key(&mut r, 0x44, Some('d'), normal);
    assert_eq!(commit, None, "大写第二码是词组入口，不顶屏");
    assert_eq!(r.engine.composition().text(), "bed");
}

#[test]
fn shengbi_uppercase_codes_offer_extended_phrases() {
    let mut r = shengbi_router();
    let normal = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };
    // 第二码大写：4 字及以上
    for (key_code, c, modifiers) in [
        (0x43, 'c', normal),
        (0x4d, 'M', shift),
        (0x57, 'w', normal),
        (0x4c, 'l', normal),
    ] {
        key(&mut r, key_code, Some(c), modifiers);
    }
    assert_eq!(
        r.engine.query().unwrap().candidates.items[0].text,
        "魑魅魍魉"
    );
    let (_, commit, _) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("魑魅魍魉"));

    // 第三码大写：2–3 字
    let mut r = shengbi_router();
    for (key_code, c, modifiers) in [
        (0x4a, 'j', normal),
        (0x53, 's', normal),
        (0x4a, 'J', shift),
        (0x4d, 'm', normal),
    ] {
        key(&mut r, key_code, Some(c), modifiers);
    }
    assert_eq!(r.engine.query().unwrap().candidates.items[0].text, "计算机");
    let (_, commit, _) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("计算机"));
}

#[test]
fn shengbi_symbols_and_digits_are_code_keys() {
    let normal = KeyModifiers::default();
    let mut r = shengbi_router();
    for c in "b'a".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    assert_eq!(r.engine.composition().text(), "b'a");
    assert_eq!(
        r.engine
            .query()
            .unwrap()
            .candidates
            .items
            .first()
            .map(|c| c.text.as_str()),
        Some("边缘")
    );
    let (_, commit, _) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("边缘"));

    // 数字起一段编码，继续按数字仍然进编码，不当选词键
    let mut r = shengbi_router();
    let (_, commit, frame) = key(&mut r, 0x30, Some('0'), normal);
    assert_eq!(commit, None);
    assert_eq!(r.engine.composition().text(), "0");
    assert_eq!(
        frame.candidates.items.first().map(|c| c.text.as_str()),
        Some("零")
    );
    let (_, commit, _) = key(&mut r, 0x31, Some('1'), normal);
    assert_eq!(commit, None, "第二个数字不该选候选");
    assert_eq!(r.engine.composition().text(), "01");
}

#[test]
fn slash_toggles_wubi_character_input_without_level_one_or_phrases() {
    let normal = KeyModifiers::default();
    let mut r = wubi_character_router();
    compose(&mut r, "f", normal);
    let first = r.engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(first.text, "发");
    assert_eq!(
        first.auxiliary.as_deref(),
        Some("①"),
        "普通五笔单键有一级简码"
    );
    let (outcome, commit, _) = key(&mut r, 0xBF, Some('/'), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None);
    assert!(r.engine.character_input(), "五笔按 / 打开逐字输入模式");
    let items = r.engine.query().unwrap().candidates.items;
    assert!(
        items.iter().all(|candidate| {
            candidate.text.chars().count() == 1 && candidate.auxiliary.as_deref() != Some("①")
        }),
        "逐字输入模式禁用一级简码和多字词：{items:?}"
    );

    // 再按一次退出，恢复普通五笔（一级简码回来）。
    key(&mut r, 0xBF, Some('/'), normal);
    assert!(!r.engine.character_input());
    let first = r.engine.query().unwrap().candidates.items[0].clone();
    assert_eq!(first.auxiliary.as_deref(), Some("①"));

    // 声笔虽然同属形码，不走五笔的逐字输入模式。
    let mut shengbi = shengbi_router();
    shengbi.config.character_input = true;
    compose(&mut shengbi, "be", normal);
    key(&mut shengbi, 0xBF, Some('/'), normal);
    assert!(!shengbi.engine.character_input(), "声笔不支持逐字输入");
}

#[test]
fn wubi_character_input_selects_one_character_per_space() {
    let normal = KeyModifiers::default();
    let mut r = wubi_character_router();
    compose(&mut r, "f", normal);
    key(&mut r, 0xBF, Some('/'), normal);
    assert!(r.engine.character_input());
    compose(&mut r, "cu;msu;", normal);
    assert_eq!(r.engine.composition().scope(), "fcu;msu;");

    let (outcome, commit, frame) = key_down(&mut r, 0x20, Some(' '), normal);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit, None, "还有 msu 没选");
    assert_eq!(r.engine.composition().selected_text(), "云");
    assert_eq!(r.engine.composition().scope(), "msu;");
    assert_eq!(
        frame.candidates.items[0].text, "朵",
        "空格选中云后进入下一字"
    );
    let (_, commit, _) = key_down(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("云朵"));
    assert!(!r.engine.character_input(), "整段选完自动关闭逐字输入模式");

    // 满 4 码自动分段：abcdfcu; → 天 + 云。
    let mut r = wubi_character_router();
    compose(&mut r, "a", normal);
    key(&mut r, 0xBF, Some('/'), normal);
    compose(&mut r, "bcdfcu;", normal);
    assert_eq!(r.engine.composition().scope(), "abcdfcu;");
    assert_eq!(r.engine.query().unwrap().candidates.items[0].text, "天");
    let (_, commit, _) = key_down(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit, None);
    assert_eq!(r.engine.composition().selected_text(), "天");
    assert_eq!(r.engine.composition().scope(), "fcu;");
    assert_eq!(r.engine.query().unwrap().candidates.items[0].text, "云");
    let (_, commit, _) = key_down(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("天云"));

    // 单引号手动分段：fcu'abcd → 云 + 天。
    let mut r = wubi_character_router();
    compose(&mut r, "f", normal);
    key(&mut r, 0xBF, Some('/'), normal);
    compose(&mut r, "cu'abcd", normal);
    assert_eq!(r.engine.composition().scope(), "fcu'abcd");
    assert_eq!(r.engine.query().unwrap().candidates.items[0].text, "云");
    let (_, commit, _) = key_down(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit, None);
    assert_eq!(r.engine.composition().scope(), "abcd");
    assert_eq!(r.engine.query().unwrap().candidates.items[0].text, "天");
    let (_, commit, _) = key_down(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("云天"));
}

#[test]
fn shengbi_ctrl_digit_selects_and_commits_candidates() {
    let normal = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..normal
    };
    // 普通数字进编码；Ctrl+1 选中首位候选并上屏，不是杀词。
    let mut r = shengbi_router();
    for c in "be".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    let (outcome, commit, frame) = key(&mut r, 0x31, Some('\u{1}'), ctrl);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("把"));
    assert!(frame.notice.is_none(), "声笔 Ctrl+数字 不做杀词提示");
    assert!(!r.composing());

    // dy 的前两位是「调 / 顶」，Ctrl+2 选择第二位并上屏。
    let mut r = shengbi_router();
    for c in "dy".chars() {
        key(&mut r, c as u32, Some(c), normal);
    }
    let candidates: Vec<String> = r
        .engine
        .query()
        .unwrap()
        .candidates
        .items
        .iter()
        .map(|candidate| candidate.text.clone())
        .collect();
    assert_eq!(&candidates[..2], ["调", "顶"]);
    let (outcome, commit, frame) = key(&mut r, 0x32, Some('\u{2}'), ctrl);
    assert_eq!(outcome, KeyOutcome::Consumed);
    assert_eq!(commit.as_deref(), Some("顶"));
    assert!(frame.notice.is_none());
    assert!(!r.composing());
}

#[test]
fn shengbi_punctuation_keys_start_composition() {
    let normal = KeyModifiers::default();
    for c in [';', ',', '.', '/'] {
        let mut r = shengbi_router();
        let (_, commit, _) = key(&mut r, c as u32, Some(c), normal);
        assert_eq!(commit, None, "`{c}` 不该当标点直接上屏");
        assert_eq!(r.engine.composition().text(), c.to_string());
    }
}

#[test]
fn shengbi_prompt_previews_the_next_stroke() {
    let normal = KeyModifiers::default();
    let options = cloudime_core::shape::TableOptions {
        alphabet: cloudime_core::shape::CodeAlphabet::new("abcdefghijklmnopqrstuvwxyz").unwrap(),
        z_modes: false,
        wildcard: false,
        digits_as_code: false,
        name_plate: false,
        pinyin_v_mode_shortcuts: false,
        phrase_abbreviation: false,
        top_immediate: Vec::new(),
        top_delayed: false,
        extended_always: false,
        numeric_hints: false,
        filter_strength: 0,
        candidate_dedup: true,
        cangjie: false,
        cangjie_quick: false,
        cangjie_sentence: false,
    };
    let table = cloudime_core::shape::Table::parse_with_options(
        "s\t是\t100\nse\t事\t50\nsi\t十\t40\nsu\t书\t30\nso\t手\t20\nsa\t水\t10\n",
        4,
        options,
    )
    .0;
    let mut engine = Engine::new(Dictionary::default());
    engine.set_shape(Some(table));
    let (hints, problems) = cloudime_core::shape::HintTable::parse("是\ts\n");
    assert!(problems.is_empty(), "{problems:?}");
    engine.set_shape_hints(Some(hints));
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            shape_unique_commit: false,
            shape_fifth_key_commit: false,
            shape_mixture_input: false,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });

    let (_, _, frame) = key(&mut r, 0x53, Some('s'), normal);
    let prompted = frame
        .candidates
        .items
        .iter()
        .any(|candidate| candidate.text == "事" && candidate.reading.as_deref() == Some("e"));
    assert!(prompted, "输入 s 时提示按 e 会出「事」");
    // 提示只是预览：按 e 仍进编码，查 `se` 得到同一个字。
    key(&mut r, 0x45, Some('e'), normal);
    assert_eq!(r.engine.composition().text(), "se");
    let (_, commit, _) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("事"));
}

#[test]
fn shengbi_semicolon_combines_two_one_char_codes() {
    let normal = KeyModifiers::default();
    let options = cloudime_core::shape::TableOptions {
        alphabet: cloudime_core::shape::CodeAlphabet::new("abcdefghijklmnopqrstuvwxyz").unwrap(),
        z_modes: false,
        wildcard: false,
        digits_as_code: false,
        name_plate: false,
        pinyin_v_mode_shortcuts: false,
        phrase_abbreviation: false,
        top_immediate: Vec::new(),
        top_delayed: false,
        extended_always: false,
        numeric_hints: false,
        filter_strength: 0,
        candidate_dedup: true,
        cangjie: false,
        cangjie_quick: false,
        cangjie_sentence: false,
    };
    let table = cloudime_core::shape::Table::parse_with_options(
        "g\t个\t100\nr\t人\t90\nwm\t我们\t80\nd\t的\t70\ny\t一\t60\n",
        4,
        options,
    )
    .0;
    let mut engine = Engine::new(Dictionary::default());
    engine.set_shape(Some(table));
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            shape_unique_commit: false,
            shape_fifth_key_commit: false,
            shape_mixture_input: false,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });

    compose(&mut r, "gr", normal);
    let (_, commit, _) = key(&mut r, 0x3B, Some(';'), normal);
    assert_eq!(commit.as_deref(), Some("个人"));

    // `wmd` + Tab：二简词 + 一简字
    compose(&mut r, "wmd", normal);
    let (_, commit, _) = key(&mut r, codes::TAB, None, normal);
    assert_eq!(commit.as_deref(), Some("我们的"));
}

#[test]
fn shengbi_z_is_a_code_key_not_z_mode() {
    let normal = KeyModifiers::default();
    let mut r = shengbi_router();
    key(&mut r, 0x5a, Some('z'), normal);
    assert_eq!(r.engine.composition().text(), "z");
    assert!(!r.engine.shape_z_mode());
    let (_, _, frame) = key(&mut r, 0x59, Some('y'), normal);
    assert_eq!(r.engine.composition().text(), "zy");
    assert!(
        frame
            .candidates
            .items
            .iter()
            .all(|candidate| candidate.kind != CandidateKind::English),
        "声笔的 z 不进临时拼音"
    );
}

#[test]
fn wubi_digits_still_select_candidates() {
    let normal = KeyModifiers::default();
    let mut r = shape_router(false, false, false);
    for (key_code, c) in [(0x57, 'w'), (0x51, 'q'), (0x56, 'v'), (0x42, 'b')] {
        key(&mut r, key_code, Some(c), normal);
    }
    let (_, commit, _) = key(&mut r, 0x31, Some('1'), normal);
    assert_eq!(commit.as_deref(), Some("你好"), "五笔数字仍然选词");
}

#[test]
fn shape_four_code_unique_commits_automatically() {
    let mut r = shape_router(true, false, false);
    let normal = KeyModifiers::default();
    key(&mut r, 0x41, Some('a'), normal);
    key(&mut r, 0x42, Some('b'), normal);
    key(&mut r, 0x43, Some('c'), normal);
    let (_, commit, _) = key(&mut r, 0x44, Some('d'), normal);
    assert_eq!(commit.as_deref(), Some("字"));
    assert!(!r.composing(), "自动上屏后组句清空");

    // 两个候选时不自动上屏
    let mut r = shape_router(true, false, false);
    for (key_code, c) in [(0x57, 'w'), (0x51, 'q'), (0x56, 'v'), (0x42, 'b')] {
        key(&mut r, key_code, Some(c), normal);
    }
    assert_eq!(r.engine.composition().text(), "wqvb");
}

#[test]
fn shape_fifth_key_tops_the_previous_code() {
    let mut r = shape_router(true, true, false);
    let normal = KeyModifiers::default();
    for (key_code, c) in [(0x57, 'w'), (0x51, 'q'), (0x56, 'v'), (0x42, 'b')] {
        key(&mut r, key_code, Some(c), normal);
    }
    let (_, commit, frame) = key(&mut r, 0x41, Some('a'), normal);
    assert_eq!(commit.as_deref(), Some("你好"), "第五码顶掉四码首选");
    assert_eq!(r.engine.composition().text(), "a", "第五码变成新一段编码");
    assert_eq!(
        frame.candidates.items.first().map(|c| c.text.as_str()),
        Some("工"),
        "新一段编码立刻出候选"
    );
}

#[test]
fn shape_v_mode_ignores_unique_and_fifth_commit() {
    let hotkey = KeyModifiers {
        ctrl: true,
        alt: true,
        ..KeyModifiers::default()
    };
    let normal = KeyModifiers::default();
    let mut r = shape_router(true, true, false);
    key(&mut r, 0x56, Some('\u{16}'), hotkey);
    assert!(r.engine.expression_mode(), "五笔也能 Ctrl+Alt+V 进 v 模式");

    // v 模式下 v + abcd = 5 个字母：既不因四码唯一自动上屏，也不在第五码顶字
    for (key_code, c) in [(0x41, 'a'), (0x42, 'b'), (0x43, 'c'), (0x44, 'd')] {
        let (_, commit, _) = key(&mut r, key_code, Some(c), normal);
        assert_eq!(commit, None, "v 模式不自动上屏：{c}");
    }
    assert_eq!(r.engine.composition().text(), "vabcd");
    let (_, commit, _) = key(&mut r, 0x45, Some('e'), normal);
    assert_eq!(commit, None, "v 模式不顶字");
    assert_eq!(r.engine.composition().text(), "vabcde");
}

#[test]
fn shape_fifth_key_is_skipped_with_english_mixed_input() {
    let mut r = shape_router(true, true, true);
    let normal = KeyModifiers::default();
    for (key_code, c) in [(0x57, 'w'), (0x51, 'q'), (0x56, 'v'), (0x42, 'b')] {
        key(&mut r, key_code, Some(c), normal);
    }
    let (_, commit, _) = key(&mut r, 0x41, Some('a'), normal);
    assert_eq!(commit, None, "英文混输开着时不顶字");
    assert_eq!(r.engine.composition().text(), "wqvba");
}

#[test]
fn v_mode_script_candidates_are_installed_on_startup() {
    let root = std::env::temp_dir().join(format!(
        "cloudime-server-v-mode-script-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let scripts = root.join("Scripts");
    write_script(
        &scripts,
        "unit.lua",
        "cloudime.script{ api = 2, trigger_condition = 'manual', timeout = 100, sync = true, handover = 'return', on_error = false }\n\
         cloudime.v_mode.register('unit', { { text = '米', display = '米 (m)' }, { text = '千米', priority = 10 } })\n",
    )
    .unwrap();

    let engine = Engine::new(Dictionary::parse("你\tni\t100\n").unwrap());
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            scripts_dir: Some(scripts),
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    let normal = KeyModifiers::default();
    let mut frame = None;
    for c in "vunit".chars() {
        let (_, commit, result) = key(&mut r, c as u32, Some(c), normal);
        assert_eq!(commit, None);
        frame = Some(result);
    }
    let frame = frame.unwrap();
    let texts: Vec<&str> = frame
        .candidates
        .items
        .iter()
        .map(|candidate| candidate.text.as_str())
        .collect();
    assert_eq!(
        texts,
        ["千米", "米"],
        "脚本候选按 priority 排，且已装进 Engine"
    );
    let _ = std::fs::remove_dir_all(root);
}

/// 仓颉五代测试路由器：多码保留、有 z 模式 / 无通配、无五笔自动上屏。
fn cangjie_router() -> Router {
    let options = cloudime_core::shape::TableOptions {
        alphabet: cloudime_core::shape::CodeAlphabet::new("abcdefghijklmnopqrstuvwxyz").unwrap(),
        z_modes: true,
        wildcard: false,
        digits_as_code: false,
        name_plate: false,
        pinyin_v_mode_shortcuts: false,
        phrase_abbreviation: false,
        top_immediate: Vec::new(),
        top_delayed: false,
        extended_always: false,
        numeric_hints: false,
        filter_strength: 0,
        candidate_dedup: false,
        cangjie: true,
        cangjie_quick: false,
        cangjie_sentence: true,
    };
    let (table, problems) = cloudime_core::shape::Table::parse_with_options(
        "abcd\t日\t1\nefgh\t月\t1\nefgi\t月\t1\nijkl\t山\t1\nmmi\t云\t1\n",
        5,
        options,
    );
    assert!(problems.is_empty(), "{problems:?}");
    let mut engine = Engine::new(Dictionary::parse("云\tyun\t100\n").unwrap());
    engine.set_shape(Some(table));
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            input_scheme: cloudime_platform::InputScheme::ShapeCode,
            shape_unique_commit: false,
            shape_fifth_key_commit: false,
            shape_mixture_input: false,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    r
}

#[test]
fn cangjie_keys_keep_duplicate_codes_and_sentence_fallback() {
    let normal = KeyModifiers::default();
    let mut r = cangjie_router();
    compose(&mut r, "ef", normal);
    let frame = r.engine.query().unwrap().candidates.items;
    let months: Vec<&str> = frame
        .iter()
        .filter(|candidate| candidate.text == "月")
        .map(|candidate| candidate.text.as_str())
        .collect();
    assert_eq!(months, ["月", "月"], "同字多码不按文字去重");
    key(&mut r, 0x20, Some(' '), normal);
    assert!(!r.composing());

    let mut r = cangjie_router();
    compose(&mut r, "abcdijkl", normal);
    let frame = r.engine.query().unwrap();
    assert_eq!(frame.candidates.items[0].text, "日山");
    let (_, commit, _) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("日山"));
    assert!(!r.composing());
}

#[test]
fn cangjie_z_enters_z_mode_and_runs_pinyin() {
    let normal = KeyModifiers::default();
    let mut r = cangjie_router();
    let (_, commit, _) = key(&mut r, 0x5A, Some('z'), normal);
    assert_eq!(commit, None);
    assert!(r.engine.shape_z_mode());
    assert_eq!(r.engine.composition().text(), "z");
    compose(&mut r, "yun", normal);
    let query = r.engine.query().unwrap();
    let candidate = query
        .candidates
        .items
        .iter()
        .find(|candidate| candidate.text == "云")
        .expect("拼音引擎出 云");
    assert_eq!(candidate.auxiliary.as_deref(), Some("mmi"), "标仓颉完整码");
    let (_, commit, _) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("云"));
    assert!(!r.composing());
}

/// 仓颉速成测试路由器：单码分隔符、短语表与组句。
fn quick_cangjie_router() -> Router {
    let options = cloudime_core::shape::TableOptions {
        alphabet: cloudime_core::shape::CodeAlphabet::new("abcdefghijklmnopqrstuvwxyz';").unwrap(),
        z_modes: true,
        wildcard: false,
        digits_as_code: false,
        name_plate: false,
        pinyin_v_mode_shortcuts: false,
        phrase_abbreviation: false,
        top_immediate: Vec::new(),
        top_delayed: false,
        extended_always: false,
        numeric_hints: false,
        filter_strength: 0,
        candidate_dedup: true,
        cangjie: true,
        cangjie_quick: true,
        cangjie_sentence: true,
    };
    let (table, problems) = cloudime_core::shape::Table::parse_with_options(
        "a\t日\t100\nb\t月\t100\nl\t中\t100\nwi\t国\t100\nl'wi\t中国\t80\n",
        10,
        options,
    );
    assert!(problems.is_empty(), "{problems:?}");
    let mut engine = Engine::new(Dictionary::default());
    engine.set_shape(Some(table));
    let mut r = Router::new(
        engine,
        RouterConfig {
            page_size: 9,
            input_scheme: cloudime_platform::InputScheme::ShapeCode,
            shape_unique_commit: false,
            shape_fifth_key_commit: false,
            shape_mixture_input: false,
            ..Default::default()
        },
    );
    r.handle(ClientMessage::OpenSession {
        session: SessionId(1),
        app: None,
        protocol: PROTOCOL_VERSION,
    });
    r
}

#[test]
fn quick_cangjie_accepts_semicolon_and_apostrophe_separators() {
    let normal = KeyModifiers::default();
    let mut r = quick_cangjie_router();
    compose(&mut r, "l", normal);
    let (_, commit, _) = key(&mut r, 0xBA, Some(';'), normal);
    assert_eq!(commit, None);
    assert_eq!(r.engine.composition().text(), "l;");
    compose(&mut r, "wi", normal);
    assert_eq!(r.engine.composition().text(), "l;wi");
    assert_eq!(r.engine.query().unwrap().candidates.items[0].text, "中国");
    let (_, commit, _) = key(&mut r, 0x20, Some(' '), normal);
    assert_eq!(commit.as_deref(), Some("中国"));
    assert!(!r.composing());

    let mut r = quick_cangjie_router();
    compose(&mut r, "a", normal);
    let (_, commit, _) = key(&mut r, 0xDE, Some('\''), normal);
    assert_eq!(commit, None);
    compose(&mut r, "b", normal);
    assert_eq!(r.engine.composition().text(), "a'b");
    assert_eq!(r.engine.query().unwrap().candidates.items[0].text, "日月");
}
