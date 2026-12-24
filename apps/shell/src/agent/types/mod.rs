// SPDX-License-Identifier: MIT
//! Domain types, wire message representations, and pure formatting helpers
//! for Lever's surface socket.

#[cfg(test)]
pub(crate) use crowbar_protocol::lever::DesktopDisplay;
#[cfg(test)]
pub(crate) use crowbar_protocol::lever::DesktopWindow;
#[cfg(any(test, feature = "gallery"))]
pub(crate) use crowbar_protocol::lever::RequestQuestionOption;
pub(crate) use crowbar_protocol::lever::{
    CommandInfo, DesktopContext, DirEntry, DirListing, DocumentAttachmentWire, EffortInfo, ErrorCode,
    ImageAttachmentWire, InstancesSnapshot, LastPick, MAX_SEND_DOCUMENTS, MAX_SEND_IMAGES, ModeInfo, ModelInfo,
    NewThreadStart, Offer, PendingMoveWire, QueuedState, RequestAnswer, RequestQuestion,
    ReviewTarget as LeverReviewTarget, SendDelegate, SendDocument, SendImage, SendShare, ShareAudit, SubagentMessage,
    ThreadMoveWire, ThreadSummary, TurnDelegate, WaitWire, answer_label, mode_name,
};

mod events;
mod formatting;
mod mark;
mod project_action;
mod requests;
mod turn;
mod video;

pub(crate) use events::*;
pub(crate) use formatting::*;
pub(crate) use mark::*;
pub(crate) use project_action::*;
pub(crate) use requests::*;
pub(crate) use turn::*;
pub(crate) use video::*;

pub(crate) fn attached_to(thread: &ThreadSummary) -> Option<&str> {
    thread
        .parent
        .as_deref()
        .filter(|task| !task.independent)
        .map(|task| task.thread.as_str())
        .or_else(|| {
            thread
                .side
                .as_deref()
                .filter(|side| !side.independent)
                .map(|side| side.thread.as_str())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_share_audit_line_distinguishes_unchanged_empty_png_and_jpeg() {
        let unchanged = ShareAudit {
            kind: "window".to_string(),
            target: Some("0x2".to_string()),
            title: Some("Terminal".to_string()),
            app_id: Some("foot".to_string()),
            width: None,
            height: None,
            scale: None,
            mime: "unchanged".to_string(),
            bytes: 0,
            truncated: false,
            timestamp: 1,
        };
        assert_eq!(
            format_share_audit_line(&unchanged),
            "Window · foot — Terminal · unchanged"
        );

        let unchanged_display = ShareAudit {
            kind: "display".to_string(),
            target: Some("Virtual-1".to_string()),
            mime: "unchanged".to_string(),
            bytes: 0,
            ..Default::default()
        };
        assert_eq!(
            format_share_audit_line(&unchanged_display),
            "Display · Virtual-1 · unchanged"
        );

        let empty_clip = ShareAudit {
            kind: "clipboard".to_string(),
            mime: "empty".to_string(),
            bytes: 0,
            ..Default::default()
        };
        assert_eq!(format_share_audit_line(&empty_clip), "Clipboard · empty");

        let jpeg_win = ShareAudit {
            kind: "window".to_string(),
            target: Some("0x4".to_string()),
            title: Some("photo.png".to_string()),
            app_id: Some("com.crowbaros.Viewer".to_string()),
            width: Some(1916),
            height: Some(1004),
            scale: Some(120),
            mime: "image/jpeg".to_string(),
            bytes: 285_158,
            truncated: false,
            timestamp: 2,
        };
        assert_eq!(
            format_share_audit_line(&jpeg_win),
            "Window · Viewer — photo.png · 1916×1004 · image/jpeg · 278.5 KiB"
        );
    }

    #[test]
    fn mark_shows_stop_control_only_while_using_working_or_waiting() {
        assert!(super::mark_shows_stop(Mark::Using));
        assert!(super::mark_shows_stop(Mark::Working));
        assert!(super::mark_shows_stop(Mark::Waiting));
        assert!(!super::mark_shows_stop(Mark::Looking));
        assert!(!super::mark_shows_stop(Mark::Done));
        assert!(!super::mark_shows_stop(Mark::Idle));
    }
}
