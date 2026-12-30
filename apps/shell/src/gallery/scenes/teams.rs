use super::{AgentIntent, Then};
use crate::agent::slash::Run;
use crowbar_protocol::lever::{
    DelegateAccess, DelegateTarget, MemberTarget, ROLE_EXAMPLES, ReadOnlyTarget, RoleOffer, RoleRequirement,
    SavedChoice, SavedDelegates, SavedMember, SendDelegate, TEAM_EXAMPLES, TeamDefinition, TeamOffer, Teammate,
    resolve_delegate_target,
};

pub(super) fn readers(targets: &mut [DelegateTarget]) {
    for target in targets {
        if let Some(access) = target.access.filter(|access| access.limited()) {
            target.read_only = Some(ReadOnlyTarget {
                status: target.status,
                detail: None,
                access: vec![access],
                messages: true,
                models: target.models.clone(),
            });
        }
    }
}

fn model(target: &DelegateTarget) -> MemberTarget {
    MemberTarget {
        instance: target.instance.clone(),
        model: target.models[0].id.clone(),
        effort: "high".into(),
    }
}

pub(super) fn saved(targets: &[DelegateTarget]) -> Box<SavedDelegates> {
    let roles = ROLE_EXAMPLES
        .iter()
        .map(|&(name, text)| RoleOffer {
            name: name.into(),
            source: None,
            blob: None,
            requires: RoleRequirement::read(text).unwrap_or_default(),
            problem: None,
        })
        .collect::<Vec<_>>();
    let teams = TEAM_EXAMPLES
        .iter()
        .filter_map(|&(name, text)| {
            Some(TeamOffer {
                name: name.into(),
                source: None,
                blob: None,
                members: TeamDefinition::read(text).ok()?.members,
                problem: None,
            })
        })
        .collect();
    Box::new(SavedDelegates {
        revision: None,
        roles: targets
            .iter()
            .map(|target| (target.instance.clone(), roles.clone()))
            .collect(),
        teams,
        members: vec![Teammate {
            team: Some("second-look".into()),
            role: "reviewer".into(),
            task: "first".into(),
            messages: true,
            mode: None,
            child: "t-first".into(),
            target: model(&targets[1]),
            access: DelegateAccess::Commands,
        }],
    })
}

pub(super) fn manage(targets: &[DelegateTarget]) -> Vec<Then> {
    let members = ["researcher", "reviewer"]
        .into_iter()
        .zip(targets)
        .map(|(role, target)| SavedMember {
            role: role.into(),
            source: None,
            blob: None,
            access: target.access.unwrap_or(DelegateAccess::Parent),
            target: model(target),
            continue_child: None,
            mode: target
                .mode
                .as_ref()
                .filter(|_| target.access == Some(DelegateAccess::Parent))
                .cloned(),
        })
        .collect();
    let request = SendDelegate::Saved {
        choice: Box::new(SavedChoice {
            team: Some("second-look".into()),
            team_source: None,
            team_blob: None,
            messages: false,
            members,
        }),
    };
    let Ok(delegate) = resolve_delegate_target(targets, &request) else {
        return Vec::new();
    };
    vec![
        Then::Intent(AgentIntent::Pick(Run::PickDelegate {
            prefix: "Check the retry tests".into(),
            delegate,
        })),
        Then::Intent(AgentIntent::Pick(Run::ManageTeam(String::new()))),
    ]
}
