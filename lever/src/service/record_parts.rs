//! A thread's record read in parts: the newest turns first, each part within
//! a budget of bytes, and each long text of a turn that has ended cut short,
//! to be read in slices.

use crowbar_protocol::lever::{CutText, RequestState, SubagentState, TurnState, TurnText, TurnWire};

/// The bytes of turns a part holds, unless one turn alone, or the turns that
/// can still change, are longer.
pub(super) const PART_BYTES: usize = 1024 * 1024;
/// A text of a turn that has ended is cut to this many bytes in a part.
pub(super) const CUT_BYTES: usize = 64 * 1024;
/// The most bytes of a text one `read-text` reply holds.
pub(super) const SLICE_BYTES: usize = 1024 * 1024;

/// Whether anything of a turn can still change: it works, a subagent of it
/// works, or it holds a request, a Share card, or a message that waits.
pub(super) fn can_change(turn: &TurnWire) -> bool {
    turn.state == TurnState::Working
        || turn.subagents.iter().any(|sub| sub.state == SubagentState::Working)
        || turn
            .requests
            .iter()
            .any(|request| request.state == RequestState::Waiting)
        || !turn.share_requests.is_empty()
        || turn
            .queued
            .iter()
            .any(|queued| queued.state == crowbar_protocol::lever::QueuedState::Queued)
}

/// Cuts each text of `turn` longer than [`CUT_BYTES`], and names it in the
/// turn's `cut`.
pub(super) fn cut_texts(turn: &mut TurnWire) {
    let mut cut = Vec::new();
    if let Some(bytes) = cut_text(&mut turn.message) {
        cut.push(named(TurnText::Message, None, None, None, bytes));
    }
    if let Some(bytes) = cut_text(&mut turn.answer) {
        cut.push(named(TurnText::Answer, None, None, None, bytes));
    }
    for act in &mut turn.acts {
        if let Some(bytes) = act.detail.as_mut().and_then(cut_text) {
            cut.push(named(TurnText::Act, Some(&act.id), None, None, bytes));
        }
    }
    for sub in &mut turn.subagents {
        for (index, message) in sub.messages.iter_mut().enumerate() {
            if let Some(bytes) = cut_text(&mut message.text) {
                cut.push(named(
                    TurnText::SubagentMessage,
                    None,
                    Some(&sub.id),
                    Some(index as u64),
                    bytes,
                ));
            }
        }
        for act in &mut sub.acts {
            if let Some(bytes) = act.detail.as_mut().and_then(cut_text) {
                cut.push(named(TurnText::SubagentAct, Some(&act.id), Some(&sub.id), None, bytes));
            }
        }
    }
    turn.cut = cut;
}

fn named(text: TurnText, act: Option<&str>, subagent: Option<&str>, index: Option<u64>, bytes: usize) -> CutText {
    CutText {
        text,
        act: act.map(str::to_string),
        subagent: subagent.map(str::to_string),
        index,
        bytes: bytes as u64,
    }
}

/// Cuts `text` to [`CUT_BYTES`] when it is longer, and gives its whole
/// length then.
fn cut_text(text: &mut String) -> Option<usize> {
    if text.len() <= CUT_BYTES {
        return None;
    }
    let whole = text.len();
    text.truncate(text.floor_char_boundary(CUT_BYTES));
    Some(whole)
}

/// Where the part of `turns` that ends before `end` begins: the newest turns
/// whose bytes, as sent, fit in `budget`, and at least one. The `newest` part,
/// which ends at the thread's newest turn, reaches back to the oldest turn
/// that can still change. The turns a part holds that cannot change have
/// their long texts cut.
pub(super) fn take_part(turns: &mut [TurnWire], end: usize, budget: usize, newest: bool) -> usize {
    let changing_from = if newest {
        turns.iter().position(can_change).unwrap_or(end)
    } else {
        end
    };
    let mut start = end;
    let mut bytes = 0usize;
    while start > 0 {
        let turn = &mut turns[start - 1];
        if !can_change(turn) {
            cut_texts(turn);
        }
        let len = serde_json::to_vec(&*turn).map_or(0, |encoded| encoded.len());
        if start < end && start <= changing_from && bytes.saturating_add(len) > budget {
            break;
        }
        bytes = bytes.saturating_add(len);
        start -= 1;
    }
    start
}

