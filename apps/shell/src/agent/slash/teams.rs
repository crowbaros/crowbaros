use super::{AgentState, Item, Menu, MenuKind, Run, Take, Wants, narrowed};
use crowbar_protocol::lever::{
    DelegateAccess, DelegateModel, DelegateStatus, DelegateTarget, MemberTarget, RoleOffer, SavedChoice,
    SavedDelegates, SavedMember, TeamMember, TeamOffer, Teammate, full_mode_name, mode_description, same_access,
};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TeamStep {
    Manage {
        query: String,
        current: Option<Box<SavedChoice>>,
    },
    Choose {
        team: Option<Box<TeamOffer>>,
        role: String,
        index: usize,
        picked: Vec<SavedMember>,
    },
}

fn item(id: String, label: String, detail: String, tag: &str, take: Take) -> Item {
    Item {
        id,
        label,
        detail,
        tag: (!tag.is_empty()).then(|| tag.into()),
        current: false,
        refusal: matches!(take, Take::Refuse(_)).then(|| "Unavailable".into()),
        explanation: None,
        access_mismatch: None,
        take,
    }
}

fn step(next: TeamStep) -> Take {
    Take::Run(Run::TeamStep(Box::new(next)))
}

fn choose_team(team: &TeamOffer, state: &AgentState) -> (Item, String) {
    let roles = team
        .members
        .iter()
        .map(|m| m.role.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let reason = team.problem.clone().or_else(|| {
        state
            .delegate_capacity()
            .filter(|cap| cap.available < team.members.len())
            .map(|_| {
                format!(
                    "{} needs {} free places. Wait for another task to finish.",
                    team.name,
                    team.members.len()
                )
            })
    });
    let take = match (reason, team.members.first()) {
        (Some(reason), _) => Take::Refuse(reason),
        (None, Some(first)) => step(TeamStep::Choose {
            team: Some(Box::new(team.clone())),
            role: first.role.clone(),
            index: 0,
            picked: Vec::new(),
        }),
        (None, None) => Take::Refuse("Give this team a member in Lever Settings.".into()),
    };
    let mut row = item(format!("team:{}", team.name), team.name.clone(), roles, "Team", take);
    row.explanation = Some(team.source_label());
    (row, team.name.clone())
}

fn pick(prefix: &str, choice: SavedChoice, state: &AgentState) -> Take {
    let Some(saved) = state.saved_delegates() else {
        return Take::Unavailable;
    };
    match saved.resolve_choice(&choice, state.delegate_targets()) {
        Ok(delegate) => Take::Run(Run::PickDelegate {
            prefix: prefix.into(),
            delegate,
        }),
        Err(reason) => Take::Refuse(reason),
    }
}

fn member_access(
    state: &AgentState,
    instance: &str,
    access: DelegateAccess,
    mode: Option<&str>,
) -> (String, String, Option<DelegateAccess>) {
    let target = state
        .delegate_targets()
        .iter()
        .find(|target| target.instance == instance && target.access == Some(access));
    if let Some(mode) = mode
        && target
            .and_then(|target| target.mode.as_deref())
            .is_none_or(|offered| !same_access(mode, offered))
    {
        return (full_mode_name(mode), mode_description(mode), None);
    }
    match target {
        Some(target) => super::delegate_access(target, access, state),
        None => (access.label().into(), access.description().into(), None),
    }
}

fn returning(prefix: &str, saved: &SavedDelegates, member: &Teammate, state: &AgentState) -> (Item, String) {
    let role = saved.role(&member.target.instance, &member.role);
    let choice = SavedChoice {
        team: None,
        team_source: None,
        team_blob: None,
        messages: member.messages,
        members: vec![SavedMember {
            role: member.role.clone(),
            target: member.target.clone(),
            access: member.access,
            mode: member.mode.clone(),
            source: role.and_then(|role| role.source.as_ref()).map(|s| s.selected.clone()),
            blob: role.and_then(|role| role.blob.clone()),
            continue_child: Some(member.child.clone()),
        }],
    };
    let label = member
        .team
        .as_ref()
        .map_or_else(|| member.role.clone(), |team| format!("{} · {team}", member.role));
    let (shown, allows, access_mismatch) =
        member_access(state, &member.target.instance, member.access, member.mode.as_deref());
    let mut detail = format!("{} · {}", member.target.model, member.target.effort);
    if member.mode.is_some() {
        detail.insert_str(0, &format!("{shown} · "));
    }
    if member.messages {
        detail.push_str(" · Messages on");
    }
    let mut row = item(
        format!("return:{}", member.child),
        label.clone(),
        detail,
        "Return",
        pick(prefix, choice, state),
    );
    row.access_mismatch = access_mismatch.filter(|_| member.mode.is_some());
    row.explanation = Some(format!(
        "Resume {} · {shown} · {allows} · {}",
        member.target.instance, member.task
    ));
    (row, format!("return {label}"))
}

pub(super) fn add_choices(items: &mut Vec<Item>, prefix: &str, query: &str, state: &AgentState) {
    let Some(saved) = state.saved_delegates() else { return };
    let names = saved
        .roles
        .values()
        .flatten()
        .map(|role| role.name.as_str())
        .collect::<BTreeSet<_>>();
    let mut choices = Vec::new();
    for name in names {
        let member = TeamMember {
            role: name.into(),
            target: None,
        };
        let take = match saved.member_problem(&member, state.delegate_targets()) {
            Some(reason) => Take::Refuse(reason),
            None => step(TeamStep::Choose {
                team: None,
                role: name.into(),
                index: 0,
                picked: Vec::new(),
            }),
        };
        let sources = saved
            .roles
            .values()
            .flatten()
            .filter(|role| role.name == name)
            .map(RoleOffer::source_label)
            .collect::<BTreeSet<_>>();
        let source = if sources.len() == 1 {
            sources.into_iter().next().unwrap_or_default()
        } else {
            "Varies by harness".into()
        };
        choices.push((
            item(format!("role:{name}"), name.into(), source, "Role", take),
            name.into(),
        ));
    }
    choices.extend(saved.teams.iter().map(|team| choose_team(team, state)));
    choices.extend(
        saved
            .members
            .iter()
            .map(|member| returning(prefix, saved, member, state)),
    );
    let mut matched = narrowed(choices, query, false);
    if !query.is_empty()
        && matched
            .iter()
            .filter(|row| row.label.eq_ignore_ascii_case(query))
            .count()
            > 1
    {
        let reason = "Choose a role, team or returning teammate with the arrow keys.";
        items.push(item(
            "target:ambiguous".into(),
            "More than one match".into(),
            reason.into(),
            "",
            Take::Refuse(reason.into()),
        ));
    }
    items.append(&mut matched);
}

impl TeamStep {
    pub(crate) fn menu(&self, prefix: &str, state: &AgentState) -> Menu {
        let mut menu = Menu::of(MenuKind::Targets, "Choose a team");
        if let Some(saved) = state.saved_delegates() {
            match self {
                Self::Manage { query, current } => manage(&mut menu, prefix, query, current.as_deref(), state, saved),
                Self::Choose {
                    team,
                    role,
                    index,
                    picked,
                } => {
                    let member = MemberMenu {
                        prefix,
                        team: team.as_deref(),
                        role,
                        index: *index,
                        picked,
                        saved,
                        state,
                    };
                    member.fill(&mut menu);
                }
            }
        } else if let Some(reason) = state.delegate_targets_error() {
            menu.note = Some(reason.to_owned());
        } else if state.delegate_targets_known() || !state.connected() {
            menu.note = Some("Saved roles and teams are unavailable here.".into());
        } else {
            menu.note = Some("Checking available targets…".into());
            menu.wants = Some(Wants::DelegateTargets);
            return menu;
        }
        if matches!(self, Self::Manage { .. }) {
            menu.items.push(item(
                "team-action:settings".into(),
                "Edit saved teams…".into(),
                "Lever Settings · Threads".into(),
                "",
                Take::Run(Run::TeamSettings),
            ));
        }
        menu.items.push(item(
            "team-action:back".into(),
            "Back".into(),
            "Keep the draft".into(),
            "Esc",
            Take::Run(Run::TeamBack),
        ));
        menu
    }
}

fn manage(
    menu: &mut Menu,
    prefix: &str,
    query: &str,
    current: Option<&SavedChoice>,
    state: &AgentState,
    saved: &SavedDelegates,
) {
    if let Some(choice) = current {
        menu.title = Some(choice.label());
        if let Err(reason) = saved.resolve_choice(choice, state.delegate_targets()) {
            menu.note = Some(reason);
        } else {
            let team = saved.teams.iter().find(|t| Some(&t.name) == choice.team.as_ref());
            for (index, member) in choice.members.iter().enumerate() {
                let (shown, allows, access_mismatch) =
                    member_access(state, &member.target.instance, member.access, member.mode.as_deref());
                let mut row = item(
                    format!("member:{}", member.role),
                    format!("{} · {}", member.role, member.target.model),
                    format!("{} · {shown}", member.target.effort),
                    "Change",
                    step(TeamStep::Choose {
                        team: team.cloned().map(Box::new),
                        role: member.role.clone(),
                        index,
                        picked: choice.members.clone(),
                    }),
                );
                row.access_mismatch = access_mismatch;
                row.explanation = Some(format!(
                    "{} · {} · {} · {allows}",
                    member.target.instance, member.target.model, row.detail
                ));
                menu.items.push(row);
            }
        }
        let what = if choice.team.is_some() { "team" } else { "role" };
        menu.items.push(item(
            "team-action:remove".into(),
            format!("Remove {what}"),
            "From this message".into(),
            "",
            Take::Run(Run::RemoveTeam),
        ));
    }
    let mut entries = saved
        .teams
        .iter()
        .map(|team| choose_team(team, state))
        .collect::<Vec<_>>();
    entries.extend(
        saved
            .members
            .iter()
            .map(|member| returning(prefix, saved, member, state)),
    );
    let rows = narrowed(entries, query, false);
    if rows.is_empty() && !query.is_empty() {
        menu.note = Some("No matching team or teammate.".into());
    }
    menu.items.extend(rows);
}

struct MemberMenu<'a> {
    prefix: &'a str,
    team: Option<&'a TeamOffer>,
    role: &'a str,
    index: usize,
    picked: &'a [SavedMember],
    saved: &'a SavedDelegates,
    state: &'a AgentState,
}

