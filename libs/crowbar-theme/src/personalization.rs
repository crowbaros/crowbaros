// SPDX-License-Identifier: MIT

use serde::{Deserialize, Serialize};

/// The reason for a selected or displayed appearance value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    Protected,
    Accessibility,
    Studio,
    Fallback,
    Locked,
    App,
    Profile,
    Adjustment,
    Style,
    Variant,
    Author,
    Default,
}

/// Inputs for one field. Supply a style only for geometry and materials.
#[derive(Clone, Debug, Default)]
pub struct Field<T> {
    pub protected: Option<T>,
    pub accessibility: Option<T>,
    pub studio: Option<T>,
    pub fallback: Option<T>,
    pub locked: Option<T>,
    pub app: Option<T>,
    pub profile: Option<T>,
    pub adjustment: Option<T>,
    pub style: Option<T>,
    pub variant: Option<T>,
    pub author: Option<T>,
}

/// The displayed value and the choice retained beneath any temporary presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolved<T> {
    pub value: T,
    pub source: Source,
    pub choice: T,
    pub choice_source: Source,
}

impl<T: Clone> Field<T> {
    /// Resolve one field without changing any of its inputs.
    pub fn resolve(&self, default: T) -> Resolved<T> {
        let first = |(source, value): (Source, &Option<T>)| value.clone().map(|v| (source, v));
        let display = [
            (Source::Protected, &self.protected),
            (Source::Accessibility, &self.accessibility),
            (Source::Studio, &self.studio),
            (Source::Fallback, &self.fallback),
        ]
        .into_iter()
        .find_map(first);
        let (choice_source, choice) = [
            (Source::Locked, &self.locked),
            (Source::App, &self.app),
            (Source::Profile, &self.profile),
            (Source::Adjustment, &self.adjustment),
            (Source::Style, &self.style),
            (Source::Variant, &self.variant),
            (Source::Author, &self.author),
        ]
        .into_iter()
        .find_map(first)
        .unwrap_or((Source::Default, default));
        let (source, value) = display.unwrap_or_else(|| (choice_source, choice.clone()));
        Resolved {
            value,
            source,
            choice,
            choice_source,
        }
    }
}
