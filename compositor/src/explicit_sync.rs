//! Explicit sync: `wp_linux_drm_syncobj_manager_v1`. A client of a GPU says
//! which point of a timeline its GPU signals when a buffer is ready to read
//! (the acquire point), and which point the compositor signals when it is
//! done with the buffer (the release point). Drivers without implicit sync,
//! as NVIDIA's, need it.
//!
//! A commit whose acquire point is not signalled yet is held, not waited for:
//! the kernel wakes an eventfd at that point, and the event loop applies the
//! commit then. The wait costs the compositor a descriptor, so an app's
//! commit waits only while the shell's reserve is whole, and is applied at
//! once when it is not (see `limits.rs`). A wait that cannot be set up for
//! any other reason is the client's `no_memory` error, and its release point
//! is signalled; Fulcrum offers explicit sync only where the
//! kernel can set one up.
//! A later commit is held behind it, and merges over it. A
//! dma-buf the compositor copies at the commit is done with then, and its
//! release point is signalled at once; one the GPU shows uncopied, when other
//! content replaces it (see `dmabuf.rs`).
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
        ids::{ClientId, SurfaceId, TimelineId},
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

    /// Holds a commit whose acquire point is not signalled yet, or one that
    /// must wait behind a held commit. `None` if it was held, and the
    /// client's `no_memory` error if its wait cannot be set up.
    pub(crate) fn hold_commit(&mut self, id: SurfaceId, state: Pending) -> Result<Option<Pending>, ProtocolError> {
        let held = self.explicit_sync.held.remove(&id);
        let replaces = held.is_some();
        let state = match held {
            Some(held) => {
                self.unwatch(held.event.as_fd());
                state.over(held.state)
            }
            None => state,
        };
        let waiting = state.acquire.as_ref().and_then(|acquire| {
            let signalled = acquire.timeline.signalled().unwrap_or(0);
            (signalled < acquire.point).then(|| acquire.clone())
        });
        let Some(acquire) = waiting else {
            return Ok(Some(state));
        };
        // Only charge the fd reserve for new waits; fall back to immediate commit if exhausted.
        if !replaces
            && let Some(client) = self.surface(id).map(|surface| surface.client)
            && self.may_hold_descriptor(client).is_err()
        {
            return Ok(Some(state));
        }
        let watched = acquire
            .timeline
            .eventfd(acquire.point)
            .and_then(|event| self.watch_as(event.as_fd(), Token::Held(id), false).map(|()| event));
        match watched {
            Ok(event) => {
                self.explicit_sync.held.insert(id, Held { state, event });
                Ok(None)
            }
            Err(error) => {
                State::signal_release(state.release);
                Err(ProtocolError {
                    object: 1,
                    code: wl_display::error::NO_MEMORY,
                    message: format!("cannot wait for a buffer's acquire point: {error}"),
                })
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

    /// A surface is gone: a commit it held goes with it, and its buffer is
    /// done with.
    pub(crate) fn forget_held(&mut self, id: SurfaceId) {
        if let Some(mut held) = self.explicit_sync.held.remove(&id) {
            self.unwatch(held.event.as_fd());
            State::signal_release(held.state.release.take());
        }
    }
}
