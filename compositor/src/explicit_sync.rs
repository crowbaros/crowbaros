//! Explicit sync: `wp_linux_drm_syncobj_manager_v1`, and implicit dma-buf
//! synchronization. A client of a GPU says which point of a timeline its GPU
//! signals when a buffer is ready to read (the acquire point), and which point
//! the compositor signals when it is done with the buffer (the release point).
//! Drivers without implicit sync, as NVIDIA's, need it. An implicitly
//! synchronized GPU dma-buf exports its read fence via
//! `DMA_BUF_IOCTL_EXPORT_SYNC_FILE` so a slow client delays only its own
//! commits.
//!
//! A commit whose acquire point or implicit dma-buf fence is not signalled yet
//! is held, not waited for: the kernel wakes an eventfd or sync file at that
//! point, and the event loop applies the commit then. The wait costs the
//! compositor a descriptor, so an app's commit waits only while the shell's
//! reserve is whole, and is applied at once when it is not (see `limits.rs`).
//! An explicit-sync wait that cannot be set up for any other reason is the
//! client's `no_memory` error, and its release point is signalled; Fulcrum
//! offers explicit sync only where the kernel can set one up. A later commit
//! is held behind it, and merges over it. A dma-buf the compositor copies at
//! the commit is done with then, and its release point is signalled at once;
//! one the GPU shows uncopied, once neither any surface nor any in-flight GPU
//! frame still holds it (see `shm.rs`).
//!
//! The table offers it to the shell and to every app.

use std::{
    borrow::Cow,
    os::fd::{AsFd, OwnedFd},
    rc::Rc,
};

use fulcrum_sys::syncobj::{self, Timeline};
use fulcrum_wire::protocol::{
    linux_drm_syncobj_v1::{
        wp_linux_drm_syncobj_manager_v1, wp_linux_drm_syncobj_surface_v1, wp_linux_drm_syncobj_timeline_v1,
    },
    wayland::wl_display,
};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    event_loop::Token,
    log,
    model::{
        explicit_sync::Held,
        globals::GlobalKind,
        ids::{BufferId, ClientId, SurfaceId, TimelineId},
        shm::Source,
        surface::Pending,
        timeline::Point,
    },
};

/// The `wp_linux_drm_syncobj_manager_v1` version Fulcrum offers.
pub(crate) const EXPLICIT_SYNC_VERSION: u32 = 1;

/// Whether the kernel can wake an eventfd at a point of a timeline on the
/// device, which holding a commit for its acquire point needs.
fn can_wait(device: &Rc<OwnedFd>) -> bool {
    syncobj::create_exported(device.as_fd())
        .and_then(|exported| Timeline::import(device, exported.as_fd()))
        .and_then(|timeline| timeline.eventfd(1))
        .is_ok()
}

impl State {
    /// Offers explicit sync on a DRM device, if the device has timeline
    /// syncobjs and the kernel can wake an eventfd at a point of one. The
    /// table still decides who sees it.
    pub fn offer_explicit_sync(&mut self, device: OwnedFd) {
        if !syncobj::supported(device.as_fd()) {
            log::info!("no explicit sync: the DRM device has no timeline syncobjs");
            return;
        }
        let device = Rc::new(device);
        if !can_wait(&device) {
            log::info!("no explicit sync: the kernel cannot wake an eventfd at a timeline point");
            return;
        }
        self.explicit_sync.device = Some(device);
        self.add_global(
            &wp_linux_drm_syncobj_manager_v1::INFO,
            EXPLICIT_SYNC_VERSION,
            GlobalKind::ExplicitSync,
        );
    }

