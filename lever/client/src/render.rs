//! Terminal rendering and shared event-display helpers for `crowbar-agent`.
//!
//! Answers stream as plain text to standard output; acts, subagents, notes,
//! requests, and errors go to standard error with control characters neutralized.

use crate::connection::plain;
use crate::links::AnswerLinks;
use crowbar_protocol::lever::{
    ActState, ActWire, DelegateAccess, ErrorCode, Event, FleetTaskState, FleetTaskView, MessageSender, NoteWire,
    PendingMoveWire, QueuedState, QueuedWire, RESULT_WAITS, RecoveryState, Reply, RequestState, RequestWire,
    RetryOffer, SubagentControls, SubagentEventWire, SubagentState, SubagentWire, Switches, TAKE_BACK, TOOL_KEEP_NOTE,
    TOOL_READ_THREAD, TOOL_REQUEST_THREAD, TaskCopy, TaskDiscussion, TaskOverlap, TaskParent, TaskState, TaskSummary,
    ThreadMoveWire, TurnDelegate, TurnFailure, TurnOrigin, TurnState, TurnWire, canonical_mode_name,
    is_instance_sign_in_hint, mode_can_write, steer_offset,
};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Result, Write, stderr};

/// The answer as it is written out, which knows whether its last line has ended.
pub(crate) struct Answer {
    out: std::io::Stdout,
    subagent_line: bool,
    links: AnswerLinks,
    #[cfg(test)]
    pub(crate) transcript: Vec<u8>,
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
            subagent_line: false,
            links: AnswerLinks::default(),
            #[cfg(test)]
            transcript: Vec::new(),
            open: false,
            way_made: false,
        }
    }

    pub(crate) fn text(&mut self, piece: &str) -> Result<()> {
        let shown = self.links.push(piece);
        self.write(&shown)
    }

    pub(crate) fn write(&mut self, piece: &str) -> Result<()> {
        if piece.is_empty() {
            return Ok(());
        }
        let piece = if std::mem::take(&mut self.way_made) {
            after_way(piece)
        } else {
            piece
        };
        if let Some(last) = piece.chars().last() {
            self.open = last != '\n';
            #[cfg(test)]
            let out = &mut self.transcript;
            #[cfg(not(test))]
            let out = &mut self.out;
            out.write_all(piece.as_bytes())?;
            out.flush()?;
        }
        Ok(())
    }

    /// Ends the line the answer left open, so what is said next starts its own.
    pub(crate) fn end(&mut self) -> Result<()> {
        self.end_subagent_line();
        let tail = self.links.finish();
        self.write(&tail)?;
        self.end_line()
    }

    pub(crate) fn steer(&mut self, text: &str) -> Result<()> {
        self.steer_from(None, text)
    }

    pub(crate) fn steer_from(&mut self, sender: Option<&MessageSender>, text: &str) -> Result<()> {
        let tail = self.links.interrupt();
        self.write(&tail)?;
        self.end_line()?;
        if let Some(sender) = sender {
            self.write(&format!("{}\n", sender_label(sender)))?;
        }
        self.write(&format!("> {}\n", message_body(text, sender)))
    }

    fn end_line(&mut self) -> Result<()> {
        if self.open { self.write("\n") } else { Ok(()) }
    }

    fn subagent_words(&mut self, title: Option<&str>, text: &str) {
        let who = title.filter(|s| !s.is_empty()).unwrap_or("subagent");
        for part in text.split_inclusive('\n') {
            if !self.subagent_line && part != "\n" {
                eprint!("[subagent: {who}] ");
            }
            eprint!("{part}");
            self.subagent_line = !part.ends_with('\n');
        }
    }

    pub(crate) fn end_subagent_line(&mut self) {
        if std::mem::take(&mut self.subagent_line) {
            eprintln!();
        }
    }

    /// Makes room for a line on standard error in the middle of the answer.
    /// Only where the two are one terminal does that line land in the
    /// answer's open line. Down a pipe or into a file nothing is put in the
    /// middle of the answer.
    pub(crate) fn make_way(&mut self) -> Result<()> {
        self.end_subagent_line();
        if self.out.is_terminal() && stderr().is_terminal() {
            self.end_line()?;
            self.way_made = true;
        }
        Ok(())
    }
}

pub(crate) fn refusal_message(code: &ErrorCode, message: &str) -> String {
    if !message.trim().is_empty() {
        return plain(message).into_owned();
    }
    match code {
        ErrorCode::Working => "This thread is already working on a turn.".to_string(),
        ErrorCode::NeedsHistory => "This thread's history must be loaded before moving it.".to_string(),
        ErrorCode::InstanceOff => "That harness instance is off.".to_string(),
        ErrorCode::InstanceRemoved => "That harness instance was removed.".to_string(),
        ErrorCode::NotInstalled => "That harness instance is not installed.".to_string(),
        ErrorCode::Unauthorized => "That harness instance is not signed in.".to_string(),
        ErrorCode::Locked => "That harness instance is locked.".to_string(),
        ErrorCode::UnsupportedVersion => "That harness version is not supported.".to_string(),
        ErrorCode::NoInstance => "No such harness instance.".to_string(),
        _ => plain(code.as_str()).into_owned(),
    }
}

/// When a reply is an error, prints it to stderr and returns its error code.
pub(crate) fn refused(reply: &Reply) -> Option<&ErrorCode> {
    let Reply::Error { code, message, .. } = reply else {
        return None;
    };
    eprintln!("crowbar-agent: {}", refusal_message(code, message));
    Some(code)
}

/// The person's name for a mode.
pub(crate) fn mode_name(mode: &str) -> String {
    if let Some(access) = crowbar_protocol::lever::AccessMode::parse(mode) {
        return access.display_name();
    }
    canonical_mode_name(mode)
        .or_else(|| crowbar_protocol::lever::access_label(mode))
        .map_or_else(|| plain(mode).into_owned(), str::to_string)
}

pub(crate) fn access_name(access: DelegateAccess, mode: &str) -> String {
    if access.limited() {
        access.label().to_owned()
    } else if mode.is_empty() {
        "Access unknown".to_owned()
    } else {
        mode_name(mode)
    }
}

fn system_copy_lines(copy: &crowbar_protocol::lever::TaskSystemCopy) -> Vec<String> {
    let mut lines: Vec<_> = copy.details().iter().map(|line| plain(line).into_owned()).collect();
    if !copy.ended {
        lines.push(crowbar_protocol::lever::TaskSystemCopy::SCOPE.into());
    }
    lines
}

pub(crate) fn handoff_advice(view: &FleetTaskView) -> Option<&'static str> {
    let FleetTaskView::Outgoing {
        handoff: true, child, ..
    } = view
    else {
        return None;
    };
    match view.status()? {
        FleetTaskState::Stopping => Some("Keep handoffs open or use fleet sync to check Stop."),
        FleetTaskState::Unconfirmed if child.is_none() => {
            Some("Check the owner first. If the brief never arrived, fleet sync can send it.")
        }
        _ => None,
    }
}

pub(crate) fn goal_delivery_advice(thread: &str, task: &str) -> String {
    let parent = plain(thread);
    let task = plain(task);
    format!(
        "  crowbar-agent fleet receipt {parent} {task} IP:PORT\n  Retrying delivery may start the saved assignment if it never arrived.\n  crowbar-agent fleet sync {parent} {task} IP:PORT"
    )
}

pub(crate) fn side_origin(side: &crowbar_protocol::lever::SideOrigin) -> String {
    let label = if side.independent {
        "Independent · started in Side with"
    } else {
        "Side of"
    };
    format!("{label} {} · turn {}", plain(&side.thread), side.turn)
}

pub(crate) fn task_origin(parent: &TaskParent) -> String {
    let source = parent
        .fleet
        .as_deref()
        .map_or_else(String::new, |fleet| format!(" · {}", plain(&fleet.details())));
    let status = if parent.independent { "Independent · " } else { "" };
    let known = parent.access.limited() || !parent.independent && !parent.mode.is_empty();
    let access = known.then(|| access_name(parent.access, &parent.mode));
    let system = parent.system_copy.as_ref().map_or_else(String::new, |copy| {
        let mut lines = system_copy_lines(copy);
        if copy.ended {
            lines.push(crowbar_protocol::lever::TaskSystemCopy::FOLLOW_UP.into());
        }
        format!(" · {}", lines.join("\n    "))
    });
    format!(
        "{status}{} from {} · turn {} · {}{}{source}{system}",
        plain(&parent.task),
        plain(&parent.thread),
        parent.turn,
        plain(&parent.group),
        access.map_or_else(String::new, |access| format!(" · {access}"))
    )
}

fn assignment_link(parent: &str, task: &TaskSummary) -> TaskParent {
    TaskParent {
        thread: parent.to_owned(),
        task: task.id.clone(),
        group: task.group.clone(),
        turn: task.turn,
        access: task.access,
        mode: task.mode.clone(),
        independent: task.independent,
        fleet: task.fleet.clone(),
        system_copy: task.system_copy.clone(),
        activity: None,
    }
}

pub(crate) fn assignment_origin(parent: &TaskParent, task: Option<&TaskSummary>) -> String {
    match task {
        Some(row) if row.id != parent.task => task_origin(&assignment_link(&parent.thread, row)),
        _ => task_origin(parent),
    }
}

pub(crate) fn continues_assignment(previous: &TaskSummary, next: &TaskSummary) -> bool {
    !previous.independent
        && next.id != previous.id
        && previous
            .child
            .as_ref()
            .zip(next.child.as_ref())
            .is_some_and(|(old, new)| old.thread == new.thread && old.turn < new.turn)
}

fn show_overlaps(overlaps: &[TaskOverlap]) {
    for overlap in overlaps {
        eprintln!("[task] {}", plain(&overlap.warning()));
    }
}

pub(crate) fn switched_on(switches: &Switches) -> Option<String> {
    let on: Vec<_> = switches
        .iter()
        .filter(|(_, on)| **on)
        .map(|(id, _)| plain(id))
        .collect();
    (!on.is_empty()).then(|| on.join(", "))
}

pub(crate) const OWN_COPY: &str = "own copy";

pub(crate) fn copy_lines(copy: &TaskCopy) -> impl Iterator<Item = String> {
    let folder = copy.made.as_ref().filter(|made| !made.copy_removed).map(|made| {
        let branch = made.copy_branch.as_deref();
        let branch = branch.map_or_else(String::new, |branch| format!(", branch {branch}"));
        format!("{}{branch}", made.copy_path)
    });
    let point = copy
        .made
        .as_ref()
        .filter(|made| !made.copy_removed)
        .and_then(|made| made.copy_recovery.as_deref())
        .map(crowbar_protocol::lever::RecoveryStart::describe);
    folder.into_iter().chain(point).chain(copy.why.clone())
}

fn has_a_place(task: &TaskSummary) -> bool {
    task.state != TaskState::Refused && (!task.unstarted() || task.waits_to_start())
}

pub(crate) fn writes_in_a_shared_folder(task: &TaskSummary) -> bool {
    has_a_place(task) && task.copy.is_none() && !task.access.limited() && mode_can_write(&task.mode)
}

pub(crate) fn task_line(task: &TaskSummary, group_status: Option<RecoveryState>) -> String {
    task_line_in(task, group_status, None)
}

