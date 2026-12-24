//! 候选窗口的一行：[`Candidate`] → 渲染器的 [`Row`]（序号、候选词、annotation 片段）。

use cloud_ui_render::{Auxiliary, InlineSpan, Row, Tone};
use cloudime_core::Candidate;
use cloudime_platform::ItemNumberStyle;

/// `position` 是页内下标（从 0 起）；`style` 是配置里的序号写法；
/// `badge` 是这一行的来源角标（用户短语「短」/ 用户自造词「造」），没有为 `None`；
/// `candidate_auxiliary` 为真时把候选带的辅助码画在候选词右边（`[XH]` 这样，Core 已经填好）。
pub(crate) fn from_candidate(
    position: usize,
    candidate: &Candidate,
    badge: Option<char>,
    style: ItemNumberStyle,
    candidate_auxiliary: bool,
) -> Row {
    let mut annotation = Vec::new();
    let (text, hint) = candidate.display_and_hint();
    // 候选右侧的辅助读音 / 注解；已经拼在 display 尾部当角标画的提示不再重复标一次。
    if hint.is_none()
        && let Some(reading) = &candidate.reading
    {
        annotation.push((reading.clone(), Tone::Gloss));
    }
    // 候选项显示辅助码：Core 只把码填在候选里，画不画由这里的那道开关决定。
    // 已经敲上的那几位交给渲染器画下划线（`Row::auxiliary` 的两个部分）。
    let auxiliary = candidate_auxiliary
        .then(|| {
            candidate.auxiliary.as_ref().map(|code| {
                Auxiliary::split(
                    code,
                    candidate.auxiliary_typed.as_deref().unwrap_or_default(),
                )
            })
        })
        .flatten();
    Row {
        index: style.format(position + 1),
        text: text.to_owned(),
        inline: inline_spans(candidate),
        annotation,
        badge: hint.map(str::to_owned).or_else(|| badge.map(String::from)),
        auxiliary,
    }
}

/// 音节纠错候选的字内标注：把纠正的字与它的正确读音插进候选文本的对应位置。
fn inline_spans(candidate: &Candidate) -> Option<Vec<InlineSpan>> {
    let marks = candidate.syllable_correction.as_ref()?;
    if marks.is_empty() {
        return None;
    }
    let chars: Vec<char> = candidate.display_text().chars().collect();
    let mut spans = Vec::new();
    let mut cursor = 0usize;
    for mark in marks {
        if mark.char_index >= chars.len() || mark.char_index < cursor {
            continue;
        }
        if mark.char_index > cursor {
            spans.push(InlineSpan {
                text: chars[cursor..mark.char_index].iter().collect(),
                tone: None,
                translate: false,
            });
        }
        spans.push(InlineSpan {
            text: chars[mark.char_index].to_string(),
            tone: Some(Tone::TranslateFresh),
            translate: false,
        });
        spans.push(InlineSpan {
            text: mark.pinyin.clone(),
            tone: Some(Tone::TranslateFresh),
            translate: true,
        });
        cursor = mark.char_index + 1;
    }
    if cursor < chars.len() {
        spans.push(InlineSpan {
            text: chars[cursor..].iter().collect(),
            tone: None,
            translate: false,
        });
    }
    (!spans.is_empty()).then_some(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloudime_core::{CandidateKind, SyllableCorrectionMark};

    fn candidate(marks: Vec<SyllableCorrectionMark>) -> Candidate {
        Candidate {
            text: "恪守".to_owned(),
            display: None,
            kind: CandidateKind::Chinese,
            syllables: vec!["ge".to_owned(), "shou".to_owned()],
            reading: None,
            syllable_correction: Some(marks),
            auxiliary: None,
            auxiliary_typed: None,
        }
    }

    #[test]
    fn display_hint_becomes_a_badge_style_hint() {
        let hinted = Candidate {
            text: "林".to_owned(),
            display: Some("林 lin".to_owned()),
            kind: cloudime_core::CandidateKind::Shortcut,
            syllables: Vec::new(),
            reading: Some("lin".to_owned()),
            syllable_correction: None,
            auxiliary: None,
            auxiliary_typed: None,
        };
        let row = from_candidate(0, &hinted, None, ItemNumberStyle::Decimal, false);
        assert_eq!(row.text, "林");
        assert_eq!(row.badge.as_deref(), Some("lin"));
        assert!(
            row.annotation.is_empty(),
            "提示已拼进 display，不再重复标读音"
        );
    }

    #[test]
    fn correction_marks_become_inline_spans() {
        let row = from_candidate(
            0,
            &candidate(vec![SyllableCorrectionMark {
                char_index: 0,
                pinyin: "ke".to_owned(),
            }]),
            None,
            ItemNumberStyle::Decimal,
            false,
        );
        let spans = row.inline.unwrap();
        let texts: Vec<&str> = spans.iter().map(|span| span.text.as_str()).collect();
        assert_eq!(texts, ["恪", "ke", "守"]);
        assert_eq!(spans[0].tone, Some(Tone::TranslateFresh));
        assert!(!spans[0].translate);
        assert_eq!(spans[1].tone, Some(Tone::TranslateFresh));
        assert!(spans[1].translate);
        assert_eq!(spans[2].tone, None);
    }
}