    pub(crate) fn explicit_sync_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        request: wp_linux_drm_syncobj_manager_v1::Request,
    ) -> Result<(), ProtocolError> {
        let fail = |code, message: String| ProtocolError { object, code, message };
        match request {
            wp_linux_drm_syncobj_manager_v1::Request::Destroy => {}
            wp_linux_drm_syncobj_manager_v1::Request::GetSurface { id, surface } => {
                let surface_id = self.checked_surface(client_id, surface);
                if self.live_surface(surface_id).syncobj.is_some() {
                    return Err(fail(
                        wp_linux_drm_syncobj_manager_v1::error::SURFACE_EXISTS,
                        format!("wl_surface#{} already has a syncobj surface", surface.0),
                    ));
                }
                let client = self.dispatching_client(client_id);
                client.create(
                    id,
                    Cow::Borrowed(wp_linux_drm_syncobj_surface_v1::NAME),
                    Some(&wp_linux_drm_syncobj_surface_v1::INFO),
                    1,
                    ObjectKind::SyncobjSurface(surface_id),
                )?;
                if let Some(state) = self.find_surface_mut(surface_id) {
                    state.syncobj = Some(id.0);
                }
            }
            wp_linux_drm_syncobj_manager_v1::Request::ImportTimeline { id, fd } => {
                let Some(device) = &self.explicit_sync.device else {
                    return Err(fail(
                        wp_linux_drm_syncobj_manager_v1::error::INVALID_TIMELINE,
                        "the compositor has no DRM device".into(),
                    ));
                };
                let timeline = Timeline::import(device, fd.as_fd()).map_err(|error| {
                    fail(
                        wp_linux_drm_syncobj_manager_v1::error::INVALID_TIMELINE,
                        format!("not a timeline: {error}"),
                    )
                })?;
                self.explicit_sync.next += 1;
                let timeline_id = self.explicit_sync.next;
                let client = self.dispatching_client(client_id);
                client.create(
                    id,
                    Cow::Borrowed(wp_linux_drm_syncobj_timeline_v1::NAME),
                    Some(&wp_linux_drm_syncobj_timeline_v1::INFO),
                    1,
                    ObjectKind::SyncobjTimeline(timeline_id),
                )?;
                self.explicit_sync.timelines.insert(timeline_id, Rc::new(timeline));
            }
        }
        Ok(())
    }

    pub(crate) fn syncobj_surface_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        surface_id: SurfaceId,
        request: wp_linux_drm_syncobj_surface_v1::Request,
    ) -> Result<(), ProtocolError> {
        let fail = |code, message: String| ProtocolError { object, code, message };
        let (timeline, point_hi, point_lo, acquire) = match request {
            wp_linux_drm_syncobj_surface_v1::Request::Destroy => {
                if let Some(surface) = self.find_surface_mut(surface_id) {
                    surface.syncobj = None;
                }
                return Ok(());
            }
            wp_linux_drm_syncobj_surface_v1::Request::SetAcquirePoint {
                timeline,
                point_hi,
                point_lo,
            } => (timeline, point_hi, point_lo, true),
            wp_linux_drm_syncobj_surface_v1::Request::SetReleasePoint {
                timeline,
                point_hi,
                point_lo,
            } => (timeline, point_hi, point_lo, false),
        };
        let Some(timeline) = self
            .client(client_id)
            .and_then(|client| client.objects.get(&timeline.0))
            .and_then(|found| match found.kind {
                ObjectKind::SyncobjTimeline(id) => self.explicit_sync.timelines.get(&id).cloned(),
                _ => None,
            })
        else {
            unreachable!("the dispatch checked the argument's interface");
        };
        let Some(surface) = self.find_surface_mut(surface_id) else {
            return Err(fail(
                wp_linux_drm_syncobj_surface_v1::error::NO_SURFACE,
                "the surface was destroyed".into(),
            ));
        };
        let point = Point {
            timeline,
            point: (u64::from(point_hi) << 32) | u64::from(point_lo),
        };
        if acquire {
            surface.pending.acquire = Some(point);
        } else {
            surface.pending.release = Some(point);
        }
        Ok(())
    }

    /// Lets go of a timeline, when its object is destroyed or its client is
    /// gone. A point a surface already set keeps the timeline, as the
    /// protocol says, until the commit it belongs to is done with.
    pub(crate) fn forget_timeline(&mut self, timeline: TimelineId) {
        self.explicit_sync.timelines.remove(&timeline);
    }

    /// How many timelines clients hold objects for.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn timelines_held(&self) -> usize {
        self.explicit_sync.timelines.len()
    }

    /// Checks a commit's points, as the protocol says, on a surface with a
    /// syncobj surface.
    pub(crate) fn check_points(&self, id: SurfaceId, state: &Pending) -> Result<(), ProtocolError> {
        let Some(object) = self.surface(id).and_then(|surface| surface.syncobj) else {
            return Ok(());
        };
        let fail = |code, message: &str| ProtocolError {
            object,
            code,
            message: message.into(),
        };
        use wp_linux_drm_syncobj_surface_v1::error;
        match state.attached() {
            Some(Some(buffer)) => {
                if state.acquire.is_none() {
                    return Err(fail(
                        error::NO_ACQUIRE_POINT,
                        "a buffer was committed with no acquire point",
                    ));
                }
                if state.release.is_none() {
                    return Err(fail(
                        error::NO_RELEASE_POINT,
                        "a buffer was committed with no release point",
                    ));
                }
                let dmabuf = self
                    .buffers
                    .get(&buffer)
                    .is_some_and(|buffer| matches!(buffer.source, Source::Dmabuf { .. } | Source::Gpu { .. }));
                if !dmabuf {
                    return Err(fail(error::UNSUPPORTED_BUFFER, "explicit sync is for dma-bufs"));
                }
            }
            _ => {
                if state.acquire.is_some() || state.release.is_some() {
                    return Err(fail(error::NO_BUFFER, "points were set with no buffer"));
                }
            }
        }
        if let (Some(acquire), Some(release)) = (&state.acquire, &state.release)
            && Rc::ptr_eq(&acquire.timeline, &release.timeline)
            && release.point <= acquire.point
        {
            return Err(fail(
                error::CONFLICTING_POINTS,
                "the release point is not after the acquire point on its timeline",
            ));
        }
        Ok(())
    }

    /// Takes the frame callbacks of a commit that still waits for its buffer.
    pub(crate) fn take_held_frames(&mut self, id: SurfaceId) -> Vec<u32> {
        let held = self.explicit_sync.held.get_mut(&id);
        held.map_or_else(Vec::new, |held| std::mem::take(&mut held.state.frames))
    }

    /// Holds a commit whose acquire point or implicit dma-buf read fence is
    /// not signalled yet, or one that must wait behind a held commit. `None`
    /// if it was held, `Some((pending, held_buffer))` if ready to apply now
    /// (with `held_buffer` to pass to [`State::finish_held_buffer`] after
    /// applying), or the client's `no_memory` error if an explicit-sync wait
    /// cannot be set up.
    pub(crate) fn hold_commit(
        &mut self,
        id: SurfaceId,
        state: Pending,
    ) -> Result<Option<(Pending, Option<BufferId>)>, ProtocolError> {
        let held = self.explicit_sync.held.remove(&id);
        let replaces = held.is_some();
        if let Some(mut prev) = held {
            if state.buffer.is_none() && state.acquire.is_none() && !held_ready(&prev) {
                let (merged, discarded) = state.over(prev.state);
                if !discarded.is_empty()
                    && let Some(client_id) = self.surface(id).map(|surface| surface.client)
                {
                    self.discard_feedback(client_id, discarded);
                }
                prev.state = merged;
                self.explicit_sync.held.insert(id, prev);
                return Ok(None);
            }
            self.unwatch(prev.event.as_fd());
            drop(prev.event);
            let prev_implicit = prev.state.acquire.is_none();
            let prev_held_buf = prev.held_buffer;
            let superseded = state.buffer.is_some() && state.buffer != prev.state.buffer;
            let (merged, discarded) = state.over(prev.state);
            if !discarded.is_empty()
                && let Some(client_id) = self.surface(id).map(|surface| surface.client)
            {
                self.discard_feedback(client_id, discarded);
            }
            let keep_for_apply = if superseded {
                if let Some(old_buf) = prev_held_buf {
                    self.discard_held_buffer(old_buf, prev_implicit);
                }
                None
            } else {
                prev_held_buf
            };
            let result = self.hold_merged_commit(id, merged, replaces);
            return match result {
                Ok(None) => {
                    if let Some(old_buf) = keep_for_apply {
                        self.finish_held_buffer(old_buf);
                    }
                    Ok(None)
                }
                Ok(Some(ready)) => Ok(Some((ready, keep_for_apply))),
                Err(error) => {
                    if let Some(old_buf) = keep_for_apply {
                        self.finish_held_buffer(old_buf);
                    }
                    Err(error)
                }
            };
        }
        Ok(self.hold_merged_commit(id, state, replaces)?.map(|ready| (ready, None)))
    }

    fn hold_merged_commit(
        &mut self,
        id: SurfaceId,
        state: Pending,
        replaces: bool,
    ) -> Result<Option<Pending>, ProtocolError> {
        if let Some(acquire) = state.acquire.as_ref() {
            let signalled = acquire.timeline.signalled().unwrap_or(0);
            if signalled >= acquire.point {
                return Ok(Some(state));
            }
            if !replaces
                && let Some(client) = self.surface(id).map(|surface| surface.client)
                && self.may_hold_descriptor(client).is_err()
            {
                return Ok(Some(state));
            }
            let event = match acquire.timeline.eventfd(acquire.point) {
                Ok(event) => event,
                Err(error) => {
                    signal_release(state.release);
                    return Err(ProtocolError {
                        object: 1,
                        code: wl_display::error::NO_MEMORY,
                        message: format!("cannot wait for a buffer's acquire point: {error}"),
                    });
                }
            };
            return self.hold_commit_on_fd(id, state, event, true);
        }
        let Some(Some(buffer_id)) = state.buffer else {
            return Ok(Some(state));
        };
        if !self.has_implicit_dmabuf_fds(buffer_id) {
            return Ok(Some(state));
        }
        if !replaces
            && let Some(client) = self.surface(id).map(|surface| surface.client)
            && self.may_hold_descriptor(client).is_err()
        {
            return Ok(Some(state));
        }
        let Some(fence) = self.implicit_dmabuf_fence(buffer_id) else {
            return Ok(Some(state));
        };
        self.hold_commit_on_fd(id, state, fence, false)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn hold_focused_commit_for_test(&mut self, fence: OwnedFd) -> bool {
        let Some(surface) = self.keyboard_focus_surface() else {
            return false;
        };
        self.hold_commit_on_fd(surface, Pending::default(), fence, false)
            .is_ok_and(|ready| ready.is_none())
    }

    fn hold_commit_on_fd(
        &mut self,
        id: SurfaceId,
        state: Pending,
        event: OwnedFd,
        protocol_error_on_fail: bool,
    ) -> Result<Option<Pending>, ProtocolError> {
        match self.watch_as(event.as_fd(), Token::Held(id), false) {
            Ok(()) => {
                let held_buffer = state.buffer.flatten().filter(|buf| self.buffers.contains_key(buf));
                if let Some(buf) = held_buffer {
                    self.retain_held_buffer(buf);
                }
                self.explicit_sync.held.insert(
                    id,
                    Held {
                        state,
                        event,
                        held_buffer,
                    },
                );
                Ok(None)
            }
            Err(error) if protocol_error_on_fail => {
                signal_release(state.release);
                Err(ProtocolError {
                    object: 1,
                    code: wl_display::error::NO_MEMORY,
                    message: format!("cannot wait for a buffer's acquire point: {error}"),
                })
            }
            Err(error) => {
                log::warning!("could not watch implicit dma-buf fence: {error}");
                Ok(Some(state))
            }
        }
    }

    fn has_implicit_dmabuf_fds(&self, buffer_id: BufferId) -> bool {
        matches!(
            self.buffers.get(&buffer_id).map(|buffer| &buffer.source),
            Some(Source::Gpu { dmabuf_fds, .. }) if !dmabuf_fds.is_empty()
        )
    }

    fn implicit_dmabuf_fence(&self, buffer_id: BufferId) -> Option<OwnedFd> {
        let Source::Gpu { dmabuf_fds, .. } = &self.buffers.get(&buffer_id)?.source else {
            return None;
        };
        let mut merged: Option<OwnedFd> = None;
        for fd in dmabuf_fds {
            let sync_fd = match fulcrum_sys::dmabuf::export_read_sync_file(fd.as_fd()) {
                Ok(sync_fd) => sync_fd,
                Err(error) => {
                    if !is_export_unsupported(&error) {
                        log::warning!("could not export implicit dma-buf fence: {error}");
                    }
                    continue;
                }
            };
            if fulcrum_sys::dmabuf::sync_file_ready(sync_fd.as_fd()) {
                continue;
            }
            merged = match merged {
                None => Some(sync_fd),
                Some(existing) => Some(merge_or_wait_sync_files(existing, sync_fd)),
            };
        }
        merged
    }

    pub(crate) fn held_commit_ready(&self, id: SurfaceId) -> bool {
        self.explicit_sync.held.get(&id).is_some_and(held_ready)
    }

    /// A surface is gone: a commit it held goes with it, its buffer is done
    /// with, and any held presentation feedback is discarded when `tell` is set.
    pub(crate) fn forget_held(&mut self, id: SurfaceId, tell: bool) {
        if let Some(mut held) = self.explicit_sync.held.remove(&id) {
            self.unwatch(held.event.as_fd());
            let release_if_unused = held.state.acquire.is_none();
            signal_release(held.state.release.take());
            if tell
                && !held.state.presentation.is_empty()
                && let Some(client_id) = self.surface(id).map(|surface| surface.client)
            {
                self.discard_feedback(client_id, std::mem::take(&mut held.state.presentation));
            }
            if let Some(buffer_id) = held.held_buffer {
                self.discard_held_buffer(buffer_id, release_if_unused);
            }
        }
    }
}

