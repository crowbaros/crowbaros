// SPDX-License-Identifier: MIT

mod assignment;
mod roles;
mod saved;
mod teams;

use super::harness::{DelegateModel, DelegateStatus};
pub use assignment::Assignment;
pub use roles::*;
pub use saved::*;
use serde::{Deserialize, Serialize};
pub use teams::*;

pub const MAX_ACTIVE_DELEGATES: usize = 3;
pub const MAX_DELEGATE_NAME_BYTES: usize = 256;

/// What a delegate can do: everything its parent can, or only read, with the
/// tools named here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DelegateAccess {
    Parent,
    FilesOnly,
    Commands,
    CommandsWithScratch,
}

impl DelegateAccess {
    pub const ALL: [Self; 4] = [Self::Parent, Self::FilesOnly, Self::Commands, Self::CommandsWithScratch];

    /// Each access a request can name to give a delegate less than its parent
    /// has.
    pub const LIMITS: [Self; 3] = [Self::FilesOnly, Self::Commands, Self::CommandsWithScratch];

    pub fn id(self) -> &'static str {
        match self {
            Self::Parent => "parent",
            Self::FilesOnly => "files-only",
            Self::Commands => "commands",
            Self::CommandsWithScratch => "commands-with-scratch",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|access| access.id() == id)
    }

    /// Whether the delegate runs in a read-only session.
    pub fn limited(self) -> bool {
        self != Self::Parent
    }

    fn rank(self) -> u8 {
        match self {
            Self::FilesOnly => 0,
            Self::Commands => 1,
            Self::CommandsWithScratch => 2,
            Self::Parent => 3,
        }
    }

    /// Whether this lets a delegate do more than `other` does.
    pub fn exceeds(self, other: Self) -> bool {
        self.rank() > other.rank()
    }

    /// Whether a read-only delegate can run commands.
    pub fn runs_commands(self) -> bool {
        matches!(self, Self::Commands | Self::CommandsWithScratch)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Parent => "The parent’s access",
            Self::FilesOnly => "Files only",
            Self::Commands => "Read-only commands",
            Self::CommandsWithScratch => "Commands and scratch space",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Parent => "Has the parent’s access.",
            Self::FilesOnly => "Can read files. Cannot run commands or edit the project.",
            Self::Commands => "Can read files and run commands offline. The project stays read-only.",
            Self::CommandsWithScratch => {
                "Commands run offline with private temporary files. The project stays read-only."
            }
        }
    }
}

/// One harness that can be given a task, and what a delegate on it would get.
/// The fields here describe an assignment that asks for nothing. `read_only`
/// is what it can ask for instead.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegateTarget {
    pub instance: String,
    pub name: String,
    pub status: DelegateStatus,
    /// What to change, when the status alone does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<DelegateAccess>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// One sentence on what the delegate could do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allows: Option<String>,
    /// Why the delegate would have less access than its parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// Whether the delegate could exchange messages with others in its group.
    #[serde(default)]
    pub messages: bool,
    pub models: Vec<DelegateModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<ReadOnlyTarget>,
}

impl DelegateTarget {
    /// Why this harness is or is not available.
    pub fn reason(&self) -> &str {
        self.detail.as_deref().unwrap_or_else(|| match self.status {
            DelegateStatus::SignInUnknown => "sign-in unknown. Choose Check harnesses in Lever Settings.",
            _ => self.status.label(),
        })
    }
}

/// The read-only sessions a harness can open for a delegate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadOnlyTarget {
    pub status: DelegateStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Each access this harness opens exactly as asked.
    #[serde(default)]
    pub access: Vec<DelegateAccess>,
    #[serde(default)]
    pub messages: bool,
    #[serde(default)]
    pub models: Vec<DelegateModel>,
}

impl ReadOnlyTarget {
    /// Why a read-only session is or is not available.
    pub fn reason(&self) -> &str {
        self.detail.as_deref().unwrap_or_else(|| self.status.label())
    }
}

/// Delegation choice requested by the person on a `send` message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SendDelegate {
    /// Exact harness instance, Model and effort selected from the available targets.
    Exact {
        access: DelegateAccess,
        instance: String,
        model: String,
        effort: String,
    },
    /// A name typed by the person, resolved by Lever against the live targets.
    Named {
        name: String,
    },
    Saved {
        choice: Box<SavedChoice>,
    },
}

/// Resolved delegation choice persisted with a person's message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnDelegate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<Box<SavedChoice>>,
    pub access: DelegateAccess,
    pub instance: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub model: String,
    pub effort: String,
}

impl TurnDelegate {
    pub fn request(&self) -> SendDelegate {
        match &self.saved {
            Some(choice) => SendDelegate::Saved { choice: choice.clone() },
            None => SendDelegate::Exact {
                access: self.access,
                instance: self.instance.clone(),
                model: self.model.clone(),
                effort: self.effort.clone(),
            },
        }
    }

