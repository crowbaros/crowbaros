// SPDX-License-Identifier: MIT

use serde::{Deserialize, Serialize};
use std::fmt;

const MAX_TOKEN_BYTES: usize = 128;

/// Fulcrum's one-use token for a launch the person asked the shell for. An
/// app that hands the launch to a copy already running hands this on too, so
/// Fulcrum knows which window to bring to the person. ASCII letters and
/// digits, at most 128 of them. Its debug form leaves the value out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ActivationToken(String);

impl ActivationToken {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ActivationToken {
    type Error = &'static str;

    fn try_from(token: String) -> Result<Self, Self::Error> {
        if token.is_empty() || token.len() > MAX_TOKEN_BYTES || !token.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err("Invalid activation token");
        }
        Ok(Self(token))
    }
}

impl From<ActivationToken> for String {
    fn from(token: ActivationToken) -> Self {
        token.0
    }
}

impl fmt::Debug for ActivationToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ActivationToken")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_token_is_a_bounded_run_of_ascii_letters_and_digits(text in prop_oneof!["[a-zA-Z0-9]{0,140}", ".{0,20}"]) {
            let valid = (1..=128).contains(&text.len()) && text.chars().all(|c| c.is_ascii_alphanumeric());
            let read = serde_json::from_value::<ActivationToken>(serde_json::json!(text));
            prop_assert_eq!(read.is_ok(), valid);
            if let Ok(token) = read {
                prop_assert_eq!(token.as_str(), &text);
                prop_assert_eq!(serde_json::to_value(&token).unwrap(), serde_json::json!(text));
                prop_assert_eq!(format!("{token:?}"), "ActivationToken");
            }
        }
    }
}