/// The compositor is done with a buffer: its release point is signalled.
pub(crate) fn signal_release(release: Option<Point>) {
    if let Some(release) = release
        && let Err(error) = release.timeline.signal(release.point)
    {
        log::warning!("could not signal a release point: {error}");
    }
}

fn is_export_unsupported(error: &std::io::Error) -> bool {
    if error.kind() == std::io::ErrorKind::Unsupported
        || (error.kind() == std::io::ErrorKind::InvalidInput && error.raw_os_error().is_none())
    {
        return true;
    }
    matches!(
        error.raw_os_error().map(rustix::io::Errno::from_raw_os_error),
        Some(rustix::io::Errno::NOTTY | rustix::io::Errno::NOSYS | rustix::io::Errno::OPNOTSUPP)
    )
}

fn merge_or_wait_sync_files(existing: OwnedFd, next: OwnedFd) -> OwnedFd {
    match fulcrum_sys::dmabuf::merge_sync_files(existing.as_fd(), next.as_fd()) {
        Ok(combined) => combined,
        Err(error) => {
            log::warning!("could not merge implicit dma-buf fences: {error}");
            let _ = fulcrum_sys::dmabuf::wait_sync_file(existing.as_fd());
            next
        }
    }
}

fn held_ready(held: &Held) -> bool {
    if let Some(acquire) = &held.state.acquire
        && acquire.timeline.signalled().unwrap_or(0) >= acquire.point
    {
        return true;
    }
    fulcrum_sys::dmabuf::sync_file_ready(held.event.as_fd())
}

