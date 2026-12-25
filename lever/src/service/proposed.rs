use crowbar_protocol::lever::DelegateAccess;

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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Proposed {
    Start {
        given: Given,
        chosen: Option<DelegateAccess>,
        less: Option<&'static str>,
    },
    Refused {
        access: DelegateAccess,
        reason: String,
        unavailable: bool,
    },
}

impl Proposed {
    pub(super) fn refuse_after(&mut self, after: &[u32], earlier: &[Self]) {
        let Self::Start { given, .. } = self else { return };
        let refused = after
            .iter()
            .find_map(|&position| match earlier.get((position as usize).checked_sub(1)?)? {
                Self::Refused { unavailable, .. } => Some((position, *unavailable)),
                Self::Start { .. } => None,
            });
        if let Some((position, unavailable)) = refused {
            *self = Self::Refused {
                access: given.access(),
                reason: format!("It waits for assignment {position}, which can’t start."),
                unavailable,
            };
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
        let Self::Start { given, chosen, .. } = self else {
            return false;
        };
        let (less_than_expected, acts) = match given {
            Given::Parent(_) => (false, true),
            Given::Limited(access, why) => (why.is_some(), access.runs_commands()),
        };
        chosen.is_some() || less_than_expected || acts && !parent_acts_freely
    }
}

#[cfg(test)]
mod tests {
    use super::{Given, Proposed};
    use crowbar_protocol::lever::DelegateAccess;

    fn starts() -> Proposed {
        Proposed::Start {
            given: Given::Limited(DelegateAccess::Commands, None),
            chosen: None,
            less: None,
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
