// SPDX-License-Identifier: MIT
//! The saved power and lock idle timeouts, and the bounds Fulcrum accepts
//! for each.

use crate::error::ActionError;
use serde::{Deserialize, Serialize};

/// Schema version of `$XDG_CONFIG_HOME/crowbaros/power.json`.
pub const POWER_SCHEMA_VERSION: u32 = 1;

/// Validation bounds aligned with Fulcrum's `configure_power` handler.
pub const LOCK_AFTER_MAX_SECS: u32 = 7200;
pub const SUSPEND_AFTER_MAX_SECS: u32 = 14400;

/// Strict schema-1 on-disk model for `$XDG_CONFIG_HOME/crowbaros/power.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerSettings {
    pub schema_version: u32,
    pub lock_after_secs: u32,
    pub suspend_after_secs: u32,
}

impl Default for PowerSettings {
    fn default() -> Self {
        Self {
            schema_version: POWER_SCHEMA_VERSION,
            lock_after_secs: 300,
            suspend_after_secs: 0,
        }
    }
}

impl PowerSettings {
    /// Validates every field against Fulcrum's accepted bounds.
    pub fn validate(&self) -> Result<(), ActionError> {
        if self.schema_version != POWER_SCHEMA_VERSION {
            return Err(ActionError::invalid_input(format!(
                "Unsupported power schema {} (expected {}).",
                self.schema_version, POWER_SCHEMA_VERSION
            )));
        }
        validate_lock_after_secs(self.lock_after_secs)?;
        validate_suspend_after_secs(self.suspend_after_secs)?;
        Ok(())
    }
}

pub fn validate_lock_after_secs(secs: u32) -> Result<(), ActionError> {
    if secs > LOCK_AFTER_MAX_SECS {
        return Err(ActionError::invalid_input(format!(
            "Invalid lock_after_secs {secs}: must be between 0 and {LOCK_AFTER_MAX_SECS} seconds (0 disables automatic lock)."
        )));
    }
    Ok(())
}

pub fn validate_suspend_after_secs(secs: u32) -> Result<(), ActionError> {
    if secs > SUSPEND_AFTER_MAX_SECS {
        return Err(ActionError::invalid_input(format!(
            "Invalid suspend_after_secs {secs}: must be between 0 and {SUSPEND_AFTER_MAX_SECS} seconds (0 disables automatic suspend)."
        )));
    }
    Ok(())
}
