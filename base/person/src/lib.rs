//! The person's account on this machine and the environment their programs
//! are started with, shared by Base's helpers and launcher:
//!
//! - [`account`]: accounts, as `/etc/passwd` lists them, the person's user
//!   ID, a listening socket one owner and group alone may use, and taking an
//!   account's groups and IDs.
//! - [`app_environment`]: the environment of the person's apps, which the
//!   launcher and the unlock helper both give the programs they start.
//!
//! `unsafe` code lives in [`account`] alone.
#![deny(unsafe_code)]

#[expect(unsafe_code, reason = "POSIX account lookups and credential syscalls use libc")]
pub mod account;
pub mod app_environment;
