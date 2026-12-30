// SPDX-License-Identifier: MIT
//! Strongly typed wire contract for Lever's surface, person, and tool sockets,
//! plus shared desktop context structs, drawer placement, the names of the
//! tools Lever serves the Agent, the one spelling of a window's ID, and pure
//! formatting helpers.

mod access;
mod agent_home;
mod capabilities;
mod copies;
mod decisions;
mod delegate;
mod desktop;
mod directory;
mod failure;
mod fleet;
mod generated_image;
mod goal_hold;
mod goals;
mod guidance;
mod handoff;
mod harness;
mod integration;
mod launch;
mod mcp_servers;
mod messages;
mod note_draft;
mod notes;
mod project_actions;
mod recording;
mod recovery;
mod recovery_point;
mod removal;
mod serde_helpers;
mod share_kind;
mod slash;
mod starts;
mod task_retry;
mod thread;
mod thread_choice;
mod thread_link;
mod tools;
mod versions;
mod video;
mod viewed_image;
mod web_address;
mod window_id;
mod words;

#[cfg(test)]
mod tests;

pub use access::*;
pub use agent_home::*;
pub use capabilities::*;
pub use copies::*;
pub use decisions::*;
pub use delegate::*;
pub use desktop::*;
pub use directory::{DirectoryIdentity, enclosing_part};
pub use failure::*;
pub use fleet::*;
pub use generated_image::*;
pub use goal_hold::*;
pub use goals::*;
pub use guidance::*;
pub use harness::*;
pub use integration::*;
pub use launch::*;
pub use mcp_servers::*;
pub use messages::*;
pub use note_draft::*;
pub use notes::*;
pub use project_actions::*;
pub use recording::*;
pub use recovery::*;
pub use recovery_point::*;
pub use removal::*;
pub use share_kind::*;
pub use slash::*;
pub use starts::*;
pub use task_retry::*;
pub use thread::*;
pub use thread_choice::*;
pub use thread_link::*;
pub use tools::*;
pub use versions::*;
pub use video::*;
pub use viewed_image::*;
pub use web_address::*;
pub use window_id::*;
pub use words::*;
