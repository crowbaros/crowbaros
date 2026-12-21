// SPDX-License-Identifier: MIT
//! Where Tab and Shift+Tab go in a quote's card.

/// A place the keyboard stops in a quote's card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Stop {
    /// The close button in the card's title row.
    Close,
    /// The link to the message a thread quote came from.
    Source,
    Destination,
    Attach,
    /// The remove button on one of the quote's pictures.
    Picture(u64),
    Comment,
    Remove,
    Cancel,
    Confirm,
    Open,
}

/// The parts a card shows that the keyboard can reach besides its comment
/// and Cancel.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Parts {
    pub(crate) close: bool,
    pub(crate) source: bool,
    pub(crate) destination: bool,
    pub(crate) attach: bool,
    pub(crate) pictures: Vec<u64>,
    pub(crate) remove: bool,
    pub(crate) open: bool,
    /// The confirm and open buttons can't be pressed, so the keyboard skips
    /// them.
    pub(crate) disabled: bool,
}

/// The card's stops in the order they read: its title row's close button,
/// where its words came from, what it quotes and where it goes, the
/// comment, then the actions.
pub(crate) fn order(parts: &Parts) -> Vec<Stop> {
    let mut stops = Vec::new();
    if parts.close {
        stops.push(Stop::Close);
    }
    if parts.source {
        stops.push(Stop::Source);
    }
    if parts.destination {
        stops.push(Stop::Destination);
    }
    if parts.attach {
        stops.push(Stop::Attach);
    }
    stops.extend(parts.pictures.iter().map(|&id| Stop::Picture(id)));
    stops.push(Stop::Comment);
    if parts.remove {
        stops.push(Stop::Remove);
    }
    stops.push(Stop::Cancel);
    if !parts.disabled {
        stops.push(Stop::Confirm);
        if parts.open {
            stops.push(Stop::Open);
        }
    }
    stops
}

/// The stop after `at`, or before it, going round; the comment when the
/// keyboard is on none of them.
pub(crate) fn step(order: &[Stop], at: Option<Stop>, forward: bool) -> Option<Stop> {
    let Some(index) = at.and_then(|stop| order.iter().position(|s| *s == stop)) else {
        return order
            .iter()
            .copied()
            .find(|s| *s == Stop::Comment)
            .or_else(|| order.first().copied());
    };
    let len = order.len();
    let next = if forward {
        (index + 1) % len
    } else {
        (index + len - 1) % len
    };
    Some(order[next])
}
