// SPDX-License-Identifier: MIT
//! What a row of the thread list says, apart from how it is drawn: the
//! thread's project, its title, how it stands, its Model, and its harness.
//! The row's name in the tree is made here too, so the Agent and a screen
//! reader are told what the row shows.

mod decisions;
mod groups;
pub(crate) use decisions::{decision_context, decision_origin, decision_title};
pub(crate) use groups::{Activity, ActivityTarget, Group, TitleHint, groups, thread_hints};

pub(super) use crate::agent::types::Attachments;
use crate::agent::{UnsentThreadDraft, types::ThreadSummary};
use crowbar_protocol::lever::{HarnessInstanceStatus, HarnessKind, InstanceState, ProjectSummary, ThreadState};

pub(crate) fn result_label(state: &ThreadState) -> &'static str {
    match state {
        ThreadState::Working => "Working",
        ThreadState::Failed => "Failed",
        ThreadState::Interrupted => "Interrupted",
        ThreadState::Stopped => "Stopped",
        ThreadState::Done => "Done",
        ThreadState::Idle => "Idle",
        ThreadState::Other(_) => "Unknown",
    }
}

/// What the right of a row's first line says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stand {
    /// A request of the thread waits for the person.
    Waiting,
    Held,
    Working,
    Stopping,
    Queued,
    /// The thread's newest turn failed.
    Failed,
    /// A turn ended that the person has not looked at.
    Done,
    Finished,
    Stopped,
    Interrupted,
    Unread,
    /// The thread has unsent text or staged quotes waiting in its composer.
    Draft,
    /// Nothing to say but how long ago the thread last changed.
    Ago(String),
}

impl Stand {
    pub(super) fn active(&self) -> bool {
        matches!(self, Self::Waiting | Self::Working | Self::Stopping | Self::Queued)
    }

    /// What the row shows, and the tree says.
    pub(crate) fn label(&self) -> &str {
        match self {
            Stand::Waiting => "Waiting for you",
            Stand::Held => "Result on hold",
            Stand::Working => "Working",
            Stand::Stopping => "Stopping",
            Stand::Queued => "Queued",
            Stand::Failed => "Failed",
            Stand::Done => "Done",
            Stand::Finished => "Finished",
            Stand::Stopped => "Stopped",
            Stand::Interrupted => "Interrupted",
            Stand::Unread => "Unread",
            Stand::Draft => "Draft",
            Stand::Ago(ago) => ago,
        }
    }
}

/// Why a harness's icon is dimmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dimmed {
    /// The instance is switched off in Lever Settings.
    Off,
    /// The instance is no longer among the person's harnesses.
    Removed,
}

/// A harness as its icon: on a thread's row, in the message box, and in the
/// Model picker's rail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HarnessMark {
    /// The kind of harness, where its instance is among the person's. A
    /// kind with a mark of its own is drawn as that mark.
    pub(crate) kind: Option<HarnessKind>,
    /// The letters of a harness with no mark of its own, as Lever Settings
    /// shows the instance.
    pub(crate) letters: String,
    /// The instance's name, or the harness's where the instance is gone.
    pub(crate) name: String,
    /// The instance's accent colour, where it has one that can be read.
    pub(crate) accent: Option<u32>,
    pub(crate) show_badge: bool,
    pub(crate) dimmed: Option<Dimmed>,
}

impl HarnessMark {
    /// The mark of the harness's kind among the shell's icons, for a kind
    /// that has one.
    pub(crate) fn asset(&self) -> Option<&'static str> {
        self.art().map(|art| art.path)
    }

    pub(crate) fn art(&self) -> Option<crowbar_ui::harness_marks::HarnessMarkArt> {
        crowbar_ui::harness_marks::for_kind(self.kind?)
    }

    pub(crate) fn badge(&self) -> Option<u32> {
        self.accent.filter(|_| self.show_badge && self.asset().is_some())
    }
}

/// One row of the thread list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ThreadRow {
    /// The project's name, or that the thread has none.
    pub(crate) project: String,
    pub(crate) has_project: bool,
    pub(crate) title: String,
    pub(crate) stand: Stand,
    pub(crate) model: Option<String>,
    /// How many subagents and waits the thread has.
    pub(crate) notes: Option<String>,
    pub(crate) child_notes: Vec<(Stand, String)>,
    pub(crate) harness: HarnessMark,
    /// A turn ended that the person has not looked at.
    pub(crate) unread: bool,
    /// A Model is writing the thread's title.
    pub(crate) titling: bool,
}

pub(crate) use crowbar_ui::harness_marks::parse_hex_accent;

/// The first letters of a harness's name, for one whose instance is gone.
fn name_letters(name: &str) -> String {
    let mut letters = String::new();
    let mut before: Option<char> = None;
    for c in name.chars() {
        let starts = c.is_alphanumeric()
            && before.is_none_or(|b| !b.is_alphanumeric() || (b.is_lowercase() && c.is_uppercase()));
        if starts && letters.chars().count() < 3 {
            letters.extend(c.to_uppercase());
        }
        before = Some(c);
    }
    if letters.is_empty() { "?".into() } else { letters }
}

/// A thread's title, or that it has none yet.
pub(crate) fn row_title_or_untitled(title: &str) -> String {
    display_title(title).to_owned()
}

fn display_title(title: &str) -> &str {
    if title.trim().is_empty() {
        "Untitled thread"
    } else {
        title
    }
}

pub(crate) fn project_name(project: &ProjectSummary, saved: &[ProjectSummary]) -> String {
    let others = saved.iter().filter(|p| p.id != project.id && p.name == project.name);
    if others.clone().next().is_none() {
        return project.name.clone();
    }
    if let Some((parent, leaf)) = project.primary.rsplit_once('/')
        && leaf == project.name
        && let Some((start, _)) = parent
            .rmatch_indices('/')
            .find(|(i, _)| !others.clone().any(|p| p.primary.ends_with(&project.primary[*i..])))
    {
        return project.primary[start + 1..].to_owned();
    }
    if let Some((start, _)) = project
        .primary
        .rmatch_indices('/')
        .find(|(i, _)| !others.clone().any(|p| p.primary.ends_with(&project.primary[*i..])))
    {
        return format!("{} · {}", &project.primary[start + 1..], project.name);
    }
    format!("{} · {}", project.name, project.primary)
}

pub(crate) fn instance_name(inst: &HarnessInstanceStatus, instances: &[HarnessInstanceStatus]) -> String {
    let name = &inst.config.name;
    if instances
        .iter()
        .any(|other| other.config.id != inst.config.id && other.config.name == *name)
    {
        format!("{name} ({})", inst.config.id)
    } else {
        name.clone()
    }
}

/// An instance of the person's as its icon. `instances` is every harness
/// they have, on or off.
pub(crate) fn instance_mark(inst: &HarnessInstanceStatus, instances: &[HarnessInstanceStatus]) -> HarnessMark {
    HarnessMark {
        kind: Some(inst.config.kind),
        letters: crowbar_ui::harness_marks::monogram(inst.config.kind).into(),
        name: instance_name(inst, instances),
        accent: parse_hex_accent(&inst.config.accent),
        show_badge: crowbar_ui::harness_marks::has_twin(
            &inst.config.id,
            inst.config.kind,
            instances
                .iter()
                .map(|other| (other.config.id.as_str(), other.config.kind)),
        ),
        dimmed: (!inst.config.enabled || inst.state == InstanceState::Off).then_some(Dimmed::Off),
    }
}

/// Resolves a harness mark for a move-divider endpoint from live instances
/// first, falling back to the kind and accent recorded on the move entry.
pub(crate) fn move_endpoint_mark(
    instance_id: &str,
    harness_name: &str,
    kind: Option<HarnessKind>,
    accent: Option<&str>,
    instances: &[HarnessInstanceStatus],
) -> HarnessMark {
    if let Some(inst) = instances.iter().find(|i| i.config.id == instance_id) {
        return instance_mark(inst, instances);
    }
    let name = if !harness_name.trim().is_empty() {
        harness_name.to_string()
    } else if !instance_id.trim().is_empty() {
        instance_id.to_string()
    } else {
        "Unknown harness".to_string()
    };
    let letters = kind.map_or_else(
        || name_letters(&name),
        |k| crowbar_ui::harness_marks::monogram(k).to_string(),
    );
    let saved = accent.and_then(parse_hex_accent);
    let accent =
        saved.or_else(|| kind.and_then(|k| parse_hex_accent(crowbar_ui::harness_marks::default_accent_for(k))));
    HarnessMark {
        kind,
        letters,
        name,
        accent,
        show_badge: saved.is_some(),
        dimmed: None,
    }
}

