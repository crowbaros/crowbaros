// SPDX-License-Identifier: MIT
//! The Quick Theme Switcher.

pub(crate) mod browse;
pub(crate) use browse::preview;
pub(crate) mod switcher;

pub(crate) use switcher::toggle as toggle_theme_switcher;
