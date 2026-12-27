// SPDX-License-Identifier: MIT
//! The desktop's wire contracts for CrowbarOS: what each service and its
//! clients say to one another, defined once so both ends share it.
//!
//! - [`buses`]: the names on the person's buses that more than one program
//!   spells.
//! - [`describe`]: the action catalog `crowbar describe` prints and Lever
//!   reads, and its schema version.
//! - [`launcher`]: the wire contract of Base's launcher service: its sockets,
//!   the requests each reads, the replies it writes, and the limits both ends
//!   hold to.
//! - [`lever`]: strongly typed Lever wire contract and desktop context types.
//! - [`notifications`]: the link between the notification service and the
//!   shell, and the bounds both ends hold its text to.
//! - [`quote`]: the shell's quote intake socket contract for apps, extensions,
//!   and `crowbar quote`.
//! - [`recorder`]: what the shell and `crowbar record` ask of the recorder
//!   service, and what it tells them of the recording it runs.
//! - [`service_report`]: the file Base publishes `sv status` of its services
//!   to, and what its readers hold in common.
//! - [`settings`]: shared typed Settings page registry, deep-link URI parsers,
//!   and per-user single-instance navigation control socket contract.
//! - [`settings_bridge`]: the requests for display, input and power settings
//!   and the read-only frame capabilities query, held to Fulcrum's contract files.
//! - [`video_embed`]: the local videos an Agent's reply embeds, as Lever and the
//!   shell both read them.
//!
//! The transport these travel over, and the root helper's own contract, are
//! `crowbar-ipc`. The root helper links that crate and never this one.

#![forbid(unsafe_code)]

pub mod buses;
pub mod describe;
pub mod launcher;
pub mod lever;
pub mod notifications;
pub mod picker;
pub mod quote;
pub mod recorder;
pub mod remote;
pub mod service_report;
pub mod settings;
pub mod settings_bridge;
pub mod time_format;
pub mod transfer;
pub mod video_embed;
pub mod viewer;