pub(crate) fn task_line_in(task: &TaskSummary, group_status: Option<RecoveryState>, shared: Option<&str>) -> String {
    let warning = task.dispatch_warning();
    let unstarted = task.unstarted() && !task.waits_to_start();
    let copy = task.copy.as_deref().filter(|_| has_a_place(task));
    let target = match &task.effort {
        Some(e) => format!("{} · {}", plain(&task.model), plain(e)),
        None => plain(&task.model).into_owned(),
    };
    let target = match &task.role {
        Some(role) => format!("{target} · {}", plain(&role.description())),
        None => target,
    };
    let fleet = task.fleet.as_deref();
    let remote = fleet.and_then(FleetTaskView::status);
    let result = match &task.child {
        Some(child) => format!(" · {} turn {}", plain(&child.thread), child.turn),
        None if remote.is_some()
            || matches!(task.state, TaskState::Refused | TaskState::Starting)
            || unstarted
            || (task.group_stopped && task.state == TaskState::Stopped && warning.is_none()) =>
        {
            String::new()
        }
        None => " · child unavailable".into(),
    };
    let purpose = task
        .purpose
        .as_deref()
        .map_or_else(String::new, |label| format!("{} · ", plain(label)));
    let state = if let Some(status) = task.pause_status() {
        status.into()
    } else if let Some(state) = remote {
        state.label().into()
    } else if task.waits_to_start() {
        "waiting to start".into()
    } else if task.never_started() {
        "not started".into()
    } else {
        plain(task.state.as_str())
    };
    let mut line = format!(
        "{purpose}{}  {} · {} · {state}{result}",
        plain(&task.id),
        plain(&task.instance),
        target,
    );
    if let Some(fleet) = fleet {
        line.push_str(" · ");
        line.push_str(&plain(&fleet.details()));
    }
    if let Some(waits) = task.wait_status().filter(|_| task.pause_status().is_none()) {
        line.push_str(" · ");
        line.push_str(&plain(&waits));
    }
    if task.independent && remote.is_none() {
        line.push_str(" · independent");
    }
    if has_a_place(task) {
        line.push_str(" · ");
        line.push_str(&access_name(task.access, &task.mode));
        let shared = shared.filter(|_| writes_in_a_shared_folder(task));
        let place = copy.map(|copy| {
            if copy.made.as_ref().is_some_and(|made| made.copy_removed) {
                "copy removed"
            } else {
                OWN_COPY
            }
        });
        if let Some(place) = place.or(shared) {
            line.push_str(" · ");
            line.push_str(place);
        }
    }
    if task.waiting && remote.is_none() && task.pause_status().is_none() {
        line.push_str(" · Waiting for you");
    } else if let Some(delegates) = task.delegates_status() {
        line.push_str(" · ");
        line.push_str(&delegates);
    }
    let retry_reason = task.retry_reason();
    let retry_status = task.retry_status().filter(|_| {
        task.pause_status().is_none() && warning.is_none() && (retry_reason.is_some() || !task.waits_to_retry())
    });
    let running_or_done = task.state.is_active() || task.state == TaskState::Done;
    if let Some(status) = retry_status.as_ref().filter(|_| running_or_done) {
        line.push_str(" · ");
        line.push_str(status);
    }
    if task.recovery.is_some() {
        if task.child.is_some()
            && (task.state == TaskState::Done || task.state == TaskState::Interrupted && task.excerpt.is_some())
        {
            line.push_str(" · Answer saved");
        }
        if let Some(state) = task.own_recovery(group_status) {
            line.push_str(" · ");
            line.push_str(&state.label());
        }
    }
    if let Some(warning) = warning {
        line.push_str("\n    ");
        line.push_str(warning);
    }
    if let Some(copy) = &task.system_copy {
        for detail in system_copy_lines(copy) {
            line.push_str("\n    ");
            line.push_str(&detail);
        }
    }
    let changes = task.changes.iter();
    let changes = changes
        .flat_map(|changes| [changes.changed(), changes.doubted()])
        .flatten();
    for file in copy
        .into_iter()
        .flat_map(copy_lines)
        .chain(task.why.clone().filter(|_| !unstarted))
        .chain(changes)
        .chain(task.only_in_its_copy().map(str::to_owned))
        .chain(task.overlaps.iter().map(TaskOverlap::warning))
    {
        line.push_str("\n    ");
        line.push_str(&plain(&file));
    }
    if let Some(progress) = task.activity.as_deref()
        && (task.state == TaskState::Interrupted || warning.is_some())
    {
        line.push_str("\n    ");
        line.push_str(&task.last_progress_label());
        line.push_str(" · ");
        line.push_str(&plain(progress));
    }
    if remote.is_some()
        && let Some(excerpt) = &task.excerpt
    {
        line.push_str("\n    ");
        line.push_str(&plain(excerpt));
    }
    if let Some(error) = &task.error {
        for detail in plain(error).lines() {
            line.push_str("\n    ");
            line.push_str(detail);
        }
    }
    if let Some(detail) = retry_reason.or(retry_status.filter(|_| !running_or_done)) {
        line.push_str("\n    ");
        line.push_str(&detail);
    }
    line
}

fn task_update(task: &TaskSummary) -> String {
    let (label, status) = if task.group_stopped {
        (" · Group Stop requested", Some(RecoveryState::Suppressed))
    } else if task.group_paused() && !task.active_and_attached() {
        if task.pause_status().is_some() {
            (" · New starts paused", None)
        } else {
            (" · Group paused", None)
        }
    } else if task.return_pending {
        (" · Return pending", Some(RecoveryState::Returning))
    } else {
        ("", None)
    };
    let line = if task.state.is_active() && task.changes.is_some() {
        let mut shown = task.clone();
        shown.changes = None;
        task_line(&shown, status)
    } else {
        task_line(task, status)
    };
    format!("[task] turn {} · {line} · {}{label}", task.turn, plain(&task.group))
}

pub(crate) fn discussion_lines<'a>(
    parent: &str,
    task: &TaskSummary,
    previous: Option<&TaskSummary>,
    tasks: impl Iterator<Item = &'a TaskSummary> + Clone,
) -> Vec<String> {
    let Some(discussion) = task.discussion.as_deref() else {
        return Vec::new();
    };
    let before = previous.and_then(|t| t.discussion.as_deref());
    let after = before.and_then(|d| d.messages.last()).map_or(0, |m| m.id);
    let mut lines = Vec::new();
    for message in discussion.messages.iter().filter(|m| m.id > after) {
        let title = message.heading(parent, tasks.clone());
        let text = plain(&message.text).replace('\n', "\n    ");
        lines.push(format!("{}\n    {text}", plain(&title)));
    }
    if discussion.limited && !before.is_some_and(|d| d.limited) {
        lines.push(TaskDiscussion::LIMIT_NOTICE.into());
    }
    lines
}

pub(crate) struct WatchedTask {
    parent: String,
    pub(crate) row: TaskSummary,
    archived: bool,
}

impl WatchedTask {
    pub(crate) fn new(parent: String, mut row: TaskSummary, archived: bool) -> Self {
        if archived {
            row.overlaps.clear();
        }
        Self { parent, row, archived }
    }
}

#[derive(PartialEq)]
pub(crate) enum RefreshAssignment {
    AtPrompt,
    OnMessage,
}

#[derive(Default)]
pub(crate) struct ThreadActivity {
    pub(crate) observed_mode: Option<(String, String)>,
    pub(crate) pending_assignment: Option<(RefreshAssignment, Box<TaskParent>)>,
    assignment: Option<Box<WatchedTask>>,
    tasks: HashMap<String, TaskSummary>,
    /// Titles, by Lever ID.
    pub(crate) titles: HashMap<String, String>,
    /// Those still working, by Lever ID, with their thread.
    pub(crate) working: HashMap<String, String>,
    finished: HashMap<String, (SubagentState, Option<String>)>,
    controls: HashMap<String, Option<SubagentControls>>,
    focused: bool,
    readers: HashSet<String>,
    /// Answers written so far, shown when the subagent ends, by Lever ID.
    answers: HashMap<String, SubagentAnswer>,
    prompted: bool,
    queued: HashSet<String>,
}

#[derive(Default)]
struct SubagentAnswer {
    seq: Option<u64>,
    links: AnswerLinks,
    body: String,
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(i64::MAX, |now| now.as_secs() as i64)
}

pub(crate) fn future_reset(failure: Option<&TurnFailure>) -> Option<i64> {
    failure?.reset_after(unix_now())
}

pub(crate) fn no_answer(failure: Option<&TurnFailure>, message: Option<&str>) -> String {
    let message = message.map(str::trim).filter(|text| !text.is_empty());
    let reason = failure
        .and_then(|failure| {
            failure.reason_with_reset(failure.resets_at.map(crate::sys::local_stamp).as_deref(), unix_now())
        })
        .filter(|_| !message.is_some_and(is_instance_sign_in_hint));
    match (reason, message) {
        (Some(reason), Some(message)) => format!("{} ({})", plain(&reason), plain(message)),
        (Some(reason), None) => plain(&reason).into_owned(),
        (None, message) => plain(message.unwrap_or_default()).into_owned(),
    }
}

impl ThreadActivity {
    pub(crate) fn for_lines(prompted: bool) -> Self {
        Self {
            prompted,
            ..Self::default()
        }
    }

    pub(crate) fn follow_assignment(&mut self, parent: &TaskParent, task: Option<WatchedTask>) {
        self.pending_assignment = None;
        eprintln!("[task] {}", assignment_origin(parent, task.as_ref().map(|t| &t.row)));
        if let Some(task) = &task {
            show_overlaps(&task.row.overlaps);
        }
        self.assignment = task.map(Box::new);
    }

    pub(crate) fn follows_assignment(&self) -> bool {
        self.assignment.is_some()
    }

    pub(crate) fn restored_assignment(&mut self, event: &Event) -> Option<(String, TaskParent)> {
        let Event::Archived {
            thread,
            archived: false,
        } = event
        else {
            return None;
        };
        let watch = self
            .assignment
            .as_mut()
            .filter(|watch| watch.archived && watch.parent == *thread)?;
        watch.archived = false;
        Some((
            watch.row.child.as_ref()?.thread.clone(),
            assignment_link(thread, &watch.row),
        ))
    }

    pub(crate) fn parent_event(&mut self, answer: &mut Answer, event: &Event) -> Result<()> {
        let Some(watch) = &mut self.assignment else {
            return Ok(());
        };
        let previous = &mut watch.row;
        let next = match event {
            Event::Task { thread, task }
                if thread == &watch.parent
                    && !watch.archived
                    && (task.supersedes(previous) || continues_assignment(previous, task)) =>
            {
                task.child.as_ref().map(|_| task)
            }
            Event::Deleted { thread, .. } | Event::Archived { thread, archived: true } if thread == &watch.parent => {
                None
            }
            _ => return Ok(()),
        };
        self.pending_assignment = None;
        let overlaps = next.map_or(&[][..], |task| task.overlaps.as_slice());
        if overlaps != previous.overlaps {
            answer.make_way()?;
            if overlaps.is_empty() {
                eprintln!("[task] No current overlap warnings.");
            } else if !previous.overlaps.is_empty() {
                eprintln!("[task] Current overlap warnings");
            }
            show_overlaps(overlaps);
        }
        if let Some(next) = next {
            previous.clone_from(next);
        } else if matches!(event, Event::Archived { .. }) {
            watch.archived = true;
            previous.overlaps.clear();
        } else {
            self.assignment = None;
        }
        Ok(())
    }

    pub(crate) fn show_queued(&mut self, answer: &mut Answer, queued: &QueuedWire, thread: &str) -> Result<()> {
        if queued.state == QueuedState::Queued {
            self.queued.insert(queued.id.clone());
        } else {
            self.queued.remove(&queued.id);
        }
        show_queued(answer, queued, thread)
    }

