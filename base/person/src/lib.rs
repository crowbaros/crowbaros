//! The person's account on this machine and the environment their programs
//! are started with, shared by Base's helpers and launcher:
//!
//! - [`account`]: accounts, as `/etc/passwd` lists them, the person's user
//!   ID, a listening socket one owner and group alone may use, and taking an
//!   account's groups and IDs.
//! - [`app_environment`]: the environment of the person's apps, which the
//!   launcher and the unlock helper both give the programs they start.
//! - [`graphics_drivers`]: what keeps a program from loading NVIDIA's
//!   driver on a machine with no NVIDIA display device, which the apps'
//!   environment holds and the shell is given.
//!
//! `unsafe` code lives in [`account`] alone.

#[expect(unsafe_code, reason = "POSIX account lookups and credential syscalls use libc")]
pub mod account;
pub mod app_environment;
pub mod graphics_drivers;
