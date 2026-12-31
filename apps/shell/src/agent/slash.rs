//! The commands of the Agent's surface: what a `/` in the message box
//! offers, and what taking one does.
//!
//! The drawer has commands of its own, which do what its controls did, and
//! lists beside them the commands the thread's harness offers. A command of
//! the drawer's that needs a choice, as `/model` does, shows the choices in
//! the same list. A command of the harness's is put in the message box and
//! sent as the thread's next message: the harness takes it for a command or
//! for words.

mod teams;

use crate::agent::{self, AgentState, Provider};
use crowbar_protocol::lever::{
    CommandKind, DelegateAccess, DelegateStatus, DelegateTarget, HarnessInstanceStatus, TurnDelegate, full_mode_name,
    has_harness_command, valid_slash_name,
};
use std::ops::Range;
pub(crate) use teams::TeamStep;

const WORKING: &str = "The Agent is working on this thread. /stop ends the turn.";

pub(crate) use crowbar_protocol::lever::DrawerCommand as Own;

trait DrawerAction {
    fn description(self) -> &'static str;
    fn takes_choice(self) -> bool;
    fn offered(self, state: &AgentState) -> bool;
    fn refusal(self, state: &AgentState) -> Option<String>;
}

impl DrawerAction for Own {
    fn description(self) -> &'static str {
        match self {
            Own::Model => "Pick this thread's Model",
            Own::Effort => "Pick how hard the Model thinks",
            Own::Mode => "Pick how much the Agent asks before it acts",
            Own::DefaultMode => "Pick the mode new threads start in",
            Own::FreeModels => "Turn free hosted Models on or off",
            Own::SignIn => "Sign in to a Model provider in a terminal",
            Own::Settings => "Open Lever Settings",
            Own::New => "Start a new thread",
            Own::Launch => "Choose a project and start an independent thread in the background",
            Own::Threads => "Go to the list of threads",
            Own::Team => "Choose or change this message’s team",
            Own::Project => "Make this thread a project",
            Own::Stop => "Stop this turn",
            Own::Secret => "Add a secret",
            Own::Archive => "Stop work and put this thread in Archived",
            Own::Delete => "Delete this thread for good",
            Own::Side | Own::Btw => "Ask or get something done alongside this conversation",
        }
    }

    /// Whether the command is finished by a choice from a list.
    fn takes_choice(self) -> bool {
        matches!(
            self,
            Own::Model | Own::Effort | Own::Mode | Own::DefaultMode | Own::FreeModels
        )
    }

    /// Whether the list offers the command at all, as the thread now is.
    fn offered(self, state: &AgentState) -> bool {
        match self {
            Own::Mode => state.mode_options_available(),
            Own::Model | Own::Effort | Own::Project if !state.thread_options_available() => false,
            Own::FreeModels => state.active_free_models_instance().is_some(),
            Own::SignIn => state.sign_in_instance().is_some(),
            Own::Stop => state.can_stop(),
            Own::Secret => state.thread_options_available() && !state.takes_text_only(),
            Own::Project if state.in_side() => false,
            Own::Launch | Own::Team => !state.beside_a_parent() && state.task_parent().is_none(),
            Own::Side | Own::Btw => state.side_source().is_some(),
            Own::Project | Own::Archive | Own::Delete => state.thread().is_some(),
            _ => true,
        }
    }

    /// Why the command cannot be taken now, when it cannot.
    fn refusal(self, state: &AgentState) -> Option<String> {
        if !state.connected() && !matches!(self, Own::Threads | Own::Settings) {
            return Some("The Agent is not reachable right now.".into());
        }
        match self {
            Own::Model | Own::Effort | Own::Mode | Own::FreeModels | Own::SignIn if state.no_harness() => {
                Some("No harness is available.".into())
            }
            Own::SignIn if state.sign_in_instance().is_none() => Some("Check the harness in Lever Settings.".into()),
            Own::FreeModels if state.active_free_models_instance().is_none() => {
                Some("Free hosted Models are unavailable for this harness.".into())
            }
            Own::Side | Own::Btw if state.side_source().is_none() => Some(state.side_refusal().into()),
            Own::Team if !self.offered(state) => Some("Choose a team from a main thread.".into()),
            Own::Launch if !self.offered(state) => Some("Start independent work from a main thread.".into()),
            Own::Model | Own::Effort | Own::Mode if state.side_draft().is_some() => {
                Some("Send the question first. Side starts with the parent’s Model, effort and access.".into())
            }
            Own::Project if state.in_side() => Some("Side stays in its parent’s folder.".into()),
            Own::Mode if let Some(limit) = state.assignment_access_limit() => {
                Some(format!("The assignment sets this thread’s access. {limit}"))
            }
            Own::Mode
                if state.task_parent().is_some()
                    && let Some(problem) = state.instance_unusable() =>
            {
                Some(problem.fixed_harness_hint().into())
            }
            Own::Model | Own::Effort | Own::Project if state.task_parent().is_some() => {
                Some("The assignment sets this thread’s Model, effort and project.".into())
            }
            Own::Model | Own::Effort | Own::Mode | Own::Project if !state.mode_options_available() => {
                Some("Open the thread’s history before changing its settings.".into())
            }
            Own::Mode if state.mode_locked() => Some(WORKING.into()),
            Own::Model | Own::Effort if state.settings_locked() => Some(WORKING.into()),
            Own::Effort => {
                let model = state.shown_model()?;
                let levels = state.efforts_for(&model)?;
                levels
                    .is_empty()
                    .then(|| format!("{} has no effort levels.", state.model_label(&model)))
            }
            Own::Secret if !self.offered(state) => Some("Open a message that accepts attachments.".into()),
            Own::Stop if !state.can_stop() => Some("Nothing is working.".into()),
            Own::Project | Own::Archive | Own::Delete if state.thread().is_none() => {
                Some("This thread has not begun.".into())
            }
            Own::Project if state.settings_locked() => Some(WORKING.into()),
            Own::Delete if state.can_stop() => Some("Stop the turn before deleting the thread.".into()),
            Own::New | Own::Threads if state.may_leave() => None,
            Own::New | Own::Launch | Own::Threads if state.is_busy() => {
                Some("One moment: the thread is still opening.".into())
            }
            _ => None,
        }
    }
}

/// What the message box holds, read as a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Typed<'a> {
    /// Words for the Agent, and no command.
    Words,
    /// `/` and the start of a name, with nothing after it yet.
    Name(&'a str),
    /// A name, and what follows it.
    Command { name: &'a str, arg: &'a str },
}

pub(crate) fn leading(text: &str) -> Typed<'_> {
    let Some(rest) = text.strip_prefix('/') else {
        return Typed::Words;
    };
    let (name, arg) = match rest.find(char::is_whitespace) {
        Some(at) => (&rest[..at], Some(rest[at..].trim())),
        None => (rest, None),
    };
    if !name.is_empty() && !valid_slash_name(name) || text.contains('\n') && !name.eq_ignore_ascii_case("launch") {
        return Typed::Words;
    }
    match arg {
        None => Typed::Name(name),
        Some(_) if name.is_empty() => Typed::Words,
        Some(arg) => Typed::Command { name, arg },
    }
}

pub(crate) fn is_command(text: &str, state: &AgentState) -> bool {
    has_harness_command(text, Some(state.harness_commands()))
}

fn command_at(text: &str, caret: usize) -> Option<(Range<usize>, &str)> {
    let (before, after) = text.split_at_checked(caret)?;
    let word = before.rsplit(char::is_whitespace).next()?;
    let query = word.strip_prefix('/')?;
    let start = caret - word.len();
    let end = caret + after.find(char::is_whitespace).unwrap_or(after.len());
    let name = &text[start + 1..end];
    (name.is_empty() || valid_slash_name(name)).then_some((start..end, query))
}

/// What a list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuKind {
    Commands,
    Models,
    Efforts,
    Modes,
    DefaultModes,
    FreeModels,
    Targets,
}

/// What taking an item does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Take {
    /// Put this in the message box: a command that waits for a choice, or
    /// for whatever the person adds before they send it.
    Fill(String),
    Run(Run),
    /// It cannot be taken now, and why.
    Refuse(String),
    Unavailable,
}

/// What the drawer carries out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Run {
    PickModel(String),
    PickInstanceModel { instance: String, model: String },
    PickEffort(String),
    PickSwitch { id: String, on: bool },
    PickMode(String),
    RememberMode(String),
    PickDefaultMode(String),
    SetFreeModels { instance: String, enabled: bool },
    SignIn,
    Settings,
    New,
    Launch(String),
    Threads,
    MakeProject,
    Stop,
    Secret,
    Archive,
    Delete,
    Side(String),
    ManageTeam(String),
    TeamStep(Box<TeamStep>),
    TeamBack,
    RemoveTeam,
    TeamSettings,
    ReferenceFiles { prefix: String },
    PickDelegate { prefix: String, delegate: TurnDelegate },
}