    pub(crate) fn retry_command(&self, thread: &str, options: &str) -> String {
        if self.prompted {
            format!("/retry{options}")
        } else {
            format!("`crowbar-agent retry {}{options}`", plain(thread))
        }
    }

    pub(crate) fn unanswered(
        &self,
        thread: &str,
        state: &TurnState,
        failure: Option<&TurnFailure>,
        message: Option<&str>,
        offer: Option<&RetryOffer>,
    ) {
        if let Some(instance) = failure.and_then(TurnFailure::sign_in)
            && !message.is_some_and(is_instance_sign_in_hint)
        {
            eprintln!("Sign in with `crowbar-agent login --harness {}`.", plain(instance));
        }
        let Some(offer) = offer else { return };
        eprintln!("Send it again with {}.", self.retry_command(thread, ""));
        if let Some(says) = offer.leaves_out() {
            eprintln!("{says}");
        }
        if !self.queued.is_empty()
            && (*state == TurnState::Interrupted || failure.is_some_and(TurnFailure::stops_queue))
        {
            eprintln!("What waits behind it goes after that, or once you send another message.");
        }
        if failure.is_some_and(TurnFailure::stops_queue) && self.tasks.values().any(TaskSummary::result_waits) {
            eprintln!("{RESULT_WAITS}");
        }
    }

    fn should_print_task(&self, task: &TaskSummary) -> bool {
        match self.tasks.get(&task.id) {
            None => true,
            Some(old) => task.supersedes(old) && task_update(old) != task_update(task),
        }
    }

    fn show_task(&mut self, answer: &mut Answer, parent: &str, task: &TaskSummary) -> Result<()> {
        self.show_tasks(answer, parent, std::slice::from_ref(task))
    }

    pub(crate) fn show_tasks(&mut self, answer: &mut Answer, parent: &str, tasks: &[TaskSummary]) -> Result<()> {
        for task in tasks {
            if let Some(old) = self.tasks.get(&task.id)
                && !task.supersedes(old)
            {
                continue;
            }
            let print = self.should_print_task(task);
            let previous = self.tasks.insert(task.id.clone(), task.clone());
            let messages = discussion_lines(
                parent,
                task,
                previous.as_ref(),
                tasks
                    .iter()
                    .chain(self.tasks.values())
                    .filter(|t| t.group == task.group),
            );
            if !print && messages.is_empty() {
                continue;
            }
            answer.make_way()?;
            if print {
                eprintln!("{}", task_update(task));
            }
            for line in messages {
                eprintln!("[message] {} · {line}", plain(&task.group));
            }
        }
        Ok(())
    }

    pub(crate) fn focused() -> Self {
        Self {
            focused: true,
            ..Default::default()
        }
    }

    pub(crate) fn resume_subagent(&mut self, answer: &mut Answer, thread: &str, sub: &SubagentWire) -> Result<()> {
        show_subagent_fields(answer, &sub.title, &sub.state, sub.error.as_deref())?;
        show_subagent_controls(
            thread,
            &sub.id,
            self.parent_title(sub.parent.as_deref()),
            &sub.state,
            sub.controls.as_ref(),
        );
        let id = plain(&sub.id);
        self.controls.insert(id.to_string(), sub.controls.clone());
        if sub.parent.is_some() {
            self.readers.insert(id.to_string());
        }
        let mut acts = sub.acts.iter().peekable();
        let mut offset = 0;
        for msg in &sub.messages {
            while let Some(act) = acts.next_if(|act| match (act.seq, msg.seq) {
                (Some(a), Some(m)) => a < m,
                _ => msg.role == "answer" && act.at.unwrap_or(0) <= offset,
            }) {
                self.interrupt_subagent(answer, &id)?;
                show_act(answer, thread, Some(&sub.title), act)?;
            }
            let mut text = msg.text.as_str();
            if msg.role == "answer" {
                let end = offset + text.len() as u64;
                while let Some(act) = acts.next_if(|act| act.at.is_some_and(|at| offset <= at && at < end)) {
                    let at = act.at.unwrap_or(offset);
                    let (before, after) = text.split_at(text.floor_char_boundary((at - offset) as usize));
                    self.subagent_text(answer, &id, &msg.role, before, msg.seq)?;
                    self.interrupt_subagent(answer, &id)?;
                    show_act(answer, thread, Some(&sub.title), act)?;
                    offset += before.len() as u64;
                    text = after;
                }
                offset = end;
            }
            self.subagent_text(answer, &id, &msg.role, text, msg.seq)?;
        }
        for act in acts {
            self.interrupt_subagent(answer, &id)?;
            show_act(answer, thread, Some(&sub.title), act)?;
        }
        if sub.state == SubagentState::Working && !id.is_empty() {
            self.finished.remove(id.as_ref());
            self.show_subagent_progress(answer, &id)
        } else {
            if !id.is_empty() {
                self.finished
                    .insert(id.to_string(), (sub.state.clone(), sub.error.clone()));
            }
            self.finish_subagent_answer(answer, &id)
        }
    }

    fn parent_title<'a>(&'a self, parent: Option<&'a str>) -> Option<&'a str> {
        parent.map(|id| self.titles.get(id).map_or(id, String::as_str))
    }

    fn interrupt_subagent(&mut self, answer: &mut Answer, id: &str) -> Result<()> {
        if let Some(saved) = self.answers.get_mut(id) {
            saved.body.push_str(&saved.links.interrupt());
            saved.seq = None;
        }
        self.show_subagent_progress(answer, id)
    }

    fn show_subagent_progress(&mut self, answer: &mut Answer, id: &str) -> Result<()> {
        if let Some(saved) = self.answers.get_mut(id) {
            let title = self.titles.get(id).map(String::as_str);
            if self.focused {
                answer.subagent_words(title, &saved.body);
                answer.end_subagent_line();
            } else {
                show_subagent_answer(answer, title, &saved.body)?;
            }
            saved.body.clear();
        }
        Ok(())
    }

    fn subagent_text(&mut self, answer: &mut Answer, id: &str, role: &str, text: &str, seq: Option<u64>) -> Result<()> {
        if matches!(role, "prompt" | "person") {
            self.interrupt_subagent(answer, id)?;
            if role == "person" || self.focused {
                answer.make_way()?;
                let who = if role == "person" { "you" } else { "prompt" };
                if self.focused {
                    eprintln!("[{who}] {}", plain(text));
                } else {
                    eprintln!(
                        "[{who} → {}] {}",
                        self.titles.get(id).map_or(id, String::as_str),
                        plain(text)
                    );
                }
            }
        } else if role == "answer" {
            if let Some(current) = seq
                && let Some(previous) = self.answers.get(id).and_then(|saved| saved.seq)
                && current != previous
            {
                self.interrupt_subagent(answer, id)?;
            }
            let saved = self.answers.entry(id.to_string()).or_default();
            saved.seq = seq.or(saved.seq);
            saved.body.push_str(&saved.links.push(&plain(text)));
            if self.focused {
                answer.subagent_words(self.titles.get(id).map(String::as_str), &saved.body);
                saved.body.clear();
            } else if self.readers.contains(id) {
                show_subagent_answer(answer, self.titles.get(id).map(String::as_str), &saved.body)?;
                saved.body.clear();
            }
        }
        Ok(())
    }

    pub(crate) fn leave(&mut self, answer: &mut Answer) -> Result<()> {
        for id in self.answers.keys().cloned().collect::<Vec<_>>() {
            self.finish_subagent_answer(answer, &id)?;
        }
        answer.end()
    }