    pub fn instances(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.instance.as_str()).chain(
            self.saved
                .iter()
                .flat_map(|saved| saved.members.iter().skip(1))
                .map(|member| member.target.instance.as_str()),
        )
    }

    pub fn has_limited_member(&self) -> bool {
        self.access.limited()
            || self
                .saved
                .as_ref()
                .is_some_and(|choice| choice.members.iter().any(|member| member.access.limited()))
    }

    pub fn chosen_access(&self, assignment: &Assignment) -> Option<DelegateAccess> {
        if let Some(saved) = &self.saved {
            let matching = saved.members.iter().filter(|member| {
                member
                    .target
                    .matches(&assignment.instance, &assignment.model, &assignment.effort)
            });
            if let Some(chosen) = matching
                .clone()
                .find(|member| assignment.role.as_ref() == Some(&member.role))
            {
                return Some(chosen.access);
            }
            return matching.map(|member| member.access).min_by_key(|access| access.rank());
        }
        self.matches_assignment(&assignment.instance, &assignment.model, &assignment.effort)
            .then_some(self.access)
    }

    /// Display name for the harness instance, falling back to its ID.
    pub fn harness_label(&self) -> &str {
        if self.name.trim().is_empty() {
            &self.instance
        } else {
            self.name.trim()
        }
    }

    /// Human-readable target summary shared by the drawer and terminal client.
    pub fn label(&self) -> String {
        if let Some(saved) = &self.saved {
            return saved.label();
        }
        format!("{} · {} · {}", self.harness_label(), self.model, self.effort)
    }

    /// Whether a `delegate` assignment targets a selected instance, Model and effort.
    pub fn matches_assignment(&self, instance: &str, model: &str, effort: &str) -> bool {
        self.instance == instance && self.model == model && self.effort == effort
            || self.saved.as_ref().is_some_and(|saved| {
                saved
                    .members
                    .iter()
                    .any(|member| member.target.matches(instance, model, effort))
            })
    }

    /// Whether all required fields are non-empty and free of control characters.
    pub fn is_valid(&self) -> bool {
        valid_token(&self.instance)
            && valid_token(&self.model)
            && valid_token(&self.effort)
            && !self.name.chars().any(char::is_control)
            && self.saved.as_ref().is_none_or(|saved| {
                saved.is_valid()
                    && saved.members.first().is_some_and(|member| {
                        member.target.matches(&self.instance, &self.model, &self.effort) && member.access == self.access
                    })
            })
    }
}

fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value == value.trim()
        && value.len() <= MAX_DELEGATE_NAME_BYTES
        && !value.chars().any(char::is_control)
}

const CHOOSE_TARGET: &str = "Choose a harness, Model and effort from the available targets.";
const ACCESS_CHANGED: &str = "This target’s access changed. Check the choices and pick again.";

fn target_display(target: &DelegateTarget) -> &str {
    if target.name.trim().is_empty() {
        &target.instance
    } else {
        target.name.trim()
    }
}

fn cannot_take(target: &DelegateTarget, reason: &str) -> String {
    format!(
        "{} ({}) cannot take a delegated assignment right now: {}.",
        target_display(target),
        target.instance,
        reason.trim_end_matches('.')
    )
}

/// The access and Models a target offers for what the person picked.
fn offered_for(target: &DelegateTarget, picked: DelegateAccess) -> Result<(DelegateAccess, &[DelegateModel]), String> {
    if !picked.limited() {
        if target.status != DelegateStatus::Available {
            return Err(cannot_take(target, target.reason()));
        }
        return match target.access {
            Some(DelegateAccess::Parent) => Ok((DelegateAccess::Parent, &target.models)),
            _ => Err(ACCESS_CHANGED.into()),
        };
    }
    let Some(limited) = &target.read_only else {
        return Err(if target.status == DelegateStatus::Available {
            ACCESS_CHANGED.into()
        } else {
            cannot_take(target, target.reason())
        });
    };
    if limited.status != DelegateStatus::Available {
        return Err(cannot_take(target, limited.reason()));
    }
    if limited.access.contains(&picked) {
        Ok((picked, &limited.models))
    } else {
        Err(ACCESS_CHANGED.into())
    }
}

fn eq_ci(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_empty() {
        return None;
    }
    let mut text_chars = text.char_indices();
    let mut prefix_lower = prefix.chars().flat_map(char::to_lowercase);
    let mut end = 0usize;
    loop {
        match prefix_lower.next() {
            None => break,
            Some(expected) => {
                let (idx, ch) = text_chars.next()?;
                let mut ch_lower = ch.to_lowercase();
                if ch_lower.next() != Some(expected) {
                    return None;
                }
                for extra in ch_lower {
                    if prefix_lower.next() != Some(extra) {
                        return None;
                    }
                }
                end = idx + ch.len_utf8();
            }
        }
    }
    let rest = &text[end..];
    let after = if let Some(after) = rest.strip_prefix(" · ") {
        after
    } else if let Some(after) = rest.strip_prefix('·') {
        after
    } else if let Some(after) = rest.strip_prefix(':') {
        after
    } else if let Some(after) = rest.strip_prefix('/') {
        after
    } else if rest.starts_with(char::is_whitespace) {
        rest
    } else {
        return None;
    };
    let trimmed = after.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn matches_inst(target: &DelegateTarget, query: &str) -> bool {
    eq_ci(&target.instance, query) || (!target.name.trim().is_empty() && eq_ci(target.name.trim(), query))
}

fn strip_inst_prefixes<'a>(query: &'a str, target: &DelegateTarget) -> [Option<&'a str>; 2] {
    let by_id = strip_prefix_ci(query, &target.instance);
    let name = target.name.trim();
    let by_name = (!name.is_empty()).then(|| strip_prefix_ci(query, name)).flatten();
    if by_name == by_id {
        [by_id, None]
    } else {
        [by_name, by_id]
    }
}