/// One row of a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    /// The control's ID on the shell's control socket: `command:<name>` or
    /// `choice:<value>`.
    pub(crate) id: String,
    /// What the row says first: `/name`, or a choice's name.
    pub(crate) label: String,
    /// What it says after, more quietly.
    pub(crate) detail: String,
    /// Whose command it is, for one of the harness's.
    pub(crate) tag: Option<String>,
    /// The choice the thread is at now.
    pub(crate) current: bool,
    /// Why it cannot be taken now.
    pub(crate) refusal: Option<String>,
    pub(crate) explanation: Option<String>,
    pub(crate) access_mismatch: Option<DelegateAccess>,
    pub(crate) take: Take,
}

/// A list above the message box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Menu {
    pub(crate) kind: MenuKind,
    pub(crate) inline: Option<Range<usize>>,
    pub(crate) enter_sends: bool,
    pub(crate) caret_only: bool,
    /// What the list is of, for a list of choices.
    pub(crate) title: Option<String>,
    pub(crate) items: Vec<Item>,
    /// What the list says in place of items: that it is being read, or that
    /// there is nothing to list.
    pub(crate) note: Option<String>,
    /// The providers beside a list of Models, and the one whose Models show.
    pub(crate) rail: Vec<Provider>,
    pub(crate) provider: Option<String>,
    pub(crate) free_models_instance: Option<String>,
    /// What the drawer must ask Lever for before the list is whole.
    pub(crate) wants: Option<Wants>,
}

/// What a list needs from Lever.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Wants {
    /// The harness's Models and modes.
    Offer,
    /// A Model's effort levels.
    Efforts(String),
    /// Who can take a task from this thread, and the access each would have.
    DelegateTargets,
}

impl Menu {
    pub(crate) fn takes_arrows(&self) -> bool {
        !self.caret_only && !self.items.is_empty()
    }

    pub(crate) fn empty_completion(&self, draft: &str) -> bool {
        let draft = self.inline.clone().and_then(|range| draft.get(range)).unwrap_or(draft);
        self.items.is_empty()
            && (self.kind == MenuKind::Targets
                || self.inline.is_some() && self.kind != MenuKind::Commands
                || self.kind == MenuKind::Commands && skill_query(draft).is_some())
    }

    /// The row a new list starts on: the choice the thread is at, else the
    /// first.
    pub(crate) fn start(&self) -> usize {
        self.items.iter().position(|item| item.current).unwrap_or(0)
    }

    fn of(kind: MenuKind, title: &str) -> Self {
        Menu {
            kind,
            inline: None,
            enter_sends: false,
            caret_only: false,
            title: Some(title.to_string()),
            items: Vec::new(),
            note: None,
            rail: Vec::new(),
            provider: None,
            free_models_instance: None,
            wants: None,
        }
    }
}

/// How well `query` finds `name` and `description`: lower is better, and
/// `None` is no match. A name counts for more than a description, and its
/// start for more than its middle. A `loose` search, as of the commands,
/// also finds a name by its letters in order.
fn score(query: &str, name: &str, description: &str, loose: bool) -> Option<u32> {
    let query = query.to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    let rank = |text: &str, base: u32| -> Option<u32> {
        let text = text.to_lowercase();
        if text == query {
            Some(base)
        } else if text.starts_with(&query) {
            Some(base + 2)
        } else if text
            .match_indices(&query)
            .any(|(at, _)| at > 0 && !text.as_bytes()[at - 1].is_ascii_alphanumeric())
        {
            Some(base + 4)
        } else if text.contains(&query) {
            Some(base + 6)
        } else {
            None
        }
    };
    let in_order = || {
        let mut letters = name.chars().flat_map(char::to_lowercase);
        query.chars().all(|wanted| letters.any(|c| c == wanted))
    };
    [
        rank(name, 0),
        rank(description, 20),
        (loose && in_order()).then_some(100),
    ]
    .into_iter()
    .flatten()
    .min()
}

/// Keeps the items `query` finds, best first, and in their own order where
/// two are found as well.
fn narrowed(items: Vec<(Item, String)>, query: &str, loose: bool) -> Vec<Item> {
    let mut found: Vec<(u32, usize, Item)> = items
        .into_iter()
        .enumerate()
        .filter_map(|(at, (item, name))| score(query, &name, &item.detail, loose).map(|s| (s, at, item)))
        .collect();
    found.sort_by_key(|(score, at, _)| (*score, *at));
    found.into_iter().map(|(_, _, item)| item).collect()
}

/// Whether `text` is a slash command owned by the drawer itself (not plain
/// words or a harness command). Used so unsent drafts of plain text, paths,
/// and harness commands are preserved while abandoned drawer commands are not.
pub(crate) fn is_drawer_command(text: &str) -> bool {
    match leading(text) {
        Typed::Name(name) | Typed::Command { name, .. } => Own::named(name).is_some(),
        Typed::Words => false,
    }
}

/// Reads an `@` token at the end of `text` for the composer's delegate and
/// file-reference menu. File references (`@"/path"`) and embedded `@` signs
/// (like email addresses) return `None`.
pub(crate) fn mention(text: &str) -> Option<(&str, &str)> {
    let (prefix, query) = text.rsplit_once('@')?;
    if !prefix.is_empty() && !prefix.ends_with(char::is_whitespace) {
        return None;
    }
    if query.contains(char::is_whitespace) || query.starts_with('"') {
        return None;
    }
    Some((prefix, query))
}

pub(super) fn skill_query(text: &str) -> Option<(&str, &str)> {
    let (prefix, query) = text.rsplit_once('$')?;
    ((prefix.is_empty() || prefix.ends_with(char::is_whitespace)) && !query.contains(char::is_whitespace))
        .then_some((prefix, query))
}

/// The list the message box calls for, if it calls for one: the commands
/// while a name is typed, and the choices of a command that takes one.
/// `provider` is the provider picked in the rail of a list of Models.
#[cfg(test)]
pub(crate) fn menu(text: &str, state: &AgentState, provider: Option<&str>) -> Option<Menu> {
    menu_for_draft(text, text.len(), state, provider, false, None)
}

pub(crate) fn standalone_drawer_command(text: &str) -> Option<Own> {
    Own::named(text.trim_end().strip_prefix('/')?)
}

pub(super) fn menu_for_draft(
    text: &str,
    caret: usize,
    state: &AgentState,
    provider: Option<&str>,
    keep_listed: bool,
    stale_stop: Option<&str>,
) -> Option<Menu> {
    if let Some((range, query)) = command_at(text, caret) {
        if let Some(own) = standalone_drawer_command(text) {
            return Some(commands(own.name(), state, stale_stop));
        }
        let drawer_command = is_drawer_command(text.trim_end());
        if range.start == 0 && drawer_command {
            return None;
        }
        let mut menu = commands(query, state, stale_stop);
        if range != (0..text.len()) || caret != text.len() {
            menu.inline = Some(range);
            menu.enter_sends = !query.eq_ignore_ascii_case("team");
            if drawer_command && menu.items.is_empty() {
                menu.note = Some("No command by that name.".into());
            }
        }
        return Some(menu);
    }
    if matches!(leading(text), Typed::Command { name, .. } if Own::named(name) == Some(Own::Launch)) {
        return None;
    }
    if caret != text.len() {
        let (before, after) = text.split_at_checked(caret)?;
        let (prefix, query) = skill_query(before)?;
        if !after.starts_with(char::is_whitespace) {
            return None;
        }
        let mut menu = skills("", query, state, keep_listed)?;
        menu.inline = Some(prefix.len()..caret);
        return Some(menu);
    }
    if let Some((prefix, query)) = mention(text)
        && !state.beside_a_parent()
        && state.task_parent().is_none()
    {
        return Some(targets(prefix, query, state));
    }
    if let Some((prefix, query)) = skill_query(text) {
        return skills(prefix, query, state, keep_listed);
    }
    command_choices(text, state, provider)
}

pub(super) fn command_choices(text: &str, state: &AgentState, provider: Option<&str>) -> Option<Menu> {
    let Typed::Command { name, arg } = leading(text) else {
        return None;
    };
    match Own::named(name)? {
        Own::Model => Some(models(arg, state, provider)),
        Own::Effort => Some(efforts(arg, state)),
        Own::Mode => Some(modes(arg, state, false)),
        Own::DefaultMode => Some(modes(arg, state, true)),
        Own::FreeModels => Some(free_models(arg, state)),
        _ => None,
    }
}

fn target_status_refusal(name: &str, target: &DelegateTarget) -> (&'static str, String) {
    let status = target.status;
    match status {
        DelegateStatus::CheckingSignIn => (
            "Checking sign-in…",
            format!("Lever is checking sign-in for {name}. Try again shortly."),
        ),
        DelegateStatus::SignInUnknown => (
            "Sign-in unknown",
            format!("Lever couldn’t check sign-in for {name}. Choose Check harnesses in Lever Settings."),
        ),
        DelegateStatus::Off => ("Switched off", format!("{name} is turned off in Lever Settings.")),
        DelegateStatus::DelegationOff => (
            "Delegation disabled",
            format!("Delegation to {name} is disabled in Lever Settings."),
        ),
        DelegateStatus::ProjectRestricted => (
            "Blocked by project",
            format!("This project does not allow delegation to {name}."),
        ),
        DelegateStatus::IncompatibleAccess => (
            "Check thread access",
            format!(
                "Lever can’t verify that {name} can work within this thread’s permissions. Check the mode and folder access."
            ),
        ),
        DelegateStatus::NoModels => (
            "No eligible Models",
            format!("No Models from {name} are available for delegation in this folder."),
        ),
        _ => {
            let short = match status {
                DelegateStatus::ProjectUnavailable => "Check project folders",
                DelegateStatus::SettingsError => "Check Lever Settings",
                DelegateStatus::CatalogUnknown => "Models not checked",
                DelegateStatus::NoModelSelection => "Cannot list Models",
                DelegateStatus::UnsupportedVersion => "Check its version",
                DelegateStatus::UnsupportedSettings => "Check its settings",
                DelegateStatus::Unverified => "Access unverified",
                _ => status.label(),
            };
            (
                short,
                match &target.detail {
                    Some(detail) => format!("{name} is unavailable. {detail}"),
                    None => format!("{name} is unavailable ({}).", status.label()),
                },
            )
        }
    }
}

