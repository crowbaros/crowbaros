// SPDX-License-Identifier: MIT

use super::{ActionError, unavailable};
use crate::curl::{self, Failure, Request};

fn request<'a>(url: &'a str, accept: &'a str, limit: u64) -> Request<'a> {
    Request {
        url,
        accept,
        user_agent: "CrowbarOS",
        limit,
        connect_secs: 10,
        total_secs: 30,
        ipv4_only: false,
        redirects: false,
    }
}

pub(super) fn get(
    url: &str,
    accept: &str,
    limit: u64,
    check: &dyn Fn() -> Result<(), ActionError>,
) -> Result<Vec<u8>, ActionError> {
    curl::read_https(curl::PROGRAM_PATH, request(url, accept, limit), |_| check()).map_err(explain)
}

fn explain(failure: Failure<ActionError>) -> ActionError {
    match failure {
        Failure::Stopped(error) => error,
        Failure::TooLong => {
            ActionError::unavailable("GitHub returned more data than expected. Check the repository and revision.")
        }
        Failure::Refused(403 | 429) => ActionError::unavailable(
            "GitHub refused the request. Check that the repository is public or try again later if you hit a rate limit.",
        ),
        Failure::Refused(_) | Failure::Unavailable => unavailable(),
    }
}

#[test]
fn a_failed_read_says_what_to_do_about_it() {
    for status in [403, 429] {
        let error = explain(Failure::Refused(status));
        assert_eq!(error.kind, crate::ErrorKind::Unavailable);
        assert!(error.message.contains("rate limit"));
    }
    for failure in [Failure::Refused(301), Failure::Unavailable, Failure::TooLong] {
        assert_eq!(explain(failure).kind, crate::ErrorKind::Unavailable);
    }
    let stopped = explain(Failure::Stopped(ActionError::conflict("Stopped")));
    assert_eq!(stopped.kind, crate::ErrorKind::Conflict);
}