#[cfg(test)]
mod tests {
    use std::{os::unix::net::UnixStream, time::Duration};

    use fulcrum_wire::socket::Connection;
    use rustix::event::{EventfdFlags, eventfd};

    use super::*;
    use crate::{
        client::Client,
        identity::Identity,
        model::{
            shm::Buffer,
            surface::{Current, Role, ShownState, Surface},
        },
    };

    fn state_with_surface() -> (State, SurfaceId, Connection) {
        let mut state = State::new().unwrap();
        let (server, peer) = UnixStream::pair().unwrap();
        state.clients.insert(1, Client::new(1, server, Identity::App).unwrap());
        let surface_id = state.next_resource();
        state.surfaces.insert(
            surface_id,
            Surface {
                client: 1,
                object: 10,
                pending: Pending::default(),
                cached: None,
                current: Current::default(),
                role: Role::None,
                parent: None,
                stack: vec![surface_id],
                pending_stack: None,
                position: (0, 0),
                pending_position: None,
                sync: true,
                commits: 0,
                entered: Vec::new(),
                viewport: None,
                fractional_scale: None,
                fractional_sent: 0,
                kde_client_frame: None,
                syncobj: None,
                shown: ShownState::Never,
                first_counted_commit: None,
            },
        );
        (state, surface_id, Connection::new(peer).unwrap())
    }

