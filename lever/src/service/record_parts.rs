//! A thread's record read in parts: the newest turns first, each part within
//! a budget of bytes, and each long text of a turn that has ended cut short,
//! to be read in slices.

use super::wire::turn_wire;
use crate::store::TurnRecord;
use crowbar_protocol::lever::{
    ActState, CompactionState, CutText, QueuedState, RequestState, SubagentState, TurnState, TurnText, TurnWire,
};

/// The bytes of turns a part holds, unless one turn alone, or the turns that
/// can still change, are longer.
pub(super) const PART_BYTES: usize = 1024 * 1024;
/// A text of a turn that has ended is cut to this many bytes in a part.
pub(super) const CUT_BYTES: usize = 64 * 1024;
/// The ordinary turn limit for `resume` and the batch size for `read-turns`.
pub(super) const TURNS_READ_AT_ONCE: u64 = 64;
/// The most bytes of a text's JSON string, escapes counted, one `read-text`
/// reply holds.
pub(super) const SLICE_BYTES: usize = 1024 * 1024;

/// Whether anything of a turn can still change: it works, a subagent of it
/// works, a command of it runs on in the background, or it holds a request, a
/// Share card, a message that waits, or a note of work under way. The `newest`
/// turn of a thread also can while an act of it is still open: the harness may
/// finish the act after the turn ends.
pub(super) fn can_change(turn: &TurnRecord, newest: bool) -> bool {
    let open = |state: &ActState| matches!(state, ActState::Pending | ActState::Working);
    turn.state == TurnState::Working
        || (newest
            && (turn.acts.iter().any(|act| open(&act.state))
                || turn
                    .subagents
                    .iter()
                    .any(|sub| sub.acts.iter().any(|act| open(&act.state)))))
        || turn.subagents.iter().any(|sub| {
            sub.state == SubagentState::Working || sub.acts.iter().any(|act| act.state == ActState::Background)
        })
        || turn.acts.iter().any(|act| act.state == ActState::Background)
        || turn
            .requests
            .iter()
            .any(|request| request.state == RequestState::Waiting)
        || !turn.share_requests.is_empty()
        || turn.notes.iter().any(|note| note.progress)
        || turn
            .compactions
            .iter()
            .any(|compaction| compaction.state == CompactionState::InProgress)
        || turn.queued.iter().any(|queued| queued.state == QueuedState::Queued)
}

/// A part of a thread's record as it is taken, newest turn first: the
/// turns whose JSON fits in its budget, and at least one, and every turn from
/// `keep_from` on, however long.
pub(super) struct Part {
    budget: usize,
    keep_from: Option<u64>,
    newest: Option<u64>,
    bytes: usize,
    newest_first: Vec<TurnWire>,
}

impl Part {
    /// A part within `budget` that keeps every turn from `keep_from` on, of
    /// a thread whose newest turn is `newest`.
    pub(super) fn new(budget: usize, keep_from: Option<u64>, newest: Option<u64>) -> Self {
        Self {
            budget,
            keep_from,
            newest,
            bytes: 1,
            newest_first: Vec::new(),
        }
    }

    /// Takes the next older turn, with its long texts cut when it cannot
    /// change. `false` when the part is full and leaves it out.
    pub(super) fn take(&mut self, turn: &TurnRecord) -> bool {
        let kept = self.newest_first.is_empty() || self.keep_from.is_some_and(|from| turn.turn >= from);
        let mut wire = turn_wire(turn);
        if !can_change(turn, self.newest == Some(turn.turn)) {
            cut_texts(&mut wire);
        }
        let len = serde_json::to_vec(&wire).map_or(0, |encoded| encoded.len()) + 1;
        if !kept && self.bytes.saturating_add(len) > self.budget {
            return false;
        }
        self.bytes = self.bytes.saturating_add(len);
        self.newest_first.push(wire);
        true
    }

    /// The turns taken, oldest first.
    pub(super) fn into_turns(self) -> Vec<TurnWire> {
        let mut turns = self.newest_first;
        turns.reverse();
        turns
    }
}