fn delegate_access(
    target: &DelegateTarget,
    access: DelegateAccess,
    state: &AgentState,
) -> (String, String, Option<DelegateAccess>) {
    let mode = target.mode.as_deref().unwrap_or_default();
    let label = if access.limited() {
        access.label().to_owned()
    } else {
        full_mode_name(mode)
    };
    let allows = target.allows.clone().unwrap_or_default();
    let Some(why) = &target.why else {
        return (label, allows, None);
    };
    let parent = state.delegate_parent_mode();
    let mismatch = format!("Can’t match {}", agent::mode_name(parent, state.modes()));
    let impact = if access.limited() {
        "No project edits"
    } else if crowbar_protocol::lever::is_auto_mode(parent) && crowbar_protocol::lever::same_access(mode, "full-access")
    {
        "No Auto review"
    } else {
        &mismatch
    };
    (
        format!("{label} · {impact}"),
        format!("{mismatch}. {why} {allows}"),
        Some(access),
    )
}

fn delegate_name(target: &DelegateTarget, targets: &[DelegateTarget]) -> String {
    let name = target.name.trim();
    if name.is_empty() {
        target.instance.clone()
    } else if targets
        .iter()
        .any(|other| other.instance != target.instance && other.name.trim() == name)
    {
        format!("{name} ({})", target.instance)
    } else {
        name.to_owned()
    }
}

fn targets(prefix: &str, query: &str, state: &AgentState) -> Menu {
    let mut menu = Menu::of(MenuKind::Targets, "Delegates & files");
    let file_entry = vec![(
        Item {
            id: "target:files".into(),
            label: "Reference files…".into(),
            detail: "Insert file paths (@\"/path\")".into(),
            tag: Some("Files".into()),
            current: false,
            refusal: None,
            explanation: None,
            access_mismatch: None,
            take: Take::Run(Run::ReferenceFiles {
                prefix: prefix.to_owned(),
            }),
        },
        "files reference path".into(),
    )];
    let file_items = narrowed(file_entry, query, false);

    if !state.connected() {
        menu.items = file_items;
        menu.note = Some("The Agent is not reachable right now.".into());
        return menu;
    }
    if let Some(err) = state.delegate_targets_error() {
        menu.items = file_items;
        menu.note = Some(err.to_string());
        return menu;
    }
    if !state.delegate_targets_known() {
        menu.items = file_items;
        menu.wants = Some(Wants::DelegateTargets);
        if !state.no_harness() {
            menu.note = Some("Checking available targets…".into());
        }
        return menu;
    }

    let mut available: Vec<(Item, String)> = Vec::new();
    let mut unavailable: Vec<(Item, String)> = Vec::new();
    let targets = state.delegate_targets();
    if let Some(capacity) = state.delegate_capacity() {
        menu.title = Some(
            if capacity.available > 0 && capacity.project.is_some_and(|budget| budget.available() == 0) {
                "Project full · New tasks will wait".into()
            } else {
                format!("Delegates · {} of {} free", capacity.available, capacity.limit)
            },
        );
    }
    if targets.is_empty() && query.is_empty() {
        menu.note = Some("No harness can take a task in this folder.".into());
    }
    for target in targets {
        let display = delegate_name(target, targets);
        if target.status == DelegateStatus::Available
            && let Some(access) = target.access
        {
            let (shown, explanation, access_mismatch) = delegate_access(target, access, state);
            for model in &target.models {
                for effort in model.efforts.iter().flatten() {
                    let delegate = TurnDelegate {
                        saved: None,
                        access,
                        instance: target.instance.clone(),
                        name: display.clone(),
                        model: model.id.clone(),
                        effort: effort.clone(),
                    };
                    let search = format!("{display} {} {} {effort}", target.instance, model.id);
                    let id = format!(
                        "target:{}:{}:{effort}:{}",
                        target.instance,
                        model.id,
                        delegate.access.id()
                    );
                    available.push((
                        Item {
                            id,
                            label: format!("{display} · {}", model.id),
                            detail: shown.clone(),
                            tag: Some(state.effort_label(None, effort)),
                            current: false,
                            refusal: None,
                            explanation: Some(explanation.clone()),
                            access_mismatch,
                            take: Take::Run(Run::PickDelegate {
                                prefix: prefix.to_owned(),
                                delegate,
                            }),
                        },
                        search,
                    ));
                }
            }
        } else {
            let (hint, reason) = target_status_refusal(&display, target);
            let search = format!("{display} {} {}", target.instance, target.reason());
            unavailable.push((
                Item {
                    id: format!("target-unavailable:{}", target.instance),
                    label: display,
                    detail: target.reason().to_owned(),
                    tag: Some("Unavailable".into()),
                    current: false,
                    refusal: Some(hint.into()),
                    explanation: None,
                    access_mismatch: None,
                    take: Take::Refuse(reason),
                },
                search,
            ));
        }
    }

    let mut items = file_items;
    teams::add_choices(&mut items, prefix, query, state);
    items.extend(narrowed(available, query, false));
    items.extend(narrowed(unavailable, query, false));
    if items.is_empty() {
        menu.note = Some(if query.is_empty() {
            "No harness can take a task in this folder.".into()
        } else {
            "No matching target or file reference.".into()
        });
    }
    menu.items = items;
    menu
}

fn skills(prefix: &str, query: &str, state: &AgentState, keep_listed: bool) -> Option<Menu> {
    let entries = state
        .harness_commands()
        .iter()
        .filter(|cmd| cmd.kind == CommandKind::Skill)
        .map(|cmd| {
            let name = &cmd.name;
            (
                Item {
                    id: format!("skill:{name}"),
                    label: format!("${name}"),
                    detail: cmd.description.clone(),
                    tag: None,
                    current: false,
                    refusal: None,
                    explanation: None,
                    access_mismatch: None,
                    take: Take::Fill(format!("{prefix}${name} ")),
                },
                name.clone(),
            )
        })
        .collect();
    let items = narrowed(entries, query, false);
    if !keep_listed && items.is_empty() && (!query.is_empty() || !state.harness_commands().is_empty()) {
        return None;
    }
    Some(Menu {
        kind: MenuKind::Commands,
        inline: None,
        enter_sends: false,
        caret_only: false,
        title: Some("Skills".into()),
        note: items.is_empty().then(|| "No skills reported yet.".into()),
        items,
        rail: Vec::new(),
        provider: None,
        free_models_instance: None,
        wants: None,
    })
}

pub(super) fn commands(query: &str, state: &AgentState, stale_stop: Option<&str>) -> Menu {
    let mut items: Vec<(Item, String)> = Vec::new();
    for own in Own::ALL {
        let stale = stale_stop.filter(|_| own == Own::Stop);
        if stale.is_none() && !own.offered(state) && !own.name().eq_ignore_ascii_case(query) {
            continue;
        }
        let refusal = stale.map(str::to_owned).or_else(|| own.refusal(state));
        let take = match &refusal {
            Some(_) if stale.is_some() => Take::Unavailable,
            Some(why) => Take::Refuse(why.clone()),
            None if own.takes_choice() => Take::Fill(format!("/{} ", own.name())),
            None => Take::Run(match own {
                Own::SignIn => Run::SignIn,
                Own::Settings => Run::Settings,
                Own::New => Run::New,
                Own::Launch => Run::Launch(String::new()),
                Own::Side | Own::Btw => Run::Side(String::new()),
                Own::Threads => Run::Threads,
                Own::Team => Run::ManageTeam(String::new()),
                Own::Project => Run::MakeProject,
                Own::Stop => Run::Stop,
                Own::Secret => Run::Secret,
                Own::Archive => Run::Archive,
                _ => Run::Delete,
            }),
        };
        items.push((
            Item {
                id: format!("command:{}", own.name()),
                label: format!("/{}", own.name()),
                detail: own.description().to_string(),
                tag: None,
                current: false,
                refusal: match refusal.as_deref() {
                    Some(WORKING) => Some("After this turn".into()),
                    _ => refusal,
                },
                explanation: None,
                access_mismatch: None,
                take,
            },
            own.name().to_string(),
        ));
    }
    let harness = state.active_harness_name().to_string();
    if state
        .harness_commands()
        .iter()
        .any(|cmd| cmd.kind == CommandKind::Skill)
        && !state
            .harness_commands()
            .iter()
            .any(|cmd| cmd.kind != CommandKind::Skill && cmd.name == "skills")
    {
        items.push((
            Item {
                id: "command:skills".into(),
                label: "/skills".into(),
                detail: "Pick a skill with $".into(),
                tag: Some(harness.clone()),
                current: false,
                refusal: None,
                explanation: None,
                access_mismatch: None,
                take: Take::Fill("$".into()),
            },
            "skills".into(),
        ));
    }
    for command in state.harness_commands() {
        if command.kind == CommandKind::Skill || !valid_slash_name(&command.name) {
            continue;
        }
        // Drawer-owned command names take precedence over harness commands.
        if Own::named(&command.name).is_some() {
            continue;
        }
        let detail = if matches!(command.kind, CommandKind::Speed | CommandKind::Planning)
            && let Some(hint) = &command.hint
        {
            format!("{hint} · {}", command.description)
        } else if !command.description.trim().is_empty() {
            command.description.clone()
        } else {
            command.hint.clone().unwrap_or_default()
        };
        items.push((
            Item {
                id: format!("command:{}", command.name),
                label: format!("/{}", command.name),
                detail,
                tag: Some(harness.clone()),
                current: false,
                refusal: None,
                explanation: None,
                access_mismatch: None,
                take: Take::Fill(format!("/{} ", command.name)),
            },
            command.name.clone(),
        ));
    }
    let items = narrowed(items, query, true);
    Menu {
        kind: MenuKind::Commands,
        inline: None,
        enter_sends: items.is_empty(),
        caret_only: false,
        title: None,
        note: items
            .is_empty()
            .then(|| "No command by that name. Enter sends it to the Agent as it is.".into()),
        items,
        rail: Vec::new(),
        provider: None,
        free_models_instance: None,
        wants: None,
    }
}