/// Builds a muted harness mark for a removed instance in the composer chip.
pub(crate) fn removed_mark(name: &str) -> HarnessMark {
    let trimmed = name.trim();
    let display = if trimmed.is_empty() {
        "Unknown harness".to_string()
    } else {
        trimmed.to_string()
    };
    HarnessMark {
        kind: None,
        letters: name_letters(&display),
        name: display,
        accent: None,
        show_badge: false,
        dimmed: Some(Dimmed::Removed),
    }
}

fn harness_mark(thread: &ThreadSummary, instances: &[HarnessInstanceStatus]) -> HarnessMark {
    let recorded = thread
        .harness_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let instance = thread
        .instance
        .as_deref()
        .and_then(|id| instances.iter().find(|inst| inst.config.id == id));
    match instance {
        Some(inst) => instance_mark(inst, instances),
        None => {
            let name = recorded
                .or(thread.instance.as_deref())
                .unwrap_or("Unknown harness")
                .to_string();
            HarnessMark {
                // Thread records omit HarnessKind, so a removed instance shows initials without an icon.
                kind: None,
                letters: name_letters(&name),
                accent: None,
                show_badge: false,
                // Only mark Removed after Lever reports instances so startup does not dim every thread.
                dimmed: (thread.instance.is_some() && !instances.is_empty()).then_some(Dimmed::Removed),
                name,
            }
        }
    }
}

fn row_model(name: Option<String>, id: Option<&str>) -> Option<String> {
    name.filter(|name| !name.trim().is_empty()).or_else(|| {
        id.filter(|id| !id.trim().is_empty()).map(|id| {
            id.rsplit('/')
                .next()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(id)
                .to_owned()
        })
    })
}

/// What `thread`'s row says. `model_name` is the name of its Model where the
/// shell knows it, `waits` what its waits come to, and `shown` whether the
/// drawer is showing the thread itself, which the person is then looking at.
pub(crate) fn thread_row(
    thread: &ThreadSummary,
    instances: &[HarnessInstanceStatus],
    model_name: Option<String>,
    projects: &[ProjectSummary],
    waits: Option<String>,
    shown: bool,
    now: i64,
) -> ThreadRow {
    let has_project = thread.project.is_some();
    let project = match thread.project.as_deref() {
        Some(id) => projects
            .iter()
            .find(|p| p.id == id)
            .map_or_else(|| "Project unavailable".into(), |p| project_name(p, projects)),
        None if !thread.project_choices.is_empty() => "Choose project".into(),
        None => "No project".into(),
    };
    let title = row_title_or_untitled(&thread.title);
    let unread = thread.unread && !shown;
    let stand = if thread.waiting {
        Stand::Waiting
    } else if thread.working {
        Stand::Working
    } else if thread.queued {
        Stand::Queued
    } else if thread.result_on_hold {
        Stand::Held
    } else if thread.finished {
        Stand::Finished
    } else {
        match thread.state {
            ThreadState::Failed => Stand::Failed,
            ThreadState::Stopped => Stand::Stopped,
            ThreadState::Interrupted => Stand::Interrupted,
            ThreadState::Done if unread => Stand::Done,
            _ if unread => Stand::Unread,
            _ => Stand::Ago(super::style::ago(now, thread.updated)),
        }
    };
    let harness = harness_mark(thread, instances);
    let model = row_model(model_name, thread.model.as_deref());
    let subagents = match thread.subagents {
        0 => None,
        1 => Some("1 subagent".to_string()),
        n => Some(format!("{n} subagents")),
    };
    let independent = thread
        .side
        .as_ref()
        .map(|s| if s.independent { "Independent" } else { "Side" }.to_owned())
        .or_else(|| {
            thread
                .parent
                .as_ref()
                .filter(|p| p.independent)
                .map(|_| "Independent".to_owned())
        });
    let queued = (thread.queued && stand != Stand::Queued).then(|| Stand::Queued.label().to_owned());
    let held = (thread.result_on_hold && stand != Stand::Held).then(|| Stand::Held.label().to_owned());
    let finished = (thread.finished && stand == Stand::Held).then(|| Stand::Finished.label().to_owned());
    let outcome = matches!(stand, Stand::Finished | Stand::Held)
        .then(|| match thread.state {
            ThreadState::Stopped => Some("Last turn stopped".to_owned()),
            ThreadState::Interrupted => Some("Last turn interrupted".to_owned()),
            ThreadState::Failed => Some("Last turn failed".to_owned()),
            _ => None,
        })
        .flatten();
    let conversation = thread.conversation.then(|| "Project conversation".into());
    let notes: Vec<String> = [
        held,
        finished,
        outcome,
        conversation,
        independent,
        subagents,
        waits,
        queued,
    ]
    .into_iter()
    .flatten()
    .collect();
    ThreadRow {
        project,
        has_project,
        title,
        stand,
        model,
        notes: (!notes.is_empty()).then(|| notes.join("  ·  ")),
        child_notes: Vec::new(),
        harness,
        unread,
        titling: thread.titling,
    }
}

/// A thread row for an unsent new-thread draft shown at the top of the thread list.
pub(crate) fn draft_row(
    draft: &UnsentThreadDraft,
    instances: &[HarnessInstanceStatus],
    projects: &[ProjectSummary],
    model_name: Option<String>,
) -> ThreadRow {
    let project = draft.project_in(projects);
    let harness = draft
        .instance
        .as_deref()
        .and_then(|id| instances.iter().find(|inst| inst.config.id == id))
        .map_or_else(
            || HarnessMark {
                kind: None,
                letters: "?".into(),
                name: "Unknown harness".into(),
                accent: None,
                show_badge: false,
                dimmed: None,
            },
            |inst| instance_mark(inst, instances),
        );
    let model = row_model(model_name, draft.model.as_deref());
    ThreadRow {
        project: project.map_or_else(|| "No project".to_string(), |p| p.name.clone()),
        has_project: project.is_some(),
        title: draft.title(),
        stand: Stand::Draft,
        model,
        notes: if draft.conversation {
            Some("Project conversation".into())
        } else {
            draft.side.is_some().then(|| "Side".to_owned())
        },
        child_notes: Vec::new(),
        harness,
        unread: false,
        titling: false,
    }
}

#[derive(Default)]
pub(crate) struct ChildActivity {
    has_side: bool,
    held: usize,
    updated: i64,
    waiting: usize,
    working: usize,
    stopping: usize,
    failed: usize,
    drafts: usize,
}

pub(crate) fn child_activity<'a>(
    threads: &'a [ThreadSummary],
    drafts: &std::collections::HashSet<String>,
    stopping: &std::collections::HashSet<String>,
) -> std::collections::HashMap<&'a str, ChildActivity> {
    let mut activity = std::collections::HashMap::new();
    let attachments = Attachments::of(threads);
    for child in threads.iter().filter(|t| !t.archived) {
        let originating = attachments.originating(child).thread.as_str();
        if originating == child.thread {
            continue;
        }
        let entry = activity.entry(originating).or_insert_with(ChildActivity::default);
        entry.has_side |= child.side.as_ref().is_some_and(|side| !side.independent);
        entry.updated = entry.updated.max(child.updated);
        entry.held += usize::from(child.result_on_hold);
        if stopping.contains(&child.thread) && (child.waiting || child.working) {
            entry.stopping += 1;
        } else if child.waiting {
            entry.waiting += 1;
        } else if child.working {
            entry.working += 1;
        } else if child.unread && child.state == ThreadState::Failed {
            entry.failed += 1;
        }
        if drafts.contains(&child.thread) {
            entry.drafts += 1;
        }
    }
    activity
}

