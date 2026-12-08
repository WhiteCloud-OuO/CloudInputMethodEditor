use super::*;

#[test]
fn backspace_removes_a_whole_grapheme() {
    let mut editor = Editor::new("a👨‍👩‍👧‍👦e\u{301}");
    assert!(editor.backspace());
    assert_eq!(editor.text(), "a👨‍👩‍👧‍👦");
    assert!(editor.backspace());
    assert_eq!(editor.text(), "a");
}

#[test]
fn insert_replaces_the_selection() {
    let mut editor = Editor::new("hello world");
    editor.set_cursor(Cursor::span(6, 11));
    assert!(editor.insert("there"));
    assert_eq!(editor.text(), "hello there");
    assert_eq!(editor.cursor(), Cursor::at(11));
}

#[test]
fn indent_paragraphs_indents_only_the_caret_paragraph() {
    let mut editor = Editor::new("one\ntwo\nthree");
    editor.set_cursor(Cursor::at(5));
    assert!(editor.indent_paragraphs(false));
    assert_eq!(editor.text(), "one\n\ttwo\nthree");
    assert_eq!(editor.cursor().caret, 6);
}

#[test]
fn indent_paragraphs_indents_every_selected_paragraph() {
    let mut editor = Editor::new("one\ntwo\nthree");
    editor.set_cursor(Cursor::span(0, 7));
    assert!(editor.indent_paragraphs(false));
    assert_eq!(editor.text(), "\tone\n\ttwo\nthree");
    // 选区仍覆盖原来的两段，并包含新插入的缩进。
    assert_eq!(editor.cursor().selection(), 1..9);
}

#[test]
fn outdent_removes_a_tab_or_up_to_four_spaces() {
    let mut editor = Editor::new("\tone\n    two\n  three\nfour");
    editor.set_cursor(Cursor::span(0, editor.text().len()));
    assert!(editor.indent_paragraphs(true));
    assert_eq!(editor.text(), "one\ntwo\nthree\nfour");

    let mut editor = Editor::new("no indent");
    assert!(!editor.indent_paragraphs(true));
    assert_eq!(editor.text(), "no indent");
}

#[test]
fn indent_paragraphs_is_one_undo_step() {
    let mut editor = Editor::new("one\ntwo");
    editor.set_cursor(Cursor::span(0, 7));
    assert!(editor.indent_paragraphs(false));
    assert_eq!(editor.text(), "\tone\n\ttwo");
    assert!(editor.undo());
    assert_eq!(editor.text(), "one\ntwo");
}

#[test]
fn word_movement_and_selection() {
    let text = "one two three";
    assert_eq!(next_word(text, 0), 3);
    assert_eq!(next_word(text, 3), 7);
    assert_eq!(prev_word(text, 13), 8);
    assert_eq!(word_at(text, 9), 8..13);

    let mut editor = Editor::new(text);
    editor.set_cursor(Cursor::at(0));
    editor.move_horizontal(true, true, false);
    assert_eq!(editor.cursor().caret, 3);
    editor.move_horizontal(true, true, true);
    assert_eq!(editor.cursor().selection(), 3..7);
}

#[test]
fn word_delete_removes_whole_words() {
    let mut editor = Editor::new("one two three");
    editor.set_cursor(Cursor::at(13));
    assert!(editor.delete_word_left());
    assert_eq!(editor.text(), "one two ");
    editor.set_cursor(Cursor::at(4));
    assert!(editor.delete_word_right());
    assert_eq!(editor.text(), "one ");

    // 有选区时按普通删除处理，不额外吞一个词。
    let mut editor = Editor::new("alpha beta");
    editor.set_cursor(Cursor::span(2, 4));
    assert!(editor.delete_word_left());
    assert_eq!(editor.text(), "ala beta");
}

#[test]
fn integer_range_rejects_non_digits_and_out_of_range() {
    let mut editor = Editor::new("255").integer_range(Some((0, 255)));
    assert_eq!(editor.text(), "255");
    assert!(!editor.insert("9"), "超过上限的输入应被拒绝");
    assert_eq!(editor.text(), "255");
    assert!(editor.backspace());
    assert!(editor.backspace());
    assert!(editor.insert("9"));
    assert_eq!(editor.text(), "29");
    assert!(!editor.insert("a"));
    assert!(!editor.set_text("999"));
    assert!(editor.set_text(""));
    assert!(editor.set_text("0"));
    assert!(!editor.set_text("256"));
}

