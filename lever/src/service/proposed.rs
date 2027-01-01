use crate::project::copies::launch_start;
use crowbar_protocol::lever::{CopyStart, DelegateAccess, LaunchCopy, ProjectCopy, TurnDelegate, mode_can_write};

pub(super) struct ReviewedChoices {
    pub(super) current: Option<(u64, Box<TurnDelegate>)>,
    pub(super) pending: super::journal::PendingChoices,
    pub(super) ordinary: Vec<(String, crate::store::RefusedLimit)>,
    pub(super) replaced: std::collections::BTreeSet<String>,
    pub(super) retries: std::collections::BTreeMap<String, String>,
}

pub(super) struct OfferedPlacement {
    pub(super) members: Vec<Proposed>,
    pub(super) retries: std::collections::BTreeMap<usize, String>,
    pub(super) replaces: Vec<String>,
}

pub(super) struct AllowedWork {
    pub(super) choices: Box<ReviewedChoices>,
    pub(super) inherited_goal: bool,
    pub(super) goal: Option<crowbar_protocol::lever::GoalWork>,
    pub(super) text: String,
    pub(super) definition_blobs: Vec<Option<String>>,
    pub(super) shown: OfferedPlacement,
    pub(super) elsewhere: Option<OfferedPlacement>,
    pub(super) system_copy: Option<OfferedPlacement>,
}

pub(super) struct RoleCall {
    pub(super) arguments: serde_json::Value,
    pub(super) meta: Option<String>,
    pub(super) work: Option<AllowedWork>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Folder,
    SystemCopy,
    Copy {
        of: String,
        options: Box<LaunchCopy>,
        why: Option<String>,
    },
    Own(Box<ProjectCopy>),
}

impl Place {
    pub(super) fn separate(&self) -> bool {
        !matches!(self, Self::Folder)
    }

    pub(super) fn line(&self, folder: &str, others_separate: bool, waits: bool) -> String {
        match self {
            Self::SystemCopy => crowbar_protocol::lever::TaskSystemCopy::PLACEMENT.to_owned(),
            Self::Folder if !others_separate => folder.to_owned(),
            Self::Folder => format!("Works in {folder}, shared with this thread"),
            Self::Copy { of, options, why } => {
                let when = if waits {
                    "made when it starts, from"
                } else {
                    "made from"
                };
                let start = launch_start(options).unwrap_or_default();
                let mut lines = vec![format!("Works in its own copy of {of}, {when} {}", made_from(&start))];
                lines.extend(options.branch.as_ref().map(|name| format!("Branch: {name}")));
                if !options.exclude.is_empty() {
                    lines.push(format!("Left out: {}", options.exclude.join(", ")));
                }
                lines.extend(
                    options
                        .compare_with
                        .as_ref()
                        .map(|id| format!("Compared with: commit {id}")),
                );
                lines.extend(why.clone());
                lines.join("\n")
            }
            Self::Own(copy) => format!("Continues in its own copy {}", copy.working.path),
        }
    }
}