impl MemberMenu<'_> {
    fn fill(&self, menu: &mut Menu) {
        menu.title = Some(match self.team {
            Some(team) => format!(
                "Choose a Model · {}\n{} · {} of {}",
                self.role,
                team.name,
                self.index + 1,
                team.members.len()
            ),
            None => format!("Choose a Model · {}", self.role),
        });
        if self.team.is_some_and(|team| !self.saved.teams.contains(team)) {
            menu.note = Some("The team changed. Go back and choose it again.".into());
            return;
        }
        for target in self.state.delegate_targets() {
            if let Some(access) = target.access.filter(|_| target.status == DelegateStatus::Available) {
                self.offer(menu, target, access, &target.models);
            }
            if let Some(reader) = target
                .read_only
                .as_ref()
                .filter(|reader| reader.status == DelegateStatus::Available)
            {
                for &access in &reader.access {
                    if Some(access) != target.access || target.status != DelegateStatus::Available {
                        self.offer(menu, target, access, &reader.models);
                    }
                }
            }
        }
        if menu.items.is_empty() {
            menu.note = Some("No Model can take this role here. Go back to choose another.".into());
        }
    }

    fn offer(&self, menu: &mut Menu, offered: &DelegateTarget, access: DelegateAccess, models: &[DelegateModel]) {
        let instance = offered.instance.as_str();
        let Some(role) = self.saved.role(instance, self.role) else {
            return;
        };
        let (shown, allows, access_mismatch) = member_access(self.state, instance, access, None);
        let display = super::delegate_name(offered, self.state.delegate_targets());
        let pinned = self.team.and_then(|team| team.members.get(self.index)?.target.as_ref());
        for model in models {
            for effort in model.efforts.iter().flatten() {
                if pinned.is_some_and(|target| !target.matches(instance, &model.id, effort)) {
                    continue;
                }
                let target = MemberTarget {
                    instance: instance.into(),
                    model: model.id.clone(),
                    effort: effort.clone(),
                };
                if self
                    .saved
                    .check_role(self.role, &target, access, None, self.state.delegate_targets())
                    .is_err()
                {
                    continue;
                }
                let member = SavedMember {
                    role: self.role.into(),
                    source: role.source.as_ref().map(|source| source.selected.clone()),
                    blob: role.blob.clone(),
                    target,
                    access,
                    mode: offered.mode.as_ref().filter(|_| !access.limited()).cloned(),
                    continue_child: None,
                };
                let id = format!("pick:{}:{instance}:{}:{effort}:{}", self.role, model.id, access.id());
                let label = format!("{display} · {}", model.id);
                let tag = self.state.effort_label(None, effort);
                let mut row = item(id, label, shown.clone(), &tag, self.take(&member));
                row.access_mismatch = access_mismatch;
                row.current = self.picked.get(self.index) == Some(&member);
                row.explanation = Some(format!("{shown} · {allows} · {}", role.details()));
                menu.items.push(row);
            }
        }
    }

    fn take(&self, member: &SavedMember) -> Take {
        let mut members = self.picked.to_vec();
        if let Some(slot) = members.get_mut(self.index) {
            *slot = member.clone();
        } else {
            members.push(member.clone());
        }
        if let Some(team) = self.team
            && let Some(next) = team.members.get(members.len())
        {
            return step(TeamStep::Choose {
                team: Some(Box::new(team.clone())),
                role: next.role.clone(),
                index: members.len(),
                picked: members,
            });
        }
        let selection = SavedChoice {
            team: self.team.map(|team| team.name.clone()),
            team_source: self
                .team
                .and_then(|team| team.source.as_ref())
                .map(|source| source.selected.clone()),
            team_blob: self.team.and_then(|team| team.blob.clone()),
            messages: false,
            members,
        };
        pick(self.prefix, selection, self.state)
    }
}