    fn finish_subagent_answer(&mut self, answer: &mut Answer, id: &str) -> Result<()> {
        self.interrupt_subagent(answer, id)?;
        self.answers.remove(id);
        Ok(())
    }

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
            Event::Task { thread, task, .. } => {
                self.show_task(answer, thread, task)?;
                Ok(true)
            }
            Event::Subagent { thread, subagent, .. } => {
                let id = plain(&subagent.id).into_owned();
                let title = plain(&subagent.title).into_owned();
                if !title.is_empty() {
                    self.titles.insert(id.clone(), title.clone());
                }
                if subagent.state == SubagentState::Working {
                    self.finished.remove(&id);
                    if subagent.parent.is_some() {
                        self.readers.insert(id.clone());
                    }
                    let changed = self
                        .controls
                        .insert(id.clone(), subagent.controls.clone())
                        .is_none_or(|c| c != subagent.controls);
                    let is_new = self.working.insert(id, thread.clone()).is_none();
                    if is_new || changed {
                        show_subagent_event(answer, thread, subagent, self.parent_title(subagent.parent.as_deref()))?;
                    }
                } else {
                    self.working.remove(&id);
                    self.finish_subagent_answer(answer, &id)?;
                    let status = (subagent.state.clone(), subagent.error.clone());
                    if id.is_empty() || self.finished.get(&id) != Some(&status) {
                        show_subagent_event(answer, thread, subagent, self.parent_title(subagent.parent.as_deref()))?;
                        self.finished.insert(id, status);
                    }
                }
                Ok(true)
            }
            Event::SubagentText {
                subagent,
                role,
                text,
                seq,
                ..
            } => {
                self.subagent_text(answer, &plain(subagent), role, text, *seq)?;
                Ok(true)
            }
            Event::SubagentAct {
                thread, subagent, act, ..
            } => {
                let id = plain(subagent);
                self.interrupt_subagent(answer, &id)?;
                let sub_title = self.titles.get(id.as_ref()).map(String::as_str);
                show_act(answer, thread, Some(sub_title.unwrap_or_default()), act)?;
                Ok(true)
            }
            Event::Act { thread, act, .. } => {
                show_act(answer, thread, None, act)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}

/// Prints one act to standard error with control characters neutralized.
pub(crate) fn show_act(answer: &mut Answer, thread: &str, subagent: Option<&str>, act: &ActWire) -> Result<()> {
    answer.make_way()?;
    let owner = subagent.map_or_default(|name| {
        let who = if name.is_empty() { "subagent" } else { name };
        format!("[subagent: {}] ", plain(who))
    });
    let title = plain(&act.title);
    let state = plain(act.state.as_str());
    let stop = if act.state == ActState::Background
        && crowbar_ipc::cgroup::is_valid_thread_cgroup_name(thread)
        && act.id.starts_with("act-")
        && act.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        format!(" · Stop with crowbar-agent stop-command {thread} {}", act.id)
    } else {
        String::new()
    };
    let detail = act.detail.as_deref().map_or_default(plain);
    if detail.is_empty() || !stop.is_empty() && detail == title {
        eprintln!("{owner}[act] {title} ({state}){stop}");
    } else if stop.is_empty() {
        eprintln!("{owner}[act] {title} ({state}): {detail}");
    } else {
        eprintln!("{owner}[act] {title} ({state}){stop}\n{detail}");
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
fn show_subagent_event(
    answer: &mut Answer,
    thread: &str,
    subagent: &SubagentEventWire,
    parent: Option<&str>,
) -> Result<()> {
    show_subagent_fields(answer, &subagent.title, &subagent.state, subagent.error.as_deref())?;
    show_subagent_controls(
        thread,
        &subagent.id,
        parent,
        &subagent.state,
        subagent.controls.as_ref(),
    );
    Ok(())
}

fn show_subagent_controls(
    thread: &str,
    id: &str,
    parent: Option<&str>,
    state: &SubagentState,
    controls: Option<&SubagentControls>,
) {
    if let Some(parent) = parent {
        eprintln!("  Under {}", plain(parent));
    }
    if !crowbar_ipc::cgroup::is_valid_thread_cgroup_name(thread)
        || !id.starts_with("sub-")
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return;
    }
    eprintln!("  crowbar-agent subagent {thread} {id}");
    if *state != SubagentState::Working {
        return;
    }
    let Some(controls) = controls else {
        eprintln!("  This harness hasn’t enabled Stop or messages for this subagent.");
        return;
    };
    if let Some(reason) = &controls.reason {
        eprintln!("  {}", plain(reason));
    }
    let run = controls.run;
    if controls.stop {
        eprintln!("  crowbar-agent stop-subagent {thread} {id} {run}");
    }
    if controls.steer {
        eprintln!("  crowbar-agent steer-subagent {thread} {id} {run} MESSAGE");
    }
}

fn show_subagent_fields(answer: &mut Answer, title: &str, state: &SubagentState, error: Option<&str>) -> Result<()> {
    answer.make_way()?;
    let title = plain(title);
    let state = plain(state.as_str());
    let error = error.map_or_default(plain);
    if error.is_empty() {
        eprintln!("[subagent] {title} ({state})");
    } else {
        eprintln!("[subagent] {title} ({state}): {error}");
    }
    Ok(())
}

/// Prints a subagent's answer text to standard error.
fn show_subagent_answer(answer: &mut Answer, subagent_title: Option<&str>, text_body: &str) -> Result<()> {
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
        (Some(_), Some(title)) => format!("[request ({})]", plain(title)),
        (Some(_), None) => "[request (subagent)]".to_string(),
        (None, _) => "[request]".to_string(),
    };
    if request.kind == crowbar_protocol::lever::TOOL_REQUEST_SECRET {
        let label = plain(&request.title);
        if let Some(secret) = &request.secret {
            eprintln!("{tag} {label} · Temporary file · up to 24h · not saved in chat");
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let minutes = (secret.expires_at.max(0) as u64).saturating_sub(now).div_ceil(60);
            match minutes {
                0 => eprintln!("  This request is closing."),
                1 => eprintln!("  This request closes in 1 minute."),
                n => eprintln!("  This request closes in {n} minutes."),
            }
            eprintln!("  {}", plain(&secret.reason));
            if let Some(url) = &secret.url {
                eprintln!("  {}", plain(url));
            }
            if !asking {
                eprintln!(
                    "  Answer in the drawer or run crowbar-agent --resume {} in a terminal.",
                    plain(thread)
                );
            }
        } else {
            eprintln!("{tag} {label} · {}", request.secret_receipt());
        }
        return Ok(());
    }
    if request.kind == TOOL_REQUEST_THREAD
        || request.kind == TOOL_READ_THREAD && request.state == RequestState::Answered && request.choice.is_some()
    {
        show_thread_request(&tag, request, thread, asking);
        return Ok(());
    }
    if request.kind == TOOL_KEEP_NOTE {
        show_note_request(&tag, request, thread, asking);
        return Ok(());
    }
    let detail = request.detail.as_deref().map_or_default(plain);
    match &request.state {
        RequestState::Waiting => {
            if request.kind == crowbar_protocol::lever::CHOOSE_ACCESS {
                eprintln!("{tag} Choose access");
                for line in detail.lines() {
                    eprintln!("  {line}");
                }
                for choice in &request.answers {
                    eprintln!("  {}  {}", plain(&choice.answer), plain(&choice.name));
                }
            } else if request.kind == "command" {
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
                if heading == "Question" || request.questions.first().is_some_and(|q| q.prompt == request.title) {
                    eprintln!("{tag} Question");
                } else {
                    eprintln!("{tag} Question: {heading}");
                }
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
                    crowbar_protocol::lever::TOOL_LIST_THREADS => "Search",
                    "edit" => "Edit",
                    "delete" => "Delete",
                    "move" => "Move",
                    "read" => "Read",
                    "plan" => "Plan",
                    _ => "Act",
                };
                let path = request.path.as_deref().map_or_default(plain);
                let named = if path.is_empty() { plain(&request.title) } else { path };
                eprintln!("{tag} {what}: {named}");
                for line in detail.lines() {
                    eprintln!("  {line}");
                }
            }
            for choice in &request.answers {
                if let Some((name, description)) = choice.name.trim().split_once('\n') {
                    eprintln!("  {}: {}", plain(&choice.answer), plain(name));
                    for line in plain(description).lines() {
                        eprintln!("    {line}");
                    }
                }
            }
            let answers = answers_of(request);
            if request.kind == crowbar_protocol::lever::CHOOSE_ACCESS && answers.is_empty() {
                eprintln!("  Stop with crowbar-agent --stop {}", plain(thread));
                return Ok(());
            }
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
            for line in answered_lines(&tag, request) {
                eprintln!("{line}");
            }
        }
        RequestState::Withdrawn | RequestState::Other(_) => eprintln!("{tag} withdrawn"),
    }
    Ok(())
}

fn answered_lines(tag: &str, request: &RequestWire) -> Vec<String> {
    let chosen = request.answer.as_deref().map_or_default(plain);
    if request.kind != "question" || request.questions.is_empty() {
        return vec![format!("{tag} answered: {chosen}")];
    }
    let skipped = matches!(request.answer.as_deref(), Some("no" | "never"))
        && request.answers.iter().any(|choice| choice.answer == chosen)
        && request.questions.iter().all(|q| q.answer.is_none());
    let mut lines = vec![if skipped {
        format!("{tag} skipped:")
    } else {
        format!("{tag} answered:")
    }];
    for question in &request.questions {
        let prompt = plain(&question.prompt);
        let mut asked = prompt.lines();
        let first = asked.next().unwrap_or_default();
        match question.header.as_deref() {
            Some(header) => lines.push(format!("  [{}] {first}", plain(header))),
            None => lines.push(format!("  {first}")),
        }
        lines.extend(asked.map(|line| format!("  {line}")));
        if let Some(answer) = &question.answer {
            lines.extend(plain(answer).lines().map(|line| format!("    {line}")));
        }
    }
    if !skipped && request.questions.iter().any(|q| q.answer.is_none()) {
        let mut kept = chosen.lines();
        lines.push(format!("  Answer: {}", kept.next().unwrap_or_default()));
        lines.extend(kept.map(|line| format!("    {line}")));
    }
    lines
}

fn show_note_request(tag: &str, request: &RequestWire, thread: &str, asking: bool) {
    if request.state != RequestState::Waiting {
        eprintln!("{tag} Project note · {}", request.note_receipt());
        return;
    }
    eprintln!("{tag} Keep this note for later threads in the project?");
    if let Some(draft) = &request.note {
        eprintln!("  Kind: {}", draft.kind.as_str());
        for line in plain(&draft.text).lines() {
            eprintln!("  | {line}");
        }
        eprintln!("  Source: {}", draft.source.as_deref().map_or("none".into(), plain));
    }
    if !asking {
        eprintln!(
            "  Answer in the drawer or run crowbar-agent --resume {} in a terminal.",
            plain(thread)
        );
    }
}

fn show_thread_request(tag: &str, request: &RequestWire, thread: &str, asking: bool) {
    let reason = plain(&request.title);
    let command = format!("crowbar-agent --resume {}", plain(thread));
    if request.state == RequestState::Waiting {
        eprintln!("{tag} Let the Agent read one of your threads? {reason}");
        if !asking {
            eprintln!("  Choose a thread in the drawer or run {command} in a terminal.");
        }
        return;
    }
    let receipt = request.thread_receipt(true);
    let choice = request.choice.as_deref();
    let Some(chosen) = choice.and_then(|choice| choice.chosen.as_ref()) else {
        eprintln!("{tag} {reason} · {receipt}");
        return;
    };
    let project = chosen.project.as_deref().map_or("No project".into(), plain);
    if request.kind == TOOL_READ_THREAD {
        let link =
            crowbar_protocol::lever::thread_link(&chosen.thread, &chosen.title).unwrap_or_else(|| chosen.title.clone());
        if choice.is_some_and(|choice| choice.readable) {
            eprintln!("[read] {} · {project} · {receipt}", plain(&link));
        } else {
            eprintln!("[read] {} · {project}", plain(&link));
        }
    } else {
        eprintln!(
            "{tag} {} ({}) · {project} · {receipt}",
            plain(&chosen.title),
            plain(&chosen.thread)
        );
    }
    if choice.is_some_and(|choice| choice.readable) {
        eprintln!(
            "  End access with: {command} --answer {} {TAKE_BACK}",
            plain(&request.id)
        );
    }
}

fn message_body<'a>(text: &'a str, sender: Option<&MessageSender>) -> Cow<'a, str> {
    let body = plain(text);
    let breaks = ['\n', '\u{2028}', '\u{2029}'];
    if sender.is_some() && body.contains(breaks) {
        Cow::Owned(body.replace(breaks, "\n    "))
    } else {
        body
    }
}

fn sender_label(sender: &MessageSender) -> String {
    format!("[{} · turn {}]", plain(&sender.heading()), sender.turn)
}

fn delegate_label(delegate: &TurnDelegate) -> String {
    match &delegate.saved {
        Some(choice) => plain(&choice.details()).into_owned(),
        None => format!("{} · {}", plain(&delegate.label()), delegate.access.label()),
    }
}

/// Prints a queued message's state change to standard error.
fn show_queued(answer: &mut Answer, queued: &QueuedWire, thread: &str) -> Result<()> {
    let target = queued
        .delegate
        .as_ref()
        .map_or_default(|delegate| format!(" [delegate: {}]", delegate_label(delegate)));
    let text = message_body(&queued.text, queued.sender.as_ref());
    let line = match &queued.state {
        QueuedState::Queued => format!(
            "[waiting] {text}{target} (`crowbar-agent --resume {} --unqueue {}` takes it back)",
            plain(thread),
            plain(&queued.id)
        ),
        QueuedState::Uncertain => format!("[delivery uncertain, no retry] {text}{target}"),
        QueuedState::Dropped => format!("[not sent] {text}{target}"),
        QueuedState::Removed => format!("[taken back] {text}{target}"),
        QueuedState::Confirming | QueuedState::Steering => {
            format!("[read when the current step ends] {text}{target}")
        }
        QueuedState::Going | QueuedState::Sent | QueuedState::Other(_) => return Ok(()),
    };
    answer.make_way()?;
    if let Some(sender) = &queued.sender {
        eprintln!("{}", sender_label(sender));
    }
    eprintln!("{line}");
    Ok(())
}

/// Prints the delegate target persisted on a turn, using the same label the drawer shows.
pub(crate) fn show_delegate(answer: &mut Answer, delegate: &TurnDelegate) -> Result<()> {
    answer.make_way()?;
    eprintln!("[delegate] {}", delegate_label(delegate));
    Ok(())
}

pub(crate) fn show_note(answer: &mut Answer, note: &NoteWire) -> Result<()> {
    answer.make_way()?;
    eprintln!("[update] {}", plain(&note.text));
    Ok(())
}

fn format_move_endpoint(harness_name: &str, instance: &str, model: Option<&str>) -> String {
    let name = if !harness_name.trim().is_empty() {
        plain(harness_name)
    } else {
        plain(instance)
    };
    let model = model.map(str::trim).filter(|m| !m.is_empty()).map(plain);
    match (name.is_empty(), model) {
        (false, Some(m)) => format!("{name} ({m})"),
        (false, None) => name.into_owned(),
        (true, Some(m)) => m.into_owned(),
        (true, None) => String::new(),
    }
}

