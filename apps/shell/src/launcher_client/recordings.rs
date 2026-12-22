// SPDX-License-Identifier: MIT
use super::LauncherClient;
use anyhow::Result;
use crowbar_protocol::{
    launcher::{RecordingFound, RecordingRead, Request},
    viewer::{MAX_STILLS_REPLY, STILLS_LIMIT, Stills},
};
use std::time::Duration;

/// Longer than the launcher leaves Viewer, so an answer with fewer stills is not lost.
pub(super) const STILLS_WAIT: Duration = STILLS_LIMIT.saturating_add(Duration::from_secs(5));

impl LauncherClient {
    /// The length of a saved recording and up to `count` stills from it, or `None` when its file
    /// is gone.
    pub(crate) fn recording_stills(&self, name: &str, count: u8, edge: u32) -> Result<Option<Stills>> {
        let request = Request::RecordingStills {
            name: name.to_owned(),
            count,
            edge,
        };
        let RecordingRead { missing, stills } = self.request_bounded(&request, MAX_STILLS_REPLY)?;
        Ok((!missing).then_some(stills))
    }

    /// Whether the file of a saved recording is gone.
    pub(crate) fn recording_is_missing(&self, name: &str) -> Result<bool> {
        let found: RecordingFound = self.request(&Request::FindRecording { name: name.to_owned() })?;
        Ok(found.missing)
    }

    pub(crate) fn trim_recording(&self, name: &str) -> Result<()> {
        self.done(&Request::TrimRecording { name: name.to_owned() })
    }

    pub(crate) fn trash_recording(&self, name: &str) -> Result<()> {
        self.done(&Request::TrashRecording { name: name.to_owned() })
    }
}

#[cfg(test)]
mod tests {
    use super::super::patience;
    use super::*;

    #[test]
    fn a_move_to_the_trash_has_no_limit_and_stills_outlast_viewer() {
        let name = "recording-20261221-120000.mp4".to_owned();
        assert_eq!(patience(&Request::TrashRecording { name: name.clone() }), None);
        let stills = Request::RecordingStills {
            name,
            count: 1,
            edge: 240,
        };
        assert!(patience(&stills).unwrap() > STILLS_LIMIT + Duration::from_secs(2));
        assert!(patience(&Request::QuickStatus {}).is_some());
    }
}