#[test]
fn read_only_blocks_edits_but_allows_selection() {
    let mut editor = Editor::new("hello").read_only(true);
    assert!(!editor.insert("x"));
    assert!(!editor.backspace());
    assert!(!editor.delete());
    assert_eq!(editor.cut(), None);
    editor.select_all();
    assert_eq!(editor.copy(), Some("hello"));
    assert_eq!(editor.text(), "hello");
}

#[test]
fn external_text_clamps_the_cursor() {
    let mut editor = Editor::new("abcdef");
    editor.set_cursor(Cursor::at(5));
    assert!(editor.set_text("abc"));
    assert_eq!(editor.cursor().caret, 3);
    assert!(!editor.set_text("abc"));
}

#[test]
fn preedit_is_not_text_until_committed() {
    let mut editor = Editor::new("ab");
    editor.set_cursor(Cursor::at(1));
    editor.set_preedit("nihao", Some((5, 5)));
    assert_eq!(editor.text(), "ab");
    assert_eq!(editor.preedit().map(|p| p.text.as_str()), Some("nihao"));
    assert!(editor.commit_preedit());
    assert_eq!(editor.text(), "anihaob");
    assert_eq!(editor.preedit(), None);

    editor.set_preedit("x", None);
    assert!(editor.cancel_preedit());
    assert_eq!(editor.text(), "anihaob");
}

#[test]
fn preedit_commit_replaces_the_selection() {
    let mut editor = Editor::new("hello");
    editor.set_cursor(Cursor::span(0, 5));
    editor.set_preedit("你好", None);
    assert!(editor.commit_preedit());
    assert_eq!(editor.text(), "你好");
}

#[test]
fn max_length_counts_graphemes() {
    let mut editor = Editor::new("ab").max_length(Some(3));
    assert!(editor.insert("c"));
    assert!(!editor.insert("d"));
    assert_eq!(editor.text(), "abc");

    let mut editor = Editor::new("")
        .text_type(TextType::RichText)
        .max_length(Some(2));
    assert!(editor.insert("👨‍👩‍👧‍👦x"));
    assert_eq!(editor.text(), "👨‍👩‍👧‍👦x");
}

#[test]
fn numeric_text_allows_sign_and_one_decimal_point() {
    let mut editor = Editor::new("").text_type(TextType::NumericText);
    assert!(!editor.insert("a1b2"), "整段不合法就拒绝，不再过滤");
    assert_eq!(editor.text(), "");
    assert!(editor.insert("12"));
    assert!(editor.insert("."));
    assert!(editor.insert("5"));
    assert!(!editor.insert("."), "不能有两个小数点");
    assert!(!editor.insert("a"));
    assert_eq!(editor.text(), "12.5");

    // 负号只能在最前面。
    let mut editor = Editor::new("1").text_type(TextType::NumericText);
    assert!(!editor.insert("-"));
    assert!(editor.insert("2"));

    let mut editor = Editor::new("").text_type(TextType::NumericText);
    assert!(editor.insert("-"));
    assert!(editor.insert("0"));
    assert!(editor.insert("."));
    assert!(editor.insert("5"));
    assert_eq!(editor.text(), "-0.5");

    // 粘贴按整段校验，非法时保持原文本。
    assert!(!editor.paste("2.3.4"));
    assert_eq!(editor.text(), "-0.5");
    assert!(editor.paste("7"));
    assert_eq!(editor.text(), "-0.57");
}

#[test]
fn numeric_text_validates_external_text() {
    let mut editor = Editor::new("12").text_type(TextType::NumericText);
    assert!(!editor.set_text("abc"));
    assert_eq!(editor.text(), "12");
    assert!(editor.set_text(" 4.5 "));
    assert_eq!(editor.text(), "4.5");
    assert!(!editor.set_text("1.2.3"));
    assert_eq!(editor.text(), "4.5");

    // 初始文本非法时清空。
    assert_eq!(
        Editor::new("abc").text_type(TextType::NumericText).text(),
        ""
    );
    assert_eq!(
        Editor::new("-2.5").text_type(TextType::NumericText).text(),
        "-2.5"
    );
}