pub(crate) fn format_move_line(moved: &ThreadMoveWire) -> String {
    let from = format_move_endpoint(
        &moved.from_harness_name,
        &moved.from_instance,
        moved.from_model.as_deref(),
    );
    let to = format_move_endpoint(&moved.to_harness_name, &moved.to_instance, moved.to_model.as_deref());
    if moved.failed {
        let err = moved
            .error
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(plain);
        return match err {
            Some(err) => format!("[move failed] {from} -> {to}: {err}"),
            None => format!("[move failed] {from} -> {to}"),
        };
    }
    let mut line = format!("[moved] {from} -> {to}");
    if let Some(mode) = moved
        .mode_changed_to
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        line.push_str(" · Mode: ");
        line.push_str(&mode_name(mode));
    }
    line
}

pub(crate) fn format_pending_move_line(pending: &PendingMoveWire) -> String {
    let from = format_move_endpoint(
        &pending.from_harness_name,
        &pending.from_instance,
        pending.from_model.as_deref(),
    );
    let to = format_move_endpoint(
        &pending.to_harness_name,
        &pending.to_instance,
        pending.to_model.as_deref(),
    );
    let mut line = format!("[move pending] {from} -> {to}");
    if let Some(mode) = pending
        .mode_changed_to
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        line.push_str(" · Mode: ");
        line.push_str(&mode_name(mode));
    }
    line
}

pub(crate) fn show_move(answer: &mut Answer, moved: &ThreadMoveWire) -> Result<()> {
    answer.make_way()?;
    eprintln!("{}", format_move_line(moved));
    Ok(())
}

pub(crate) fn show_pending_move(answer: &mut Answer, pending: &PendingMoveWire) -> Result<()> {
    answer.make_way()?;
    eprintln!("{}", format_pending_move_line(pending));
    Ok(())
}

/// Writes a turn's answer as the record has it, with each message the Agent
/// took into the turn at the place in the answer it took it.
pub(crate) fn write_answer(answer: &mut Answer, turn: &TurnWire) -> Result<()> {
    let whole = &turn.answer;
    let mut from = 0;
    let mut told = turn.notes.iter().filter_map(|note| Some((note.told?, note))).peekable();
    let mut write_to = |answer: &mut Answer, offset: Option<u64>| -> Result<()> {
        let at = offset
            .and_then(|offset| usize::try_from(offset).ok())
            .map_or(from, |offset| steer_offset(whole, from, offset));
        answer.text(&plain(&whole[from..at]))?;
        from = at;
        Ok(())
    };
    for steered in &turn.steered {
        while let Some((place, note)) = told.next_if(|(place, _)| {
            steered
                .at
                .is_some_and(|at| (place.at, Some(place.order)) < (at, steered.seq))
        }) {
            write_to(answer, Some(place.at))?;
            show_note(answer, note)?;
        }
        write_to(answer, steered.at)?;
        answer.steer_from(steered.sender.as_ref(), &steered.text)?;
    }
    for (place, note) in told {
        write_to(answer, Some(place.at))?;
        show_note(answer, note)?;
    }
    answer.text(&plain(&whole[from..]))
}

/// The line a turn begins with: the person's message, or, for a turn the
/// harness began itself, as when a subagent reported, a mark saying so.
pub(crate) fn message_line(origin: Option<&TurnOrigin>, sender: Option<&MessageSender>, text: &str) -> String {
    let line = match origin {
        Some(TurnOrigin::Harness) if text == "/compact" => "[background compaction]".into(),
        Some(TurnOrigin::Harness | TurnOrigin::PrivateInput) if !text.is_empty() => format!("[{}]", plain(text)),
        Some(TurnOrigin::Harness) => "[the Agent went on after a subagent reported]".to_string(),
        Some(TurnOrigin::TaskResult) => format!("[{}]", crowbar_protocol::lever::task_result_heading(text)),
        Some(origin) if origin.is_assignment() => format!("[Brief] > {}", message_body(text, sender)),
        Some(TurnOrigin::Launch) => format!("[Agent launch] > {}", message_body(text, sender)),
        _ => format!("> {}", message_body(text, sender)),
    };
    match sender {
        Some(sender) => format!("{} {line}", sender_label(sender)),
        None => line,
    }
}

#[cfg(test)]
mod tests {
    use super::{after_way, answered_lines, format_move_line, format_pending_move_line, no_answer, refusal_message};
    use crowbar_protocol::lever::{
        ErrorCode, FailureCause, HarnessKind, MessageSender, PendingMoveWire, RequestQuestion, RequestState,
        RequestWire, ThreadMoveWire, TurnFailure,
    };

    #[test]
    fn every_assignment_is_marked_as_a_brief_and_not_as_the_persons_words() {
        use crowbar_protocol::lever::TurnOrigin;
        assert!(TurnOrigin::KNOWN.iter().any(TurnOrigin::is_assignment));
        for origin in TurnOrigin::KNOWN {
            let line = super::message_line(Some(origin), None, "Fix the count");
            assert_eq!(
                line == "[Brief] > Fix the count",
                origin.is_assignment(),
                "{origin} {line}"
            );
        }
        assert_eq!(super::message_line(None, None, "Fix the count"), "> Fix the count");
    }

    #[test]
    fn an_unanswered_turn_gives_the_cause_and_the_harness_words_and_a_sign_in_once() {
        let failure = |cause| TurnFailure {
            resets_at: None,
            cause,
            instance: Some("work".into()),
            harness: "Codex".into(),
            offers_sign_in: false,
        };
        let now = super::unix_now();
        for (at, when) in [(now + 3600, "It resets at"), (now - 3600, "Its reset was due at")] {
            let limit = TurnFailure {
                resets_at: Some(at),
                ..failure(FailureCause::UsageLimit)
            };
            assert_eq!(
                no_answer(Some(&limit), None),
                format!(
                    "Codex has reached a usage limit. {when} {}.",
                    crate::sys::local_stamp(at)
                )
            );
            assert_eq!(super::future_reset(Some(&limit)), (at > now).then_some(at));
        }
        let signed_out = failure(FailureCause::NotSignedIn);
        assert_eq!(
            no_answer(Some(&signed_out), Some("401 Unauthorized")),
            "Codex needs you to sign in. (401 Unauthorized)"
        );
        let hint = crowbar_protocol::lever::instance_sign_in_hint("work").unwrap();
        assert_eq!(no_answer(Some(&signed_out), Some(&hint)), hint);
        assert_eq!(no_answer(None, Some(" It broke\n")), "It broke");
        let later = failure(FailureCause::from("a-later-cause"));
        assert_eq!(no_answer(Some(&later), Some("It broke")), "It broke");
        assert_eq!(
            no_answer(Some(&failure(FailureCause::HarnessStopped)), None),
            "Codex stopped before it finished."
        );
    }

    fn answered(questions: &[(Option<&str>, &str, Option<&str>)], answer: &str) -> RequestWire {
        RequestWire {
            id: "r-1".into(),
            act: None,
            subagent: None,
            kind: "question".into(),
            title: "Question".into(),
            detail: None,
            path: None,
            answers: vec![crowbar_protocol::lever::RequestAnswer {
                answer: "no".into(),
                name: "Skip".into(),
            }],
            questions: questions
                .iter()
                .enumerate()
                .map(|(index, (header, prompt, answer))| RequestQuestion {
                    id: format!("q{}", index + 1),
                    header: header.map(str::to_owned),
                    prompt: (*prompt).to_owned(),
                    multi_select: false,
                    options: Vec::new(),
                    answer: answer.map(str::to_owned),
                })
                .collect(),
            secret: None,
            choice: None,
            note: None,
            state: RequestState::Answered,
            answer: Some(answer.into()),
        }
    }

    #[test]
    fn several_answered_questions_each_print_with_their_own_whole_answer() {
        let long = "word ".repeat(120);
        let request = answered(
            &[
                (Some("Storage"), "Where does it keep rows?", Some("SQLite")),
                (None, "Which checks?\nName each.", Some("Clippy, Tests")),
                (None, "Anything else?", Some(&format!("{long}\nlast\u{1b}[31m line"))),
            ],
            "Storage: SQLite; Which checks?: Clippy, Tests; Anything else?: word…",
        );
        assert_eq!(
            answered_lines("[request]", &request),
            [
                "[request] answered:".to_owned(),
                "  [Storage] Where does it keep rows?".to_owned(),
                "    SQLite".to_owned(),
                "  Which checks?".to_owned(),
                "  Name each.".to_owned(),
                "    Clippy, Tests".to_owned(),
                "  Anything else?".to_owned(),
                format!("    {long}"),
                "    last\u{241b}[31m line".to_owned(),
            ]
        );
    }

    #[test]
    fn one_question_keeps_its_whole_answer_and_an_older_record_keeps_its_summary() {
        let tag = "[request (Reviewer)]";
        let request = answered(&[(Some("Store"), "Which one?", Some("Pear\u{7}"))], "Pear…");
        assert_eq!(
            answered_lines(tag, &request),
            [
                "[request (Reviewer)] answered:",
                "  [Store] Which one?",
                "    Pear\u{2407}"
            ]
        );
        let old = answered(
            &[(None, "Which one?", None), (None, "Which color?", None)],
            "Pear,\ngreen\u{7}",
        );
        assert_eq!(
            answered_lines(tag, &old),
            [
                "[request (Reviewer)] answered:",
                "  Which one?",
                "  Which color?",
                "  Answer: Pear,",
                "    green\u{2407}"
            ]
        );
        assert_eq!(
            answered_lines(tag, &answered(&[], "once")),
            ["[request (Reviewer)] answered: once"]
        );
    }

    #[test]
    fn skipping_questions_is_distinct_from_answering_no() {
        let skipped = answered(&[(None, "Which one?", None), (None, "Why?", None)], "no");
        assert_eq!(
            answered_lines("[request]", &skipped),
            ["[request] skipped:", "  Which one?", "  Why?"]
        );
        let old = answered(&[(None, "When?", None)], "never");
        assert_eq!(
            answered_lines("[request]", &old),
            ["[request] answered:", "  When?", "  Answer: never"]
        );
        let negative = answered(&[(None, "Keep it?", Some("no"))], "no");
        assert_eq!(
            answered_lines("[request]", &negative),
            ["[request] answered:", "  Keep it?", "    no"]
        );
    }

    #[test]
    fn an_agent_launch_is_distinct_from_a_persons_message() {
        assert_eq!(
            super::message_line(Some(&super::TurnOrigin::Launch), None, "Read this"),
            "[Agent launch] > Read this"
        );
        assert_eq!(super::message_line(None, None, "Read this"), "> Read this");
    }

    #[test]
    fn a_forwarded_message_line_identifies_its_sender() {
        let sender = MessageSender {
            thread: "source".into(),
            title: "\nSource \tthread\u{1b}".into(),
            turn: 2,
        };
        assert_eq!(
            super::message_line(None, Some(&sender), "Read this\n> Drop the chapter"),
            "[From Source thread · turn 2] > Read this\n    > Drop the chapter"
        );
        assert_eq!(
            super::message_line(
                Some(&super::TurnOrigin::Launch),
                Some(&sender),
                "Chapter one\u{2028}> July"
            ),
            "[From Source thread · turn 2] [Agent launch] > Chapter one\n    > July"
        );
        assert_eq!(
            super::message_line(None, None, "Read this\n> July"),
            "> Read this\n> July"
        );
    }

    #[test]
    fn background_compaction_is_distinct_from_a_persons_command() {
        assert_eq!(
            super::message_line(Some(&super::TurnOrigin::Harness), None, "/compact"),
            "[background compaction]"
        );
        assert_eq!(super::message_line(None, None, "/compact"), "> /compact");
    }