/// Cuts each text of `turn` longer than [`CUT_BYTES`], and names it in the
/// turn's `cut`.
pub(super) fn cut_texts(turn: &mut TurnWire) {
    let mut cut = Vec::new();
    if let Some(bytes) = cut_text(&mut turn.message) {
        cut.push(named(TurnText::Message, None, None, None, None, bytes));
    }
    if let Some(bytes) = cut_text(&mut turn.answer) {
        cut.push(named(TurnText::Answer, None, None, None, None, bytes));
    }
    for act in &mut turn.acts {
        if let Some(bytes) = act.detail.as_mut().and_then(cut_text) {
            cut.push(named(TurnText::Act, Some(&act.id), None, None, None, bytes));
        }
    }
    for thought in &mut turn.thoughts {
        if let Some(bytes) = cut_text(&mut thought.text) {
            cut.push(named(TurnText::Thought, None, Some(&thought.id), None, None, bytes));
        }
    }
    for sub in &mut turn.subagents {
        for (index, message) in sub.messages.iter_mut().enumerate() {
            if let Some(bytes) = cut_text(&mut message.text) {
                cut.push(named(
                    TurnText::SubagentMessage,
                    None,
                    None,
                    Some(&sub.id),
                    Some(index as u64),
                    bytes,
                ));
            }
        }
        for act in &mut sub.acts {
            if let Some(bytes) = act.detail.as_mut().and_then(cut_text) {
                cut.push(named(
                    TurnText::SubagentAct,
                    Some(&act.id),
                    None,
                    Some(&sub.id),
                    None,
                    bytes,
                ));
            }
        }
    }
    turn.cut = cut;
}

