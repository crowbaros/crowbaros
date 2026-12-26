// SPDX-License-Identifier: MIT

use super::Said;
use crate::model::agent::request_for;
use crate::model::failure::said;
use crowbar_protocol::quote::agent::{ask_at, open_thread_at};
use crowbar_protocol::quote::{DEFAULT_TIMEOUT, QuoteSubmitError, socket_path};

const OUT_OF_REACH: &str = "The Agent can't be reached right now. Try again in a moment.";

pub(super) fn ask(app: &str) -> Said<Option<String>> {
    ask_at(&socket_path(), &request_for(app), DEFAULT_TIMEOUT).map_err(in_words)
}

pub(super) fn open_thread(thread: &str) -> Said<()> {
    open_thread_at(&socket_path(), thread, DEFAULT_TIMEOUT).map_err(in_words)
}

fn in_words(error: QuoteSubmitError) -> String {
    match error {
        QuoteSubmitError::Rejected { message, .. } => said(&message, OUT_OF_REACH),
        QuoteSubmitError::Validation(why) | QuoteSubmitError::Transport(why) => {
            eprintln!("crowbaros-software: {why}");
            OUT_OF_REACH.into()
        }
    }
}