fn choice(value: &str, label: String, detail: String, current: bool, run: Run) -> (Item, String) {
    (
        Item {
            id: format!("choice:{value}"),
            label: label.clone(),
            detail,
            tag: None,
            current,
            refusal: None,
            explanation: None,
            access_mismatch: None,
            take: Take::Run(run),
        },
        label,
    )
}

fn strip_prefix_ignore_ascii_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if text.len() < prefix.len() || !text.is_char_boundary(prefix.len()) {
        return None;
    }
    let (head, rest) = text.split_at(prefix.len());
    head.eq_ignore_ascii_case(prefix).then_some(rest)
}

fn split_instance_filter<'a>(query: &'a str, instances: &[HarnessInstanceStatus]) -> Option<(String, &'a str)> {
    let (prefix, rest, by_id) = if let Some((prefix, rest)) = query.split_once(':')
        && crowbar_protocol::lever::is_valid_instance_id(prefix.trim())
    {
        (prefix.trim(), rest.trim(), true)
    } else {
        let len = instances
            .iter()
            .flat_map(|inst| [inst.config.name.as_str(), inst.config.id.as_str()])
            .filter(|candidate| {
                strip_prefix_ignore_ascii_case(query, candidate)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
            })
            .map(str::len)
            .max()?;
        (&query[..len], query[len..].trim(), false)
    };
    let inst = instances.iter().find(|i| i.config.id == prefix).or_else(|| {
        let mut matches = instances.iter().filter(|i| {
            i.config.id.eq_ignore_ascii_case(prefix) || (!by_id && i.config.name.eq_ignore_ascii_case(prefix))
        });
        let only = matches.next()?;
        matches.next().is_none().then_some(only)
    })?;
    inst.config.enabled.then(|| (inst.config.id.clone(), rest))
}