fn strip_inst_prefix<'a>(query: &'a str, target: &DelegateTarget) -> Option<&'a str> {
    match strip_inst_prefixes(query, target) {
        [Some(a), Some(b)] => Some(if b.len() < a.len() { b } else { a }),
        [a, b] => a.or(b),
    }
}

fn format_candidates(candidates: &[TurnDelegate]) -> String {
    let duplicate_labels = candidates
        .iter()
        .enumerate()
        .any(|(i, a)| candidates[i + 1..].iter().any(|b| a.label() == b.label()));
    let shown: Vec<String> = candidates
        .iter()
        .take(4)
        .map(|c| {
            if duplicate_labels {
                format!("{} ({}) · {} · {}", c.harness_label(), c.instance, c.model, c.effort)
            } else {
                c.label()
            }
        })
        .collect();
    if candidates.len() > 4 {
        format!("{}, and {} more", shown.join(", "), candidates.len() - 4)
    } else {
        shown.join(", ")
    }
}

fn push_unique(out: &mut Vec<TurnDelegate>, candidate: TurnDelegate) {
    if !out.contains(&candidate) {
        out.push(candidate);
    }
}

/// Resolves a requested delegate target against the live targets.
///
/// What the person picked with the parent’s access never becomes less, and
/// what they picked as read-only never becomes more.
///
/// Refuses unknown, disabled, stale, or ambiguous targets with a specific reason.
pub fn resolve_delegate_target(targets: &[DelegateTarget], request: &SendDelegate) -> Result<TurnDelegate, String> {
    match request {
        SendDelegate::Exact {
            access,
            instance,
            model,
            effort,
        } => {
            if !valid_token(instance) || !valid_token(model) || !valid_token(effort) {
                return Err(CHOOSE_TARGET.into());
            }
            let Some(target) = targets.iter().find(|t| t.instance == *instance) else {
                return Err(format!("No harness named “{instance}” is configured."));
            };
            let (access, models) = offered_for(target, *access)?;
            let Some(offered) = models.iter().find(|m| m.id == *model) else {
                return Err(format!(
                    "{} ({}) does not offer Model “{model}” for delegation in this folder.",
                    target_display(target),
                    target.instance
                ));
            };
            if !offered
                .efforts
                .as_ref()
                .is_some_and(|levels| levels.iter().any(|level| level == effort))
            {
                return Err(format!(
                    "{} ({}) does not offer effort “{effort}” for Model “{model}” in this folder.",
                    target_display(target),
                    target.instance
                ));
            }
            Ok(TurnDelegate {
                saved: None,
                access,
                instance: target.instance.clone(),
                name: target_display(target).to_string(),
                model: offered.id.clone(),
                effort: effort.clone(),
            })
        }
        SendDelegate::Named { name } => resolve_named_target(targets, name),
        SendDelegate::Saved { choice } => {
            if !choice.is_valid() {
                return Err("Choose a saved role or a complete team.".into());
            }
            let mut first = None;
            for member in &choice.members {
                let resolved = resolve_delegate_target(targets, &member.target.request(member.access))
                    .map_err(|reason| format!("{}. {reason}", member.role))?;
                first.get_or_insert(resolved);
            }
            let mut delegate = first.ok_or(CHOOSE_TARGET)?;
            delegate.saved = Some(choice.clone());
            Ok(delegate)
        }
    }
}