pub(crate) fn attached_title(attachments: &Attachments<'_>, owner: &str, thread: &ThreadSummary) -> String {
    let mut titles: Vec<_> = attachments
        .above(thread)
        .take_while(|above| above.thread != owner)
        .map(|above| row_title_or_untitled(&above.title))
        .collect();
    titles.reverse();
    titles.push(row_title_or_untitled(&thread.title));
    titles.join(" › ")
}

impl ThreadRow {
    pub(crate) fn with_stop(mut self, stopping: bool) -> Self {
        if stopping && matches!(self.stand, Stand::Working | Stand::Waiting) {
            self.stand = Stand::Stopping;
        }
        self
    }

    pub(crate) fn with_child_activity(mut self, activity: Option<&ChildActivity>, updated: i64, now: i64) -> Self {
        let Some(a) = activity else { return self };
        if matches!(self.stand, Stand::Queued | Stand::Held) && (a.waiting > 0 || a.working > 0 || a.stopping > 0) {
            self.prepend_note(if self.stand == Stand::Queued {
                "Queued"
            } else {
                "Result on hold"
            });
        }
        if a.waiting > 0 {
            self.stand = Stand::Waiting;
        } else if a.working > 0 && self.stand != Stand::Waiting {
            self.stand = Stand::Working;
        } else if a.stopping > 0 && !matches!(self.stand, Stand::Waiting | Stand::Working) {
            self.stand = Stand::Stopping;
        } else if a.held > 0 && !self.stand.active() {
            match self.stand {
                Stand::Finished => self.prepend_note("Finished"),
                Stand::Failed => self.prepend_note("Last turn failed"),
                Stand::Interrupted => self.prepend_note("Last turn interrupted"),
                Stand::Stopped => self.prepend_note("Last turn stopped"),
                _ => {}
            }
            self.stand = Stand::Held;
        } else if a.failed > 0 && !self.stand.active() && self.stand != Stand::Held {
            self.stand = Stand::Failed;
        } else if a.updated > updated && matches!(self.stand, Stand::Ago(_)) {
            self.stand = Stand::Ago(super::style::ago(now, a.updated));
        }
        let noun = if a.has_side { "thread" } else { "task" };
        let mut notes = Vec::new();
        for (count, stand, label) in [
            (a.waiting, Stand::Waiting, "waiting"),
            (a.held, Stand::Held, "with a result on hold"),
            (a.working, Stand::Working, "working"),
            (a.stopping, Stand::Stopping, "stopping"),
            (a.failed, Stand::Failed, "failed"),
        ] {
            if count > 0 {
                let plural = if count == 1 { "" } else { "s" };
                notes.push((stand, format!("{count} {noun}{plural} {label}")));
            }
        }
        if a.drafts > 0 {
            let draft = if a.drafts == 1 { "draft" } else { "drafts" };
            notes.push((Stand::Draft, format!("{} {noun} {draft}", a.drafts)));
        }
        self.child_notes = notes;
        self
    }

    /// Marks a row as having an unsent draft: `Stand::Draft` when idle, or a
    /// `Draft` note on line 3 when an active status occupies `Stand`.
    pub(crate) fn with_draft(mut self, has_draft: bool) -> Self {
        if !has_draft {
            return self;
        }
        match self.stand {
            Stand::Ago(_) => self.stand = Stand::Draft,
            Stand::Finished => {
                self.prepend_note("Finished");
                self.stand = Stand::Draft;
            }
            Stand::Stopped | Stand::Interrupted if !self.unread => {
                self.prepend_note(if self.stand == Stand::Stopped {
                    "Last turn stopped"
                } else {
                    "Last turn interrupted"
                });
                self.stand = Stand::Draft;
            }
            _ => self.prepend_note("Draft"),
        }
        self
    }

    fn prepend_note(&mut self, note: &str) {
        self.notes = Some(match self.notes.take() {
            Some(existing) => format!("{note}  ·  {existing}"),
            None => note.to_string(),
        });
    }

    /// The row's name in the tree: everything the row shows, in words, with
    /// the harness named, since its icon says nothing to a reader of the tree.
    pub(crate) fn name(&self) -> String {
        let harness = match self.harness.dimmed {
            None => format!("on {}", self.harness.name),
            Some(Dimmed::Off) => format!("on {}, which is off", self.harness.name),
            Some(Dimmed::Removed) => format!("on {}, which was removed", self.harness.name),
        };
        let mut parts = vec![
            self.title.clone(),
            if self.has_project {
                format!("project {}", self.project)
            } else {
                self.project.to_lowercase()
            },
        ];
        if let Some(model) = &self.model {
            parts.push(format!("Model {model}"));
        }
        parts.push(harness);
        parts.push(match &self.stand {
            Stand::Ago(ago) if ago == "now" => "changed just now".to_string(),
            Stand::Ago(ago) => format!("changed {ago} ago"),
            stand => stand.label().to_lowercase(),
        });
        if self.unread && self.stand != Stand::Unread {
            parts.push("unread".into());
        }
        if self.titling {
            parts.push("a title is being written".into());
        }
        parts.extend(self.child_notes.iter().map(|(_, text)| text.clone()));
        if let Some(notes) = &self.notes {
            parts.push(notes.replace("  ·  ", ", "));
        }
        parts.join(", ")
    }
}

/// What a row's menu offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuItem {
    FocusProject,
    ArchiveProject,
    RemoveProject,
    ConfirmRemoval,
    CancelRemoval,
    ProjectActions,
    ProjectSettings,
    ProjectNotes,
    PinProject,
    RenameProject,
    ProjectIcon,
    SetIcon(&'static crowbar_protocol::lever::ProjectIcon),
    MoveUp,
    MoveDown,
    RecentUse,
    Fork,
    Branch,
    EditMessage,
    CopyMessage,
    CopyMessageLink,
    RecordGoal,
    KeepNote,
    OpenLink,
    ShowInFiles,
    CopyLink,
    New,
    Rename,
    RegenerateTitle,
    MarkUnread,
    Finish,
    /// Opens the menu of what to copy.
    Copy,
    CopyPath,
    CopyThread,
    CopyId,
    Archive,
    Delete,
    /// Discard an unsent new-thread draft row.
    DiscardDraft,
}

impl MenuItem {
    /// The item's name on the shell's control socket, after `thread-menu:`.
    pub(crate) fn id(self) -> &'static str {
        match self {
            MenuItem::FocusProject => "focus-project",
            MenuItem::ArchiveProject => "archive-project",
            MenuItem::RemoveProject => "remove-project",
            MenuItem::CancelRemoval => "cancel-removal",
            MenuItem::ConfirmRemoval => "confirm-removal",
            MenuItem::ProjectActions => "project-actions",
            MenuItem::ProjectSettings => "project-settings",
            MenuItem::ProjectNotes => "project-notes",
            MenuItem::RecordGoal => "record-goal",
            MenuItem::KeepNote => "keep-note",
            MenuItem::PinProject => "pin-project",
            MenuItem::RenameProject => "rename-project",
            MenuItem::ProjectIcon => "project-icon",
            MenuItem::SetIcon(icon) => crate::catalog::project_icon(icon).name(),
            MenuItem::MoveUp => "move-project-up",
            MenuItem::MoveDown => "move-project-down",
            MenuItem::RecentUse => "recent-use",
            MenuItem::Fork => "fork",
            MenuItem::Branch => "branch",
            MenuItem::EditMessage => "edit-message",
            MenuItem::CopyMessage => "copy-message",
            MenuItem::CopyMessageLink => "copy-message-link",
            MenuItem::OpenLink => "open-link",
            MenuItem::ShowInFiles => "show-in-files",
            MenuItem::CopyLink => "copy-link",
            MenuItem::New => "new",
            MenuItem::Rename => "rename",
            MenuItem::RegenerateTitle => "regenerate-title",
            MenuItem::MarkUnread => "mark-unread",
            MenuItem::Finish => "finish",
            MenuItem::Copy => "copy",
            MenuItem::CopyPath => "copy-path",
            MenuItem::CopyThread => "copy-thread",
            MenuItem::CopyId => "copy-id",
            MenuItem::Archive => "archive",
            MenuItem::Delete => "delete",
            MenuItem::DiscardDraft => "discard-draft",
        }
    }
}