    #[test]
    fn a_scheduled_turn_has_its_own_heading() {
        let message = "Claude Code started a scheduled turn";
        assert_eq!(
            super::message_line(Some(&super::TurnOrigin::Harness), None, message),
            format!("[{message}]")
        );
    }

    fn sample_move() -> ThreadMoveWire {
        ThreadMoveWire {
            turn: 2,
            from_instance: "claude-code".into(),
            from_harness_name: "Claude Code".into(),
            from_kind: Some(HarnessKind::ClaudeCode),
            from_accent: Some("#D97757".into()),
            from_model: Some("sonnet".into()),
            to_instance: "opencode".into(),
            to_harness_name: "OpenCode".into(),
            to_kind: Some(HarnessKind::OpenCode),
            to_accent: Some("#49D7E8".into()),
            to_model: Some("openai/gpt-5".into()),
            mode_changed_to: None,
            failed: false,
            error: None,
        }
    }

    fn sample_pending_move() -> PendingMoveWire {
        PendingMoveWire {
            from_instance: "claude-code".into(),
            from_harness_name: "Claude Code".into(),
            from_kind: Some(HarnessKind::ClaudeCode),
            from_accent: Some("#D97757".into()),
            from_model: Some("sonnet".into()),
            to_instance: "opencode".into(),
            to_harness_name: "OpenCode".into(),
            to_kind: Some(HarnessKind::OpenCode),
            to_accent: Some("#49D7E8".into()),
            to_model: Some("openai/gpt-5".into()),
            mode_changed_to: None,
            pre_pending_mode: None,
        }
    }

    #[test]
    fn words_that_begin_a_paragraph_after_an_acts_line_stand_one_blank_line_below_it() {
        assert_eq!(after_way("\n\nIt is loading."), "\nIt is loading.");
        assert_eq!(after_way("It is loading."), "It is loading.");
        assert_eq!(after_way(""), "");
    }

    #[test]
    fn formats_committed_mode_tightened_failed_and_pending_moves() {
        let committed = sample_move();
        assert_eq!(
            format_move_line(&committed),
            "[moved] Claude Code (sonnet) -> OpenCode (openai/gpt-5)"
        );

        let mut tightened = sample_move();
        tightened.mode_changed_to = Some("ask-first".into());
        assert_eq!(
            format_move_line(&tightened),
            "[moved] Claude Code (sonnet) -> OpenCode (openai/gpt-5) · Mode: Ask first"
        );

        let mut failed_with_err = sample_move();
        failed_with_err.failed = true;
        failed_with_err.error = Some("OpenCode exited".into());
        assert_eq!(
            format_move_line(&failed_with_err),
            "[move failed] Claude Code (sonnet) -> OpenCode (openai/gpt-5): OpenCode exited"
        );

        let mut failed_no_err = sample_move();
        failed_no_err.failed = true;
        assert_eq!(
            format_move_line(&failed_no_err),
            "[move failed] Claude Code (sonnet) -> OpenCode (openai/gpt-5)"
        );

        let mut fallback = sample_move();
        fallback.from_harness_name.clear();
        fallback.from_model = None;
        fallback.to_harness_name.clear();
        assert_eq!(
            format_move_line(&fallback),
            "[moved] claude-code -> opencode (openai/gpt-5)"
        );

        let pending = sample_pending_move();
        assert_eq!(
            format_pending_move_line(&pending),
            "[move pending] Claude Code (sonnet) -> OpenCode (openai/gpt-5)"
        );

        let mut pending_tightened = sample_pending_move();
        pending_tightened.mode_changed_to = Some("ask-first".into());
        pending_tightened.pre_pending_mode = Some("accept-edits".into());
        assert_eq!(
            format_pending_move_line(&pending_tightened),
            "[move pending] Claude Code (sonnet) -> OpenCode (openai/gpt-5) · Mode: Ask first"
        );
    }

    #[test]
    fn move_rendering_neutralizes_terminal_control_characters() {
        let mut moved = sample_move();
        moved.from_harness_name = "\x1b[31mClaude".into();
        moved.to_model = Some("gpt\x075".into());
        moved.failed = true;
        moved.error = Some("bad\x1b[2Jerr".into());
        assert_eq!(
            format_move_line(&moved),
            "[move failed] ␛[31mClaude (sonnet) -> OpenCode (gpt␇5): bad␛[2Jerr"
        );
    }

    #[test]
    fn refusal_message_prefers_server_text_and_falls_back_cleanly_by_code() {
        assert_eq!(
            refusal_message(
                &ErrorCode::NeedsHistory,
                "Turn Claude Code back on to load this thread's history before moving it."
            ),
            "Turn Claude Code back on to load this thread's history before moving it."
        );
        assert_eq!(
            refusal_message(&ErrorCode::Working, ""),
            "This thread is already working on a turn."
        );
        assert_eq!(
            refusal_message(&ErrorCode::NeedsHistory, "  "),
            "This thread's history must be loaded before moving it."
        );
        assert_eq!(
            refusal_message(&ErrorCode::InstanceOff, ""),
            "That harness instance is off."
        );
        assert_eq!(
            refusal_message(&ErrorCode::InstanceRemoved, ""),
            "That harness instance was removed."
        );
    }

    #[test]
    fn a_pending_start_stopped_before_launch_has_no_missing_child() {
        let mut task: super::TaskSummary = serde_json::from_value(serde_json::json!({
            "access":"files-only","mode":"read-only+never",
            "id":"check","group":"group","turn":1,"position":0,"state":"starting",
            "instance":"work","model":"example","started":1
        }))
        .unwrap();
        assert!(super::task_line(&task, None).ends_with(" · starting · Files only"));
        task.state = super::TaskState::Stopped;
        task.group_stopped = true;
        assert!(super::task_line(&task, None).ends_with(" · stopped · Files only"));
    }

    #[test]
    fn an_interrupted_assignment_can_have_a_saved_answer() {
        let task: super::TaskSummary = serde_json::from_value(serde_json::json!({
            "access":"files-only","mode":"read-only+never",
            "id":"check","group":"group","turn":1,"position":0,"state":"interrupted",
            "instance":"work","model":"example","started":1,"ended":5,
            "child":{"thread":"reviewer","turn":2},"excerpt":"The ending fits.",
            "prompt_may_have_been_sent":true,
            "recovery":{"state":"held","revision":2}
        }))
        .unwrap();
        let line = super::task_line(&task, None);
        assert!(
            line.contains("interrupted · reviewer turn 2 · Files only · Answer saved"),
            "{line}"
        );
        assert!(!line.contains("prompt may have been sent"));
        assert!(!line.contains("Last progress"));
    }

    #[test]
    fn watching_a_stopped_repeat_forgets_deleted_progress_but_keeps_the_warning() {
        use super::{Answer, TaskSummary, ThreadActivity, task_update};
        let mut activity = ThreadActivity::default();
        let mut answer = Answer::new();
        let mut task: TaskSummary = serde_json::from_value(serde_json::json!({
            "access":"files-only","mode":"read-only+never",
            "id":"check","group":"group","turn":1,"position":0,"state":"stopped",
            "instance":"work","model":"example","started":1,"ended":5,
            "child":{"thread":"reviewer","turn":2},"group_stopped":true,
            "activity":"Checking the first change","progress_turn":1,"prompt_may_have_been_sent":true,
            "recovery":{"state":"suppressed","revision":4}
        }))
        .unwrap();
        activity.show_task(&mut answer, "parent", &task).unwrap();
        let original = task.clone();
        let line = task_update(&task);
        assert!(
            line.contains("stopped") && line.contains("Last progress from turn 1 · Checking the first change"),
            "{line}"
        );
        task.child = None;
        task.progress_turn = None;
        task.activity = None;
        assert!(activity.should_print_task(&task));
        activity.show_task(&mut answer, "parent", &task).unwrap();
        assert!(!activity.should_print_task(&original));
        let deleted = task_update(&task);
        assert!(
            deleted.contains("child unavailable") && !deleted.contains("Last progress"),
            "{deleted}"
        );
        for line in [line, deleted] {
            assert!(line.contains("An earlier prompt may have been sent") && line.contains("Group Stop requested"));
        }
    }

    #[test]
    fn messages_after_a_finished_task_are_shown_once_and_cannot_print_terminal_controls() {
        use super::{Answer, TaskDiscussion, TaskSummary, ThreadActivity, discussion_lines};
        use serde_json::json;
        let original: TaskSummary = serde_json::from_value(json!({
            "access":"files-only","mode":"read-only+never",
            "id":"draft","group":"work","turn":1,"position":0,"state":"done",
            "purpose":"Draft","instance":"work","model":"example","started":1,"ended":5,
            "child":{"thread":"child","turn":1},
            "discussion":{"revision":1,"limited":false,"messages":[
                {"id":1,"sender":{"thread":"child","turn":1},"origin":{"thread":"child","turn":1},
                 "to":"parent","kind":"question","text":"Which part?"}
            ]}
        }))
        .unwrap();
        let mut later = original.clone();
        let discussion = later.discussion.as_mut().unwrap();
        discussion.revision = 3;
        discussion.limited = true;
        discussion.messages.push(
            serde_json::from_value(json!({
                "id":2,"sender":{"thread":"other","turn":1},"origin":{"thread":"child","turn":1},
                "kind":"message","text":"Ready.\n[task] \u{1b}[2J"
            }))
            .unwrap(),
        );
        let lines = |before| discussion_lines("parent", &later, before, [&later].into_iter());
        let shown = lines(Some(&original));
        assert_eq!(
            shown,
            [
                "Group · other · Relayed from Draft\n    Ready.\n    [task] ␛[2J",
                TaskDiscussion::LIMIT_NOTICE
            ]
        );
        assert!(lines(Some(&later)).is_empty());
        assert_eq!(lines(None).len(), 3);
        let mut activity = ThreadActivity::default();
        let mut answer = Answer::new();
        for task in [&original, &later, &original] {
            activity.show_task(&mut answer, "parent", task).unwrap();
        }
        assert_eq!(activity.tasks["draft"], later);
    }

    #[test]
    fn a_task_prints_once_for_each_step_of_its_starts() {
        use super::{Answer, TaskSummary, ThreadActivity, task_line};
        use serde_json::json;
        const REASON: &str = "The harness could not reach its provider.";
        const NEXT: &str = "Open the child thread to check what happened.";
        let task = |state: &str, attempt: u32, retry: &str| -> TaskSummary {
            let ended = state != "working";
            serde_json::from_value(json!({
                "access":"files-only","mode":"read-only+never",
                "id":"check","group":"group","turn":1,"position":0,"state":state,
                "instance":"work","model":"example","started":1,"ended":ended.then_some(5),
                "child":{"thread":"reviewer","turn":1},
                "error":(state == "failed").then(|| format!("{REASON} {NEXT}")),
                "retry":{"attempt":attempt,"limit":3,"reason":"unreachable","state":retry}
            }))
            .unwrap()
        };
        let head = "check  work · example ·";
        let waits = |n| {
            format!(
                "{head} working · reviewer turn 1 · Files only · Trying again, attempt {n} of 3\n    {REASON} No prompt was sent."
            )
        };
        let steps = [
            (task("working", 2, "waiting"), waits(2)),
            (
                task("working", 2, "started"),
                format!("{head} working · reviewer turn 1 · Files only · Attempt 2 of 3"),
            ),
            (task("working", 3, "waiting"), waits(3)),
            (
                task("failed", 3, "unsent"),
                format!(
                    "{head} failed · reviewer turn 1 · Files only\n    {REASON} {NEXT}\n    Tried 3 times. No prompt was sent."
                ),
            ),
        ];
        let mut activity = ThreadActivity::default();
        let mut answer = Answer::new();
        for (step, line) in &steps {
            assert_eq!(&task_line(step, None), line);
            assert!(activity.should_print_task(step), "{line}");
            activity.show_task(&mut answer, "parent", step).unwrap();
            let mut unrelated = step.clone();
            unrelated.activity = Some("Reading files".into());
            assert!(!activity.should_print_task(&unrelated), "{line}");
        }
        for (step, line) in &steps {
            assert!(!activity.should_print_task(step), "{line}");
        }
        assert_eq!(
            task_line(&task("done", 2, "started"), None),
            format!("{head} done · reviewer turn 1 · Files only · Finished on attempt 2")
        );
        let mut stopped = task("working", 2, "waiting");
        stopped.group_stopped = true;
        assert_eq!(
            task_line(&stopped, None),
            format!("{head} working · reviewer turn 1 · Files only")
        );
        stopped.state = super::TaskState::Stopped;
        stopped.retry = task("stopped", 1, "unsent").retry;
        assert_eq!(
            task_line(&stopped, None),
            format!("{head} stopped · reviewer turn 1 · Files only\n    Tried once. No prompt was sent.")
        );
    }

