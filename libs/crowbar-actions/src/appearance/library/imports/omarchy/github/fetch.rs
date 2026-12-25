// SPDX-License-Identifier: MIT

use super::{ActionError, Marketplace, Watch, unavailable};
use crate::curl::{self, Failure, Request};

/// The slowest that a file may come, on average.
const LEAST_RATE: u64 = 64 * 1024;
/// What an answer may hold beside what was asked for, such as the words of a redirect.
const LEAST_LIMIT: u64 = 4096;

fn request<'a>(url: &'a str, accept: &'a str, limit: u64) -> Request<'a> {
    Request {
        url,
        accept,
        user_agent: "CrowbarOS",
        limit: limit.max(LEAST_LIMIT),
        connect_secs: 10,
        total_secs: 30 + u32::try_from(limit / LEAST_RATE).unwrap_or(u32::MAX - 30),
        ipv4_only: false,
        redirects: false,
        compressed: false,
    }
}

/// What to say when the files are not where they were.
pub(super) struct Lost<'a> {
    pub(super) missing: &'a str,
    pub(super) moved: &'a str,
}

pub(super) fn get(
    market: &Marketplace,
    url: &str,
    accept: &str,
    limit: u64,
    lost: &Lost<'_>,
    watch: &Watch<'_>,
    seen: &dyn Fn(u64),
) -> Result<Vec<u8>, ActionError> {
    let check = |read: u64| {
        seen(read.min(limit));
        watch.check()
    };
    curl::read_https(market.curl(), request(url, accept, limit), check).map_err(|failure| explain(failure, lost))
}

fn explain(failure: Failure<ActionError>, lost: &Lost<'_>) -> ActionError {
    match failure {
        Failure::Stopped(error) => error,
        Failure::TooLong => ActionError::invalid_input(
            "This repository holds more than CrowbarOS reads of a theme. Check its address and revision.",
        ),
        Failure::Refused(403 | 429) => ActionError::unavailable(
            "GitHub refused the request. Check that the repository is public or try again later if you hit a rate limit.",
        ),
        Failure::Refused(404 | 410 | 422) => ActionError::unavailable(lost.missing),
        Failure::Refused(301 | 302 | 303 | 307 | 308) => ActionError::unavailable(lost.moved),
        Failure::Refused(status) => ActionError::unavailable(format!(
            "GitHub has a problem and answered with status {status}. Try again later."
        )),
        Failure::Unavailable => unavailable(),
    }
}

#[test]
fn a_failed_read_says_what_happened() {
    let lost = Lost {
        missing: "Gone.",
        moved: "Moved.",
    };
    let told = |failure| explain(failure, &lost);
    for (failure, words) in [
        (Failure::Refused(403), "rate limit"),
        (Failure::Refused(429), "rate limit"),
        (Failure::Refused(404), "Gone."),
        (Failure::Refused(422), "Gone."),
        (Failure::Refused(301), "Moved."),
        (Failure::Refused(302), "Moved."),
        (Failure::Refused(307), "Moved."),
        (Failure::Refused(308), "Moved."),
        (Failure::Refused(502), "status 502"),
        (Failure::Unavailable, "Check your connection"),
    ] {
        let error = told(failure);
        assert_eq!(error.kind, crate::ErrorKind::Unavailable);
        assert!(error.message.contains(words), "{}", error.message);
    }
    let large = told(Failure::TooLong);
    assert_eq!(large.kind, crate::ErrorKind::InvalidInput);
    assert!(large.message.contains("more than CrowbarOS reads"));
    let stopped = told(Failure::Stopped(ActionError::conflict("Stopped")));
    assert_eq!(stopped.kind, crate::ErrorKind::Conflict);
}