/// One line of a row's menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MenuEntry {
    pub(crate) item: MenuItem,
    pub(crate) label: &'static str,
    pub(crate) enabled: bool,
    /// The item cannot be undone, and is drawn so.
    pub(crate) danger: bool,
}

fn entry(item: MenuItem, label: &'static str, enabled: bool) -> MenuEntry {
    MenuEntry {
        item,
        label,
        enabled,
        danger: false,
    }
}

pub(crate) fn project_menu(
    projects: &[ProjectSummary],
    id: &str,
    focused: bool,
    manual: bool,
    connected: bool,
    ready: bool,
) -> Option<Vec<Vec<MenuEntry>>> {
    let index = projects.iter().position(|p| p.id == id)?;
    let pinned = projects[index].pinned;
    let can_move = |step| {
        index
            .checked_add_signed(step)
            .and_then(|i| projects.get(i))
            .is_some_and(|p| p.pinned == pinned)
    };
    Some(vec![
        vec![
            entry(
                MenuItem::FocusProject,
                if focused { "All projects" } else { "Focus on project" },
                ready,
            ),
            entry(MenuItem::ProjectActions, "Actions…", connected && ready),
            entry(MenuItem::ProjectNotes, "Notes…", connected && ready),
        ],
        vec![
            entry(
                MenuItem::PinProject,
                if pinned { "Unpin project" } else { "Pin project" },
                connected,
            ),
            entry(MenuItem::RenameProject, "Rename project", connected),
            entry(MenuItem::ProjectIcon, "Change icon", connected),
        ],
        vec![
            entry(MenuItem::MoveUp, "Move up", can_move(-1)),
            entry(MenuItem::MoveDown, "Move down", can_move(1)),
            entry(MenuItem::RecentUse, "Order by recent use", manual),
        ],
        vec![
            entry(MenuItem::RemoveProject, "Remove project…", connected),
            entry(MenuItem::ArchiveProject, "Archive project…", connected && ready),
            entry(MenuItem::ProjectSettings, "Project settings", true),
        ],
    ])
}

pub(crate) fn removal_menu(connected: bool) -> Vec<Vec<MenuEntry>> {
    vec![vec![
        entry(MenuItem::CancelRemoval, "Cancel", true),
        entry(MenuItem::ConfirmRemoval, "Remove from Lever", connected),
    ]]
}

pub(crate) fn icon_menu(connected: bool) -> Vec<MenuEntry> {
    use crowbar_protocol::lever::ProjectIcon;
    ProjectIcon::KNOWN
        .iter()
        .map(|icon| {
            let label = match icon {
                ProjectIcon::Folder | ProjectIcon::Other(_) => "Folder",
                ProjectIcon::Pencil => "Pencil",
                ProjectIcon::Image => "Image",
                ProjectIcon::Terminal => "Terminal",
                ProjectIcon::File => "File",
            };
            entry(MenuItem::SetIcon(icon), label, connected)
        })
        .collect()
}

fn finish_entry(thread: &ThreadSummary, connected: bool) -> MenuEntry {
    entry(
        MenuItem::Finish,
        if thread.finished {
            "Mark active"
        } else {
            "Mark finished"
        },
        connected && !thread.archived && !thread.working && !thread.waiting && !thread.queued,
    )
}

/// The menu of `thread`'s row, in the groups a rule is drawn between. An
/// item that cannot be taken now stays in its place, dimmed, so the menu
/// keeps its shape from row to row.
pub(crate) fn thread_menu(thread: &ThreadSummary, connected: bool) -> Vec<Vec<MenuEntry>> {
    let has_turns = thread.turns > 0;
    let busy = thread.working || thread.waiting;
    vec![
        vec![
            entry(MenuItem::Rename, "Rename thread", connected),
            if thread.titling {
                entry(MenuItem::RegenerateTitle, "Writing a title…", false)
            } else {
                entry(MenuItem::RegenerateTitle, "Regenerate title", connected && has_turns)
            },
            entry(
                MenuItem::MarkUnread,
                "Mark unread",
                connected && has_turns && !busy && !thread.unread,
            ),
        ],
        vec![entry(MenuItem::Copy, "Copy", true), fork_entry(thread, connected)],
        vec![
            finish_entry(thread, connected),
            entry(
                MenuItem::Archive,
                if busy || thread.queued {
                    "Stop and archive thread"
                } else {
                    "Archive thread"
                },
                connected,
            ),
            MenuEntry {
                danger: true,
                ..entry(MenuItem::Delete, "Delete", connected && !busy)
            },
        ],
    ]
}

/// Fork in a menu of `thread`: the reply it forks through, or what to do
/// before it can be taken.
pub(crate) fn fork_label(thread: &ThreadSummary, reply: Option<u64>) -> String {
    if thread.archived {
        return "Fork · Restore first".into();
    }
    if thread.parent.is_some() {
        return "Fork · Not for a child thread".into();
    }
    if thread.side.as_ref().is_some_and(|side| !side.independent) {
        return "Fork · Make independent first".into();
    }
    if !thread.project_choices.is_empty() {
        return "Fork · Choose project first".into();
    }
    reply.map_or_else(
        || "Fork · No completed reply".into(),
        |turn| format!("Fork · Through reply {turn}"),
    )
}

pub(crate) fn fork_entry(thread: &ThreadSummary, connected: bool) -> MenuEntry {
    let enabled = thread.turns > 0
        && thread.last_reply.is_some()
        && thread.project_choices.is_empty()
        && thread.parent.is_none()
        && thread.side.as_ref().is_none_or(|side| side.independent)
        && !thread.archived;
    entry(MenuItem::Fork, "Fork", connected && enabled)
}

pub(crate) struct MessageItems {
    pub(crate) enabled: bool,
    pub(crate) edit: bool,
    pub(crate) copy: bool,
    pub(crate) link: bool,
    pub(crate) is_reply: bool,
    pub(crate) goal: Option<bool>,
    pub(crate) note: Option<bool>,
}

pub(crate) fn message_menu(items: MessageItems) -> Vec<Vec<MenuEntry>> {
    let MessageItems {
        enabled,
        edit,
        copy,
        link,
        is_reply,
        goal,
        note,
    } = items;
    let mut primary = vec![entry(MenuItem::Branch, "Branch from here", enabled)];
    if !is_reply {
        primary.push(entry(MenuItem::EditMessage, "Edit in fork", enabled && edit));
        primary.push(entry(MenuItem::CopyMessage, "Copy message", copy));
    }
    primary.push(entry(MenuItem::CopyMessageLink, "Copy link", link));
    primary.extend(goal.map(|enabled| entry(MenuItem::RecordGoal, "Record goal…", enabled)));
    primary.extend(note.map(|enabled| entry(MenuItem::KeepNote, "Keep as note…", enabled)));
    vec![primary]
}

pub(crate) fn link_menu(link: &super::links::Link) -> Vec<Vec<MenuEntry>> {
    use super::links::Link;
    if matches!(link, Link::File { .. }) {
        return vec![vec![
            entry(MenuItem::OpenLink, "Open", true),
            entry(MenuItem::ShowInFiles, "Show in Files", true),
            entry(MenuItem::CopyLink, "Copy path", true),
        ]];
    }
    let open = matches!(link, Link::Web { .. }).then(|| entry(MenuItem::OpenLink, "Open link", true));
    vec![
        open.into_iter()
            .chain([entry(MenuItem::CopyLink, "Copy link", true)])
            .collect(),
    ]
}

pub(crate) fn commands(thread: &ThreadSummary, connected: bool, query: &str) -> Vec<Vec<MenuEntry>> {
    let query = query.to_ascii_lowercase();
    let mut entries = vec![
        fork_entry(thread, connected),
        entry(MenuItem::New, "New thread", connected),
        entry(MenuItem::CopyThread, "Copy thread", connected && thread.turns > 0),
        entry(MenuItem::CopyId, "Copy thread ID", true),
        entry(MenuItem::CopyPath, "Copy folder path", !thread.cwd.is_empty()),
        finish_entry(thread, connected),
    ];
    entries.retain(|entry| entry.label.to_ascii_lowercase().contains(&query));
    vec![entries]
}