    #[test]
    fn implicit_fence_holds_commit_merges_metadata_and_applies_when_signalled() {
        let (mut state, surface_id, _peer) = state_with_surface();
        let baseline_fds = state.descriptors_held();

        let fence = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap();
        let trigger = fence.try_clone().unwrap();
        let pending = Pending {
            frames: vec![101],
            ..Default::default()
        };
        assert!(
            state
                .hold_commit_on_fd(surface_id, pending, fence, false)
                .unwrap()
                .is_none()
        );
        assert_eq!(state.descriptors_held(), baseline_fds + 1);
        assert_eq!(state.surfaces[&surface_id].commits, 0);

        let metadata_only = Pending {
            frames: vec![102],
            ..Default::default()
        };
        assert!(state.hold_commit(surface_id, metadata_only).unwrap().is_none());
        assert_eq!(state.descriptors_held(), baseline_fds + 1);

        state.turn(Some(Duration::from_millis(5))).unwrap();
        assert_eq!(state.surfaces[&surface_id].commits, 0);

        rustix::io::write(&trigger, &1u64.to_ne_bytes()).unwrap();
        state.turn(Some(Duration::from_millis(50))).unwrap();
        assert_eq!(state.surfaces[&surface_id].commits, 1);
        assert_eq!(state.surfaces[&surface_id].current.frames, vec![101, 102]);
        assert_eq!(state.descriptors_held(), baseline_fds);
    }