pub(super) fn made_from(start: &CopyStart) -> String {
    match start {
        CopyStart::Current => "its current files, with uncommitted and untracked work".into(),
        CopyStart::Revision(id) if id == "HEAD" => "its last commit".into(),
        CopyStart::Revision(id) => format!("commit {id}"),
        CopyStart::Branch(name) => format!("branch {name}"),
        CopyStart::RemoteDefault => "the default branch of origin, as last fetched".into(),
        CopyStart::RecoveryPoint(point) => format!("the files saved before turn {} in {}", point.turn, point.thread),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Given {
    Parent(String),
    Limited(DelegateAccess, Option<&'static str>),
}

impl Given {
    pub(super) fn access(&self) -> DelegateAccess {
        match self {
            Self::Parent(_) => DelegateAccess::Parent,
            Self::Limited(access, _) => *access,
        }
    }

    pub(super) fn writes(&self) -> bool {
        matches!(self, Self::Parent(mode) if mode_can_write(mode))
    }

    pub(super) fn chosen_access(&self, place: &Place) -> DelegateAccess {
        match place {
            Place::SystemCopy => DelegateAccess::Parent,
            _ => self.access(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Proposed {
    Start {
        given: Given,
        chosen: Option<DelegateAccess>,
        less: Option<&'static str>,
        place: Place,
    },
    Refused {
        access: DelegateAccess,
        reason: String,
        unavailable: bool,
    },
}

impl Proposed {
    pub(super) fn refuse_after(&mut self, after: &[u32], earlier: &[Self]) {
        let Self::Start { given, place, .. } = self else { return };
        let refused = after
            .iter()
            .find_map(|&position| match earlier.get((position as usize).checked_sub(1)?)? {
                Self::Refused { unavailable, .. } => Some((position, *unavailable)),
                Self::Start { .. } => None,
            });
        if let Some((position, unavailable)) = refused {
            *self = Self::Refused {
                access: given.chosen_access(place),
                reason: format!("It waits for assignment {position}, which can’t start."),
                unavailable,
            };
        }
    }

    pub(super) fn place(&self) -> Option<&Place> {
        match self {
            Self::Start { place, .. } => Some(place),
            Self::Refused { .. } => None,
        }
    }

    pub(super) fn writes_in(&self) -> Option<&Place> {
        match self {
            Self::Start { given, place, .. } if given.writes() => Some(place),
            _ => None,
        }
    }

    pub(super) fn shares_the_folder(&self) -> bool {
        self.writes_in() == Some(&Place::Folder)
    }

    pub(super) fn moved_to(&mut self, to: Place) {
        if let Self::Start { place, .. } = self {
            *place = to;
        }
    }

    pub(super) fn own_copy(&self) -> Option<&ProjectCopy> {
        match self.place()? {
            Place::Own(copy) => Some(copy),
            _ => None,
        }
    }

    pub(super) fn why(&self) -> Option<&'static str> {
        match self {
            Self::Start {
                given: Given::Limited(_, why),
                ..
            } if why.is_some() => *why,
            Self::Start { less, .. } => *less,
            Self::Refused { .. } => None,
        }
    }

    pub(super) fn needs_the_person(&self, parent_acts_freely: bool) -> bool {
        let Self::Start {
            given, chosen, place, ..
        } = self
        else {
            return false;
        };
        let (less_than_expected, acts) = match given {
            Given::Parent(_) => (false, true),
            Given::Limited(access, why) => (why.is_some(), access.runs_commands()),
        };
        chosen.is_some() || less_than_expected || (acts || *place == Place::SystemCopy) && !parent_acts_freely
    }
}

#[cfg(test)]
mod tests {
    use super::{Given, Place, Proposed};
    use crowbar_protocol::lever::DelegateAccess;

    fn starts() -> Proposed {
        Proposed::Start {
            given: Given::Limited(DelegateAccess::Commands, None),
            chosen: None,
            less: None,
            place: Place::Folder,
        }
    }

    fn refused(unavailable: bool) -> Proposed {
        Proposed::Refused {
            access: DelegateAccess::Parent,
            reason: "No.".into(),
            unavailable,
        }
    }

    #[test]
    fn an_assignment_is_refused_exactly_when_something_it_comes_after_is() {
        let orders: [&[&[u32]]; 3] = [&[&[]], &[&[], &[1]], &[&[], &[1], &[2], &[1, 2]]];
        let kinds = [starts, || refused(false), || refused(true)];
        for case in 0..27 {
            for second in orders[1] {
                for third in orders[2] {
                    let after = [orders[0][0], second, third];
                    let mut members = [0, 1, 2].map(|index| kinds[case / 3usize.pow(index) % 3]());
                    let own = members.clone();
                    let mut held: Vec<bool> = Vec::new();
                    for index in 0..3 {
                        let before = |n: &u32| *n as usize - 1;
                        let behind = after[index].iter().map(before).find(|&n| held[n]);
                        let (earlier, rest) = members.split_at_mut(index);
                        rest[0].refuse_after(after[index], earlier);
                        let itself = matches!(own[index], Proposed::Refused { .. });
                        held.push(itself || behind.is_some());
                        match (&members[index], behind) {
                            (Proposed::Start { .. }, None) => assert!(!itself),
                            (now, _) if itself => assert_eq!(*now, own[index]),
                            (
                                Proposed::Refused {
                                    access,
                                    reason,
                                    unavailable,
                                },
                                Some(first),
                            ) => {
                                assert_eq!(*access, DelegateAccess::Commands);
                                let position = first + 1;
                                assert_eq!(
                                    *reason,
                                    format!("It waits for assignment {position}, which can’t start.")
                                );
                                let cause = matches!(members[first], Proposed::Refused { unavailable: true, .. });
                                assert_eq!(*unavailable, cause);
                            }
                            (now, behind) => panic!("{after:?} {own:?} {now:?} {behind:?}"),
                        }
                    }
                }
            }
        }
    }
}
