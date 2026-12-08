//! Terminal rendering and shared event-display helpers for `crowbar-agent`.
//!
//! Answers stream as plain text to standard output; acts, subagents, notes,
//! requests, and errors go to standard error with control characters neutralized.

use crate::connection::plain;
use crowbar_protocol::lever::{
    ActWire, ErrorCode, Event, NoteWire, QueuedState, QueuedWire, Reply, RequestState, RequestWire, SubagentEventWire,
    SubagentState, SubagentWire, TurnOrigin, TurnWire, canonical_mode_name, steer_offset,
};
use std::collections::HashMap;
use std::io::{IsTerminal, Result, Write, stderr};

/// The answer as it is written out, which knows whether its last line has ended.
pub(crate) struct Answer {
    out: std::io::Stdout,
    open: bool,
    /// A line on standard error has just ended the answer's line.
    way_made: bool,
}

/// A piece of the answer as it is written after a line on standard error
/// ended the answer's line: that line end is the first of the piece's own,
/// so words that begin a paragraph after an act stand one blank line below
/// the act's line, not two.
fn after_way(piece: &str) -> &str {
    piece.strip_prefix('\n').unwrap_or(piece)
}

impl Answer {
    pub(crate) fn new() -> Answer {
        Answer {
            out: std::io::stdout(),
            open: false,
            way_made: false,
        }
    }

    pub(crate) fn write(&mut self, piece: &str) -> Result<()> {
        let piece = if std::mem::take(&mut self.way_made) {
            after_way(piece)
        } else {
            piece
        };
        if let Some(last) = piece.chars().last() {
            self.open = last != '\n';
            self.out.write_all(piece.as_bytes())?;
            self.out.flush()?;
        }
        Ok(())
    }

    /// Ends the line the answer left open, so what is said next starts its own.
    pub(crate) fn end(&mut self) -> Result<()> {
        if self.open { self.write("\n") } else { Ok(()) }
    }

    /// Makes room for a line on standard error in the middle of the answer.
    /// Only where the two are one terminal does that line land in the
    /// answer's open line. Down a pipe or into a file nothing is put in the
    /// middle of the answer.
    fn make_way(&mut self) -> Result<()> {
        if self.out.is_terminal() && stderr().is_terminal() {
            self.end()?;
            self.way_made = true;
        }
        Ok(())
    }
}

/// When a reply is an error, prints it to stderr and returns its error code.
pub(crate) fn refused(reply: &Reply) -> Option<&ErrorCode> {
    let Reply::Error { code, message, .. } = reply else {
        return None;
    };
    eprintln!("crowbar-agent: {}", plain(message));
    Some(code)
}

/// The person's name for a mode.
pub(crate) fn mode_name(mode: &str) -> String {
    canonical_mode_name(mode)
        .map(str::to_string)
        .unwrap_or_else(|| plain(mode).into_owned())
}

/// What is known of the subagents of the threads watched, kept from one
/// watch to the next: a subagent may outlive the turn that began it.
#[derive(Default)]
pub(crate) struct Subagents {
    /// Titles, by Lever ID.
    pub(crate) titles: HashMap<String, String>,
    /// Those still working, by Lever ID, with their thread.
    pub(crate) working: HashMap<String, String>,
    /// Answers written so far, shown when the subagent ends, by Lever ID.
    answers: HashMap<String, String>,
}

impl Subagents {
    pub(crate) fn working_on(&self, thread: &str) -> bool {
        self.working.values().any(|t| t == thread)
    }

    pub(crate) fn title_for_request(&self, request: &RequestWire) -> Option<&str> {
        request
            .subagent
            .as_deref()
            .and_then(|id| self.titles.get(plain(id).as_ref()))
            .map(String::as_str)
    }

