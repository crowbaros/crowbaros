// SPDX-License-Identifier: MIT
//! What the Agent does for a person who looks for an app: the offer to find one
//! that nothing has, and the page of one it saved a recipe for.

use super::act::Act;
use super::item::AppItem;
use super::page::{Button, Look, WAITS, not_tested};
use super::shelf::Shelf;

const LONGEST_NAME: usize = 100;
const ASKING: &str = "The Agent is being asked.";
const SENT: &str =
    "The Agent was asked, in a thread of its own. What it saves is shown here, and you decide whether to install it.";

/// Whether the Agent is being asked for an app, and what became of it the last
/// time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    pub is_asking: bool,
    pub went: Option<Went>,
}

/// What became of asking the Agent for an app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Went {
    Sent,
    /// The words are in a draft, for this reason.
    Waits(String),
    /// Nothing was asked, for this reason.
    Refused(String),
}

/// The offer to ask the Agent, on the page of a search that finds nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub button: Button,
    /// What came of the last asking, and whether it failed.
    pub said: Option<(String, bool)>,
}

/// The offer to find `name`, and what became of asking for it before.
pub fn offer(name: &str, asked: Option<&Asked>, shelf: &Shelf) -> Offer {
    let went = asked.and_then(|asked| asked.went.as_ref());
    let blocked = if asked.is_some_and(|asked| asked.is_asking) {
        Some(ASKING.into())
    } else {
        (!shelf.online).then(|| WAITS.into())
    };
    let (label, look) = match went {
        Some(Went::Sent) => ("Ask again", Look::Plain),
        _ => ("Ask the Agent to find it", Look::Primary),
    };
    Offer {
        button: Button {
            label: label.into(),
            name: label.into(),
            act: Act::AskAgent(name.into()),
            look,
            blocked,
        },
        said: match went {
            None => None,
            Some(Went::Sent) => Some((SENT.into(), false)),
            Some(Went::Waits(why)) => Some((why.clone(), false)),
            Some(Went::Refused(why)) => Some((why.clone(), true)),
        },
    }
}

/// What the Agent is told, in the person's name.
pub fn request_for(name: &str) -> String {
    let plain = name.chars().filter(|c| !c.is_control());
    let name: String = plain.take(LONGEST_NAME).collect();
    format!(
        "Find an app called “{name}” for me and save its recipe, so that I can look it over and install it from Software."
    )
}

/// What stands above the facts of an app whose recipe a thread saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub title: &'static str,
    pub words: String,
    /// Leads to that thread.
    pub open: Button,
}

/// What stands in place of the panel of the person's own recipe. `None` for one
/// that names no thread: anybody may have written it.
pub fn found(item: &AppItem) -> Option<Found> {
    let thread = item.thread.clone()?;
    Some(Found {
        title: "The Agent found this for you",
        words: not_tested(item)?,
        open: Button {
            label: "Open the thread".into(),
            name: "Open the thread".into(),
            act: Act::OpenThread(thread),
            look: Look::Quiet,
            blocked: None,
        },
    })
}