fn resolve_named_target(targets: &[DelegateTarget], raw_name: &str) -> Result<TurnDelegate, String> {
    if raw_name.len() > MAX_DELEGATE_NAME_BYTES || raw_name.chars().any(char::is_control) {
        return Err(CHOOSE_TARGET.into());
    }
    let raw = raw_name.trim();
    if raw.is_empty() {
        return Err(CHOOSE_TARGET.into());
    }
    if raw.starts_with("@\"") || raw.starts_with('"') {
        return Err(
            "That looks like a file reference, not a delegation target. Keep file references in the message text and choose one of the available targets."
                .into(),
        );
    }
    let query = raw.strip_prefix('@').unwrap_or(raw).trim();
    if query.is_empty() {
        return Err(CHOOSE_TARGET.into());
    }

    let available: Vec<(&DelegateTarget, DelegateAccess, &str, &str)> = targets
        .iter()
        .filter(|t| t.status == DelegateStatus::Available)
        .filter_map(|t| t.access.map(|access| (t, access)))
        .flat_map(|(t, access)| {
            t.models.iter().flat_map(move |m| {
                m.efforts
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .map(move |e| (t, access, m.id.as_str(), e.as_str()))
            })
        })
        .collect();

    let mut matches = Vec::new();
    for &(target, access, model, effort) in &available {
        let prefixes = strip_inst_prefixes(query, target);
        let matched = prefixes.into_iter().flatten().any(|rest| {
            eq_ci(model, rest) || strip_prefix_ci(rest, model).is_some_and(|effort_part| eq_ci(effort_part, effort))
        }) || matches_inst(target, query)
            || eq_ci(model, query)
            || strip_prefix_ci(query, model).is_some_and(|rest| eq_ci(effort, rest));
        if matched {
            push_unique(
                &mut matches,
                TurnDelegate {
                    saved: None,
                    access,
                    instance: target.instance.clone(),
                    name: target_display(target).to_string(),
                    model: model.to_string(),
                    effort: effort.to_string(),
                },
            );
        }
    }
    if matches.len() == 1 {
        return Ok(matches.swap_remove(0));
    }
    if matches.len() > 1 {
        return Err(format!(
            "“{raw}” is ambiguous and matches multiple targets ({}). Name the exact harness, Model and effort.",
            format_candidates(&matches)
        ));
    }

    let unavailable: Vec<&DelegateTarget> = targets
        .iter()
        .filter(|t| t.status != DelegateStatus::Available)
        .filter(|t| {
            matches_inst(t, query)
                || strip_inst_prefix(query, t).is_some()
                || t.models
                    .iter()
                    .any(|m| eq_ci(&m.id, query) || strip_prefix_ci(query, &m.id).is_some())
        })
        .collect();
    if unavailable.len() == 1 {
        let target = unavailable[0];
        return Err(cannot_take(target, target.reason()));
    }
    if unavailable.len() > 1 {
        let names: Vec<String> = unavailable
            .iter()
            .take(4)
            .map(|t| {
                format!(
                    "{} ({}): {}",
                    target_display(t),
                    t.instance,
                    t.reason().trim_end_matches('.')
                )
            })
            .collect();
        return Err(format!(
            "“{raw}” matches multiple unavailable targets: {}.",
            names.join("; ")
        ));
    }

    let inst_prefixed: Vec<(&DelegateTarget, &str)> = targets
        .iter()
        .filter(|t| t.status == DelegateStatus::Available)
        .filter_map(|t| strip_inst_prefix(query, t).map(|rest| (t, rest)))
        .collect();
    if inst_prefixed.len() == 1 {
        let (target, rest) = inst_prefixed[0];
        if let Some((model, effort_rest)) = target
            .models
            .iter()
            .find_map(|m| strip_prefix_ci(rest, &m.id).map(|eff| (&m.id, eff)))
        {
            return Err(format!(
                "{} ({}) does not offer effort “{effort_rest}” for Model “{model}” in this folder.",
                target_display(target),
                target.instance
            ));
        }
        return Err(format!(
            "{} ({}) does not offer “{rest}” for delegation in this folder.",
            target_display(target),
            target.instance
        ));
    }
    if inst_prefixed.len() > 1 {
        let names: Vec<String> = inst_prefixed
            .iter()
            .take(4)
            .map(|(t, _)| format!("{} ({})", target_display(t), t.instance))
            .collect();
        return Err(format!(
            "“{raw}” is ambiguous and matches multiple harnesses ({}). Name the exact harness, Model and effort.",
            names.join(", ")
        ));
    }

    Err(format!(
        "No eligible target matches “{raw}” in this folder. Check the available targets."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lever::{ClientRequest, DelegateModel, Event, QueuedWire, TurnWire};
    use serde_json::json;

    fn target(instance: &str, name: &str, status: DelegateStatus, models: &[(&str, &[&str])]) -> DelegateTarget {
        let models: Vec<_> = models
            .iter()
            .map(|(id, efforts)| DelegateModel {
                id: (*id).into(),
                efforts: Some(efforts.iter().map(|e| (*e).into()).collect()),
            })
            .collect();
        let available = status == DelegateStatus::Available;
        DelegateTarget {
            instance: instance.into(),
            name: name.into(),
            status,
            detail: None,
            access: available.then_some(DelegateAccess::FilesOnly),
            mode: available.then(|| "read-only+never".into()),
            allows: None,
            why: None,
            messages: false,
            read_only: available.then(|| ReadOnlyTarget {
                status,
                detail: None,
                access: vec![DelegateAccess::FilesOnly],
                messages: false,
                models: models.clone(),
            }),
            models,
        }
    }

    #[test]
    fn ordinary_choices_can_pin_a_mode_and_must_pin_it_for_a_return() {
        for access in DelegateAccess::ALL {
            for child in [None, Some("t-one")] {
                for mode in [
                    None,
                    Some("plan"),
                    Some("workspace-write"),
                    Some("full-access"),
                    Some("auto"),
                    Some("unknown"),
                    Some(""),
                ] {
                    let member = json!({
                        "role":"reviewer", "target":{"instance":"work", "model":"one", "effort":"high"},
                        "access":access, "continue_child":child, "mode":mode
                    });
                    let pick: SavedChoice = serde_json::from_value(json!({"members":[member]})).unwrap();
                    let expected = match (access, child) {
                        (DelegateAccess::Parent, None) => {
                            matches!(mode, None | Some("plan" | "workspace-write" | "full-access" | "auto"))
                        }
                        (DelegateAccess::Parent, Some(_)) => {
                            matches!(mode, Some("plan" | "workspace-write" | "full-access" | "auto"))
                        }
                        _ => mode.is_none(),
                    };
                    assert_eq!(pick.is_valid(), expected, "{pick:?}");
                }
            }
        }
    }

    #[test]
    fn a_saved_choice_requires_every_exact_target_and_keeps_the_access_for_each_role() {
        use crate::lever::{
            MemberTarget, RoleOffer, RoleRequirement, SavedDelegates, TEAM_EXAMPLES, TeamDefinition, TeamOffer,
        };
        let mut offered = target("one", "One", DelegateStatus::Available, &[("m", &["high"])]);
        offered.access = Some(DelegateAccess::Parent);
        let targets = [offered];
        let (name, text) = TEAM_EXAMPLES[0];
        let members = TeamDefinition::read(text).unwrap().members;
        let mut catalog = SavedDelegates::default();
        catalog.roles.insert(
            "one".into(),
            members
                .iter()
                .map(|member| RoleOffer {
                    name: member.role.clone(),
                    source: None,
                    blob: None,
                    requires: RoleRequirement::None,
                    problem: None,
                })
                .collect(),
        );
        catalog.teams.push(TeamOffer {
            name: name.into(),
            source: None,
            blob: None,
            problem: None,
            members: members.clone(),
        });
        let mut picks = SavedChoice {
            team: Some(name.into()),
            team_source: None,
            team_blob: None,
            messages: false,
            members: members
                .iter()
                .map(|member| SavedMember {
                    role: member.role.clone(),
                    source: None,
                    blob: None,
                    continue_child: None,
                    mode: None,
                    access: DelegateAccess::Parent,
                    target: MemberTarget {
                        instance: "one".into(),
                        model: "m".into(),
                        effort: "high".into(),
                    },
                })
                .collect(),
        };
        for first in DelegateAccess::ALL {
            for second in DelegateAccess::ALL {
                picks.members[0].access = first;
                picks.members[1].access = second;
                let allowed = [first, second]
                    .iter()
                    .all(|access| matches!(access, DelegateAccess::Parent | DelegateAccess::FilesOnly));
                let send = SendDelegate::Saved {
                    choice: Box::new(picks.clone()),
                };
                let choice = resolve_delegate_target(&targets, &send);
                assert_eq!(choice.is_ok(), allowed);
                assert_eq!(catalog.resolve_choice(&picks, &targets).is_ok(), allowed);
                if let Ok(turn) = choice {
                    assert!(turn.is_valid());
                    assert_eq!(turn.request(), send);
                    assert_eq!(turn.has_limited_member(), first.limited() || second.limited());
                    let unnamed =
                        serde_json::from_value(json!({"instance":"one","model":"m","effort":"high","brief":"Check."}))
                            .unwrap();
                    assert_eq!(
                        turn.chosen_access(&unnamed),
                        Some(if first.exceeds(second) { second } else { first })
                    );
                    for member in &picks.members {
                        let assignment = serde_json::from_value(
                            json!({"instance":"one","model":"m","effort":"high","brief":"Check.","role":member.role}),
                        )
                        .unwrap();
                        assert_eq!(turn.chosen_access(&assignment), Some(member.access));
                    }
                }
            }
        }
        let mut pinned = picks.clone();
        for member in &mut pinned.members {
            member.access = DelegateAccess::Parent;
            member.mode = Some("plan".into());
        }
        let mut offered = targets.clone();
        offered[0].mode = Some("plan".into());
        let resolved = catalog.resolve_choice(&pinned, &offered).unwrap();
        assert_eq!(resolved.saved.as_deref(), Some(&pinned));
        offered[0].mode = Some("full-access".into());
        assert!(catalog.resolve_choice(&pinned, &offered).is_err());
        for member in &mut picks.members {
            member.access = DelegateAccess::FilesOnly;
        }
        assert!(catalog.resolve_choice(&picks, &targets).is_ok());
        let mut stale = picks.clone();
        stale.members[1].continue_child = Some("t-missing".into());
        assert!(catalog.resolve_choice(&stale, &targets).is_err());
        for field in ["instance", "model", "effort"] {
            let mut data = serde_json::to_value(&picks).unwrap();
            data["members"][1]["target"][field] = json!("other");
            let old = serde_json::from_value(data).unwrap();
            assert!(catalog.resolve_choice(&old, &targets).is_err());
        }
        picks.members[1].role = picks.members[0].role.clone();
        assert!(!picks.is_valid());
        picks.members.clear();
        assert!(!picks.is_valid());
    }

    #[test]
    fn a_saved_reviewer_reports_an_unknown_sign_in_before_comparing_access() {
        let saved: SavedDelegates = serde_json::from_value(json!({
            "roles":{"work":[{"name":"reviewer","requires":"none"}]}
        }))
        .unwrap();
        let choice: SavedChoice = serde_json::from_value(json!({"members":[{
            "role":"reviewer", "access":"parent", "mode":"plan",
            "target":{"instance":"work","model":"one","effort":"high"}
        }]}))
        .unwrap();
        let mut work = target("work", "Work", DelegateStatus::Available, &[("one", &["high"])]);
        work.access = Some(DelegateAccess::Parent);
        work.mode = Some("plan".into());
        let other = target("other", "Other", DelegateStatus::Available, &[("one", &["high"])]);
        let mut targets = [work, other];
        assert!(saved.resolve_choice(&choice, &targets).is_ok());
        targets[0].mode = Some("full-access".into());
        let changed = saved.resolve_choice(&choice, &targets).unwrap_err();
        assert!(changed.contains("access for reviewer changed"), "{changed}");
        targets[0] = target("work", "Work", DelegateStatus::SignInUnknown, &[]);
        let reason = saved.resolve_choice(&choice, &targets).unwrap_err();
        assert!(
            reason.contains("Work") && reason.contains("sign-in unknown") && reason.contains("Check harnesses"),
            "{reason}"
        );
    }

    #[test]
    fn exact_resolution_succeeds_only_for_available_listed_triples() {
        let targets = vec![
            target(
                "claude-code",
                "Claude Code",
                DelegateStatus::Available,
                &[("claude-opus-4-6", &["medium", "high"])],
            ),
            target("codex", "Codex", DelegateStatus::DelegationOff, &[("gpt-5", &["high"])]),
        ];

        let ok = resolve_delegate_target(
            &targets,
            &SendDelegate::Exact {
                access: DelegateAccess::FilesOnly,
                instance: "claude-code".into(),
                model: "claude-opus-4-6".into(),
                effort: "high".into(),
            },
        )
        .unwrap();
        assert_eq!(
            ok,
            TurnDelegate {
                saved: None,
                access: DelegateAccess::FilesOnly,
                instance: "claude-code".into(),
                name: "Claude Code".into(),
                model: "claude-opus-4-6".into(),
                effort: "high".into(),
            }
        );
        assert_eq!(ok.label(), "Claude Code · claude-opus-4-6 · high");
        assert!(ok.matches_assignment("claude-code", "claude-opus-4-6", "high"));
        assert!(!ok.matches_assignment("claude-code", "claude-opus-4-6", "medium"));

        let prefixed_name_targets = vec![target(
            "codex",
            "Codex Work",
            DelegateStatus::Available,
            &[("gpt-5.4", &["low", "high"])],
        )];
        let by_full_name = resolve_delegate_target(
            &prefixed_name_targets,
            &SendDelegate::Named {
                name: "Codex Work · gpt-5.4 · high".into(),
            },
        )
        .unwrap();
        assert_eq!(by_full_name.instance, "codex");
        assert_eq!(by_full_name.name, "Codex Work");
        assert_eq!(by_full_name.model, "gpt-5.4");
        assert_eq!(by_full_name.effort, "high");

        let overlapping_model_name_targets = vec![target(
            "claude",
            "Claude Opus",
            DelegateStatus::Available,
            &[("opus", &["low", "high"])],
        )];
        for input in ["claude opus high", "claude/opus/high", "Claude Opus · opus · high"] {
            let resolved = resolve_delegate_target(
                &overlapping_model_name_targets,
                &SendDelegate::Named { name: input.into() },
            )
            .unwrap_or_else(|e| panic!("{input} failed: {e}"));
            assert_eq!(resolved.instance, "claude", "{input}");
            assert_eq!(resolved.name, "Claude Opus", "{input}");
            assert_eq!(resolved.model, "opus", "{input}");
            assert_eq!(resolved.effort, "high", "{input}");
        }

        let competing_name_targets = vec![
            target(
                "claude",
                "Claude Opus",
                DelegateStatus::Available,
                &[("opus", &["high"])],
            ),
            target(
                "other",
                "Claude Opus High",
                DelegateStatus::Available,
                &[("gpt-5.4", &["high"])],
            ),
        ];
        let ambiguous_competing = resolve_delegate_target(
            &competing_name_targets,
            &SendDelegate::Named {
                name: "claude opus high".into(),
            },
        )
        .unwrap_err();
        assert!(ambiguous_competing.contains("ambiguous"), "{ambiguous_competing}");

        let competing_provider_model_targets = vec![
            target(
                "claude",
                "Claude Code",
                DelegateStatus::Available,
                &[("opus", &["high"])],
            ),
            target(
                "opencode",
                "OpenCode",
                DelegateStatus::Available,
                &[("claude/opus", &["high"])],
            ),
        ];
        let ambiguous_provider_model = resolve_delegate_target(
            &competing_provider_model_targets,
            &SendDelegate::Named {
                name: "claude/opus/high".into(),
            },
        )
        .unwrap_err();
        assert!(
            ambiguous_provider_model.contains("ambiguous"),
            "{ambiguous_provider_model}"
        );

        let unknown_inst = resolve_delegate_target(
            &targets,
            &SendDelegate::Exact {
                access: DelegateAccess::FilesOnly,
                instance: "ghost".into(),
                model: "claude-opus-4-6".into(),
                effort: "high".into(),
            },
        )
        .unwrap_err();
        assert!(unknown_inst.contains("ghost"), "{unknown_inst}");

        let disabled = resolve_delegate_target(
            &targets,
            &SendDelegate::Exact {
                access: DelegateAccess::FilesOnly,
                instance: "codex".into(),
                model: "gpt-5".into(),
                effort: "high".into(),
            },
        )
        .unwrap_err();
        assert!(disabled.contains(DelegateStatus::DelegationOff.label()), "{disabled}");

        let stale_model = resolve_delegate_target(
            &targets,
            &SendDelegate::Exact {
                access: DelegateAccess::FilesOnly,
                instance: "claude-code".into(),
                model: "claude-sonnet-4".into(),
                effort: "high".into(),
            },
        )
        .unwrap_err();
        assert!(stale_model.contains("claude-sonnet-4"), "{stale_model}");

        let stale_effort = resolve_delegate_target(
            &targets,
            &SendDelegate::Exact {
                access: DelegateAccess::FilesOnly,
                instance: "claude-code".into(),
                model: "claude-opus-4-6".into(),
                effort: "max".into(),
            },
        )
        .unwrap_err();
        assert!(stale_effort.contains("max"), "{stale_effort}");
    }

    #[test]
    fn a_target_picked_with_one_access_never_resolves_to_another() {
        let limits = [
            DelegateAccess::FilesOnly,
            DelegateAccess::Commands,
            DelegateAccess::CommandsWithScratch,
        ];
        let offers = (0..8).map(|bits| {
            let offered = limits.iter().enumerate().filter(|(index, _)| bits >> index & 1 == 1);
            offered.map(|(_, access)| *access).collect::<Vec<_>>()
        });
        let model = |id: &str| DelegateModel {
            id: id.into(),
            efforts: Some(vec!["high".into()]),
        };
        for (offered, top) in offers.flat_map(|offered| DelegateAccess::ALL.map(|top| (offered.clone(), top))) {
            let mut targets = vec![target("one", "One", DelegateStatus::Available, &[])];
            targets[0].access = Some(top);
            targets[0].models = vec![model("shared"), model("ordinary")];
            let limited = targets[0].read_only.as_mut().unwrap();
            limited.access.clone_from(&offered);
            limited.models = vec![model("shared"), model("limited")];
            let resolve = |access, model: &str| {
                let picked = SendDelegate::Exact {
                    access,
                    instance: "one".into(),
                    model: model.into(),
                    effort: "high".into(),
                };
                resolve_delegate_target(&targets, &picked).map(|resolved| resolved.access)
            };
            for picked in DelegateAccess::ALL {
                let expected = match picked {
                    DelegateAccess::Parent => (top == picked).then_some(picked),
                    limit => offered.contains(&limit).then_some(limit),
                };
                let case = format!("{picked:?} {top:?} {offered:?}");
                assert_eq!(resolve(picked, "shared").ok(), expected, "{case}");
                let own = if picked.limited() { "limited" } else { "ordinary" };
                assert_eq!(resolve(picked, own).ok(), expected, "{case}");
                let other = if picked.limited() { "ordinary" } else { "limited" };
                assert!(resolve(picked, other).is_err(), "{case}");
                if expected.is_none() {
                    assert_eq!(resolve(picked, "shared").unwrap_err(), ACCESS_CHANGED, "{case}");
                }
            }
            let named = SendDelegate::Named {
                name: "one/ordinary".into(),
            };
            assert_eq!(resolve_delegate_target(&targets, &named).unwrap().access, top);
        }
    }

    #[test]
    fn a_target_whose_read_only_session_is_unavailable_says_why() {
        let mut one = target("one", "One", DelegateStatus::Available, &[("m", &["high"])]);
        one.access = Some(DelegateAccess::Parent);
        let limited = one.read_only.as_mut().unwrap();
        limited.status = DelegateStatus::UnsupportedVersion;
        limited.detail = Some("Update it first.".into());
        let pick = |access| SendDelegate::Exact {
            access,
            instance: "one".into(),
            model: "m".into(),
            effort: "high".into(),
        };
        let targets = [one];
        assert!(resolve_delegate_target(&targets, &pick(DelegateAccess::Parent)).is_ok());
        for access in DelegateAccess::ALL.into_iter().filter(|access| access.limited()) {
            let refusal = resolve_delegate_target(&targets, &pick(access)).unwrap_err();
            assert!(refusal.ends_with("Update it first."), "{refusal}");
        }
    }

    #[test]
    fn one_access_exceeds_another_by_what_it_lets_a_delegate_do() {
        use DelegateAccess::{Commands, CommandsWithScratch, FilesOnly, Parent};
        let order = [FilesOnly, Commands, CommandsWithScratch, Parent];
        for (one, high) in order.iter().enumerate() {
            for (other, low) in order.iter().enumerate() {
                assert_eq!(high.exceeds(*low), one > other, "{high:?} {low:?}");
            }
        }
        for access in DelegateAccess::ALL {
            assert_eq!(
                access.runs_commands(),
                access.limited() && access.exceeds(FilesOnly),
                "{access:?}"
            );
        }
    }

    #[test]
    fn a_target_names_its_access_and_none_is_read_into_one_that_does_not() {
        let part = json!({"instance":"one","model":"one","effort":"one"});
        let with = |field: &str, value: serde_json::Value| {
            let mut target = part.clone();
            target[field] = value;
            target
        };
        let send = |target: &serde_json::Value| {
            let mut target = target.clone();
            target["kind"] = json!("exact");
            serde_json::from_value::<SendDelegate>(target)
        };
        for access in DelegateAccess::ALL {
            let target = with("access", json!(access.id()));
            let turn: TurnDelegate = serde_json::from_value(target.clone()).unwrap();
            assert_eq!(turn.access, access);
            assert_eq!(serde_json::to_value(&turn).unwrap(), target);
            assert!(matches!(send(&target), Ok(SendDelegate::Exact { access: read, .. }) if read == access));
        }
        for target in [
            part.clone(),
            with("tools", json!("commands")),
            with("access", json!("read-only")),
            with("access", json!(null)),
        ] {
            assert!(
                serde_json::from_value::<TurnDelegate>(target.clone()).is_err(),
                "{target}"
            );
            assert!(send(&target).is_err(), "{target}");
        }
    }

    #[test]
    fn every_unavailable_status_refuses_with_its_reason() {
        let statuses = [
            DelegateStatus::DelegationOff,
            DelegateStatus::ProjectRestricted,
            DelegateStatus::ProjectUnavailable,
            DelegateStatus::SettingsError,
            DelegateStatus::Off,
            DelegateStatus::NotInstalled,
            DelegateStatus::UnsupportedVersion,
            DelegateStatus::Locked,
            DelegateStatus::CheckingSignIn,
            DelegateStatus::SignInUnknown,
            DelegateStatus::NotSignedIn,
            DelegateStatus::CatalogUnknown,
            DelegateStatus::NoModelSelection,
            DelegateStatus::NoModels,
            DelegateStatus::IncompatibleAccess,
            DelegateStatus::UnsupportedSettings,
            DelegateStatus::Unverified,
        ];
        for status in statuses {
            let targets = vec![target("rev", "Reviewer", status, &[("m", &["high"])])];
            for req in [
                SendDelegate::Exact {
                    access: DelegateAccess::FilesOnly,
                    instance: "rev".into(),
                    model: "m".into(),
                    effort: "high".into(),
                },
                SendDelegate::Named { name: "rev".into() },
                SendDelegate::Named {
                    name: "rev/m/high".into(),
                },
            ] {
                let err = resolve_delegate_target(&targets, &req).unwrap_err();
                assert!(err.contains(status.label()), "status {status:?} req {req:?}: {err}");
                let mut detailed = targets.clone();
                detailed[0].detail = Some("Read-only delegates need version 2 or newer.".into());
                let err = resolve_delegate_target(&detailed, &req).unwrap_err();
                assert!(
                    err.contains("Read-only delegates need version 2 or newer") && !err.contains(".."),
                    "{err}"
                );
            }
        }
    }

    #[test]
    fn named_resolution_handles_slash_models_ambiguity_and_file_references() {
        let targets = vec![
            target(
                "opencode",
                "OpenCode",
                DelegateStatus::Available,
                &[("anthropic/claude-opus-4-6", &["high"])],
            ),
            target(
                "claude-a",
                "Claude Code",
                DelegateStatus::Available,
                &[("opus", &["medium", "high"])],
            ),
            target(
                "claude-b",
                "Claude Code",
                DelegateStatus::Available,
                &[("opus", &["high"])],
            ),
        ];

        let slash_model = resolve_delegate_target(
            &targets,
            &SendDelegate::Named {
                name: "@opencode/anthropic/claude-opus-4-6/high".into(),
            },
        )
        .unwrap();
        assert_eq!(slash_model.instance, "opencode");
        assert_eq!(slash_model.model, "anthropic/claude-opus-4-6");
        assert_eq!(slash_model.effort, "high");

        let unique_inst = resolve_delegate_target(
            &targets,
            &SendDelegate::Named {
                name: "opencode".into(),
            },
        )
        .unwrap();
        assert_eq!(unique_inst, slash_model);

        let ambiguous_name = resolve_delegate_target(
            &targets,
            &SendDelegate::Named {
                name: "Claude Code".into(),
            },
        )
        .unwrap_err();
        assert!(ambiguous_name.contains("ambiguous"), "{ambiguous_name}");
        assert!(ambiguous_name.contains("claude-a"), "{ambiguous_name}");
        assert!(ambiguous_name.contains("claude-b"), "{ambiguous_name}");

        let ambiguous_efforts = resolve_delegate_target(
            &targets,
            &SendDelegate::Named {
                name: "claude-a/opus".into(),
            },
        )
        .unwrap_err();
        assert!(ambiguous_efforts.contains("ambiguous"), "{ambiguous_efforts}");
        assert!(ambiguous_efforts.contains("medium"), "{ambiguous_efforts}");
        assert!(ambiguous_efforts.contains("high"), "{ambiguous_efforts}");

        let file_ref = resolve_delegate_target(
            &targets,
            &SendDelegate::Named {
                name: r#"@"/tmp/src/main.rs""#.into(),
            },
        )
        .unwrap_err();
        assert!(file_ref.contains("file reference"), "{file_ref}");

        let unicode_no_panic = resolve_delegate_target(
            &targets,
            &SendDelegate::Named {
                name: "İ/ß/Ö".into()
            },
        );
        assert!(unicode_no_panic.is_err());
    }

    #[test]
    fn wire_frames_roundtrip_delegate_and_stay_backwards_compatible() {
        let delegate = TurnDelegate {
            saved: None,
            access: DelegateAccess::FilesOnly,
            instance: "claude-code".into(),
            name: "Claude Code".into(),
            model: "claude-opus-4-6".into(),
            effort: "high".into(),
        };
        let send: ClientRequest = serde_json::from_value(json!({
            "op": "send",
            "thread": "t-1",
            "text": "Review @\"src/lib.rs\"",
            "delegate": {"kind": "exact", "access": "parent", "instance": "claude-code", "model": "claude-opus-4-6", "effort": "high"}
        }))
        .unwrap();
        let encoded = serde_json::to_value(&send).unwrap();
        assert_eq!(serde_json::from_value::<ClientRequest>(encoded).unwrap(), send);

        let targets: ClientRequest =
            serde_json::from_value(json!({"op": "delegate-targets", "thread": "t-1"})).unwrap();
        assert!(matches!(
            targets,
            ClientRequest::DelegateTargets {
                thread: Some(ref t),
                cwd: None,
                ..
            } if t == "t-1"
        ));

        let msg: Event = serde_json::from_value(json!({
            "event": "message",
            "thread": "t-1",
            "turn": 1,
            "text": "Check this",
            "delegate": delegate,
        }))
        .unwrap();
        let Event::Message {
            delegate: parsed_delegate,
            ..
        } = msg
        else {
            panic!("expected message event");
        };
        assert_eq!(parsed_delegate, Some(delegate.clone()));

        let turn: TurnWire = serde_json::from_value(json!({
            "turn": 1,
            "message": "Check @\"src/lib.rs\"",
            "delegate": delegate,
        }))
        .unwrap();
        assert_eq!(turn.delegate, Some(delegate.clone()));

        let queued: QueuedWire = serde_json::from_value(json!({
            "queued": "q-1",
            "text": "Later",
            "state": "queued",
            "delegate": delegate,
        }))
        .unwrap();
        assert_eq!(queued.delegate, Some(delegate));
    }
}