fn models(query: &str, state: &AgentState, provider: Option<&str>) -> Menu {
    let mut menu = Menu::of(MenuKind::Models, "Model");
    if let Some(why) = Own::Model.refusal(state) {
        menu.note = Some(why);
        return menu;
    }
    menu.wants = Some(Wants::Offer);
    let mut enabled = state.enabled_instances();
    if state.beside_a_parent() {
        enabled.retain(|instance| state.active_instance() == Some(instance.config.id.as_str()));
    }
    if enabled.is_empty() {
        return models_single_legacy(query, state, provider, menu);
    }
    let active_inst = state.active_instance();
    let current = state.shown_model();
    let multi = enabled.len() > 1;

    let mut ordered: Vec<&HarnessInstanceStatus> = Vec::with_capacity(enabled.len());
    if let Some(active) = active_inst
        && let Some(inst) = enabled.iter().copied().find(|i| i.config.id == active)
    {
        ordered.push(inst);
    }
    for inst in &enabled {
        if active_inst != Some(inst.config.id.as_str()) {
            ordered.push(*inst);
        }
    }

    let filter = split_instance_filter(query, state.instances());
    let (target_inst, effective_query) = match &filter {
        Some((id, rest)) => (Some(id.as_str()), *rest),
        None => (None, query),
    };
    let scoped: Vec<&HarnessInstanceStatus> = match target_inst {
        Some(id) => ordered.into_iter().filter(|i| i.config.id == id).collect(),
        None => ordered,
    };

    let single = target_inst.or_else(|| {
        let [inst] = scoped.as_slice() else { return None };
        state
            .last_pick_instance()
            .filter(|id| query.is_empty() && *id == inst.config.id)
    });
    menu.free_models_instance = single
        .and_then(|id| state.free_models_instance(id))
        .map(|inst| inst.config.id.clone());

    let any_known = scoped.iter().any(|i| state.offer_models(&i.config.id).is_some());
    let any_models = scoped
        .iter()
        .any(|i| state.offer_models(&i.config.id).is_some_and(|m| !m.is_empty()));
    if !any_models {
        menu.note = Some(if !any_known {
            state
                .modes_error()
                .filter(|_| target_inst.is_none() || target_inst == state.last_pick_instance())
                .unwrap_or("Reading the Models…")
                .to_string()
        } else {
            state.no_models_message(single)
        });
        return menu;
    }

    if !multi {
        let inst = scoped[0];
        let offered = state.offer_models(&inst.config.id).unwrap_or_default();
        let rail = agent::providers(offered);
        let searching = !effective_query.is_empty();
        let on_active = active_inst == Some(inst.config.id.as_str());
        let picked = provider
            .filter(|id| rail.iter().any(|p| p.id == *id))
            .map(str::to_string)
            .or_else(|| {
                let of_current = on_active
                    .then(|| {
                        offered
                            .iter()
                            .find(|m| Some(&m.id) == current.as_ref())
                            .map(|m| m.provider.clone().unwrap_or_default())
                    })
                    .flatten();
                of_current.or_else(|| rail.first().map(|p| p.id.clone()))
            });
        let items: Vec<(Item, String)> = offered
            .iter()
            .filter(|m| searching || picked.as_deref() == Some(m.provider.as_deref().unwrap_or("")))
            .map(|m| {
                let detail = if searching {
                    m.provider_name
                        .clone()
                        .or_else(|| m.provider.clone())
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                let (item, _) = choice(
                    &m.id,
                    m.label().to_string(),
                    detail,
                    on_active && Some(&m.id) == current.as_ref(),
                    Run::PickInstanceModel {
                        instance: inst.config.id.clone(),
                        model: m.id.clone(),
                    },
                );
                (item, format!("{} {}", m.label(), m.id))
            })
            .collect();
        menu.items = narrowed(items, effective_query, false);
        if menu.items.is_empty() {
            menu.note = Some("No Model by that name.".into());
        }
        if !searching {
            menu.provider = picked;
            if rail.len() > 1 {
                menu.rail = rail;
            }
        }
        return menu;
    }

    let mut items: Vec<(Item, String)> = Vec::new();
    for inst in scoped {
        let offered = state.offer_models(&inst.config.id).unwrap_or_default();
        let on_active = active_inst == Some(inst.config.id.as_str());
        for m in offered {
            let detail = m
                .provider_name
                .clone()
                .or_else(|| m.provider.clone())
                .unwrap_or_default();
            let id = format!("{}:{}", inst.config.id, m.id);
            let (mut item, _) = choice(
                &id,
                m.label().to_string(),
                detail,
                on_active && Some(&m.id) == current.as_ref(),
                Run::PickInstanceModel {
                    instance: inst.config.id.clone(),
                    model: m.id.clone(),
                },
            );
            item.tag = Some(inst.config.name.clone());
            let searchable = if target_inst.is_some() {
                format!("{} {}", m.label(), m.id)
            } else {
                format!("{} {} {} {}", m.label(), m.id, inst.config.name, inst.config.id)
            };
            items.push((item, searchable));
        }
    }
    menu.items = narrowed(items, effective_query, false);
    if menu.items.is_empty() {
        menu.note = Some("No Model by that name.".into());
    }
    menu
}

fn models_single_legacy(query: &str, state: &AgentState, provider: Option<&str>, mut menu: Menu) -> Menu {
    if !state.offer_known() && state.models().is_empty() {
        menu.note = Some(state.modes_error().unwrap_or("Reading the Models…").to_string());
        return menu;
    }
    if state.models().is_empty() {
        menu.note = Some(
            state
                .missing_model()
                .unwrap_or("The harness offers no Model right now.")
                .to_string(),
        );
        return menu;
    }
    let current = state.shown_model();
    let rail = agent::providers(state.models());
    let searching = !query.is_empty();
    let picked = provider
        .filter(|id| rail.iter().any(|p| p.id == *id))
        .map(str::to_string)
        .or_else(|| {
            let of_current = state
                .models()
                .iter()
                .find(|m| Some(&m.id) == current.as_ref())
                .map(|m| m.provider.clone().unwrap_or_default());
            of_current.or_else(|| rail.first().map(|p| p.id.clone()))
        });
    let items: Vec<(Item, String)> = state
        .models()
        .iter()
        .filter(|m| searching || picked.as_deref() == Some(m.provider.as_deref().unwrap_or("")))
        .map(|m| {
            let detail = if searching {
                m.provider_name
                    .clone()
                    .or_else(|| m.provider.clone())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let (item, _) = choice(
                &m.id,
                m.label().to_string(),
                detail,
                Some(&m.id) == current.as_ref(),
                Run::PickModel(m.id.clone()),
            );
            (item, format!("{} {}", m.label(), m.id))
        })
        .collect();
    menu.items = narrowed(items, query, false);
    if menu.items.is_empty() {
        menu.note = Some("No Model by that name.".into());
    }
    if !searching {
        menu.provider = picked;
        if rail.len() > 1 {
            menu.rail = rail;
        }
    }
    menu
}

fn efforts(query: &str, state: &AgentState) -> Menu {
    let mut menu = Menu::of(MenuKind::Efforts, "Effort");
    if let Some(why) = Own::Effort.refusal(state) {
        menu.note = Some(why);
        return menu;
    }
    let Some(model) = state.shown_model() else {
        // Which Model a thread starts with is the harness's to say.
        menu.wants = Some(Wants::Offer);
        menu.note = Some(if state.offer_known() {
            "The harness offers no Model right now.".into()
        } else {
            "Reading the Models…".into()
        });
        return menu;
    };
    menu.title = Some(format!("Effort · {}", state.model_label(&model)));
    let Some(levels) = state.efforts_for(&model) else {
        menu.wants = Some(Wants::Efforts(model));
        menu.note = Some("Reading the effort levels…".into());
        return menu;
    };
    let current = state.shown_effort();
    let items = levels
        .iter()
        .map(|level| {
            choice(
                &level.id,
                level.name.clone(),
                String::new(),
                Some(&level.id) == current.as_ref(),
                Run::PickEffort(level.id.clone()),
            )
        })
        .collect();
    menu.items = narrowed(items, query, false);
    if menu.items.is_empty() {
        menu.note = Some("No effort by that name.".into());
    }
    menu
}

fn modes(query: &str, state: &AgentState, starting: bool) -> Menu {
    let (kind, title, own) = if starting {
        (MenuKind::DefaultModes, "New threads start in", Own::DefaultMode)
    } else {
        (MenuKind::Modes, "Mode", Own::Mode)
    };
    let mut menu = Menu::of(kind, title);
    if let Some(why) = own.refusal(state) {
        menu.note = Some(why);
        return menu;
    }
    if !starting && !state.offer_known() {
        menu.wants = Some(Wants::Offer);
        if state.modes().is_empty() || state.task_parent().is_some() {
            menu.note = Some(
                state
                    .modes_error()
                    .map_or_else(|| "Reading the modes…".into(), str::to_string),
            );
            return menu;
        }
    }
    let items: Vec<(Item, String)> = if starting {
        crowbar_protocol::lever::STARTING_MODES
            .into_iter()
            .map(|id| {
                let name = agent::mode_name(id, &[]);
                let detail = if id == "auto" {
                    crowbar_protocol::lever::AUTO_START_HINT.to_owned()
                } else {
                    crowbar_protocol::lever::mode_description(id)
                };
                let (item, _) = choice(
                    id,
                    name.clone(),
                    detail,
                    state.starting_choice() == id,
                    Run::PickDefaultMode(id.to_owned()),
                );
                (item, format!("{name} {id}"))
            })
            .collect()
    } else {
        let current = state.shown_mode();
        state
            .offered_modes()
            .map(|mode| {
                let name = agent::mode_name(&mode.id, state.modes());
                let (item, _) = choice(
                    &mode.id,
                    name.clone(),
                    mode.description(),
                    Some(&mode.id) == current.as_ref(),
                    Run::PickMode(mode.id.clone()),
                );
                (item, format!("{name} {}", mode.id))
            })
            .collect()
    };
    if items.is_empty() {
        menu.note = Some("This harness offers no modes.".into());
        return menu;
    }
    menu.items = narrowed(items, query, false);
    if menu.items.is_empty() {
        menu.note = Some("No mode by that name.".into());
    }
    menu
}

fn free_models(query: &str, state: &AgentState) -> Menu {
    let mut menu = Menu::of(MenuKind::FreeModels, "Free hosted Models");
    if let Some(why) = Own::FreeModels.refusal(state) {
        menu.note = Some(why);
        return menu;
    }
    let Some(inst) = state.active_free_models_instance() else {
        return menu;
    };
    let harness = &inst.config.name;
    menu.title = Some(format!("{harness} free hosted Models"));
    let pick = |enabled| Run::SetFreeModels {
        instance: inst.config.id.clone(),
        enabled,
    };
    let items = vec![
        choice(
            "on",
            "On".into(),
            format!("Use {harness}'s free hosted Models (requests go to OpenCode's makers)"),
            inst.config.free_hosted_models,
            pick(true),
        ),
        choice(
            "off",
            "Off".into(),
            "Use only providers you signed in to".into(),
            !inst.config.free_hosted_models,
            pick(false),
        ),
    ];
    menu.items = narrowed(items, query, false);
    if menu.items.is_empty() {
        menu.note = Some("Choose `on` or `off`.".into());
    }
    menu
}

/// What Enter does with the message box when no list has a row to take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Resolve {
    /// Send it to the Agent: words, or a command the harness is to take.
    Send,
    Run(Run),
    Fill(String),
    Refuse(String),
}

/// Reads a whole typed command, as `/mode plan` or `/stop`. What is no
/// command of the drawer's goes to the Agent as it is.
pub(crate) fn resolve(text: &str, state: &AgentState) -> Resolve {
    let (name, arg) = match leading(text) {
        Typed::Words => return Resolve::Send,
        Typed::Name(name) => (name, ""),
        Typed::Command { name, arg } => (name, arg),
    };
    let Some(own) = Own::named(name) else {
        return Resolve::Send;
    };
    if let Some(why) = own.refusal(state) {
        return Resolve::Refuse(why);
    }
    if matches!(own, Own::Side | Own::Btw) {
        return Resolve::Run(Run::Side(arg.trim().into()));
    }
    if own == Own::Team {
        return Resolve::Run(Run::ManageTeam(arg.to_owned()));
    }
    if own == Own::Launch {
        return Resolve::Run(Run::Launch(arg.to_owned()));
    }
    if !own.takes_choice() {
        if !arg.is_empty() {
            return Resolve::Refuse(format!("/{} takes nothing after it.", own.name()));
        }
        return Resolve::Run(match own {
            Own::SignIn => Run::SignIn,
            Own::Settings => Run::Settings,
            Own::New => Run::New,
            Own::Threads => Run::Threads,
            Own::Project => Run::MakeProject,
            Own::Stop => Run::Stop,
            Own::Secret => Run::Secret,
            Own::Archive => Run::Archive,
            _ => Run::Delete,
        });
    }
    if arg.is_empty() {
        return Resolve::Fill(format!("/{} ", own.name()));
    }
    let Some(menu) = command_choices(text, state, None) else {
        return Resolve::Send;
    };
    let effective_arg = if own == Own::Model {
        split_instance_filter(arg, state.instances()).map_or(arg, |(_, rest)| rest)
    } else {
        arg
    };
    let named = |item: &&Item| {
        let choice_id = item.id.strip_prefix("choice:");
        let take_model = match &item.take {
            Take::Run(Run::PickInstanceModel { model, .. } | Run::PickModel(model)) => Some(model.as_str()),
            _ => None,
        };
        choice_id.is_some_and(|id| id.eq_ignore_ascii_case(arg) || id.eq_ignore_ascii_case(effective_arg))
            || take_model.is_some_and(|m| m.eq_ignore_ascii_case(effective_arg))
            || item.label.eq_ignore_ascii_case(arg)
            || item.label.eq_ignore_ascii_case(effective_arg)
    };
    let exact: Vec<&Item> = menu.items.iter().filter(named).collect();
    let found = match exact.as_slice() {
        [only] => Some(*only),
        [] => match menu.items.as_slice() {
            [only] => Some(only),
            _ => None,
        },
        _ => None,
    };
    match found.map(|item| &item.take) {
        Some(Take::Run(run)) => Resolve::Run(run.clone()),
        _ => Resolve::Refuse(match (menu.items.is_empty(), menu.note) {
            (true, Some(note)) => note,
            _ => format!("More than one choice fits “{arg}”."),
        }),
    }
}

/// Whether `draft` is `/model <arg>` and `<arg>` names at least one Model row
/// exactly.
pub(crate) fn has_exact_model_match(draft: &str, state: &AgentState) -> bool {
    let Typed::Command { name, arg } = leading(draft) else {
        return false;
    };
    if Own::named(name) != Some(Own::Model) {
        return false;
    }
    let arg = arg.trim();
    if arg.is_empty() {
        return false;
    }
    let menu = models(arg, state, None);
    let effective_arg = split_instance_filter(arg, state.instances()).map_or(arg, |(_, rest)| rest);
    menu.items.iter().any(|item| {
        let choice_id = item.id.strip_prefix("choice:");
        let take_model = match &item.take {
            Take::Run(Run::PickInstanceModel { model, .. } | Run::PickModel(model)) => Some(model.as_str()),
            _ => None,
        };
        choice_id.is_some_and(|id| id.eq_ignore_ascii_case(arg) || id.eq_ignore_ascii_case(effective_arg))
            || take_model.is_some_and(|m| m.eq_ignore_ascii_case(effective_arg))
            || item.label.eq_ignore_ascii_case(arg)
            || item.label.eq_ignore_ascii_case(effective_arg)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::types::{CommandInfo, EffortInfo, ModeInfo, ModelInfo};
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn command_at_uses_the_prefix_for_search_and_the_whole_word_for_replacement(
            left in r"(?s).{0,30}[ \n\t\p{Zs}]",
            name in "[a-zA-Z0-9][a-zA-Z0-9_.:-]{0,20}",
            right in r"[ \n\t\p{Zs}](?s).{0,30}",
        ) {
            let draft = format!("{left}/{name}{right}");
            let start = left.len();
            let end = start + name.len() + 1;
            prop_assert!(command_at(&draft, start).is_none());
            for offset in 0..=name.len() {
                let caret = start + 1 + offset;
                prop_assert_eq!(command_at(&draft, caret), Some((start..end, &name[..offset])));
            }
            for at in 0..=draft.len() {
                if !draft.is_char_boundary(at) {
                    prop_assert!(command_at(&draft, at).is_none());
                }
            }
        }
    }

    fn model(id: &str, name: &str, provider: &str) -> ModelInfo {
        ModelInfo {
            auto_unavailable: false,
            id: id.into(),
            name: name.into(),
            provider: Some(provider.into()),
            provider_name: Some(provider.to_uppercase()),
            starred: false,
            added: false,
            switches: Default::default(),
        }
    }

    /// A drawer on a new thread, with what a harness offers known.
    fn ready() -> AgentState {
        let mut state = AgentState::new(true);
        state.set_connected_for_test(true);
        state.set_list_view_for_test(false);
        state.set_harnesses_for_test(vec!["OpenCode".into()]);
        state.set_offer_known_for_test(true);
        state.set_modes_for_test(
            ["ask-first", "full-access", "plan"]
                .map(|id| ModeInfo {
                    id: id.into(),
                    name: String::new(),
                })
                .to_vec(),
        );
        state.apply(crate::agent::types::AgentEvent::DefaultMode("ask-first".into()), true);
        state.set_models_for_test(vec![
            model("acme/small", "Small", "acme"),
            model("acme/large", "Large", "acme"),
            model("other/tiny", "Tiny", "other"),
        ]);
        state.set_default_model_for_test(Some("acme/small".into()));
        state.set_commands_for_test(vec![
            CommandInfo {
                kind: Default::default(),
                name: "review".into(),
                description: "review changes".into(),
                hint: None,
            },
            CommandInfo {
                kind: Default::default(),
                name: "compact".into(),
                description: "Compact the session".into(),
                hint: None,
            },
        ]);
        state
    }

    fn with_opencode(free: bool) -> AgentState {
        let mut state = ready();
        let mut inst = crate::agent::tests::harness_instance("oc", "opencode", "OpenCode");
        inst.config.free_hosted_models = free;
        state.apply(
            crate::agent::AgentEvent::Instances(crowbar_protocol::lever::InstancesSnapshot {
                instances: vec![inst],
                ..Default::default()
            }),
            true,
        );
        state
    }

    fn labels(menu: &Menu) -> Vec<&str> {
        menu.items.iter().map(|item| item.label.as_str()).collect()
    }

    #[test]
    fn the_leading_command_is_separate_from_words_in_a_draft() {
        assert_eq!(leading("hello"), Typed::Words);
        assert_eq!(leading(""), Typed::Words);
        assert_eq!(leading("/"), Typed::Name(""));
        assert_eq!(leading("/mo"), Typed::Name("mo"));
        assert_eq!(leading("/mode "), Typed::Command { name: "mode", arg: "" });
        assert_eq!(
            leading("/mode  plan "),
            Typed::Command {
                name: "mode",
                arg: "plan"
            }
        );
        assert_eq!(
            leading("/review the last commit"),
            Typed::Command {
                name: "review",
                arg: "the last commit"
            }
        );
        assert_eq!(leading("/etc/hosts is wrong"), Typed::Words);
        assert_eq!(leading("/ what"), Typed::Words);
        assert_eq!(leading("/mode\nplan"), Typed::Words);
        assert_eq!(leading(" /mode"), Typed::Words);
    }

    #[test]
    fn a_slash_lists_the_drawers_commands_and_then_the_harness_s() {
        let state = with_opencode(false);
        let menu = menu("/", &state, None).unwrap();
        assert_eq!(menu.kind, MenuKind::Commands);
        assert_eq!(
            labels(&menu),
            [
                "/model",
                "/effort",
                "/mode",
                "/default-mode",
                "/free-models",
                "/sign-in",
                "/settings",
                "/new",
                "/launch",
                "/threads",
                "/team",
                "/secret",
                "/review",
                "/compact"
            ]
        );
        let review = &menu.items[12];
        assert_eq!(
            (review.tag.as_deref(), review.detail.as_str()),
            (Some("OpenCode"), "review changes")
        );
        assert_eq!(review.take, Take::Fill("/review ".into()));
        assert_eq!(review.id, "command:review");
        assert_eq!(menu.items[0].take, Take::Fill("/model ".into()));
        assert_eq!(menu.items[4].take, Take::Fill("/free-models ".into()));
        assert_eq!(menu.items[5].take, Take::Run(Run::SignIn));
        assert_eq!(menu.items[6].take, Take::Run(Run::Settings));
        assert_eq!(menu.items[7].take, Take::Run(Run::New));
        assert_eq!(menu.items[8].take, Take::Run(Run::Launch(String::new())));
        assert_eq!(menu.items[10].take, Take::Run(Run::ManageTeam(String::new())));
        assert_eq!(menu.items[11].take, Take::Run(Run::Secret));
        assert_eq!(menu.start(), 0);
    }

    #[test]
    fn typing_narrows_the_list_by_name_first_and_then_by_what_a_command_does() {
        let state = with_opencode(false);
        let found = |text: &str| -> Vec<String> {
            menu(text, &state, None)
                .unwrap()
                .items
                .into_iter()
                .map(|i| i.label)
                .collect()
        };
        assert_eq!(
            found("/mo"),
            [
                "/model",
                "/mode",
                "/default-mode",
                "/free-models",
                "/effort",
                "/sign-in"
            ]
        );
        assert_eq!(
            found("/mode"),
            [
                "/mode",
                "/model",
                "/default-mode",
                "/free-models",
                "/effort",
                "/sign-in"
            ]
        );
        assert_eq!(found("/MODEL"), ["/model", "/free-models", "/effort", "/sign-in"]);
        assert_eq!(found("/dfm"), ["/default-mode"]);
        assert_eq!(found("/session"), ["/compact"]);
        assert_eq!(
            found("/thread"),
            ["/threads", "/model", "/default-mode", "/new", "/launch"]
        );
        let none = menu("/zzz", &state, None).unwrap();
        assert!(none.items.is_empty());
        assert!(none.note.unwrap().contains("Enter sends it"));
    }

    #[test]
    fn an_idle_delegate_explains_its_fixed_assignment_without_offering_stop() {
        let mut state = ready();
        state.apply(
            crate::agent::wire::parse_agent_event(&serde_json::json!({
                "reply":"resumed","thread":"child","turns":[{"turn":1,"message":"Check","state":"done"}],
                "parent":{"access":"files-only","thread":"parent","turn":1,"group":"check","task":"test"}
            }))
            .unwrap(),
            true,
        );
        assert!(!state.can_stop());
        assert!(!labels(&menu("/", &state, None).unwrap()).contains(&"/launch"));
        assert!(matches!(resolve("/launch Check", &state), Resolve::Refuse(_)));
        for name in ["/model", "/effort", "/mode", "/project"] {
            assert!(
                matches!(resolve(name, &state), Resolve::Refuse(why) if why.contains("assignment") && !why.contains("/stop")),
                "{name}"
            );
            assert!(!labels(&menu("/", &state, None).unwrap()).contains(&name));
        }
    }

    #[test]
    fn a_thread_offers_what_it_can_take_and_says_why_it_cannot() {
        let mut state = ready();
        state.set_thread_for_test(Some("t-1".into()));
        state.set_mode_for_test(Some("ask-first".into()));
        let idle = menu("/", &state, None).unwrap();
        assert!(
            labels(&idle).contains(&"/project")
                && labels(&idle).contains(&"/archive")
                && labels(&idle).contains(&"/delete")
        );
        assert!(!labels(&idle).contains(&"/stop"));

        state.set_sending_for_test(true);
        let working = menu("/", &state, None).unwrap();
        let refused: Vec<&str> = working
            .items
            .iter()
            .filter(|item| item.refusal.is_some())
            .map(|item| item.label.as_str())
            .collect();
        assert_eq!(
            refused,
            ["/model", "/effort", "/mode", "/project"],
            "a message Lever has yet to answer leaves the other threads open"
        );
        for name in ["/model", "/effort", "/mode", "/project"] {
            let item = working.items.iter().find(|item| item.label == name).unwrap();
            assert_eq!(item.refusal.as_deref(), Some("After this turn"));
            assert!(matches!(&item.take, Take::Refuse(why) if why.contains("/stop")));
        }
        assert_eq!(
            resolve("/mode plan", &state),
            Resolve::Refuse(Own::Mode.refusal(&state).unwrap())
        );

        state.set_sending_for_test(false);
        state.set_connected_for_test(false);
        let away = menu("/", &state, None).unwrap();
        let own = away.items.iter().filter(|item| item.tag.is_none());
        assert!(own.clone().count() >= 7);
        assert!(
            own.into_iter()
                .all(|item| item.refusal.is_some() == !matches!(item.label.as_str(), "/threads" | "/settings"))
        );
        assert_eq!(resolve("/settings", &state), Resolve::Run(Run::Settings));
    }

    #[test]
    fn the_harness_s_commands_are_the_threads_own_once_lever_has_said_them() {
        let mut state = ready();
        state.set_thread_for_test(Some("t-1".into()));
        state.set_thread_commands_for_test(Some(vec![
            CommandInfo {
                kind: Default::default(),
                name: "deploy".into(),
                description: String::new(),
                hint: Some("where to".into()),
            },
            CommandInfo {
                kind: Default::default(),
                name: "new".into(),
                description: "the harness's".into(),
                hint: None,
            },
        ]));
        let menu = menu("/", &state, None).unwrap();
        let harness: Vec<(&str, &str)> = menu
            .items
            .iter()
            .filter(|item| item.tag.is_some())
            .map(|item| (item.label.as_str(), item.detail.as_str()))
            .collect();
        assert_eq!(harness, [("/deploy", "where to")]);
    }

    #[test]
    fn model_lists_one_providers_models_beside_a_rail_and_a_search_looks_through_all() {
        let mut state = ready();
        let list = menu("/model ", &state, None).unwrap();
        assert_eq!(list.kind, MenuKind::Models);
        assert_eq!(
            list.rail.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["ACME", "OTHER"]
        );
        assert_eq!(list.provider.as_deref(), Some("acme"));
        assert_eq!(labels(&list), ["Small", "Large"]);
        assert_eq!(list.start(), 0);
        assert_eq!(list.items[1].take, Take::Run(Run::PickModel("acme/large".into())));
        assert_eq!(list.items[1].id, "choice:acme/large");

        let other = menu("/model ", &state, Some("other")).unwrap();
        assert_eq!(
            (other.provider.as_deref(), labels(&other)),
            (Some("other"), vec!["Tiny"])
        );

        let found = menu("/model ti", &state, Some("acme")).unwrap();
        assert!(found.rail.is_empty());
        assert_eq!(
            (labels(&found), found.items[0].detail.as_str()),
            (vec!["Tiny"], "OTHER")
        );
        assert_eq!(labels(&menu("/model acme/l", &state, None).unwrap()), ["Large"]);
        assert_eq!(
            menu("/model zzz", &state, None).unwrap().note.as_deref(),
            Some("No Model by that name.")
        );

        state.set_offer_known_for_test(false);
        state.set_models_for_test(Vec::new());
        let unread = menu("/model ", &state, None).unwrap();
        assert_eq!(
            (unread.wants, unread.note.as_deref()),
            (Some(Wants::Offer), Some("Reading the Models…"))
        );
        state.set_offer_known_for_test(true);
        state.set_missing_model_for_test(Some("No Model is available.".into()));
        assert_eq!(
            menu("/model ", &state, None).unwrap().note.as_deref(),
            Some("No Model is available.")
        );
    }

    #[test]
    fn effort_lists_the_levels_of_the_threads_model_and_asks_for_them_once() {
        let mut state = ready();
        let unread = menu("/effort ", &state, None).unwrap();
        assert_eq!(unread.wants, Some(Wants::Efforts("acme/small".into())));
        assert_eq!(unread.title.as_deref(), Some("Effort · Small"));

        state.set_efforts_for_test(
            "acme/small".into(),
            ["low", "high", "default"]
                .map(|id| EffortInfo {
                    id: id.into(),
                    name: id.to_uppercase(),
                })
                .to_vec(),
        );
        state.set_pending_effort_for_test(Some("high".into()));
        let list = menu("/effort ", &state, None).unwrap();
        assert_eq!(
            (labels(&list), list.start(), list.wants.clone()),
            (vec!["LOW", "HIGH", "DEFAULT"], 1, None)
        );
        assert_eq!(
            resolve("/effort low", &state),
            Resolve::Run(Run::PickEffort("low".into()))
        );

        state.set_efforts_for_test("acme/small".into(), Vec::new());
        assert_eq!(
            menu("/effort ", &state, None).unwrap().note.as_deref(),
            Some("Small has no effort levels.")
        );
        let commands = menu("/eff", &state, None).unwrap();
        assert!(matches!(&commands.items[0].take, Take::Refuse(why) if why == "Small has no effort levels."));
    }

    #[test]
    fn thread_modes_follow_the_harness_and_starting_modes_apply_across_harnesses() {
        let mut state = ready();
        state.set_thread_for_test(Some("t-1".into()));
        state.set_mode_for_test(Some("plan".into()));
        let list = menu("/mode ", &state, None).unwrap();
        assert_eq!(
            (labels(&list), list.start()),
            (vec!["Ask first", "Full access", "Plan"], 2)
        );
        assert_eq!(
            list.items[0].detail,
            "Asks before commands and edits unless already allowed."
        );
        assert_eq!(labels(&menu("/mode fu", &state, None).unwrap()), ["Full access"]);
        let starting = menu("/default-mode ", &state, None).unwrap();
        assert_eq!(
            (labels(&starting), starting.start()),
            (vec!["Ask first", "Auto", "Full access"], 0)
        );
        assert!(starting.items[1].detail.contains("OpenCode has no Auto"));
        assert_eq!(
            resolve("/default-mode auto", &state),
            Resolve::Run(Run::PickDefaultMode("auto".into()))
        );
        assert_eq!(
            starting.items[2].take,
            Take::Run(Run::PickDefaultMode("full-access".into()))
        );

        state.set_modes_for_test(Vec::new());
        assert_eq!(
            menu("/mode ", &state, None).unwrap().note.as_deref(),
            Some("This harness offers no modes.")
        );
        state.set_offer_known_for_test(false);
        assert_eq!(menu("/mode ", &state, None).unwrap().wants, Some(Wants::Offer));
    }

    #[test]
    fn a_command_typed_whole_needs_no_list() {
        let mut state = ready();
        state.set_thread_for_test(Some("t-1".into()));
        state.set_mode_for_test(Some("ask-first".into()));
        assert_eq!(resolve("hello there", &state), Resolve::Send);
        for command in ["/mode plan", "/MoDe plan"] {
            assert_eq!(resolve(command, &state), Resolve::Run(Run::PickMode("plan".into())));
        }
        assert_eq!(
            resolve("/mode Full Access", &state),
            Resolve::Run(Run::PickMode("full-access".into()))
        );
        assert_eq!(
            resolve("/mode fu", &state),
            Resolve::Run(Run::PickMode("full-access".into()))
        );
        assert_eq!(
            resolve("/model other/tiny", &state),
            Resolve::Run(Run::PickModel("other/tiny".into()))
        );
        assert_eq!(
            resolve("/default-mode full-access", &state),
            Resolve::Run(Run::PickDefaultMode("full-access".into()))
        );
        assert_eq!(resolve("/mode", &state), Resolve::Fill("/mode ".into()));
        assert_eq!(resolve("/new", &state), Resolve::Run(Run::New));
        assert_eq!(resolve("/threads", &state), Resolve::Run(Run::Threads));
        assert_eq!(resolve("/project", &state), Resolve::Run(Run::MakeProject));
        assert_eq!(resolve("/archive", &state), Resolve::Run(Run::Archive));
        assert_eq!(resolve("/delete", &state), Resolve::Run(Run::Delete));
        assert_eq!(
            resolve("/mode nope", &state),
            Resolve::Refuse("No mode by that name.".into())
        );
        assert_eq!(
            resolve("/model a", &state),
            Resolve::Refuse("More than one choice fits “a”.".into())
        );
        assert_eq!(resolve("/stop", &state), Resolve::Refuse("Nothing is working.".into()));
        assert_eq!(
            resolve("/new now", &state),
            Resolve::Refuse("/new takes nothing after it.".into())
        );
        assert_eq!(resolve("/review the last commit", &state), Resolve::Send);
        assert_eq!(resolve("/nothing-known", &state), Resolve::Send);
        assert_eq!(resolve("/etc/hosts is wrong", &state), Resolve::Send);
        assert!(menu("/review the last commit", &state, None).is_none());
    }

    #[test]
    fn only_drawer_owned_commands_are_excluded_from_drafts_and_empty_catalog_retries() {
        assert!(is_drawer_command("/mode"));
        assert!(is_drawer_command("/mode plan"));
        assert!(is_drawer_command("/model "));
        assert!(is_drawer_command("/delete"));
        assert!(!is_drawer_command("/review focus on lock screen"));
        assert!(!is_drawer_command("/rev"));
        assert!(!is_drawer_command("/etc/hosts is wrong"));
        assert!(!is_drawer_command("/mode\nplan"));
        assert!(!is_drawer_command("hello"));

        let mut state = ready();
        state.set_models_for_test(Vec::new());
        state.set_offer_known_for_test(true);
        let picker = menu("/model ", &state, None).unwrap();
        assert_eq!(picker.wants, Some(Wants::Offer));
        assert_eq!(picker.note.as_deref(), Some("The harness offers no Model right now."));
    }

    #[test]
    fn free_models_and_sign_in_commands_list_and_resolve() {
        let state = with_opencode(false);
        let list = menu("/free-models ", &state, None).unwrap();
        assert_eq!(list.kind, MenuKind::FreeModels);
        assert_eq!(labels(&list), ["On", "Off"]);
        assert_eq!(list.start(), 1);
        assert_eq!(
            resolve("/free-models on", &state),
            Resolve::Run(Run::SetFreeModels {
                instance: "oc".into(),
                enabled: true
            })
        );
        assert_eq!(
            resolve("/free-models off", &state),
            Resolve::Run(Run::SetFreeModels {
                instance: "oc".into(),
                enabled: false
            })
        );
        assert_eq!(resolve("/sign-in", &state), Resolve::Run(Run::SignIn));
        assert!(is_drawer_command("/free-models on"));
        assert!(is_drawer_command("/sign-in"));

        let mut state = with_opencode(true);
        assert_eq!(menu("/free-models ", &state, None).unwrap().start(), 0);

        state.set_no_harness_for_test(true);
        assert!(matches!(resolve("/sign-in", &state), Resolve::Refuse(_)));
        assert!(matches!(resolve("/free-models on", &state), Resolve::Refuse(_)));
    }

    #[test]
    fn mode_command_offers_all_five_modes_while_default_mode_keeps_three() {
        let mut state = ready();
        state.set_modes_for_test(vec![
            ModeInfo {
                id: "ask-first".into(),
                name: "Ask first".into(),
            },
            ModeInfo {
                id: "accept-edits".into(),
                name: "Accept edits".into(),
            },
            ModeInfo {
                id: "auto".into(),
                name: "Auto".into(),
            },
            ModeInfo {
                id: "plan".into(),
                name: "Plan".into(),
            },
            ModeInfo {
                id: "full-access".into(),
                name: "Full access".into(),
            },
        ]);

        let mode_menu = menu("/mode ", &state, None).unwrap();
        assert_eq!(mode_menu.kind, MenuKind::Modes);
        assert_eq!(
            labels(&mode_menu),
            ["Ask first", "Accept edits", "Auto", "Plan", "Full access"]
        );
        for (row, mode) in mode_menu.items.iter().zip(state.modes()) {
            assert!(!row.detail.is_empty());
            assert_eq!(row.detail, mode.description());
        }

        let default_menu = menu("/default-mode ", &state, None).unwrap();
        assert_eq!(default_menu.kind, MenuKind::DefaultModes);
        assert_eq!(labels(&default_menu), ["Ask first", "Auto", "Full access"]);
    }

    #[test]
    fn model_command_searches_all_enabled_instances_disambiguates_and_preserves_ollama_colons() {
        use crate::agent::types::{AgentEvent, Offer};
        use crowbar_protocol::lever::{
            HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
            InstancesSnapshot,
        };

        let make_inst = |id: &str, kind: HarnessKind, name: &str| HarnessInstanceStatus {
            config: HarnessInstanceConfig {
                id: id.into(),
                kind,
                name: name.into(),
                accent: "#49D7E8".into(),
                enabled: true,
                program: id.into(),
                config_dir: None,
                args: Vec::new(),
                env: Default::default(),
                sensitive_env: Vec::new(),
                free_hosted_models: id == "opencode",
                background_compaction: None,
                prompt_suggestions: true,
                models: InstanceModelsConfig::default(),
                watch_paths: Vec::new(),
            },
            builtin: true,
            installed: true,
            state: InstanceState::SignedIn,
            version: None,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set: Vec::new(),
            keyring_locked: false,
        };

        let mut state = ready();
        state.set_thread_for_test(Some("t-1".into()));
        state.set_thread_instance_for_test(Some("opencode".into()));
        state.apply(
            AgentEvent::Instances(InstancesSnapshot {
                copy_retention: Default::default(),
                project_delegation: vec![],
                delegation: Default::default(),
                instances: vec![
                    make_inst("opencode", HarnessKind::OpenCode, "OpenCode"),
                    make_inst("claude-code", HarnessKind::ClaudeCode, "Claude Code"),
                ],
                new_thread: Default::default(),
                last_pick: Default::default(),
                titles: Default::default(),
                settings_path: None,
                settings_error: None,
            }),
            true,
        );
        state.apply(
            AgentEvent::Offer(Offer {
                instance: Some("opencode".into()),
                supported: true,
                models: vec![
                    ModelInfo {
                        auto_unavailable: false,
                        id: "shared/opus".into(),
                        name: "Opus".into(),
                        provider: Some("shared".into()),
                        provider_name: Some("Shared".into()),
                        starred: false,
                        added: false,
                        switches: Default::default(),
                    },
                    ModelInfo {
                        auto_unavailable: false,
                        id: "ollama/qwen3-coder:30b".into(),
                        name: "Qwen3 Coder 30B".into(),
                        provider: Some("ollama".into()),
                        provider_name: Some("Ollama".into()),
                        starred: false,
                        added: false,
                        switches: Default::default(),
                    },
                ],
                default_model: Some("shared/opus".into()),
                free_hosted_models: true,
                access_source: None,
                requires_mode: false,
                modes: Vec::new(),
                steering: true,
            }),
            true,
        );
        state.apply(
            AgentEvent::Offer(Offer {
                instance: Some("claude-code".into()),
                supported: true,
                models: vec![
                    ModelInfo {
                        auto_unavailable: false,
                        id: "shared/opus".into(),
                        name: "Opus".into(),
                        provider: Some("shared".into()),
                        provider_name: Some("Shared".into()),
                        starred: false,
                        added: false,
                        switches: Default::default(),
                    },
                    ModelInfo {
                        auto_unavailable: false,
                        id: "claude-sonnet-4-6".into(),
                        name: "Claude Sonnet 4.6".into(),
                        provider: Some("anthropic".into()),
                        provider_name: Some("Anthropic".into()),
                        starred: false,
                        added: false,
                        switches: Default::default(),
                    },
                ],
                default_model: Some("claude-sonnet-4-6".into()),
                free_hosted_models: false,
                access_source: None,
                requires_mode: false,
                modes: Vec::new(),
                steering: true,
            }),
            true,
        );

        let all = menu("/model ", &state, None).unwrap();
        assert_eq!(all.kind, MenuKind::Models);
        assert!(all.items.iter().all(|item| item.tag.is_some()));
        assert!(all.items.iter().any(|item| {
            item.take
                == Take::Run(Run::PickInstanceModel {
                    instance: "claude-code".into(),
                    model: "claude-sonnet-4-6".into(),
                })
        }));

        assert!(matches!(resolve("/model shared/opus", &state), Resolve::Refuse(_)));

        assert_eq!(
            resolve("/model claude-code:shared/opus", &state),
            Resolve::Run(Run::PickInstanceModel {
                instance: "claude-code".into(),
                model: "shared/opus".into(),
            })
        );
        assert_eq!(
            resolve("/model Claude Code shared/opus", &state),
            Resolve::Run(Run::PickInstanceModel {
                instance: "claude-code".into(),
                model: "shared/opus".into(),
            })
        );
        assert_eq!(
            resolve("/model ollama/qwen3-coder:30b", &state),
            Resolve::Run(Run::PickInstanceModel {
                instance: "opencode".into(),
                model: "ollama/qwen3-coder:30b".into(),
            })
        );
    }
    #[test]
    fn picking_a_skill_keeps_the_draft_and_names_the_skill() {
        let mut state = ready();
        state.set_commands_for_test(vec![CommandInfo {
            name: "check".into(),
            kind: CommandKind::Skill,
            ..Default::default()
        }]);
        let slash = menu("/skills", &state, None).unwrap();
        assert_eq!(slash.items[0].take, Take::Fill("$".into()));
        let picker = menu("Use $ch", &state, None).unwrap();
        assert_eq!(picker.items[0].take, Take::Fill("Use $check ".into()));
        assert!(menu("Use $check ", &state, None).is_none());
        assert!(menu("Spend $20", &state, None).is_none());
        assert!(menu("foo$ch", &state, None).is_none());
    }
}