    #[test]
    fn superseding_and_forgetting_held_implicit_commit_releases_unused_buffers() {
        let (mut state, surface_id, mut peer) = state_with_surface();
        let pool_id = state.next_resource();
        let buf_a = state.next_resource();
        let buf_b = state.next_resource();
        state
            .buffers
            .insert(buf_a, Buffer::new(1, 51, Source::Pool(pool_id), 0, (4, 4), 16, 0));
        state
            .buffers
            .insert(buf_b, Buffer::new(1, 52, Source::Pool(pool_id), 0, (4, 4), 16, 0));
        let baseline_fds = state.descriptors_held();

        let fence_a = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap();
        let pending_a = Pending {
            buffer: Some(Some(buf_a)),
            ..Default::default()
        };
        assert!(
            state
                .hold_commit_on_fd(surface_id, pending_a, fence_a, false)
                .unwrap()
                .is_none()
        );
        assert_eq!(state.descriptors_held(), baseline_fds + 1);

        let pending_b = Pending {
            buffer: Some(Some(buf_b)),
            ..Default::default()
        };
        let applied = state.hold_commit(surface_id, pending_b).unwrap();
        assert!(applied.is_some());
        assert_eq!(state.descriptors_held(), baseline_fds);
        let _ = state.flush_clients();
        assert!(peer.fill().unwrap() > 0);
        let msg = peer.next_message().unwrap().expect("wl_buffer.release for buf_a");
        assert_eq!(msg.header.object, 51);
        assert_eq!(msg.header.opcode, 0);

        let fence_b = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap();
        let pending_b2 = Pending {
            buffer: Some(Some(buf_b)),
            ..Default::default()
        };
        assert!(
            state
                .hold_commit_on_fd(surface_id, pending_b2, fence_b, false)
                .unwrap()
                .is_none()
        );
        state.forget_held(surface_id, true);
        assert_eq!(state.descriptors_held(), baseline_fds);
        let _ = state.flush_clients();
        assert!(peer.fill().unwrap() > 0);
        let msg = peer.next_message().unwrap().expect("wl_buffer.release for buf_b");
        assert_eq!(msg.header.object, 52);
        assert_eq!(msg.header.opcode, 0);
    }

    #[test]
    fn destroying_wl_buffer_while_commit_is_held_still_latches_without_unmapping() {
        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let texture = Rc::new(gles.upload(4, 4, &[0xff40_80c0; 16]).unwrap());
        let (mut state, surface_id, mut peer) = state_with_surface();
        let buffer_id = state.next_resource();
        state.buffers.insert(
            buffer_id,
            Buffer::new(
                1,
                61,
                Source::Gpu {
                    texture,
                    fourcc: fulcrum_sys::drm::FORMAT_XRGB8888,
                    modifier: 0,
                    capture_target: None,
                    dmabuf_fds: Vec::new(),
                },
                0,
                (4, 4),
                16,
                crate::image::format::XRGB8888,
            ),
        );

        let fence = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap();
        let trigger = fence.try_clone().unwrap();
        let pending = Pending {
            buffer: Some(Some(buffer_id)),
            ..Default::default()
        };
        assert!(
            state
                .hold_commit_on_fd(surface_id, pending, fence, false)
                .unwrap()
                .is_none()
        );

        state.forget_buffer(buffer_id);
        assert!(state.buffers.contains_key(&buffer_id));
        assert!(!state.buffers[&buffer_id].object_alive);

        rustix::io::write(&trigger, &1u64.to_ne_bytes()).unwrap();
        state.turn(Some(Duration::from_millis(50))).unwrap();

        assert!(state.surfaces[&surface_id].current.content.is_some());
        assert!(!state.buffers.contains_key(&buffer_id));
        let _ = state.flush_clients();
        assert_eq!(peer.fill().unwrap(), 0);
    }

