// SPDX-License-Identifier: MIT
//! The saved keyboard and pointer input settings, and the bounds Fulcrum
//! accepts for each field.

use crate::error::ActionError;
use serde::{Deserialize, Serialize};

/// Schema version of `$XDG_CONFIG_HOME/crowbaros/input.json`.
pub const INPUT_SCHEMA_VERSION: u32 = 1;

/// Validation bounds aligned with Fulcrum's `configure_input` handler.
pub const MAX_LAYOUT_LEN: usize = 32;
pub const REPEAT_RATE_MIN: i32 = 10;
pub const REPEAT_RATE_MAX: i32 = 80;
pub const REPEAT_DELAY_MIN: i32 = 150;
pub const REPEAT_DELAY_MAX: i32 = 1000;
pub const POINTER_SPEED_MIN: i32 = -10;
pub const POINTER_SPEED_MAX: i32 = 10;

/// Strict schema-1 on-disk model for `$XDG_CONFIG_HOME/crowbaros/input.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSettings {
    pub schema_version: u32,
    pub layout: String,
    pub repeat_rate: i32,
    pub repeat_delay: i32,
    pub pointer_speed: i32,
    pub natural_scroll: bool,
}

impl Default for InputSettings {
    fn default() -> Self {
        Self {
            schema_version: INPUT_SCHEMA_VERSION,
            layout: "us".into(),
            repeat_rate: 25,
            repeat_delay: 200,
            pointer_speed: 0,
            natural_scroll: false,
        }
    }
}

impl InputSettings {
    /// Validates every field against Fulcrum's accepted bounds and syntax.
    pub fn validate(&self) -> Result<(), ActionError> {
        if self.schema_version != INPUT_SCHEMA_VERSION {
            return Err(ActionError::invalid_input(format!(
                "Unsupported input schema {} (expected {}).",
                self.schema_version, INPUT_SCHEMA_VERSION
            )));
        }
        validate_layout_syntax(&self.layout)?;
        validate_repeat_rate(self.repeat_rate)?;
        validate_repeat_delay(self.repeat_delay)?;
        validate_pointer_speed(self.pointer_speed)?;
        Ok(())
    }
}

/// Validates XKB layout identifier syntax (matching Fulcrum's `configure_input`
/// parser) without consulting the local `evdev.lst` registry.
pub fn validate_layout_syntax(layout: &str) -> Result<(), ActionError> {
    if layout.is_empty()
        || layout.len() > MAX_LAYOUT_LEN
        || !layout
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    {
        return Err(ActionError::invalid_input(format!(
            "Invalid keyboard layout '{layout}': must be 1 to {MAX_LAYOUT_LEN} lowercase ASCII letters, digits, '-' or '_'."
        )));
    }
    Ok(())
}

pub fn validate_repeat_rate(rate: i32) -> Result<(), ActionError> {
    if !(REPEAT_RATE_MIN..=REPEAT_RATE_MAX).contains(&rate) {
        return Err(ActionError::invalid_input(format!(
            "Invalid repeat_rate {rate}: must be between {REPEAT_RATE_MIN} and {REPEAT_RATE_MAX} keys per second."
        )));
    }
    Ok(())
}

pub fn validate_repeat_delay(delay: i32) -> Result<(), ActionError> {
    if !(REPEAT_DELAY_MIN..=REPEAT_DELAY_MAX).contains(&delay) {
        return Err(ActionError::invalid_input(format!(
            "Invalid repeat_delay {delay}: must be between {REPEAT_DELAY_MIN} and {REPEAT_DELAY_MAX} milliseconds."
        )));
    }
    Ok(())
}

pub fn validate_pointer_speed(speed: i32) -> Result<(), ActionError> {
    if !(POINTER_SPEED_MIN..=POINTER_SPEED_MAX).contains(&speed) {
        return Err(ActionError::invalid_input(format!(
            "Invalid pointer_speed {speed}: must be between {POINTER_SPEED_MIN} and {POINTER_SPEED_MAX}."
        )));
    }
    Ok(())
}
