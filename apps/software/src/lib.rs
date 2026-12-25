// SPDX-License-Identifier: MIT
//! Software without its window: what there is to install and what is installed
//! ([`model`]), and the calls that read and change it ([`calls`]).

pub mod calls;
pub mod model;
#[cfg(feature = "sample")]
pub mod sample;