    #[test]
    fn a_task_says_what_its_child_can_do_and_which_files_changed() {
        use super::{Answer, DelegateAccess, TaskState, TaskSummary, ThreadActivity, task_line, task_origin};
        use crowbar_protocol::lever::TaskParent;
        use serde_json::json;
        let task = |access: DelegateAccess, mode: &str| -> TaskSummary {
            serde_json::from_value(json!({
                "id":"count","group":"group","turn":1,"position":0,"state":"working","access":access,"mode":mode,
                "instance":"work","model":"example","started":1,"child":{"thread":"child","turn":1}
            }))
            .unwrap()
        };
        let head = "count  work · example · working · child turn 1 ·";
        for (mode, name) in [
            ("ask-first", "Ask first"),
            ("full-access", "Full access"),
            ("plan", "Plan"),
        ] {
            assert_eq!(
                task_line(&task(DelegateAccess::Parent, mode), None),
                format!("{head} {name}")
            );
        }
        for access in DelegateAccess::ALL.into_iter().filter(|access| access.limited()) {
            let line = task_line(&task(access, "read-only+never"), None);
            assert_eq!(line, format!("{head} {}", access.label()));
        }
        let mut refused = task(DelegateAccess::Parent, "full-access");
        refused.state = TaskState::Refused;
        refused.child = None;
        assert_eq!(task_line(&refused, None), "count  work · example · refused");

        let mut less = task(DelegateAccess::Parent, "ask-first");
        less.why = Some("This child has less\u{1b}[2J access than this thread.".into());
        let line = task_line(&less, None);
        assert_eq!(
            line,
            format!("{head} Ask first\n    This child has less␛[2J access than this thread.")
        );
        assert_eq!(
            task_line(&task(DelegateAccess::Parent, ""), None),
            format!("{head} Access unknown")
        );

        let origin = |access: DelegateAccess, independent: bool| {
            let parent: TaskParent = serde_json::from_value(json!({
                "thread":"parent","turn":1,"group":"group","task":"count","access":access,"independent":independent,
                "mode":"ask-first"
            }))
            .unwrap();
            task_origin(&parent)
        };
        let from = "count from parent · turn 1 · group";
        assert_eq!(origin(DelegateAccess::Parent, false), format!("{from} · Ask first"));
        assert_eq!(origin(DelegateAccess::Parent, true), format!("Independent · {from}"));
        for independent in [false, true] {
            assert!(origin(DelegateAccess::Commands, independent).ends_with(" · Read-only commands"));
        }

        let changed = |count: u32| {
            let mut task = task(DelegateAccess::Parent, "ask-first");
            task.changes = serde_json::from_value(json!({"reported":["src/a\u{1b}[2J.rs"],"reported_count":count,
                "unattributed":["Cargo.lock"],"unattributed_count":1}))
            .unwrap();
            task.overlaps = serde_json::from_value(json!([
                {"thread":"other","title":"Notes","evidence":"reported","files":["src/b.rs"],"count":1}
            ]))
            .unwrap();
            task
        };
        let line = task_line(&changed(3), None);
        let lines: Vec<_> = line.lines().map(str::trim).collect();
        assert_eq!(
            lines[2..],
            [
                "Cargo.lock changed while this thread worked. Lever can’t tell who changed it.",
                "src/b.rs also edited by “Notes”."
            ]
        );
        assert!(lines[1].starts_with("Changed src/a") && lines[1].ends_with("and 2 other files."));
        assert!(!line.contains('\u{1b}'), "{line:?}");

        let mut activity = ThreadActivity::default();
        let mut answer = Answer::new();
        activity.show_task(&mut answer, "parent", &changed(1)).unwrap();
        assert!(!activity.should_print_task(&changed(2)));
        let mut ended = changed(2);
        ended.state = TaskState::Done;
        ended.ended = Some(5);
        assert!(activity.should_print_task(&ended));
        activity.show_task(&mut answer, "parent", &ended).unwrap();
        let mut later = ended.clone();
        later.changes.as_mut().unwrap().reported_count = 3;
        assert!(activity.should_print_task(&later));
    }

    #[test]
    fn a_system_copy_survives_the_child_and_keeps_the_result_and_limits_of_recovery() {
        let mut task: super::TaskSummary = serde_json::from_value(serde_json::json!({
            "id":"experiment","group":"g","position":1,"turn":1,"state":"working","access":"commands",
            "mode":"read-only+never","instance":"test","model":"example","started":1,
            "child":{"thread":"child","turn":1},"system_copy":{"owner":"child","id":"c-12345678","state":"asking",
                "selected":["/etc/issue","/etc/motd"],"revision":2}
        }))
        .unwrap();
        let asking = super::task_line(&task, None);
        assert!(
            asking.contains("System copy c-12345678 · Owner child · Waiting for your approval"),
            "{asking}"
        );
        assert!(asking.contains("Selected  /etc/issue, /etc/motd"));
        let before = task.clone();
        task.ended = Some(2);
        task.child = None;
        task.state = crowbar_protocol::lever::TaskState::Interrupted;
        let copy = task.system_copy.as_mut().unwrap();
        copy.revision += 1;
        copy.ended = true;
        copy.state = crowbar_protocol::lever::SystemCopyState::Partial;
        copy.applied.push(crowbar_protocol::lever::SystemCopyApplication {
            record: "a-abcdefgh".into(),
            changed: vec!["/etc/issue".into()],
            unchanged: vec!["/etc/motd".into()],
            ..Default::default()
        });
        let done = super::task_line(&task, None);
        for fact in [
            "Owner child",
            "Some files applied",
            "Applied  /etc/issue",
            "Unchanged  /etc/motd",
            "crowbar system-copy undo a-abcdefgh",
            "Programs may already have acted",
            "crowbar system-copy changes c-12345678",
            "crowbar system-copy discard c-12345678",
        ] {
            assert!(done.contains(fact), "{done}");
        }
        for (snapshot, ended) in [(&before, false), (&task, true)] {
            let parent = serde_json::from_value(serde_json::json!({
                "thread":"parent","turn":1,"group":"g","task":"experiment","access":"commands",
                "mode":"read-only+never","system_copy":snapshot.system_copy
            }))
            .unwrap();
            let origin = super::task_origin(&parent);
            let mut earlier = super::assignment_link("parent", snapshot);
            earlier.task = "earlier".into();
            earlier.system_copy = None;
            assert_eq!(super::assignment_origin(&earlier, Some(snapshot)), origin);
            assert!(origin.contains("System copy c-12345678 · Owner child"), "{origin}");
            assert_eq!(origin.contains("Follow-up messages are read-only."), ended);
            assert_eq!(origin.contains("Commands run as root in the copy"), !ended);
        }
        assert!(!before.supersedes(&task));
    }

    #[test]
    fn a_task_says_where_its_child_works() {
        use super::{TaskSummary, task_line_in, writes_in_a_shared_folder};
        use serde_json::{Value, json};
        let row = |fields: Value| -> TaskSummary {
            let mut row = json!({
                "id":"count","group":"group","turn":1,"position":0,"state":"working","access":"parent",
                "mode":"full-access","instance":"work","model":"example","started":1,
                "child":{"thread":"child","turn":1}
            });
            row.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
            serde_json::from_value(row).unwrap()
        };
        let line = |task: &TaskSummary| task_line_in(task, None, Some("project folder"));
        let made = json!({"copy_id":"c-one","copy_path":"/copies/c-\u{1b}[2Jone","copy_source":"/work/Book",
            "copy_branch":"lever/c-one"});
        let head = "count  work · example · working · child turn 1 ·";

        assert_eq!(line(&row(json!({}))), format!("{head} Full access · project folder"));
        assert_eq!(task_line_in(&row(json!({})), None, None), format!("{head} Full access"));
        for (access, mode, name) in [
            ("commands", "read-only+never", "Read-only commands"),
            ("parent", "plan", "Plan"),
        ] {
            let reader = row(json!({"access":access,"mode":mode}));
            assert_eq!(line(&reader), format!("{head} {name}"));
            assert!(!writes_in_a_shared_folder(&reader));
        }
        assert_eq!(
            line(&row(json!({"copy":made}))),
            format!("{head} Full access · own copy\n    /copies/c-␛[2Jone, branch lever/c-one")
        );
        let mut chosen = made.clone();
        chosen["why"] = json!("This project starts work in copies.");
        chosen["copy_branch"] = json!(null);
        assert_eq!(
            line(&row(json!({"copy":chosen,"why":"Less access."}))),
            format!(
                "{head} Full access · own copy\n    /copies/c-␛[2Jone\n    This project starts work in copies.\n    Less access."
            )
        );

        let after = json!([{"task":"first","position":0,"state":"working"}]);
        let undecided = json!({"why":"This project starts work in copies."});
        for (state, copy, says) in [
            ("starting", json!(null), " · project folder"),
            (
                "starting",
                undecided.clone(),
                " · own copy\n    This project starts work in copies.",
            ),
            ("failed", undecided.clone(), ""),
        ] {
            let task = row(json!({"state":state,"copy":copy,"after":after,"child":null}));
            let line = line(&task);
            assert!(line.ends_with(says), "{line}");
            assert_eq!(line.contains("Full access"), !says.is_empty(), "{line}");
            assert_eq!(line.contains("copy"), says.contains("copy"), "{line}");
        }
        let refused = row(json!({"state":"refused","child":null,"mode":""}));
        assert_eq!(line(&refused), "count  work · example · refused");

        let elsewhere = "This task changed its copy. See Saved results for the project.";
        for (state, reported, says) in [
            ("done", "src/a.rs", true),
            ("working", "src/a.rs", false),
            ("done", "/work/Book/src/a.rs", false),
        ] {
            let changes = json!({"reported":[reported],"reported_count":1});
            let line = line(&row(json!({"state":state,"copy":made,"changes":changes})));
            assert_eq!(line.ends_with(&format!("\n    {elsewhere}")), says, "{line}");
        }
    }