/// The slice of `text` from `offset`, at most [`SLICE_BYTES`] long and ending
/// on a character's boundary, or `None` when `offset` is past its end or
/// within a character.
pub(super) fn slice_from(text: &str, offset: u64) -> Option<&str> {
    let start = usize::try_from(offset).ok()?;
    if start > text.len() || !text.is_char_boundary(start) {
        return None;
    }
    let end = text.floor_char_boundary(start.saturating_add(SLICE_BYTES).min(text.len()));
    Some(&text[start..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::{ActWire, SubagentMessage, SubagentWire};

    fn turn(number: u64, answer: &str, state: TurnState) -> TurnWire {
        serde_json::from_value(serde_json::json!({
            "turn": number,
            "message": format!("message {number}"),
            "answer": answer,
            "state": state,
        }))
        .unwrap()
    }

    fn sent_len(turn: &TurnWire) -> usize {
        serde_json::to_vec(turn).unwrap().len()
    }

    #[test]
    fn a_part_holds_the_newest_turns_that_fit_and_at_least_one() {
        let mut turns: Vec<_> = (1..=10).map(|n| turn(n, &"a".repeat(1000), TurnState::Done)).collect();
        let one = sent_len(&turns[0]);
        let start = take_part(&mut turns, 10, one * 3 + 10, true);
        assert_eq!(start, 7);
        let start = take_part(&mut turns, 7, one * 3 + 10, false);
        assert_eq!(start, 4);
        assert_eq!(
            take_part(&mut turns, 4, 1, false),
            3,
            "one turn when even one is too long"
        );
        assert_eq!(take_part(&mut turns, 0, 1, false), 0);
    }

    #[test]
    fn the_newest_part_reaches_back_to_the_oldest_turn_that_can_still_change() {
        let mut turns: Vec<_> = (1..=10).map(|n| turn(n, "done", TurnState::Done)).collect();
        turns[2].subagents.push(SubagentWire {
            id: "sub-1".into(),
            title: "Look".into(),
            state: SubagentState::Working,
            error: None,
            started: None,
            ended: None,
            messages: Vec::new(),
            acts: Vec::new(),
        });
        assert_eq!(take_part(&mut turns, 10, 1, true), 2);
        assert_eq!(
            take_part(&mut turns, 2, 1, false),
            1,
            "an older part ends where it is asked to"
        );
    }

    #[test]
    fn texts_of_a_turn_that_ended_are_cut_and_named_and_one_that_works_is_whole() {
        let long = "é".repeat(CUT_BYTES);
        let mut ended = turn(1, &long, TurnState::Done);
        ended.acts.push(ActWire {
            id: "act-1".into(),
            kind: "command".into(),
            title: "Run".into(),
            state: crowbar_protocol::lever::ActState::Done,
            detail: Some(long.clone()),
            at: None,
        });
        ended.subagents.push(SubagentWire {
            id: "sub-1".into(),
            title: "Look".into(),
            state: SubagentState::Done,
            error: None,
            started: None,
            ended: None,
            messages: vec![SubagentMessage {
                role: "answer".into(),
                text: long.clone(),
            }],
            acts: Vec::new(),
        });
        let mut working = turn(2, &long, TurnState::Working);
        let mut turns = vec![ended, working.clone()];
        assert_eq!(take_part(&mut turns, 2, usize::MAX, true), 0);

        let cut = &turns[0];
        assert!(cut.answer.len() <= CUT_BYTES && long.starts_with(&cut.answer));
        assert_eq!(cut.cut.len(), 3);
        assert_eq!(cut.cut[0].text, TurnText::Answer);
        assert_eq!(cut.cut[0].bytes, long.len() as u64);
        assert_eq!(cut.cut[1].act.as_deref(), Some("act-1"));
        assert_eq!(cut.cut[2].subagent.as_deref(), Some("sub-1"));
        assert_eq!(cut.cut[2].index, Some(0));
        working.cut = Vec::new();
        assert_eq!(turns[1], working);
    }

    #[test]
    fn a_text_is_read_in_slices_on_character_boundaries() {
        let text = format!("{}{}", "a", "é".repeat(SLICE_BYTES));
        let first = slice_from(&text, 0).unwrap();
        assert!(first.len() <= SLICE_BYTES && first.len() > SLICE_BYTES - 4);
        let mut read = first.to_string();
        while read.len() < text.len() {
            read.push_str(slice_from(&text, read.len() as u64).unwrap());
        }
        assert_eq!(read, text);
        assert_eq!(slice_from(&text, text.len() as u64), Some(""));
        assert_eq!(slice_from(&text, 2), None, "within a character");
        assert_eq!(slice_from(&text, text.len() as u64 + 1), None);
    }
}