fn named(
    text: TurnText,
    act: Option<&str>,
    thought: Option<&str>,
    subagent: Option<&str>,
    index: Option<u64>,
    bytes: usize,
) -> CutText {
    CutText {
        text,
        act: act.map(str::to_string),
        thought: thought.map(str::to_string),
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

/// The slice of `text` from `offset` whose JSON string, escaped, is at most
/// [`SLICE_BYTES`] long, ending on a character's boundary, or `None` when
/// `offset` is past its end or within a character.
pub(super) fn slice_from(text: &str, offset: u64) -> Option<&str> {
    let start = usize::try_from(offset).ok()?;
    if start > text.len() || !text.is_char_boundary(start) {
        return None;
    }
    let mut escaped = 0usize;
    let mut end = start;
    for (at, c) in text[start..].char_indices() {
        escaped += escaped_len(c);
        if escaped > SLICE_BYTES {
            break;
        }
        end = start + at + c.len_utf8();
    }
    Some(&text[start..end])
}

/// How many bytes `c` takes in a JSON string.
fn escaped_len(c: char) -> usize {
    match c {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        c if (c as u32) < 0x20 => 6,
        c => c.len_utf8(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{ActRecord, SubagentMessageRecord, SubagentRecord};

    fn turn(number: u64, answer: &str, state: TurnState) -> TurnRecord {
        TurnRecord {
            changes: None,
            tasks: Vec::new(),
            turn: number,
            message: format!("message {number}"),
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            answer: answer.to_string(),
            videos: Vec::new(),
            state,
            error: None,
            failure: None,
            incomplete: false,
            mode: None,
            origin: None,
            sender: None,
            started: 0,
            ended: None,
            acts: Vec::new(),
            thoughts: Vec::new(),
            compactions: Vec::new(),
            requests: Vec::new(),
            share_requests: Vec::new(),
            notes: Vec::new(),
            subagents: Vec::new(),
            steered: Vec::new(),
            queued: Vec::new(),
        }
    }

    fn act(id: &str, state: ActState, detail: &str) -> ActRecord {
        ActRecord {
            generated_image: None,
            viewed_images: Vec::new(),
            id: id.into(),
            kind: "command".into(),
            title: "Run".into(),
            state,
            detail: Some(detail.into()),
            at: None,
            seq: None,
        }
    }

    fn subagent(state: SubagentState, text: &str) -> SubagentRecord {
        SubagentRecord {
            parent: None,
            controls: None,
            id: "sub-1".into(),
            title: "Look".into(),
            state,
            error: None,
            started: 0,
            ended: None,
            at: None,
            seq: None,
            messages: vec![SubagentMessageRecord {
                role: "answer".into(),
                text: text.into(),
                seq: None,
                videos: Vec::new(),
            }],
            acts: Vec::new(),
        }
    }

    fn numbers(part: Part) -> Vec<u64> {
        part.into_turns().iter().map(|turn| turn.turn).collect()
    }

    fn taken(turns: &[TurnRecord], budget: usize, keep_from: Option<u64>) -> Vec<u64> {
        let mut part = Part::new(budget, keep_from, None);
        for turn in turns.iter().rev() {
            if !part.take(turn) {
                break;
            }
        }
        numbers(part)
    }

    #[test]
    fn a_part_holds_the_newest_turns_whose_json_fits_and_at_least_one() {
        let turns: Vec<_> = (1..=10).map(|n| turn(n, &"a".repeat(1000), TurnState::Done)).collect();
        let three: Vec<TurnWire> = turns[7..].iter().map(turn_wire).collect();
        let fits = serde_json::to_vec(&three).unwrap().len();
        assert_eq!(taken(&turns, fits, None), [8, 9, 10]);
        assert_eq!(
            taken(&turns, fits - 1, None),
            [9, 10],
            "the array's brackets and commas count"
        );
        assert_eq!(taken(&turns[..4], 1, None), [4], "one turn when even one is too long");
    }

    #[test]
    fn a_part_keeps_every_turn_from_the_one_it_must_reach() {
        let turns: Vec<_> = (1..=10).map(|n| turn(n, "done", TurnState::Done)).collect();
        assert_eq!(taken(&turns, 1, Some(3)), (3..=10).collect::<Vec<_>>());
    }

    #[test]
    fn a_turn_with_a_working_subagent_can_change_and_an_open_act_only_in_the_newest_turn() {
        let mut working_sub = turn(1, "done", TurnState::Done);
        working_sub.subagents.push(subagent(SubagentState::Working, "on it"));
        let mut open_act = turn(2, "done", TurnState::Interrupted);
        open_act.acts.push(act("act-1", ActState::Working, "running"));
        let mut closed = turn(3, "done", TurnState::Done);
        closed.acts.push(act("act-2", ActState::Done, "ran"));
        assert!(can_change(&working_sub, false));
        assert!(can_change(&open_act, true));
        assert!(
            !can_change(&open_act, false),
            "an older turn's open act does not hold the turn whole"
        );
        assert!(!can_change(&closed, true));
        assert!(can_change(&turn(4, "", TurnState::Working), false));
    }

    #[test]
    fn texts_of_a_turn_that_ended_are_cut_and_named_and_one_that_works_is_whole() {
        let long = "é".repeat(CUT_BYTES);
        let mut ended = turn(1, &long, TurnState::Done);
        ended.message.clone_from(&long);
        ended.acts.push(act("act-1", ActState::Done, &long));
        ended.thoughts.push(crate::store::ThoughtRecord {
            id: "th-1".into(),
            text: long.clone(),
            at: 0,
            seq: 1,
        });
        let mut sub = subagent(SubagentState::Done, &long);
        sub.acts.push(act("act-2", ActState::Done, &long));
        ended.subagents.push(sub);
        let working = turn(2, &long, TurnState::Working);
        let mut part = Part::new(usize::MAX, None, Some(2));
        assert!(part.take(&working));
        assert!(part.take(&ended));
        let turns = part.into_turns();

        let cut = &turns[0];
        assert!(cut.answer.len() <= CUT_BYTES && long.starts_with(&cut.answer));
        let named: Vec<_> = cut
            .cut
            .iter()
            .map(|c| {
                (
                    c.text,
                    c.act.as_deref(),
                    c.thought.as_deref(),
                    c.subagent.as_deref(),
                    c.index,
                    c.bytes,
                )
            })
            .collect();
        let bytes = long.len() as u64;
        assert_eq!(
            named,
            [
                (TurnText::Message, None, None, None, None, bytes),
                (TurnText::Answer, None, None, None, None, bytes),
                (TurnText::Act, Some("act-1"), None, None, None, bytes),
                (TurnText::Thought, None, Some("th-1"), None, None, bytes),
                (TurnText::SubagentMessage, None, None, Some("sub-1"), Some(0), bytes),
                (TurnText::SubagentAct, Some("act-2"), None, Some("sub-1"), None, bytes),
            ]
        );
        for c in &cut.cut {
            let text = cut.text(c.name()).unwrap();
            assert!(text.len() <= CUT_BYTES && long.starts_with(text));
        }
        assert_eq!(turns[1], turn_wire(&working));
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

    #[test]
    fn a_slice_of_text_json_must_escape_stays_within_its_bytes_as_sent() {
        let text = "\u{0}\"".repeat(SLICE_BYTES);
        let mut read = String::new();
        while read.len() < text.len() {
            let slice = slice_from(&text, read.len() as u64).unwrap();
            assert!(!slice.is_empty());
            let sent = serde_json::to_string(slice).unwrap().len() - 2;
            assert!(sent <= SLICE_BYTES, "{sent} bytes");
            read.push_str(slice);
        }
        assert_eq!(read, text);
    }
}