    #[test]
    fn a_paused_interruption_tracks_the_desktop_operation_to_its_end() {
        use super::{Answer, TaskSummary, ThreadActivity, task_update};
        use serde_json::json;
        let mut activity = ThreadActivity::default();
        let mut answer = Answer::new();
        for state in ["paused", "unsupported", "finishing", "paused"] {
            let task: TaskSummary = serde_json::from_value(json!({
                "access":"parent","mode":"ask-first","id":"check","group":"group","turn":1,"position":0,
                "state":"interrupted","instance":"work","model":"example","started":1,"ended":5,
                "child":{"thread":"child","turn":1},"pause":{"revision":1,"state":state}
            }))
            .unwrap();
            let line = task_update(&task);
            assert!(line.to_lowercase().contains("interrupted"), "{line}");
            assert_eq!(line.contains("This turn can’t pause"), state == "unsupported", "{line}");
            assert_eq!(line.contains("Finishing an operation"), state == "finishing", "{line}");
            assert_eq!(line.contains("New starts paused"), state != "paused", "{line}");
            assert!(activity.should_print_task(&task), "{line}");
            activity.show_task(&mut answer, "parent", &task).unwrap();
            assert!(!activity.should_print_task(&task));
        }
    }

    #[test]
    fn a_task_line_follows_a_child_that_waits_for_its_delegates_to_its_last_answer() {
        use super::{Answer, TaskSummary, ThreadActivity, task_line};
        use serde_json::json;
        let row = |turn: u64, state: &str, delegates: serde_json::Value, waiting: bool| -> TaskSummary {
            serde_json::from_value(json!({
                "id":"split","group":"group","turn":1,"position":0,"state":state,"access":"parent","mode":"full-access",
                "instance":"work","model":"example","started":1,"ended":(state != "working").then_some(5),
                "child":{"thread":"child","turn":turn},"delegates":delegates,"waiting":waiting
            }))
            .unwrap()
        };
        let line = |state: &str, turn: u64, says: &str| {
            format!("split  work · example · {state} · child turn {turn} · Full access{says}")
        };
        let works = |working: u32| json!({"working":working});
        let awaits = |working: u32| json!({"working":working,"awaited":true});
        let mut activity = ThreadActivity::default();
        let mut answer = Answer::new();
        for (step, says) in [
            (row(1, "working", json!(null), false), line("working", 1, "")),
            (
                row(1, "working", works(2), false),
                line("working", 1, " · 2 delegates working"),
            ),
            (
                row(1, "working", awaits(2), false),
                line("working", 1, " · Waiting for 2 delegates"),
            ),
            (
                row(1, "working", awaits(1), true),
                line("working", 1, " · Waiting for you"),
            ),
            (
                row(1, "working", awaits(0), false),
                line("working", 1, " · Waiting for its delegates"),
            ),
            (
                row(1, "working", json!({"working":0,"starting":1,"awaited":true}), false),
                line("working", 1, " · Waiting for 1 task to start"),
            ),
            (
                row(
                    1,
                    "working",
                    json!({"working":0,"awaited":true,"project_limit":1}),
                    false,
                ),
                line(
                    "working",
                    1,
                    " · Waiting for a project place to answer. Limit of 1 delegate at once.",
                ),
            ),
            (row(2, "working", json!(null), false), line("working", 2, "")),
            (row(2, "done", json!(null), false), line("done", 2, "")),
        ] {
            assert_eq!(task_line(&step, None), says);
            assert!(activity.should_print_task(&step), "{says}");
            activity.show_task(&mut answer, "parent", &step).unwrap();
            assert!(!activity.should_print_task(&step), "{says}");
        }
        assert!(!activity.should_print_task(&row(1, "working", works(2), false)));
    }

    #[test]
    fn a_task_says_what_it_waits_for_or_why_it_never_started() {
        use super::{Answer, RecoveryState, TaskSummary, ThreadActivity, task_line};
        use serde_json::{Value, json};
        let task = |fields: Value| -> TaskSummary {
            let mut task = json!({
                "id":"write","group":"group","turn":1,"position":2,"state":"starting","access":"parent",
                "mode":"ask-first","instance":"work","model":"example","started":1,"after":[
                    {"task":"api","position":0,"purpose":"Check\u{1b}[2J the API","state":"done"},
                    {"task":"tests","position":1,"state":"working"}]
            });
            task.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            serde_json::from_value(task).unwrap()
        };
        let before = |api: &str, tests: &str| {
            json!([{"task":"api","position":0,"purpose":"Check\u{1b}[2J the API","state":api},
                {"task":"tests","position":1,"state":tests}])
        };
        let head = "write  work · example ·";
        let project = task(json!({"after":[],"project_limit":1}));
        assert_eq!(
            task_line(&project, None),
            format!(
                "{head} waiting to start · Waiting for a place in this project. Limit of 1 delegate at once. · Ask first"
            )
        );
        let withdrawn = task(json!({"after":[],"project_limit":1,"state":"stopped","ended":3}));
        assert_eq!(task_line(&withdrawn, None), format!("{head} stopped"));
        let waiting = task(json!({}));
        assert_eq!(
            task_line(&waiting, None),
            format!("{head} waiting to start · Waits for task 2 · Ask first")
        );
        let both = task_line(&task(json!({"after":before("working", "interrupted")})), None);
        assert!(both.contains("the API” and task 2, which was interrupted"), "{both}");
        assert!(!both.contains('\u{1b}'), "{both:?}");
        let ready = task(json!({"after":before("done", "done"),"recovery":{"state":"held","revision":1}}));
        for status in [None, Some(RecoveryState::Held)] {
            assert_eq!(
                task_line(&ready, status),
                format!("{head} waiting to start · Ready to start · Ask first")
            );
        }
        let needs = task(json!({"after":before("done", "done"),"needs":"unlock"}));
        assert_eq!(
            task_line(&needs, None),
            format!("{head} waiting to start · Ready to start. Unlock the keyring to go on. · Ask first")
        );
        let reason = "This task waited for task 2, which failed.";
        let failed =
            task(json!({"state":"failed","ended":5,"error":reason,"why":"Less.","after":before("done", "failed")}));
        assert_eq!(task_line(&failed, None), format!("{head} not started\n    {reason}"));
        let stopped = task(json!({"state":"stopped","ended":5}));
        assert_eq!(task_line(&stopped, None), format!("{head} stopped"));
        let started = task(json!({"state":"working","after":[],"child":{"thread":"child","turn":1}}));
        assert_eq!(
            task_line(&started, None),
            format!("{head} working · child turn 1 · Ask first")
        );

        for after in [&ready, &needs, &failed, &stopped, &started] {
            let mut activity = ThreadActivity::default();
            let mut answer = Answer::new();
            activity.show_task(&mut answer, "parent", &waiting).unwrap();
            assert!(!activity.should_print_task(&waiting));
            assert!(activity.should_print_task(after));
        }
    }

    #[test]
    fn paired_tasks_announce_their_owner_and_preserve_stop_uncertainty_and_partial_results() {
        use super::{TaskSummary, task_line};
        use serde_json::json;
        for (state, unconfirmed, shown) in [
            ("question", false, "Waiting for you"),
            ("question", true, "Awaiting confirmation"),
            ("stopping", true, "Stop requested"),
            ("outcome-unknown", false, "Outcome unknown"),
            ("stopped", false, "Stopped"),
            ("done", false, "Done"),
        ] {
            let member: TaskSummary = serde_json::from_value(json!({
                "id":"member","group":"first","turn":1,"position":0,"access":"commands","started":2,
                "state":if matches!(state,"stopped"|"done") {state} else if state=="outcome-unknown" {"failed"} else {"working"},
                "instance":"work","model":"example","mode":"read-only+never",
                "excerpt":(state=="done").then_some("Checked the draft."),
                "fleet":{"direction":"outgoing","machine":{"id":"abcdefgh1234","name":"Desk"},
                    "thread":"anchor","child":{"thread":"parent","turn":3},"state":state,"unconfirmed":unconfirmed,
                    "limits":{"status":"available","capacity":{"active":1,"available":2,"limit":3}}}
            }))
            .unwrap();
            let line = task_line(&member, None);
            for part in [
                shown,
                "Desk · abcdefgh1234",
                "child parent turn 3",
                "1 of 3 places in use",
                "Read-only commands",
            ] {
                assert!(line.contains(part), "{line}");
            }
            assert!(!line.contains("child unavailable"));
            assert_eq!(line.matches("Checked the draft.").count(), usize::from(state == "done"));
        }
    }

    #[test]
    fn show_task_skips_reprinting_when_only_activity_changes() {
        use super::{Answer, TaskState, TaskSummary, ThreadActivity};
        let mut activity = ThreadActivity::default();
        let mut answer = Answer::new();
        let base = TaskSummary {
            role: None,
            system_copy: None,
            fleet: None,
            access: crowbar_protocol::lever::DelegateAccess::Commands,
            mode: "read-only+never".into(),
            why: None,
            copy: None,
            changes: None,
            discussion: None,
            recovery: None,
            retry: None,
            waiting: false,
            delegates: None,
            group_stopped: false,
            group_work_pending: false,
            stopping: false,
            pause: None,
            return_pending: false,
            report: Default::default(),
            id: "t-1".into(),
            group: "g-1".into(),
            turn: 1,
            position: 0,
            state: TaskState::Working,
            instance: "codex".into(),
            model: "gpt".into(),
            effort: None,
            child: Some(crowbar_protocol::lever::TaskChild {
                thread: "c-1".into(),
                turn: 1,
            }),
            started: 10,
            ended: None,
            error: None,
            group_purpose: None,
            purpose: None,
            independent: false,
            activity: Some("Reading files".into()),
            progress_turn: None,
            overlaps: Vec::new(),
            after: Vec::new(),
            project_limit: None,
            needs: None,
            prompt_may_have_been_sent: None,
            excerpt: None,
            at: None,
            seq: None,
        };
        assert!(super::task_line(&base, None).contains("Read-only commands"));
        assert!(activity.show_task(&mut answer, "parent", &base).is_ok());
        assert_eq!(
            activity.tasks.get("t-1").and_then(|t| t.activity.as_deref()),
            Some("Reading files")
        );

        let mut updated = base.clone();
        updated.activity = Some("Running tests".into());
        assert!(updated.supersedes(&base));
        assert!(!activity.should_print_task(&updated));
        assert!(activity.show_task(&mut answer, "parent", &updated).is_ok());
        assert_eq!(
            activity.tasks.get("t-1").and_then(|t| t.activity.as_deref()),
            Some("Running tests")
        );

        let mut waiting = updated.clone();
        waiting.waiting = true;
        assert!(activity.should_print_task(&waiting));
        assert!(super::task_line(&waiting, None).contains("Waiting for you"));
        activity.show_task(&mut answer, "parent", &waiting).unwrap();
        assert!(activity.should_print_task(&updated));
        assert!(!super::task_line(&updated, None).contains("Waiting for you"));
        activity.show_task(&mut answer, "parent", &updated).unwrap();

        let mut finished = updated.clone();
        finished.state = TaskState::Done;
        finished.ended = Some(20);
        finished.activity = None;
        finished.excerpt = Some("Done summary".into());
        assert!(activity.should_print_task(&finished));

        let mut shared = updated.clone();
        shared.overlaps = vec![crowbar_protocol::lever::TaskOverlap {
            thread: "c-2".into(),
            title: Some("Notes\u{1b}[2J".into()),
            evidence: crowbar_protocol::lever::OverlapEvidence::Reported,
            files: vec!["src/a.rs".into()],
            count: 3,
        }];
        assert!(activity.should_print_task(&shared));
        let line = super::task_line(&shared, None);
        assert!(
            line.contains("\n    src/a.rs and 2 other files also edited by"),
            "{line}"
        );
        assert!(!line.contains('\u{1b}'), "{line:?}");
    }
}