    #[test]
    fn stale_held_token_does_not_apply_unsignalled_replacement_commit() {
        let (mut state, surface_id, _peer) = state_with_surface();
        let fence = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap();
        let trigger = fence.try_clone().unwrap();
        let pending = Pending {
            frames: vec![201],
            ..Default::default()
        };
        assert!(
            state
                .hold_commit_on_fd(surface_id, pending, fence, false)
                .unwrap()
                .is_none()
        );

        state.release_held(surface_id);
        assert_eq!(state.surfaces[&surface_id].commits, 0);
        assert!(state.explicit_sync.held.contains_key(&surface_id));

        rustix::io::write(&trigger, &1u64.to_ne_bytes()).unwrap();
        state.release_held(surface_id);
        assert_eq!(state.surfaces[&surface_id].commits, 1);
        assert_eq!(state.surfaces[&surface_id].current.frames, vec![201]);
    }

    #[test]
    fn superseding_held_commit_discards_old_presentation_feedback() {
        use fulcrum_wire::{NewId, protocol::presentation_time::wp_presentation_feedback};

        let (mut state, surface_id, mut peer) = state_with_surface();
        let pool_id = state.next_resource();
        let buf_a = state.next_resource();
        let buf_b = state.next_resource();
        state
            .buffers
            .insert(buf_a, Buffer::new(1, 51, Source::Pool(pool_id), 0, (4, 4), 16, 0));
        state
            .buffers
            .insert(buf_b, Buffer::new(1, 52, Source::Pool(pool_id), 0, (4, 4), 16, 0));

        let client = state.client_mut(1).unwrap();
        for fb in [81u32, 82, 83] {
            client
                .create(
                    NewId(fb),
                    Cow::Borrowed(wp_presentation_feedback::NAME),
                    Some(&wp_presentation_feedback::INFO),
                    1,
                    ObjectKind::PresentationFeedback,
                )
                .unwrap();
        }

        let fence_a = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap();
        let pending_a = Pending {
            buffer: Some(Some(buf_a)),
            presentation: vec![81],
            ..Default::default()
        };
        assert!(
            state
                .hold_commit_on_fd(surface_id, pending_a, fence_a, false)
                .unwrap()
                .is_none()
        );

        let metadata_only = Pending {
            presentation: vec![82],
            ..Default::default()
        };
        assert!(state.hold_commit(surface_id, metadata_only).unwrap().is_none());
        assert_eq!(state.explicit_sync.held[&surface_id].state.presentation, vec![81, 82]);

        let pending_b = Pending {
            buffer: Some(Some(buf_b)),
            presentation: vec![83],
            ..Default::default()
        };
        let (merged, _) = state
            .hold_commit(surface_id, pending_b)
            .unwrap()
            .expect("replacement without fence is ready");
        assert_eq!(merged.presentation, vec![83]);

        let _ = state.flush_clients();
        assert!(peer.fill().unwrap() > 0);
        let mut discarded = Vec::new();
        while let Some(msg) = peer.next_message().unwrap() {
            if msg.header.opcode == 2 {
                discarded.push(msg.header.object);
            }
        }
        assert_eq!(discarded, vec![81, 82]);
        assert!(!state.clients[&1].objects.contains_key(&81));
        assert!(!state.clients[&1].objects.contains_key(&82));
        assert!(state.clients[&1].objects.contains_key(&83));

        let fence_c = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap();
        assert!(
            state
                .hold_commit_on_fd(surface_id, merged, fence_c, false)
                .unwrap()
                .is_none()
        );
        state.forget_held(surface_id, true);
        let _ = state.flush_clients();
        assert!(peer.fill().unwrap() > 0);
        let mut destroyed_discarded = Vec::new();
        while let Some(msg) = peer.next_message().unwrap() {
            if msg.header.opcode == 2 {
                destroyed_discarded.push(msg.header.object);
            }
        }
        assert_eq!(destroyed_discarded, vec![83]);
        assert!(!state.clients[&1].objects.contains_key(&83));
    }

    #[test]
    fn merge_or_wait_sync_files_preserves_second_fence_when_merge_fails() {
        let first = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap();
        rustix::io::write(&first, &1u64.to_ne_bytes()).unwrap();
        let second = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap();
        let trigger_second = second.try_clone().unwrap();

        let kept = merge_or_wait_sync_files(first, second);
        assert!(!fulcrum_sys::dmabuf::sync_file_ready(kept.as_fd()));

        rustix::io::write(&trigger_second, &1u64.to_ne_bytes()).unwrap();
        assert!(fulcrum_sys::dmabuf::sync_file_ready(kept.as_fd()));
    }
}
