use crowbar_protocol::lever::DelegateAccess;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Given {
    Parent(String),
    Limited(DelegateAccess, Option<&'static str>),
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