/// What the Copy item of `thread`'s menu offers.
pub(crate) fn copy_menu(thread: &ThreadSummary, connected: bool) -> Vec<MenuEntry> {
    vec![
        entry(MenuItem::CopyPath, "Path", !thread.cwd.trim().is_empty()),
        entry(MenuItem::CopyThread, "Thread", connected && thread.turns > 0),
        entry(MenuItem::CopyId, "Thread ID", true),
    ]
}

/// The right-click menu for an unsent new-thread `Draft` row.
pub(crate) fn draft_menu() -> Vec<Vec<MenuEntry>> {
    vec![vec![entry(MenuItem::DiscardDraft, "Discard draft", true)]]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::time_format::TimeFormat;
    use crowbar_protocol::lever::HarnessInstanceConfig;
    use std::collections::HashSet;

    const NOW: i64 = 1_800_000_000;

    fn thread(title: &str, cwd: &str) -> ThreadSummary {
        ThreadSummary {
            conversation: false,
            result_on_hold: false,
            decisions: Vec::new(),
            finished: false,
            copy: None,
            side: None,
            order: None,
            last_reply: Some(2),
            fork: None,
            project: None,
            project_choices: Vec::new(),
            parent: None,
            archived: false,
            moved_away: false,
            thread: "t-1".into(),
            title: title.into(),
            cwd: cwd.into(),
            instance: Some("claude-code".into()),
            harness_name: Some("Claude Code".into()),
            model: Some("claude-sonnet-5-5".into()),
            effort: None,
            started: NOW - 7200,
            updated: NOW - 3600,
            turns: 2,
            state: "done".into(),
            working: false,
            waiting: false,
            pending: Vec::new(),
            queued: false,
            subagents: 0,
            mode: Some("ask-first".into()),
            unread: false,
            titling: false,
            closing: None,
        }
    }

    fn instance(id: &str, kind: HarnessKind, name: &str, accent: &str, enabled: bool) -> HarnessInstanceStatus {
        HarnessInstanceStatus {
            config: HarnessInstanceConfig {
                id: id.into(),
                kind,
                name: name.into(),
                accent: accent.into(),
                enabled,
                program: "harness".into(),
                config_dir: None,
                args: Vec::new(),
                env: Default::default(),
                sensitive_env: Vec::new(),
                free_hosted_models: false,
                background_compaction: None,
                prompt_suggestions: true,
                models: Default::default(),
                watch_paths: Vec::new(),
            },
            builtin: true,
            installed: true,
            state: if enabled {
                InstanceState::SignedIn
            } else {
                InstanceState::Off
            },
            version: None,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set: Vec::new(),
            keyring_locked: false,
        }
    }

    fn instances() -> Vec<HarnessInstanceStatus> {
        vec![
            instance("opencode", HarnessKind::OpenCode, "OpenCode", "#49D7E8", true),
            instance("claude-code", HarnessKind::ClaudeCode, "Claude Work", "#d97757", true),
        ]
    }

    fn row(thread: &ThreadSummary) -> ThreadRow {
        thread_row(thread, &instances(), Some("Sonnet 5.5".into()), &[], None, false, NOW)
    }

    #[test]
    fn a_held_result_belongs_to_its_thread_and_never_makes_it_busy() {
        let mut owner = thread("Review", "");
        for flags in 0..64 {
            owner.result_on_hold = true;
            owner.conversation = flags & 32 != 0;
            owner.working = flags & 1 != 0;
            owner.waiting = flags & 2 != 0;
            owner.queued = flags & 4 != 0;
            owner.finished = flags & 8 != 0;
            let view = row(&owner).with_draft(flags & 16 != 0);
            let active = owner.working || owner.waiting || owner.queued;
            assert_eq!(view.stand.active(), active);
            assert_eq!(view.stand == Stand::Held, !active);
            assert_eq!(view.stand == Stand::Waiting, owner.waiting);
            assert_eq!(view.name().contains("Project conversation"), owner.conversation);
            assert!(view.name().to_lowercase().contains("result on hold"), "{view:?}");
            if !active {
                assert_eq!(view.name().contains("Finished"), owner.finished);
            }
            let targets = Activity::all([&owner], &HashSet::new());
            assert_eq!(targets.held, [ActivityTarget::Holder(owner.thread.clone())]);
            assert_eq!(targets.has_live_work(), active);
            owner.result_on_hold = false;
            assert!(Activity::all([&owner], &HashSet::new()).held.is_empty());
            assert!(!row(&owner).name().to_lowercase().contains("result on hold"));
        }
    }

    #[test]
    fn child_activity_rolls_up_to_the_parent_with_questions_first() {
        let mut parent = thread("Review the change", "");
        parent.subagents = 1;
        let child = |id: &str, status: &str| {
            let mut child = thread("Review", "");
            child.thread = id.to_owned();
            child.parent = Some(Box::new(crowbar_protocol::lever::TaskParent {
                system_copy: None,
                fleet: None,
                access: crowbar_protocol::lever::DelegateAccess::Commands,
                mode: String::new(),
                independent: false,
                activity: None,
                thread: parent.thread.clone(),
                turn: 2,
                group: "check".into(),
                task: id.into(),
            }));
            child.working = status == "waiting" || status == "working";
            child.waiting = status == "waiting";
            child.state = status.into();
            child.unread = true;
            child
        };
        let listed = parent.clone();
        let child_activity = |children: &[ThreadSummary], drafts: &HashSet<String>, stopping: &HashSet<String>| {
            let threads = [children, std::slice::from_ref(&listed)].concat();
            super::child_activity(&threads, drafts, stopping).remove("t-1")
        };
        let entries = [
            child("one", "working"),
            child("two", "waiting"),
            child("three", "failed"),
        ];
        let drafts = HashSet::from(["one".into()]);
        let activity = child_activity(&entries, &drafts, &Default::default());
        let view = row(&parent).with_child_activity(activity.as_ref(), parent.updated, NOW);
        assert_eq!(view.stand, Stand::Waiting);
        assert_eq!(view.child_notes.len(), 4);
        for label in [
            "1 task waiting",
            "1 task working",
            "1 task failed",
            "1 task draft",
            "1 subagent",
        ] {
            assert!(view.name().contains(label), "{label} missing in {}", view.name());
        }
        let activity = child_activity(&entries[..1], &drafts, &Default::default());
        assert_eq!(
            row(&parent)
                .with_child_activity(activity.as_ref(), parent.updated, NOW)
                .stand,
            Stand::Working
        );
        let activity = child_activity(&entries[2..], &drafts, &Default::default());
        assert_eq!(
            row(&parent)
                .with_child_activity(activity.as_ref(), parent.updated, NOW)
                .stand,
            Stand::Failed
        );
        parent.queued = true;
        let view = row(&parent).with_child_activity(activity.as_ref(), parent.updated, NOW);
        assert_eq!(view.stand, Stand::Queued);
        assert!(view.name().contains("1 task failed"));
        parent.working = true;
        let view = row(&parent).with_child_activity(activity.as_ref(), parent.updated, NOW);
        assert_eq!(view.stand, Stand::Working);
        assert!(view.name().contains("1 task failed"));
        assert_eq!(view.name().to_lowercase().matches("queued").count(), 1);
        for (children, stand) in [(&entries[..1], Stand::Working), (&entries[..2], Stand::Waiting)] {
            let activity = child_activity(children, &drafts, &Default::default());
            let view = row(&parent).with_child_activity(activity.as_ref(), parent.updated, NOW);
            assert_eq!(view.stand, stand);
            assert!(view.notes.as_deref().unwrap().contains("Queued"), "{}", view.name());
            assert!(view.name().contains("1 subagent"));
        }
        parent.working = false;
        parent.queued = false;
        let mut mixed = entries;
        mixed[0].parent.as_mut().unwrap().access = crowbar_protocol::lever::DelegateAccess::Parent;
        let activity = child_activity(&mixed, &drafts, &Default::default());
        let view = row(&parent).with_child_activity(activity.as_ref(), parent.updated, NOW);
        assert!(view.name().contains("1 task working"));
        assert!(view.name().contains("1 task draft"));
        for entry in &mut mixed {
            entry.parent.as_mut().unwrap().independent = true;
        }
        assert!(child_activity(&mixed, &drafts, &Default::default()).is_none());
        assert!(row(&mixed[0]).name().contains("Independent"));
        let mut done = child("four", "done");
        done.updated = NOW - 120;
        let mut entries = [done];
        let activity = child_activity(&entries, &drafts, &Default::default());
        assert_eq!(
            row(&parent)
                .with_child_activity(activity.as_ref(), parent.updated, NOW)
                .stand,
            Stand::Ago("2m".into())
        );
        entries[0].result_on_hold = true;
        let held = child_activity(&entries, &drafts, &Default::default());
        parent.finished = true;
        let finished = row(&parent).with_child_activity(held.as_ref(), parent.updated, NOW);
        assert_eq!(finished.stand, Stand::Held);
        assert!(finished.name().contains("Finished"));
        parent.finished = false;
        for outcome in ["failed", "interrupted", "stopped"] {
            parent.state = outcome.into();
            let view = row(&parent).with_child_activity(held.as_ref(), parent.updated, NOW);
            assert_eq!(view.stand, Stand::Held);
            assert!(view.name().contains("1 task with a result on hold"));
            assert!(view.name().contains(&format!("Last turn {outcome}")), "{}", view.name());
        }
        entries[0].working = true;
        let busy = child_activity(&entries, &drafts, &Default::default());
        let view = row(&parent).with_child_activity(busy.as_ref(), parent.updated, NOW);
        assert_eq!(view.stand, Stand::Working);
        assert!(view.name().contains("1 task with a result on hold"));
    }

    #[test]
    fn a_row_says_the_project_the_title_how_long_ago_the_model_and_the_harness() {
        let mut work = thread("Fix the drawer flicker", "/home/crowbar/Code/crowbaros/apps");
        work.project = Some("p-1".into());
        let project = ProjectSummary {
            archive: None,
            start: Default::default(),
            pinned: false,
            icon: Default::default(),
            id: "p-1".into(),
            name: "crowbaros".into(),
            primary: "/home/crowbar/Code/crowbaros".into(),
            folder_identities: Default::default(),
            folders: vec![],
        };
        let row = thread_row(
            &work,
            &instances(),
            Some("Sonnet 5.5".into()),
            &[project],
            None,
            false,
            NOW,
        );
        assert_eq!(row.project, "crowbaros");
        assert!(row.has_project);
        assert_eq!(row.title, "Fix the drawer flicker");
        assert_eq!(row.stand, Stand::Ago("1h".into()));
        assert_eq!(row.model.as_deref(), Some("Sonnet 5.5"));
        assert_eq!(
            row.harness,
            HarnessMark {
                kind: Some(HarnessKind::ClaudeCode),
                letters: "CC".into(),
                name: "Claude Work".into(),
                accent: Some(0xd97757),
                show_badge: false,
                dimmed: None,
            }
        );
        assert_eq!(row.harness.asset(), Some(crowbar_ui::harness_marks::CLAUDE_CODE.path));
        assert_eq!(
            row.name(),
            "Fix the drawer flicker, project crowbaros, Model Sonnet 5.5, on Claude Work, changed 1h ago"
        );
    }

    #[test]
    fn title_hints_are_unique_and_stable_across_activity_order_and_unusable_times() {
        let starts = [i64::MIN, -1, 0, 1, NOW - 10, NOW - 1, NOW, i64::MAX];
        for first in starts {
            for second in starts {
                let mut a = thread("", "");
                a.started = first;
                let mut b = thread("Untitled thread", "");
                b.thread = "t-2".into();
                b.started = second;
                let mut c = thread("Other", "");
                c.thread = "t-3".into();
                let mut group = Group::default();
                group.threads = vec![&a, &b, &c];
                let hints = group.title_hints(NOW, TimeFormat::TwelveHour);
                assert_eq!(hints.len(), 2);
                assert_ne!(hints["t-1"].detail, hints["t-2"].detail);
                assert_eq!(hints["t-1"].number, if first <= second { 1 } else { 2 });
                assert_eq!(hints["t-2"].number, if first <= second { 2 } else { 1 });
                group.threads.reverse();
                assert_eq!(group.title_hints(NOW, TimeFormat::TwelveHour), hints);
                group.threads.pop();
                assert!(group.title_hints(NOW, TimeFormat::TwelveHour).is_empty());
            }
        }
    }

    #[test]
    fn matching_project_names_show_the_distinct_folders_before_the_path_can_be_clipped() {
        let saved = [
            "/work/notes/Folders/Manuscript",
            "/work/notes/Folders/other/Manuscript",
            "/work/archive/Folders/Manuscript",
        ]
        .map(|path| ProjectSummary {
            archive: None,
            start: Default::default(),
            pinned: false,
            icon: Default::default(),
            id: path.into(),
            name: "Manuscript".into(),
            primary: path.into(),
            folder_identities: Default::default(),
            folders: Vec::new(),
        });
        assert_eq!(project_name(&saved[0], &saved), "notes/Folders/Manuscript");
        assert_eq!(project_name(&saved[1], &saved), "other/Manuscript");
        assert_eq!(project_name(&saved[2], &saved), "archive/Folders/Manuscript");
        assert_eq!(project_name(&saved[0], &saved[..1]), "Manuscript");
    }

    #[test]
    fn long_duplicate_project_names_still_differ_at_the_start_of_a_folded_row() {
        let name = "Manuscript with a long name and several chapters";
        let saved = ["early", "late"].map(|folder| ProjectSummary {
            archive: None,
            start: Default::default(),
            pinned: false,
            icon: Default::default(),
            id: folder.into(),
            name: name.into(),
            primary: format!("/work/{folder}/{name}"),
            folder_identities: Default::default(),
            folders: Vec::new(),
        });
        for project in &saved {
            assert_eq!(project_name(project, &saved), format!("{}/{name}", project.id));
        }
    }

    #[test]
    fn membership_comes_from_lever_even_when_the_folder_looks_like_a_project() {
        for cwd in ["/home/crowbar", "/srv/work/site", "/", ""] {
            let row = row(&thread("Tidy my notes", cwd));
            assert_eq!(row.project, "No project", "{cwd:?}");
            assert!(!row.has_project, "{cwd:?}");
            assert!(row.name().contains(", no project, "), "{}", row.name());
        }
        let mut terminal = thread("Terminal", "/srv/site/subfolder");
        terminal.project_choices = vec!["p-1".into(), "p-2".into()];
        assert!(row(&terminal).name().contains(", choose project, "));
        let projects = ["p-1", "p-2"].map(|id| ProjectSummary {
            archive: None,
            start: Default::default(),
            pinned: false,
            icon: Default::default(),
            id: id.into(),
            name: "Site".into(),
            primary: format!("/{id}/site"),
            folder_identities: Default::default(),
            folders: vec!["/srv/site".into()],
        });
        terminal.project = Some("p-2".into());
        terminal.project_choices.clear();
        let row = thread_row(&terminal, &[], None, &projects, None, false, NOW);
        assert_eq!(row.project, "p-2/site · Site");
        assert!(row.name().contains("project p-2/site · Site"));
    }

    #[test]
    fn a_long_title_is_kept_whole_for_the_row_to_cut_and_the_tree_to_say() {
        let long =
            "Why the nested compositor build fails on my desktop but passes in CI and what to change so both agree";
        let row = row(&thread(long, "/home/crowbar/Code/crowbaros"));
        assert_eq!(row.title, long);
        assert!(row.name().starts_with(long), "{}", row.name());
        assert_eq!(super::row_title_or_untitled(" "), "Untitled thread");
    }

    #[test]
    fn a_thread_whose_instance_is_off_or_removed_has_a_dimmed_icon_and_the_tree_says_why() {
        let mut list = instances();
        list[1] = instance("claude-code", HarnessKind::ClaudeCode, "Claude Work", "#d97757", false);
        let t = thread("Fix the drawer flicker", "/home/crowbar/Code/crowbaros");
        let off = thread_row(&t, &list, None, &[], None, false, NOW);
        assert_eq!(off.harness.dimmed, Some(Dimmed::Off));
        assert_eq!(off.harness.letters, "CC");
        assert_eq!(off.harness.accent, Some(0xd97757), "its colour stays, dimmed");
        assert!(off.name().contains("on Claude Work, which is off"), "{}", off.name());

        list.remove(1);
        let removed = thread_row(&t, &list, None, &[], None, false, NOW);
        assert_eq!(removed.harness.dimmed, Some(Dimmed::Removed));
        assert_eq!(removed.harness.letters, "CC");
        assert_eq!(
            removed.harness.asset(),
            None,
            "its kind went with it, so it has letters"
        );
        assert_eq!(removed.harness.accent, None);
        assert!(
            removed.name().contains("on Claude Code, which was removed"),
            "{}",
            removed.name()
        );

        let early = thread_row(&t, &[], None, &[], None, false, NOW);
        assert_eq!(early.harness.dimmed, None);
        assert_eq!(early.harness.name, "Claude Code");
    }

    #[test]
    fn a_follow_up_never_hides_a_request_or_live_work_and_is_announced_once() {
        for flags in 0..16 {
            let mut t = thread("Check chapter two", "");
            t.waiting = flags & 1 != 0;
            t.working = flags & 2 != 0;
            t.queued = flags & 4 != 0;
            let draft = flags & 8 != 0;
            let view = row(&t).with_draft(draft);
            assert_eq!(view.stand == Stand::Waiting, t.waiting, "{view:?}");
            assert_eq!(view.stand == Stand::Working, t.working && !t.waiting, "{view:?}");
            assert_eq!(
                view.stand == Stand::Queued,
                t.queued && !t.waiting && !t.working,
                "{view:?}"
            );
            let name = view.name().to_lowercase();
            assert_eq!(name.matches("queued").count(), usize::from(t.queued), "{name}");
            assert_eq!(name.matches("draft").count(), usize::from(draft), "{name}");
        }
    }

    #[test]
    fn unread_is_independent_of_whether_a_turn_completed_successfully() {
        for (state, expected) in [
            ("done", "Done"),
            ("failed", "Failed"),
            ("stopped", "Stopped"),
            ("interrupted", "Interrupted"),
            ("idle", "Unread"),
            ("unknown", "Unread"),
        ] {
            let mut thread = thread("Check", "");
            thread.state = state.into();
            thread.unread = true;
            for draft in [false, true] {
                let view = row(&thread).with_draft(draft);
                assert_eq!(view.stand.label(), expected, "{state}");
                let name = view.name();
                assert_eq!(name.matches("unread").count(), 1, "{name}");
                assert_eq!(name.contains("done"), state == "done", "{name}");
                assert_eq!(name.contains("Draft"), draft, "{name}");
            }
        }
    }

    #[test]
    fn a_stopped_or_interrupted_turn_keeps_its_outcome_alongside_a_follow_up() {
        for state in ["stopped", "interrupted"] {
            let mut entry = thread("Check", "");
            entry.state = state.into();
            for unread in [false, true] {
                entry.unread = unread;
                for shown in [false, true] {
                    for draft in [false, true] {
                        let view = thread_row(&entry, &instances(), None, &[], None, shown, NOW).with_draft(draft);
                        let name = view.name().to_lowercase();
                        assert_eq!(name.matches(state).count(), 1, "{name}");
                        assert_eq!(name.matches("unread").count(), usize::from(unread && !shown), "{name}");
                        assert_eq!(name.matches("draft").count(), usize::from(draft), "{name}");
                        assert_eq!(view.stand == Stand::Draft, draft && !view.unread, "{name}");
                        if draft && !view.unread {
                            assert!(name.ends_with(&format!("draft, last turn {state}")), "{name}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_right_of_line_one_says_how_the_thread_stands_before_how_long_ago() {
        let base = thread("x", "/home/crowbar/site");
        let stand = |change: fn(&mut ThreadSummary)| {
            let mut t = base.clone();
            change(&mut t);
            row(&t).stand
        };
        assert_eq!(stand(|t| t.working = true), Stand::Working);
        assert_eq!(
            stand(|t| {
                t.working = true;
                t.waiting = true;
            }),
            Stand::Waiting
        );
        assert_eq!(stand(|t| t.state = "failed".into()), Stand::Failed);
        assert_eq!(stand(|t| t.unread = true), Stand::Done);
        assert_eq!(stand(|t| t.updated = NOW - 30), Stand::Ago("now".into()));

        let mut unread = base.clone();
        unread.unread = true;
        let shown = thread_row(&unread, &instances(), None, &[], None, true, NOW);
        assert!(!shown.unread);
        assert_eq!(shown.stand, Stand::Ago("1h".into()));
        assert!(row(&unread).name().ends_with("done, unread"), "{}", row(&unread).name());
    }

    #[test]
    fn a_row_falls_back_to_the_models_id_then_the_harness_and_carries_its_notes() {
        let mut t = thread("x", "/home/crowbar/site");
        t.model = Some("anthropic/claude-sonnet-5-5".into());
        t.subagents = 2;
        t.titling = true;
        let row = thread_row(&t, &instances(), None, &[], Some("3 waits, 1 held".into()), false, NOW);
        assert_eq!(row.model.as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(row.notes.as_deref(), Some("2 subagents  ·  3 waits, 1 held"));
        assert!(
            row.name()
                .ends_with("a title is being written, 2 subagents, 3 waits, 1 held"),
            "{}",
            row.name()
        );
        t.model = None;
        let none = thread_row(&t, &instances(), None, &[], None, false, NOW);
        assert_eq!(none.model, None);
        assert_eq!(none.harness.name, "Claude Work");
        assert!(none.name().contains("on Claude Work"));
        assert!(!none.name().contains("Model Claude Work"), "{}", none.name());
    }

    #[test]
    fn a_harness_is_drawn_as_its_kinds_mark_in_the_marks_own_colour() {
        let list = instances();
        let claude = instance_mark(&list[1], &list);
        assert_eq!(claude.asset(), Some(crowbar_ui::harness_marks::CLAUDE_CODE.path));
        assert_eq!(claude.art().unwrap().fill(true), Some(0xd97757));
        assert_eq!(
            claude.art().unwrap().fill(false),
            Some(0xd97757),
            "Claude's orange on any theme"
        );
        let opencode = instance_mark(&list[0], &list);
        assert_eq!(opencode.asset(), Some(crowbar_ui::harness_marks::OPENCODE.path));
        assert_eq!(
            opencode.art().unwrap().fill(true),
            Some(0xf1ecec),
            "light ink on a dark theme"
        );
        assert_eq!(
            opencode.art().unwrap().fill(false),
            Some(0x211e1e),
            "dark ink on a light one"
        );
        for mark in [&claude, &opencode] {
            let bytes = gpui::AssetSource::load(&crate::ui::Assets, mark.asset().unwrap()).unwrap();
            assert!(bytes.is_some_and(|bytes| bytes.starts_with(b"<svg")), "{}", mark.name);
        }
        let acp = instance("local", HarnessKind::Acp, "Local ACP", "#74b49b", true);
        let mark = instance_mark(&acp, std::slice::from_ref(&acp));
        assert_eq!(mark.asset(), None);
        assert_eq!(mark.letters, "ACP");
        assert_eq!(mark.accent, Some(0x74b49b));
    }

    #[test]
    fn antigravity_keeps_its_colours_and_each_instances_accent() {
        let list = [
            instance("work", HarnessKind::Antigravity, "Work", "#387ada", true),
            instance("home", HarnessKind::Antigravity, "Home", "#ae5085", false),
        ];
        let first = instance_mark(&list[0], &list);
        let second = instance_mark(&list[1], &list);
        assert_eq!(first.art(), Some(crowbar_ui::harness_marks::ANTIGRAVITY));
        assert_eq!(first.art(), second.art());
        assert_eq!(first.badge(), Some(0x387ada));
        assert_eq!(second.badge(), Some(0xae5085));
        assert_eq!(second.dimmed, Some(Dimmed::Off));
        assert_eq!(instance_mark(&list[0], &list[..1]).badge(), None);
        let bytes = gpui::AssetSource::load(&crate::ui::Assets, first.asset().unwrap())
            .unwrap()
            .unwrap();
        let image = image::load_from_memory(&bytes).unwrap();
        assert_eq!((image.width(), image.height()), (128, 128));
        let past = move_endpoint_mark("past", "Past", Some(HarnessKind::Antigravity), None, &[]);
        assert_eq!(past.art(), first.art());
    }

    #[test]
    fn two_instances_of_one_kind_each_carry_their_accent_beside_the_mark() {
        let mut list = instances();
        assert_eq!(instance_mark(&list[1], &list).badge(), None);
        list.push(instance(
            "claude-home",
            HarnessKind::ClaudeCode,
            "Claude Home",
            "#6e9cd8",
            true,
        ));
        assert_eq!(instance_mark(&list[1], &list).badge(), Some(0xd97757));
        assert_eq!(instance_mark(&list[2], &list).badge(), Some(0x6e9cd8));
        assert_eq!(
            instance_mark(&list[0], &list).badge(),
            None,
            "OpenCode is still the only one"
        );
        list[2] = instance("claude-home", HarnessKind::ClaudeCode, "Claude Home", "#6e9cd8", false);
        assert_eq!(instance_mark(&list[1], &list).badge(), Some(0xd97757));
        list.push(instance("a", HarnessKind::Acp, "A", "#111111", true));
        list.push(instance("b", HarnessKind::Acp, "B", "#222222", true));
        assert_eq!(instance_mark(&list[3], &list).badge(), None);
        let mut t = thread("Fix the drawer flicker", "/home/crowbar/Code/crowbaros");
        t.instance = Some("claude-home".into());
        let row = thread_row(&t, &list, None, &[], None, false, NOW);
        assert_eq!(row.harness.badge(), Some(0x6e9cd8));
        assert_eq!(row.harness.dimmed, Some(Dimmed::Off));
        assert_eq!(row.harness.name, "Claude Home");
        list[1].config.name = "Claude Home".into();
        assert_eq!(instance_mark(&list[2], &list).name, "Claude Home (claude-home)");
    }

    #[test]
    fn an_accent_is_read_from_six_hex_digits_and_nothing_else() {
        assert_eq!(parse_hex_accent(" #49D7E8 "), Some(0x49d7e8));
        for bad in ["49D7E8", "#49D7", "#zzzzzz", ""] {
            assert_eq!(parse_hex_accent(bad), None, "{bad:?}");
        }
        assert_eq!(name_letters("Claude Code"), "CC");
        assert_eq!(name_letters("OpenCode"), "OC");
        assert_eq!(name_letters("my-own harness 2"), "MOH");
        assert_eq!(name_letters("  "), "?");
    }

    fn labels(groups: &[Vec<MenuEntry>]) -> Vec<Vec<(&'static str, bool)>> {
        groups
            .iter()
            .map(|group| group.iter().map(|e| (e.label, e.enabled)).collect())
            .collect()
    }

    #[test]
    fn a_rows_menu_names_the_thread_copies_it_and_ends_it() {
        let t = thread("Fix the drawer flicker", "/home/crowbar/Code/crowbaros");
        let menu = thread_menu(&t, true);
        assert_eq!(
            labels(&menu),
            vec![
                vec![
                    ("Rename thread", true),
                    ("Regenerate title", true),
                    ("Mark unread", true)
                ],
                vec![("Copy", true), ("Fork", true)],
                vec![("Mark finished", true), ("Archive thread", true), ("Delete", true)],
            ]
        );
        assert!(menu[2][2].danger && !menu[2][1].danger && !menu[2][0].danger);
        assert_eq!(
            copy_menu(&t, true)
                .iter()
                .map(|e| (e.item, e.label, e.enabled))
                .collect::<Vec<_>>(),
            vec![
                (MenuItem::CopyPath, "Path", true),
                (MenuItem::CopyThread, "Thread", true),
                (MenuItem::CopyId, "Thread ID", true),
            ]
        );
    }

    #[test]
    fn the_archive_action_says_when_it_will_stop_live_work() {
        for flags in 0..8 {
            let mut row = thread("Review", "/work");
            row.working = flags & 1 != 0;
            row.waiting = flags & 2 != 0;
            row.queued = flags & 4 != 0;
            let archive = thread_menu(&row, true)
                .into_iter()
                .flatten()
                .find(|item| item.item == MenuItem::Archive)
                .unwrap();
            assert_eq!(
                archive.label,
                if flags == 0 {
                    "Archive thread"
                } else {
                    "Stop and archive thread"
                }
            );
        }
    }

    #[test]
    fn an_item_that_cannot_be_taken_now_stays_in_the_menu_dimmed() {
        let base = thread("x", "/home/crowbar/site");
        let enabled = |change: fn(&mut ThreadSummary), connected: bool| -> Vec<(MenuItem, bool)> {
            let mut t = base.clone();
            change(&mut t);
            thread_menu(&t, connected)
                .into_iter()
                .flatten()
                .chain(copy_menu(&t, connected))
                .map(|e| (e.item, e.enabled))
                .collect()
        };
        let off = |items: &[(MenuItem, bool)]| -> Vec<MenuItem> {
            items.iter().filter(|(_, on)| !on).map(|(item, _)| *item).collect()
        };
        assert_eq!(
            off(&enabled(|t| t.working = true, true)),
            vec![MenuItem::MarkUnread, MenuItem::Finish, MenuItem::Delete]
        );
        assert_eq!(off(&enabled(|t| t.unread = true, true)), vec![MenuItem::MarkUnread]);
        let mut titling = base.clone();
        titling.titling = true;
        let item = &thread_menu(&titling, true)[0][1];
        assert_eq!((item.label, item.enabled), ("Writing a title…", false));
        assert_eq!(
            off(&enabled(|t| t.turns = 0, true)),
            vec![
                MenuItem::RegenerateTitle,
                MenuItem::MarkUnread,
                MenuItem::Fork,
                MenuItem::CopyThread
            ]
        );
        assert_eq!(
            enabled(|_| {}, false)
                .into_iter()
                .filter(|(_, on)| *on)
                .map(|(item, _)| item)
                .collect::<Vec<_>>(),
            vec![MenuItem::Copy, MenuItem::CopyPath, MenuItem::CopyId]
        );
        assert_eq!(off(&enabled(|t| t.cwd.clear(), true)), vec![MenuItem::CopyPath]);
    }

    #[test]
    fn draft_status_replaces_idle_timestamp_or_appends_note_when_active() {
        let idle = thread("Idle", "/home/crowbar/site");
        let row = thread_row(&idle, &instances(), None, &[], None, false, NOW).with_draft(true);
        assert_eq!(row.stand, Stand::Draft);
        assert_eq!(row.stand.label(), "Draft");
        assert_eq!(row.notes, None);
        assert!(row.name().contains("draft"));

        let mut working = thread("Busy", "/home/crowbar/site");
        working.working = true;
        working.subagents = 1;
        let row = thread_row(&working, &instances(), None, &[], None, false, NOW).with_draft(true);
        assert_eq!(row.stand, Stand::Working);
        assert_eq!(row.notes.as_deref(), Some("Draft  ·  1 subagent"));
        assert!(row.name().contains("Draft"));

        let unsent = UnsentThreadDraft {
            conversation: false,
            side: None,
            project: None,
            mode: None,
            effort: None,
            switches: Default::default(),
            id: "draft:1".into(),
            text: "  First line of draft\nsecond line".into(),
            fallback_title: None,
            inherited_instance: false,
            instance: Some("claude-code".into()),
            model: Some("claude-sonnet-5-5".into()),
        };
        let drow = draft_row(&unsent, &instances(), &[], Some("Claude Sonnet 5.5".into()));
        assert_eq!(drow.title, "First line of draft");
        assert_eq!(drow.project, "No project");
        assert_eq!(drow.stand, Stand::Draft);
        assert_eq!(drow.model.as_deref(), Some("Claude Sonnet 5.5"));

        let menu = draft_menu();
        assert_eq!(menu.len(), 1);
        assert_eq!(menu[0].len(), 1);
        assert_eq!(menu[0][0].item, MenuItem::DiscardDraft);
        assert!(!menu[0][0].danger);
    }
}