    /// Applies and renders events that are handled identically in both `watch`
    /// and `repl` (`Subagent`, `SubagentText`, `SubagentAct`, `Act`).
    /// Returns `Ok(true)` if the event was handled here.
    pub(crate) fn handle_shared_event(&mut self, answer: &mut Answer, event: &Event) -> Result<bool> {
        match event {
            Event::Subagent { thread, subagent, .. } => {
                let id = plain(&subagent.id).into_owned();
                let title = plain(&subagent.title).into_owned();
                if !title.is_empty() {
                    self.titles.insert(id.clone(), title.clone());
                }
                if subagent.state == SubagentState::Working {
                    let is_new = self.working.insert(id, thread.clone()).is_none();
                    if is_new {
                        show_subagent_event(answer, subagent)?;
                    }
                } else {
                    self.working.remove(&id);
                    if let Some(body) = self.answers.remove(&id) {
                        let sub_title = self.titles.get(&id).map(String::as_str).or(Some(title.as_str()));
                        show_subagent_answer(answer, sub_title, &body)?;
                    }
                    show_subagent_event(answer, subagent)?;
                }
                Ok(true)
            }
            Event::SubagentText {
                subagent, role, text, ..
            } => {
                if role != "prompt" {
                    let id = plain(subagent).into_owned();
                    self.answers.entry(id).or_default().push_str(&plain(text));
                }
                Ok(true)
            }
            Event::SubagentAct { subagent, act, .. } => {
                let id = plain(subagent);
                let sub_title = self.titles.get(id.as_ref()).map(String::as_str);
                show_subagent_act(answer, sub_title, act)?;
                Ok(true)
            }
            Event::Act { act, .. } => {
                show_act(answer, act)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}

/// Prints one act to standard error with control characters neutralized.
pub(crate) fn show_act(answer: &mut Answer, act: &ActWire) -> Result<()> {
    answer.make_way()?;
    let title = plain(&act.title);
    let state = plain(act.state.as_str());
    let detail = act.detail.as_deref().map(plain).unwrap_or_default();
    if detail.is_empty() {
        eprintln!("[act] {title} ({state})");
    } else {
        eprintln!("[act] {title} ({state}): {detail}");
    }
    Ok(())
}

/// The answers a request offers, as Lever names them.
pub(crate) fn answers_of(request: &RequestWire) -> Vec<String> {
    request
        .answers
        .iter()
        .map(|a| plain(&a.answer).into_owned())
        .filter(|a| !a.is_empty())
        .collect()
}

/// Prints a subagent's status line from a live `subagent` event.
fn show_subagent_event(answer: &mut Answer, subagent: &SubagentEventWire) -> Result<()> {
    show_subagent_fields(answer, &subagent.title, &subagent.state, subagent.error.as_deref())
}

/// Prints a subagent's status line from a resumed turn record.
pub(crate) fn show_subagent(answer: &mut Answer, subagent: &SubagentWire) -> Result<()> {
    show_subagent_fields(answer, &subagent.title, &subagent.state, subagent.error.as_deref())
}

fn show_subagent_fields(answer: &mut Answer, title: &str, state: &SubagentState, error: Option<&str>) -> Result<()> {
    answer.make_way()?;
    let title = plain(title);
    let state = plain(state.as_str());
    let error = error.map(plain).unwrap_or_default();
    if error.is_empty() {
        eprintln!("[subagent] {title} ({state})");
    } else {
        eprintln!("[subagent] {title} ({state}): {error}");
    }
    Ok(())
}

/// Prints one subagent act to standard error.
pub(crate) fn show_subagent_act(answer: &mut Answer, subagent_title: Option<&str>, act: &ActWire) -> Result<()> {
    answer.make_way()?;
    let who = subagent_title.filter(|s| !s.is_empty()).unwrap_or("subagent");
    let title = plain(&act.title);
    let state = plain(act.state.as_str());
    let detail = act.detail.as_deref().map(plain).unwrap_or_default();
    if detail.is_empty() {
        eprintln!("[subagent: {who}] [act] {title} ({state})");
    } else {
        eprintln!("[subagent: {who}] [act] {title} ({state}): {detail}");
    }
    Ok(())
}

/// Prints a subagent's answer text to standard error.
pub(crate) fn show_subagent_answer(answer: &mut Answer, subagent_title: Option<&str>, text_body: &str) -> Result<()> {
    let trimmed = text_body.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    answer.make_way()?;
    let who = subagent_title.filter(|s| !s.is_empty()).unwrap_or("subagent");
    let mut lines = trimmed.lines();
    eprintln!("[subagent: {who}] {}", lines.next().unwrap_or_default());
    for line in lines {
        eprintln!("  {line}");
    }
    Ok(())
}

/// Prints a request to standard error: what it asks to do, the exact command
/// or the file and the change, and, when it waits, how to answer it. With
/// `asking`, the answer is asked for here.
pub(crate) fn show_request(
    answer: &mut Answer,
    request: &RequestWire,
    thread: &str,
    asking: bool,
    subagent_title: Option<&str>,
) -> Result<()> {
    answer.make_way()?;
    let tag = match (
        request.subagent.as_deref().filter(|s| !s.is_empty()),
        subagent_title.filter(|s| !s.is_empty()),
    ) {
        (Some(_), Some(title)) => format!("[request ({title})]"),
        (Some(_), None) => "[request (subagent)]".to_string(),
        (None, _) => "[request]".to_string(),
    };
    let detail = request.detail.as_deref().map(plain).unwrap_or_default();
    match &request.state {
        RequestState::Waiting => {
            if request.kind == "command" {
                let command = if detail.is_empty() {
                    plain(&request.title)
                } else {
                    detail.clone()
                };
                let mut lines = command.lines();
                eprintln!("{tag} Run: {}", lines.next().unwrap_or_default());
                for line in lines {
                    eprintln!("  {line}");
                }
            } else if request.kind == "question" {
                let heading = plain(&request.title);
                eprintln!("{tag} Question: {heading}");
                if request.questions.is_empty() {
                    for line in detail.lines() {
                        eprintln!("  {line}");
                    }
                } else {
                    for q in &request.questions {
                        if let Some(ref h) = q.header {
                            eprintln!("  [{}] {}", plain(h), plain(&q.prompt));
                        } else {
                            eprintln!("  {}", plain(&q.prompt));
                        }
                        for (idx, opt) in q.options.iter().enumerate() {
                            match &opt.description {
                                Some(desc) => {
                                    eprintln!(
                                        "    {}. {} — {} ({})",
                                        idx + 1,
                                        plain(&opt.id),
                                        plain(&opt.label),
                                        plain(desc)
                                    );
                                }
                                None => eprintln!("    {}. {} — {}", idx + 1, plain(&opt.id), plain(&opt.label)),
                            }
                        }
                    }
                }
            } else {
                let what = match request.kind.as_str() {
                    "edit" => "Edit",
                    "delete" => "Delete",
                    "move" => "Move",
                    "read" => "Read",
                    "plan" => "Plan",
                    _ => "Act",
                };
                let path = request.path.as_deref().map(plain).unwrap_or_default();
                let named = if path.is_empty() { plain(&request.title) } else { path };
                eprintln!("{tag} {what}: {named}");
                for line in detail.lines() {
                    eprintln!("  {line}");
                }
            }
            let answers = answers_of(request);
            if asking {
                if request.kind == "question" && !request.questions.is_empty() {
                    let q = &request.questions[0];
                    let can_skip = answers.iter().any(|a| a == "no");
                    let hint = match (q.multi_select, q.options.is_empty(), can_skip) {
                        (true, _, true) => "comma-separated 1..N / custom / no to skip",
                        (true, _, false) => "comma-separated 1..N / custom",
                        (false, true, true) => "custom / no to skip",
                        (false, true, false) => "custom",
                        (false, false, true) => "1..N / custom / no to skip",
                        (false, false, false) => "1..N / custom",
                    };
                    eprint!("Answer Q1/{} [{hint}]: ", request.questions.len());
                    let _ = stderr().flush();
                } else {
                    eprint!("Answer [{}]: ", answers.join("/"));
                    let _ = stderr().flush();
                }
            } else {
                eprintln!(
                    "  Answer with: crowbar-agent --resume {} --answer {} <{}>",
                    plain(thread),
                    plain(&request.id),
                    answers.join("|")
                );
            }
        }
        RequestState::Answered => {
            let chosen = request.answer.as_deref().map(plain).unwrap_or_default();
            eprintln!("{tag} answered: {chosen}");
        }
        RequestState::Withdrawn | RequestState::Other(_) => eprintln!("{tag} withdrawn"),
    }
    Ok(())
}

/// Prints a queued message's state change to standard error.
pub(crate) fn show_queued(answer: &mut Answer, queued: &QueuedWire, thread: &str) -> Result<()> {
    let line = match &queued.state {
        QueuedState::Queued => format!(
            "[waiting] {} (`crowbar-agent --resume {} --unqueue {}` takes it back)",
            plain(&queued.text),
            plain(thread),
            plain(&queued.id)
        ),
        QueuedState::Dropped => format!("[not sent] {}", plain(&queued.text)),
        QueuedState::Removed => format!("[taken back] {}", plain(&queued.text)),
        QueuedState::Steering | QueuedState::Going | QueuedState::Sent | QueuedState::Other(_) => return Ok(()),
    };
    answer.make_way()?;
    eprintln!("{line}");
    Ok(())
}

pub(crate) fn show_note(answer: &mut Answer, note: &NoteWire) -> Result<()> {
    answer.make_way()?;
    eprintln!("[update] {}", plain(&note.text));
    Ok(())
}

/// Writes a turn's answer as the record has it, with each message the Agent
/// took into the turn at the place in the answer it took it.
pub(crate) fn write_answer(answer: &mut Answer, turn: &TurnWire) -> Result<()> {
    let whole = plain(&turn.answer);
    let mut from = 0;
    for steered in &turn.steered {
        let at = steered
            .at
            .and_then(|offset| usize::try_from(offset).ok())
            .map(|offset| steer_offset(&whole, from, offset))
            .unwrap_or(from);
        answer.write(&whole[from..at])?;
        answer.end()?;
        answer.write(&format!("> {}\n", plain(&steered.text)))?;
        from = at;
    }
    answer.write(&whole[from..])
}

/// The line a turn begins with: the person's message, or, for a turn the
/// harness began itself, as when a subagent reported, a mark saying so.
pub(crate) fn message_line(origin: Option<&TurnOrigin>, text: &str) -> String {
    if origin == Some(&TurnOrigin::Harness) {
        "[the Agent went on after a subagent reported]".to_string()
    } else {
        format!("> {}", plain(text))
    }
}

#[cfg(test)]
mod tests {
    use super::after_way;

    #[test]
    fn words_that_begin_a_paragraph_after_an_acts_line_stand_one_blank_line_below_it() {
        assert_eq!(after_way("\n\nIt is loading."), "\nIt is loading.");
        assert_eq!(after_way("It is loading."), "It is loading.");
        assert_eq!(after_way(""), "");
    }
}
