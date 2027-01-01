use crate::store::AssignedTurn;

#[cfg(kani)]
mod proofs;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Authority {
    Attached,
    Independent,
}

#[cfg_attr(kani, derive(kani::Arbitrary))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Check {
    pub(super) generation: u64,
    pub(super) run: Option<(u64, u64)>,
}

#[cfg_attr(kani, derive(kani::Arbitrary))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum State {
    Pending,
    Checking(Check),
    Claiming(Check),
    Unsent(u64),
    Preparing(Check),
    Writing(Check),
    Attempted(Check),
    Recording(Check),
    Sent,
    Ended,
}

#[cfg_attr(kani, derive(kani::Arbitrary))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Event {
    Start(Check),
    CheckBlocked(u64),
    Checked(Check),
    Claimed(Check, Option<u64>),
    Prepared(Check),
    Intent(Check),
    Called(Check),
    Receipt(Check, bool),
    Resume(u64),
    Stop(u64),
}

#[cfg_attr(kani, derive(kani::Arbitrary))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Facts {
    Current,
    Paused,
    Busy,
    Recheck,
    Storage,
    Withdrawn,
    Missing,
    TimedOut,
    Moved,
    Stopping,
    Stopped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Effect {
    Ignore,
    CheckFolder,
    Claim,
    StartSession,
    Defer(Facts),
    Refuse(Facts),
    Stop,
    Prepare,
    SaveIntent,
    Send,
    SaveReceipt,
    RetryReceipt,
    Finish,
}

pub(super) fn decide(state: State, event: Event, facts: Facts) -> (State, Effect) {
    use Effect::*;
    use Event::*;
    use State::*;
    let blocked = |turn: Option<u64>| match facts {
        Facts::Stopped => (Ended, Effect::Stop),
        Facts::Paused | Facts::Busy | Facts::Recheck | Facts::Storage | Facts::Stopping => {
            (turn.map_or(Pending, Unsent), Defer(facts))
        }
        _ => (Ended, Refuse(facts)),
    };
    match (state, event) {
        (Pending, Start(check)) if check.run.is_none() => (Checking(check), CheckFolder),
        (Checking(expected), Checked(check)) if expected == check => match (facts, check.run) {
            (Facts::Current, None) => (Claiming(check), Claim),
            (Facts::TimedOut, None) => (Pending, Defer(facts)),
            (Facts::Current, Some(_)) => (Preparing(check), Prepare),
            _ => blocked(check.run.map(|run| run.0)),
        },
        (Claiming(expected), Claimed(check, turn)) if expected == check => match turn {
            Some(turn) => (Unsent(turn), StartSession),
            None => (Pending, Defer(Facts::Storage)),
        },
        (Unsent(turn), Resume(current)) if turn == current => match facts {
            Facts::Current => (state, StartSession),
            _ => blocked(Some(turn)),
        },
        (Unsent(turn), CheckBlocked(current)) if turn == current && facts != Facts::Current => blocked(Some(turn)),
        (Unsent(turn), Start(check)) if check.run.is_some_and(|run| run.0 == turn) => (Checking(check), CheckFolder),
        (Preparing(expected), Prepared(check)) if expected == check => match facts {
            Facts::Current => (Writing(check), SaveIntent),
            _ => blocked(check.run.map(|run| run.0)),
        },
        (Writing(expected), Intent(check)) if expected == check => match facts {
            Facts::Current => (Attempted(check), Send),
            _ => blocked(check.run.map(|run| run.0)),
        },
        (Attempted(expected), Called(check)) if expected == check => (Recording(check), SaveReceipt),
        (Recording(expected), Receipt(check, saved)) if expected == check => {
            if saved {
                (Sent, Finish)
            } else {
                (state, RetryReceipt)
            }
        }
        (Unsent(turn), Event::Stop(requested)) if requested == turn => (Ended, Effect::Stop),
        (Checking(check) | Preparing(check) | Writing(check), Event::Stop(requested))
            if check.run.is_some_and(|run| run.0 == requested) =>
        {
            (Ended, Effect::Stop)
        }
        _ => (state, Ignore),
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct ReminderHandoff {
    pub(super) task: String,
    pub(super) assigned: u64,
    pub(super) folder_id: String,
}

pub(super) struct Reminder {
    pub(super) wait: String,
    pub(super) owner: AssignedTurn,
    pub(super) state: State,
}

impl Reminder {
    pub(super) fn advance(&mut self, event: Event, facts: Facts) -> Effect {
        let (state, effect) = decide(self.state, event, facts);
        self.state = state;
        effect
    }
}

impl Facts {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::Storage => "Lever couldn’t save or check this reminder. It will try again.",
            Self::TimedOut => "Lever couldn’t check the task folder in time. Check the folder and try again.",
            Self::Moved => "The working folder changed. Check it and try again.",
            Self::Withdrawn => "The assignment or its access changed. Nothing was sent.",
            Self::Missing => "Lever couldn’t verify the assignment or its folder. Nothing was sent.",
            Self::Stopped => "The reminder was stopped.",
            Self::Paused | Self::Busy | Self::Stopping | Self::Recheck | Self::Current => {
                "The reminder is waiting for the assignment."
            }
        }
    }
}
