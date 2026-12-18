// SPDX-License-Identifier: MIT

use crowbar_theme::store::FileStatus;
use serde::{Deserialize, Serialize};

/// A file update, a request to an existing application or a suggested next step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppStatus {
    #[default]
    Unchanged,
    RestartRequired,
    NotConfigured,
    OptedOut,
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
            FileStatus::OptedOut => Self::OptedOut,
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
            Self::RestartRequired => "reopen running apps to use the new colors",
            Self::OptedOut => "left unchanged by choice",
            Self::NotConfigured => "palette ready, no app configuration found",
            Self::NotRunning => "palette ready for next launch",
            Self::ReloadRequested => "reload requested",
            Self::PersonalConfig => "check the personal configuration",
            Self::WriteFailed => "settings could not be written",
            Self::ReloadFailed => "reload failed, restart the app",
        }
    }

    fn needs_attention(self) -> bool {
        matches!(self, Self::WriteFailed | Self::ReloadFailed | Self::PersonalConfig)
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
}

impl AppReport {
    fn apps(self) -> [(&'static str, AppStatus); 4] {
        [
            ("Foot", self.foot),
            ("Ghostty", self.ghostty),
            ("GTK 3", self.gtk3),
            ("GTK 4", self.gtk4),
        ]
    }

    pub fn warning(self) -> Option<String> {
        let messages = self
            .apps()
            .into_iter()
            .filter(|(_, status)| status.needs_attention())
            .map(|(name, status)| match status {
                AppStatus::PersonalConfig => format!("Check the personal configuration for {name}"),
                _ => format!("{name} {}", status.message()),
            })
            .collect::<Vec<_>>();
        (!messages.is_empty()).then(|| format!("{}. Run crowbar appearance sync to retry.", messages.join(". ")))
    }

    pub fn restart_notice(self) -> Option<String> {
        let apps = self
            .apps()
            .into_iter()
            .filter_map(|(name, status)| (status == AppStatus::RestartRequired).then_some(name))
            .collect::<Vec<_>>();
        (!apps.is_empty()).then(|| format!("Reopen running apps for the new colors ({})", apps.join(", ")))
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
