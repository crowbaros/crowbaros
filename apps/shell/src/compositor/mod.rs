// SPDX-License-Identifier: MIT
//! Compositor control channel (Fulcrum) behind an injectable `Adapter` trait
//! and `CompositorClient` handle — no process-global `OnceLock` singletons.

mod client;
#[cfg(test)]
mod contract;
mod fulcrum;
mod protocol;
#[cfg(test)]
mod tests;

pub(crate) use client::{CompositorClient, WorkspaceOutcome, WorkspacePreview};
#[cfg(test)]
use client::{adapter_for, wait_for_a_display_on};
#[cfg(test)]
pub(crate) use fulcrum::Compositor;
#[cfg(test)]
pub(crate) use protocol::DisplayBounds;
#[cfg(any(test, feature = "gallery"))]
pub(crate) use protocol::Workspace;
pub(crate) use protocol::{
    AGENT_WORKSPACE, ActiveCaptureStream, ActiveWindowUse, Adapter, Client, DisplayScale, Event, Kind, MediaKey,
    PlacementTarget, PreviewEnd, PreviewFrame, QuoteGesture, Request, RootState, ShareAllowance, ShareKind, ShareScope,
    ShareTake, SharesGrantRequest, SharesSnapshot, Snapshot, Summon, Target, WindowBounds, YoloDuration,
    update_minimized_order,
};

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::channel::Sender;
    use std::{
        io::{Read, Write},
        os::unix::net::UnixStream,
        thread::JoinHandle,
        time::Duration,
    };

    pub(crate) const PATIENCE: Duration = Duration::from_secs(20);

    pub(crate) fn framed(message: &str) -> Vec<u8> {
        let mut frame = (message.len() as u32).to_be_bytes().to_vec();
        frame.extend_from_slice(message.as_bytes());
        frame
    }

    pub(crate) fn read_frame(stream: &mut UnixStream) -> String {
        let mut length = [0u8; 4];
        stream.read_exact(&mut length).unwrap();
        let mut message = vec![0u8; u32::from_be_bytes(length) as usize];
        stream.read_exact(&mut message).unwrap();
        String::from_utf8(message).unwrap()
    }

    pub(crate) const VERSION: &str = r#"{"version":1}"#;
    pub(crate) const LAUNCHING: &str = r#"{"reply":"launching","token":"0123456789abcdef"}"#;

    pub(crate) fn exchange_versions(stream: &mut UnixStream) {
        assert_eq!(read_frame(stream), VERSION);
        stream.write_all(&framed(VERSION)).unwrap();
    }

    pub(crate) fn patient(ours: UnixStream, events: Option<Sender<Event>>) -> Compositor {
        let held = ours.try_clone().unwrap();
        let compositor = Compositor::new(ours, events).unwrap();
        held.set_read_timeout(Some(PATIENCE)).unwrap();
        compositor
    }

    type Script = Vec<(&'static str, &'static [&'static str])>;

    pub(crate) fn scripted(script: Script) -> (Compositor, JoinHandle<()>) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        (patient(ours, None), answer(theirs, script))
    }

    pub(crate) fn scripted_with_late_replies(script: Script) -> (Compositor, UnixStream, JoinHandle<()>) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let held = ours.try_clone().unwrap();
        (Compositor::new(ours, None).unwrap(), held, answer(theirs, script))
    }

    fn answer(mut theirs: UnixStream, script: Script) -> JoinHandle<()> {
        theirs.set_read_timeout(Some(PATIENCE)).unwrap();
        std::thread::spawn(move || {
            exchange_versions(&mut theirs);
            for (expected, replies) in script {
                let sent: serde_json::Value = serde_json::from_str(&read_frame(&mut theirs)).unwrap();
                let expected: serde_json::Value = serde_json::from_str(expected).unwrap();
                assert_eq!(sent, expected);
                for reply in replies {
                    theirs.write_all(&framed(reply)).unwrap();
                }
            }
        })
    }
}
