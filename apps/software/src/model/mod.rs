// SPDX-License-Identifier: MIT
//! What the window shows, as plain data and words. Nothing here draws, reads
//! a file or runs a program.

pub mod act;
mod address;
pub mod agent;
pub mod discover;
pub mod elsewhere;
mod facts;
pub mod failure;
pub mod installed;
pub mod item;
pub mod job;
pub mod links;
mod matching;
pub mod page;
pub mod remove;
pub mod request;
pub mod search;
pub mod setup;
pub mod shelf;
pub mod step;
pub mod system;
#[cfg(test)]
mod tests;
pub mod version;
pub mod website;
