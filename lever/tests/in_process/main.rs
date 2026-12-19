//! Lever's `Service` run in the test process, against fake harnesses and a
//! real database. That service waits for every ended child of its process
//! that it did not start, so no test here starts a process of its own: a
//! test that does is one of `tests/suite/`.

#![expect(clippy::unwrap_used, reason = "integration test helpers")]
#![expect(clippy::expect_used, reason = "integration test helpers")]

mod common;
mod providers;

mod capabilities;
mod harness_image_gen;
mod os_actions;
mod root_asks;
mod sensitive_env;
mod service_in_process;
mod skills;
mod thread_titles;
mod wire_requests;
