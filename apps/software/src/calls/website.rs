// SPDX-License-Identifier: MIT
//! The calls of the form that adds a website. A silent site and an SVG can both
//! take long, so each has a thread of its own and keeps none of the window's.
//! Either ends once its [`Awaited`] is dropped.

use super::{Said, in_words};
use crate::model::website::NOT_DRAWN;
use crowbar_actions::error::{ActionError, ErrorKind};
use crowbar_vendor_apps::LookedUp;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Hears the answers of a call that has answered already. It is dropped once
/// there are no more.
pub type Hears<T> = Box<dyn Fn(T) + Send>;

/// Something that was asked for and goes on until this is dropped.
#[derive(Debug, Default)]
pub struct Awaited {
    is_over: Arc<AtomicBool>,
}

impl Awaited {
    /// Whether somebody still waits for its answer, for the one who works on
    /// it.
    pub fn goes_on(&self) -> impl Fn() -> bool + Send + use<> {
        let is_over = self.is_over.clone();
        move || !is_over.load(Ordering::Relaxed)
    }
}

impl Drop for Awaited {
    fn drop(&mut self) {
        self.is_over.store(true, Ordering::Relaxed);
    }
}

fn apart(what: &str, does: impl FnOnce() + Send + 'static) {
    if let Err(error) = std::thread::Builder::new().name(what.into()).spawn(does) {
        eprintln!("crowbaros-software: {error}");
    }
}

pub(super) fn look_up(typed: &str, tell: Hears<Said<LookedUp>>) -> Awaited {
    let looking = Awaited::default();
    let (typed, goes_on) = (typed.to_owned(), looking.goes_on());
    apart("website", move || {
        let ended = crowbar_vendor_apps::look_up_site(&typed, &|told| tell(Ok(told)), &goes_on);
        match ended {
            Err(error) if error.kind == ErrorKind::InvalidInput => tell(Err(error.message)),
            Err(error) => eprintln!("crowbaros-software: {error}"),
            Ok(()) => {}
        }
    });
    looking
}

pub(super) fn draw_icon(file: &Path, tell: Hears<Said<Vec<u8>>>) -> Awaited {
    let drawing = Awaited::default();
    let (file, goes_on) = (file.to_owned(), drawing.goes_on());
    apart("icon", move || {
        tell(crowbar_vendor_apps::website_icon(&file, &goes_on).map_err(|error| why(&error)));
    });
    drawing
}

fn why(error: &ActionError) -> String {
    if error.kind == ErrorKind::InvalidInput {
        error.message.clone()
    } else {
        in_words(error, NOT_DRAWN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    const SOON: Duration = Duration::from_secs(20);

    #[test]
    fn what_is_wrong_with_an_address_is_said_as_it_is_and_then_nothing_more() {
        for (typed, words) in [
            ("", "Type the website's address."),
            (
                "http://example.org",
                "A web app needs an address that starts with https://. This one isn't encrypted.",
            ),
            ("notes", "“notes” isn't a website's address."),
        ] {
            let (tell, told) = channel();
            let _looking = look_up(typed, Box::new(move |said| tell.send(said).unwrap()));
            assert_eq!(told.recv_timeout(SOON).unwrap(), Err(words.into()));
            assert!(told.recv_timeout(SOON).is_err());
        }
    }

    #[test]
    fn what_is_asked_for_goes_on_until_nobody_keeps_it() {
        let looking = Awaited::default();
        let goes_on = looking.goes_on();
        assert!(goes_on());
        drop(looking);
        assert!(!goes_on());
    }
}
