// SPDX-License-Identifier: MIT

use crowbar_theme::store::FileStatus;
use serde::{Deserialize, Serialize};

const FONTCONFIG: &str = "Fontconfig";

/// A file update, a request to an existing application or a suggested next step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppStatus {
    #[default]
    Unchanged,
    RestartRequired,
    NotConfigured,
    NotRunning,
    ReloadRequested,
    PersonalConfig,
    WriteFailed,
    ReloadFailed,
}

impl From<FileStatus> for AppStatus {
    fn from(status: FileStatus) -> Self {
        match status {
            FileStatus::Written => Self::RestartRequired,
            FileStatus::Unchanged => Self::Unchanged,
            FileStatus::NotConfigured => Self::NotConfigured,
            FileStatus::Personal => Self::PersonalConfig,
            FileStatus::Failed => Self::WriteFailed,
        }
    }
}

impl AppStatus {
    fn message(self) -> &'static str {
        match self {
            Self::Unchanged => "settings unchanged",
            Self::RestartRequired => "reopen running apps to see the change",
            Self::NotConfigured => "palette ready, no app configuration found",
            Self::NotRunning => "palette ready for next launch",
            Self::ReloadRequested => "reload requested",
            Self::PersonalConfig => "personal configuration left unchanged",
            Self::WriteFailed => "settings could not be written",
            Self::ReloadFailed => "reload failed, restart the app",
        }
    }

    fn needs_attention(self) -> bool {
        matches!(self, Self::WriteFailed | Self::ReloadFailed)
    }
}

/// Path-free status of the application settings for one committed desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppReport {
    pub revision: u64,
    pub foot: AppStatus,
    pub ghostty: AppStatus,
    pub gtk3: AppStatus,
    pub gtk4: AppStatus,
    pub fontconfig: AppStatus,
}

impl AppReport {
    fn apps(self) -> [(&'static str, AppStatus); 5] {
        [
            ("Foot", self.foot),
            ("Ghostty", self.ghostty),
            ("GTK 3", self.gtk3),
            ("GTK 4", self.gtk4),
            (FONTCONFIG, self.fontconfig),
        ]
    }

    pub fn warning(self) -> Option<String> {
        let messages = self
            .apps()
            .into_iter()
            .filter(|(_, status)| status.needs_attention())
            .map(|(name, status)| format!("{name} {}", status.message()))
            .collect::<Vec<_>>();
        (!messages.is_empty()).then(|| format!("{}. Run crowbar appearance sync to retry.", messages.join(". ")))
    }

    /// The apps that show this desktop only once they are opened again.
    pub fn apps_to_reopen(self) -> Vec<&'static str> {
        self.apps()
            .into_iter()
            .filter(|(_, status)| *status == AppStatus::RestartRequired)
            .map(|(name, _)| if name == FONTCONFIG { "other apps" } else { name })
            .collect()
    }

    pub fn restart_notice(self) -> Option<String> {
        let apps = self.apps_to_reopen();
        (!apps.is_empty()).then(|| format!("Reopen running apps to see the change ({})", apps.join(", ")))
    }

    pub fn summary(self) -> String {
        if self.revision == 0 {
            return "No saved appearance to sync.".into();
        }
        let mut lines = vec![format!("Appearance revision {}", self.revision)];
        lines.extend(
            self.apps()
                .map(|(name, status)| format!("{name}: {}", status.message())),
        );
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_names_the_apps_to_reopen_and_never_fontconfig_as_one_of_them() {
        assert_eq!(AppReport::default().restart_notice(), None);
        let report = AppReport {
            foot: AppStatus::RestartRequired,
            fontconfig: AppStatus::RestartRequired,
            ..Default::default()
        };
        assert_eq!(
            report.restart_notice().unwrap(),
            "Reopen running apps to see the change (Foot, other apps)"
        );
    }
}