#[test]
fn pure_text_accepts_chinese_but_rejects_emoji() {
    let mut editor = Editor::new("").text_type(TextType::PureText);
    assert!(editor.insert("中文"));
    assert!(editor.insert("abc"));
    assert!(editor.insert("-+*/"));
    assert!(!editor.insert("😀"), "纯文本不接受 emoji");
    assert_eq!(editor.text(), "中文abc-+*/");
    assert!(!editor.set_text("x😀"));
    assert_eq!(editor.text(), "中文abc-+*/");
}

#[test]
fn rich_text_accepts_emoji() {
    let mut editor = Editor::new("").text_type(TextType::RichText);
    assert!(editor.insert("😀"));
    assert!(editor.insert("中文"));
    assert_eq!(editor.text(), "😀中文");
}

#[test]
fn password_hides_each_grapheme() {
    let editor = Editor::new("ab+-").text_type(TextType::PasswordText);
    assert_eq!(editor.display_text(), "****");
}

#[test]
fn password_only_accepts_ascii_letters_digits_and_punctuation() {
    let mut editor = Editor::new("").text_type(TextType::PasswordText);
    assert!(editor.insert("abcXYZ0123-_.!"));
    assert!(!editor.insert("中"), "密码不接受中文");
    assert!(!editor.insert(" "), "密码不接受空格");
    assert!(!editor.insert("，"), "密码不接受全角标点");
    assert!(!editor.insert("😀"), "密码不接受 emoji");
    assert_eq!(editor.text(), "abcXYZ0123-_.!");
}

#[test]
fn password_blocks_copy_cut_and_paste() {
    let mut editor = Editor::new("abc").text_type(TextType::PasswordText);
    editor.set_cursor(Cursor::span(0, 2));
    assert_eq!(editor.copy(), None);
    assert_eq!(editor.cut(), None);
    assert_eq!(editor.text(), "abc");
    assert!(!editor.paste("xy"));
    assert_eq!(editor.text(), "abc");
}

#[test]
fn cut_copy_and_paste() {
    let mut editor = Editor::new("hello");
    editor.set_cursor(Cursor::span(0, 2));
    assert_eq!(editor.copy(), Some("he"));
    assert_eq!(editor.cut().as_deref(), Some("he"));
    assert_eq!(editor.text(), "llo");
    assert!(editor.paste("he"));
    assert_eq!(editor.text(), "hello");
}

#[test]
fn undo_coalesces_consecutive_typing() {
    let mut editor = Editor::new("");
    editor.insert("a");
    editor.insert("b");
    editor.insert("c");
    assert_eq!(editor.text(), "abc");
    assert!(editor.undo());
    assert_eq!(editor.text(), "");
    assert_eq!(editor.cursor().caret, 0);
    assert!(editor.redo());
    assert_eq!(editor.text(), "abc");
}

#[test]
fn cursor_movement_starts_a_new_undo_step() {
    let mut editor = Editor::new("");
    editor.insert("ab");
    editor.move_horizontal(false, false, false);
    editor.insert("c");
    assert_eq!(editor.text(), "acb");
    editor.undo();
    assert_eq!(editor.text(), "ab");
    editor.undo();
    assert_eq!(editor.text(), "");
}

#[test]
fn undo_restores_deleted_and_cut_text() {
    let mut editor = Editor::new("hello world");
    editor.backspace();
    editor.backspace();
    assert_eq!(editor.text(), "hello wor");
    editor.undo();
    assert_eq!(editor.text(), "hello world");

    editor.set_cursor(Cursor::span(0, 5));
    editor.cut();
    assert_eq!(editor.text(), " world");
    editor.undo();
    assert_eq!(editor.text(), "hello world");
    assert_eq!(editor.cursor().selection(), 0..5);
}

#[test]
fn external_text_clears_history() {
    let mut editor = Editor::new("");
    editor.insert("a");
    assert!(editor.can_undo());
    assert!(editor.set_text("xyz"));
    assert!(!editor.can_undo());
    assert!(!editor.can_redo());
}

#[test]
fn read_only_blocks_undo_and_redo() {
    let mut editor = Editor::new("");
    editor.insert("a");
    editor.set_read_only(true);
    assert!(!editor.undo());
    editor.set_read_only(false);
    assert!(editor.undo());
}
