//! Explicit sync: a commit waits for its acquire point, and the compositor
//! signals its release point when it is done with the buffer.
//!
//! These need a render node with timeline syncobjs, which CI's machines
//! have not. Where there is none, each test says so and passes. A unit test
//! in `src/state/mod.rs` covers, with no device, that a destroyed timeline is
//! let go.

use crate::{common, evidence::FlipBackend};

use std::{
    os::fd::{AsFd, OwnedFd},
    rc::Rc,
};

use common::{Compositor, OUTPUT_SIZE, own_uid};
use crowbar_probe::{Client, Toplevel};
use fulcrum_sys::syncobj::{self, Timeline};
use fulcrum_wire::{
    ObjectId,
    protocol::{
        linux_dmabuf_v1::{zwp_linux_buffer_params_v1, zwp_linux_dmabuf_v1},
        linux_drm_syncobj_v1::{
            wp_linux_drm_syncobj_manager_v1, wp_linux_drm_syncobj_surface_v1, wp_linux_drm_syncobj_timeline_v1,
        },
        wayland::{wl_callback, wl_compositor, wl_subcompositor, wl_subsurface, wl_surface},
        xdg_shell::xdg_toplevel,
    },
};

const RED: u32 = 0xffc0_2020;
const BLUE: u32 = 0xff20_20c0;

fn render_node() -> Option<OwnedFd> {
    let path = std::fs::read_dir("/dev/dri")
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("renderD"))
        })?;
    let fd: OwnedFd = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .ok()?
        .into();
    syncobj::supported(fd.as_fd()).then_some(fd)
}

/// A compositor that offers explicit sync on this machine's render node, and
/// the test's own descriptor of the node.
fn compositor() -> Option<(Compositor, Rc<OwnedFd>)> {
    let Some(node) = render_node() else {
        fulcrum_sys::skip::skipped("no render node with timeline syncobjs");
        return None;
    };
    let offered = node.try_clone().unwrap();
    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.add_output("TEST-1", OUTPUT_SIZE, 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
        state.offer_explicit_sync(offered);
    });
    Some((compositor, Rc::new(node)))
}

/// A one-colour "dma-buf" of 64x48 as a memfd, and its buffer.
fn dmabuf_buffer(client: &mut Client, argb: u32) -> u32 {
    let fd = rustix::fs::memfd_create("test-dmabuf", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
    let bytes: Vec<u8> = std::iter::repeat_n(argb.to_le_bytes(), 64 * 48).flatten().collect();
    rustix::io::write(&fd, &bytes).unwrap();
    let dmabuf = client.bind(zwp_linux_dmabuf_v1::NAME, 4).unwrap();
    let params = client.new_id(zwp_linux_buffer_params_v1::NAME);
    client
        .request(dmabuf, zwp_linux_dmabuf_v1::Request::CreateParams { params_id: params })
        .unwrap();
    client
        .request(
            params.0,
            zwp_linux_buffer_params_v1::Request::Add {
                fd,
                plane_idx: 0,
                offset: 0,
                stride: 64 * 4,
                modifier_hi: 0,
                modifier_lo: 0,
            },
        )
        .unwrap();
    let buffer = client.new_id("wl_buffer");
    client
        .request(
            params.0,
            zwp_linux_buffer_params_v1::Request::CreateImmed {
                buffer_id: buffer,
                width: 64,
                height: 48,
                format: u32::from_le_bytes(*b"XR24"),
                flags: 0,
            },
        )
        .unwrap();
    buffer.0
}

struct Synced {
    client: Client,
    window: Toplevel,
    syncobj_surface: u32,
    /// The client's timeline object, and the test's own handle on it.
    timeline: u32,
    handle: Timeline,
}

fn synced(compositor: &Compositor, node: &Rc<OwnedFd>) -> Synced {
    let mut client = compositor.app();
    let window = client.open_toplevel("app", "test.app", (64, 48), RED).unwrap();
    let manager = client.bind(wp_linux_drm_syncobj_manager_v1::NAME, 1).unwrap();
    let exported = syncobj::create_exported(node.as_fd()).unwrap();
    let handle = Timeline::import(node, exported.as_fd()).unwrap();
    let timeline = client.new_id(wp_linux_drm_syncobj_timeline_v1::NAME);
    client
        .request(
            manager,
            wp_linux_drm_syncobj_manager_v1::Request::ImportTimeline {
                id: timeline,
                fd: exported,
            },
        )
        .unwrap();
    let syncobj_surface = client.new_id(wp_linux_drm_syncobj_surface_v1::NAME);
    client
        .request(
            manager,
            wp_linux_drm_syncobj_manager_v1::Request::GetSurface {
                id: syncobj_surface,
                surface: ObjectId(window.surface),
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    Synced {
        client,
        window,
        syncobj_surface: syncobj_surface.0,
        timeline: timeline.0,
        handle,
    }
}

fn point(client: &mut Client, syncobj_surface: u32, timeline: u32, acquire: bool, point: u64) {
    let (point_hi, point_lo) = ((point >> 32) as u32, point as u32);
    let request = if acquire {
        wp_linux_drm_syncobj_surface_v1::Request::SetAcquirePoint {
            timeline: ObjectId(timeline),
            point_hi,
            point_lo,
        }
    } else {
        wp_linux_drm_syncobj_surface_v1::Request::SetReleasePoint {
            timeline: ObjectId(timeline),
            point_hi,
            point_lo,
        }
    };
    client.request(syncobj_surface, request).unwrap();
}

fn attach_and_commit(client: &mut Client, surface: u32, buffer: u32) {
    client
        .request(
            surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(buffer)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
    client.request(surface, wl_surface::Request::Commit).unwrap();
}

#[test]
fn a_commit_waits_for_its_acquire_point_and_its_release_point_is_signalled() {
    let Some((compositor, node)) = compositor() else { return };
    let mut synced = synced(&compositor, &node);
    let buffer = dmabuf_buffer(&mut synced.client, BLUE);
    point(&mut synced.client, synced.syncobj_surface, synced.timeline, true, 1);
    point(&mut synced.client, synced.syncobj_surface, synced.timeline, false, 2);

    attach_and_commit(&mut synced.client, synced.window.surface, buffer);
    synced.client.roundtrip().unwrap();

    assert_eq!(
        compositor.screen(0).pixel(60, 60),
        Some(RED),
        "drawn before its acquire point"
    );
    assert!(synced.handle.signalled().unwrap() < 2);

    synced.handle.signal(1).unwrap();
    synced.client.roundtrip().unwrap();
    compositor.wait_until_still();

    assert_eq!(
        compositor.screen(0).pixel(60, 60),
        Some(BLUE),
        "not drawn after its acquire point"
    );
    assert_eq!(
        synced.handle.signalled().unwrap(),
        2,
        "the release point was not signalled"
    );
}

/// A client makes and destroys timelines whenever it rebuilds a swapchain.
/// The compositor lets each go with its object, and a point already set on
/// a destroyed timeline still counts, as the protocol says.
#[test]
fn a_destroyed_timeline_is_let_go_and_a_point_already_set_on_it_still_counts() {
    let Some((compositor, node)) = compositor() else { return };
    let mut synced = synced(&compositor, &node);
    let manager = synced.client.bind(wp_linux_drm_syncobj_manager_v1::NAME, 1).unwrap();
    for _ in 0..32 {
        let timeline = synced.client.new_id(wp_linux_drm_syncobj_timeline_v1::NAME);
        let fd = syncobj::create_exported(node.as_fd()).unwrap();
        synced
            .client
            .request(
                manager,
                wp_linux_drm_syncobj_manager_v1::Request::ImportTimeline { id: timeline, fd },
            )
            .unwrap();
        synced
            .client
            .request(timeline.0, wp_linux_drm_syncobj_timeline_v1::Request::Destroy)
            .unwrap();
    }
    synced.client.roundtrip().unwrap();
    assert_eq!(
        compositor.with(|state| state.timelines_held()),
        1,
        "the compositor holds timelines whose objects were destroyed"
    );

    let buffer = dmabuf_buffer(&mut synced.client, BLUE);
    point(&mut synced.client, synced.syncobj_surface, synced.timeline, true, 1);
    point(&mut synced.client, synced.syncobj_surface, synced.timeline, false, 2);
    synced
        .client
        .request(synced.timeline, wp_linux_drm_syncobj_timeline_v1::Request::Destroy)
        .unwrap();
    attach_and_commit(&mut synced.client, synced.window.surface, buffer);
    synced.client.roundtrip().unwrap();

    assert_eq!(compositor.with(|state| state.timelines_held()), 0);
    assert_eq!(
        compositor.screen(0).pixel(60, 60),
        Some(RED),
        "drawn before its acquire point"
    );

    synced.handle.signal(1).unwrap();
    synced.client.roundtrip().unwrap();
    compositor.wait_until_still();

    assert_eq!(
        compositor.screen(0).pixel(60, 60),
        Some(BLUE),
        "not drawn after its acquire point"
    );
    assert_eq!(
        synced.handle.signalled().unwrap(),
        2,
        "the release point was not signalled"
    );
}

/// A commit that waits for its acquire point costs the compositor an
/// eventfd. An app's commit waits only while the shell's reserve is whole,
/// and is applied at once when it is not; a commit in a held one's place
/// takes its eventfd's place (see `limits.rs`).
#[test]
fn an_apps_commit_does_not_wait_out_of_the_reserve() {
    use crowbar_compositor::limits;

    let Some((compositor, node)) = compositor() else { return };
    let mut first = synced(&compositor, &node);
    let mut second = synced(&compositor, &node);
    for synced in [&mut first, &mut second] {
        let buffer = dmabuf_buffer(&mut synced.client, BLUE);
        point(&mut synced.client, synced.syncobj_surface, synced.timeline, true, 1);
        point(&mut synced.client, synced.syncobj_surface, synced.timeline, false, 2);
        synced
            .client
            .request(
                synced.window.surface,
                wl_surface::Request::Attach {
                    buffer: Some(ObjectId(buffer)),
                    x: 0,
                    y: 0,
                },
            )
            .unwrap();
        synced.client.roundtrip().unwrap();
    }
    // Pre-create buffer before tightening the descriptor limit below.
    let later = dmabuf_buffer(&mut first.client, BLUE);
    first.client.roundtrip().unwrap();
    let before = compositor.with(|state| {
        let held = state.descriptors_held();
        state.set_descriptor_limit(held + limits::RESERVE + 1);
        held
    });

    let commit = |synced: &mut Synced| {
        synced
            .client
            .request(synced.window.surface, wl_surface::Request::Commit)
            .and_then(|()| synced.client.roundtrip())
    };
    commit(&mut first).unwrap();
    assert_eq!(
        compositor.with(|state| state.descriptors_held()),
        before + 1,
        "a held commit's eventfd is not counted"
    );

    commit(&mut second).unwrap();
    compositor.wait_until_still();
    assert_eq!(
        compositor.with(|state| state.descriptors_held()),
        before + 1,
        "a commit waited on a descriptor out of the reserve"
    );
    assert_eq!(
        second.handle.signalled().unwrap(),
        2,
        "the commit that could not wait was not applied"
    );

    // Replacing the held commit reuses its eventfd and supersedes release point 2, so use points 3/4.
    compositor.with(move |state| state.set_descriptor_limit(before + limits::RESERVE));
    point(&mut first.client, first.syncobj_surface, first.timeline, true, 3);
    point(&mut first.client, first.syncobj_surface, first.timeline, false, 4);
    first
        .client
        .request(
            first.window.surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(later)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
    commit(&mut first).unwrap();
    assert_eq!(
        compositor.with(|state| state.descriptors_held()),
        before + 1,
        "the commit in a held one's place did not wait"
    );

    assert_eq!(first.handle.signalled().unwrap(), 2);

    first.handle.signal(3).unwrap();
    first.client.roundtrip().unwrap();
    compositor.wait_until_still();
    assert_eq!(
        first.handle.signalled().unwrap(),
        4,
        "the held commit was never applied"
    );
}

/// Expects the compositor to refuse what `send` does with `code`.
fn refused(code: u32, send: impl FnOnce(&mut Synced)) {
    let Some((compositor, node)) = compositor() else { return };
    let mut synced = synced(&compositor, &node);
    send(&mut synced);
    assert!(synced.client.roundtrip().is_err(), "the compositor accepted it");
    let error = synced.client.error.clone().unwrap();
    assert_eq!(error.code, code, "{error:?}");
}

#[test]
fn the_explicit_sync_errors() {
    use wp_linux_drm_syncobj_surface_v1::error;
    refused(error::NO_ACQUIRE_POINT, |synced| {
        let buffer = dmabuf_buffer(&mut synced.client, BLUE);
        point(&mut synced.client, synced.syncobj_surface, synced.timeline, false, 2);
        attach_and_commit(&mut synced.client, synced.window.surface, buffer);
    });
    refused(error::NO_RELEASE_POINT, |synced| {
        let buffer = dmabuf_buffer(&mut synced.client, BLUE);
        point(&mut synced.client, synced.syncobj_surface, synced.timeline, true, 1);
        attach_and_commit(&mut synced.client, synced.window.surface, buffer);
    });
    refused(error::UNSUPPORTED_BUFFER, |synced| {
        let buffer = synced.client.shm_buffer((64, 48), BLUE).unwrap();
        point(&mut synced.client, synced.syncobj_surface, synced.timeline, true, 1);
        point(&mut synced.client, synced.syncobj_surface, synced.timeline, false, 2);
        let id = buffer.buffer;
        attach_and_commit(&mut synced.client, synced.window.surface, id);
    });
    refused(error::NO_BUFFER, |synced| {
        point(&mut synced.client, synced.syncobj_surface, synced.timeline, true, 1);
        synced
            .client
            .request(synced.window.surface, wl_surface::Request::Commit)
            .unwrap();
    });
    refused(error::CONFLICTING_POINTS, |synced| {
        let buffer = dmabuf_buffer(&mut synced.client, BLUE);
        point(&mut synced.client, synced.syncobj_surface, synced.timeline, true, 3);
        point(&mut synced.client, synced.syncobj_surface, synced.timeline, false, 3);
        attach_and_commit(&mut synced.client, synced.window.surface, buffer);
    });
}

#[test]
fn a_descriptor_that_is_not_a_timeline_is_refused() {
    let Some((compositor, _node)) = compositor() else {
        return;
    };
    let mut client = compositor.app();
    let manager = client.bind(wp_linux_drm_syncobj_manager_v1::NAME, 1).unwrap();
    let memfd = rustix::fs::memfd_create("not-a-timeline", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
    let timeline = client.new_id(wp_linux_drm_syncobj_timeline_v1::NAME);
    client
        .request(
            manager,
            wp_linux_drm_syncobj_manager_v1::Request::ImportTimeline {
                id: timeline,
                fd: memfd,
            },
        )
        .unwrap();

    assert!(client.roundtrip().is_err());
    assert_eq!(
        client.error.clone().unwrap().code,
        wp_linux_drm_syncobj_manager_v1::error::INVALID_TIMELINE
    );
}

#[test]
fn synchronized_subsurface_waits_for_acquire_point_on_parent_commit_and_desync() {
    let Some((compositor, node)) = compositor() else { return };
    let mut synced = synced(&compositor, &node);
    let wl_comp = synced.client.bind(wl_compositor::NAME, 4).unwrap();
    let subcomp = synced.client.bind(wl_subcompositor::NAME, 1).unwrap();
    let manager = synced.client.bind(wp_linux_drm_syncobj_manager_v1::NAME, 1).unwrap();

    let child = synced.client.new_id(wl_surface::NAME);
    synced
        .client
        .request(wl_comp, wl_compositor::Request::CreateSurface { id: child })
        .unwrap();
    let sub = synced.client.new_id(wl_subsurface::NAME);
    synced
        .client
        .request(
            subcomp,
            wl_subcompositor::Request::GetSubsurface {
                id: sub,
                surface: ObjectId(child.0),
                parent: ObjectId(synced.window.surface),
            },
        )
        .unwrap();
    let child_sync = synced.client.new_id(wp_linux_drm_syncobj_surface_v1::NAME);
    synced
        .client
        .request(
            manager,
            wp_linux_drm_syncobj_manager_v1::Request::GetSurface {
                id: child_sync,
                surface: ObjectId(child.0),
            },
        )
        .unwrap();

    let buf_parent = dmabuf_buffer(&mut synced.client, BLUE);
    point(&mut synced.client, child_sync.0, synced.timeline, true, 1);
    point(&mut synced.client, child_sync.0, synced.timeline, false, 2);
    attach_and_commit(&mut synced.client, child.0, buf_parent);
    synced
        .client
        .request(synced.window.surface, wl_surface::Request::Commit)
        .unwrap();
    synced.client.roundtrip().unwrap();
    compositor.wait_until_still();

    assert_eq!(
        compositor.screen(0).pixel(60, 60),
        Some(RED),
        "synchronized subsurface drew before its acquire point on parent commit"
    );
    assert!(synced.handle.signalled().unwrap() < 2);

    synced.handle.signal(1).unwrap();
    synced.client.roundtrip().unwrap();
    compositor.wait_until_still();

    assert_eq!(
        compositor.screen(0).pixel(60, 60),
        Some(BLUE),
        "synchronized subsurface did not draw after its acquire point"
    );
    assert_eq!(synced.handle.signalled().unwrap(), 2);

    let buf_desync = dmabuf_buffer(&mut synced.client, RED);
    point(&mut synced.client, child_sync.0, synced.timeline, true, 3);
    point(&mut synced.client, child_sync.0, synced.timeline, false, 4);
    attach_and_commit(&mut synced.client, child.0, buf_desync);
    synced.client.request(sub.0, wl_subsurface::Request::SetDesync).unwrap();
    synced.client.roundtrip().unwrap();
    compositor.wait_until_still();

    assert_eq!(
        compositor.screen(0).pixel(60, 60),
        Some(BLUE),
        "synchronized subsurface drew before its acquire point on set_desync"
    );
    assert!(synced.handle.signalled().unwrap() < 4);

    synced.handle.signal(3).unwrap();
    synced.client.roundtrip().unwrap();
    compositor.wait_until_still();

    assert_eq!(
        compositor.screen(0).pixel(60, 60),
        Some(RED),
        "desynced subsurface did not draw after its acquire point"
    );
    assert_eq!(synced.handle.signalled().unwrap(), 4);
}

#[test]
fn a_frame_held_for_the_gpu_is_answered_when_its_window_is_hidden() {
    let backend = FlipBackend::default();
    let Some((compositor, node)) = compositor() else { return };
    compositor.with(move |state| state.set_backend(backend));
    for (shown, hidden_by_null) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut synced = synced(&compositor, &node);
        let (surface, timeline) = (synced.window.surface, synced.timeline);
        let mut waiting = Vec::new();
        if !shown {
            synced.client.show(surface, None).unwrap();
            synced.client.request(surface, wl_surface::Request::Commit).unwrap();
            synced.client.roundtrip().unwrap();
        }
        synced.handle.signal(1).unwrap();
        for acquire in if shown { vec![1, 3] } else { vec![3] } {
            let buffer = dmabuf_buffer(&mut synced.client, BLUE);
            point(&mut synced.client, synced.syncobj_surface, timeline, true, acquire);
            point(&mut synced.client, synced.syncobj_surface, timeline, false, acquire + 1);
            let callback = synced.client.new_id(wl_callback::NAME);
            let frame = wl_surface::Request::Frame { callback };
            synced.client.request(surface, frame).unwrap();
            attach_and_commit(&mut synced.client, surface, buffer);
            synced.client.roundtrip().unwrap();
            waiting.push(callback.0);
        }
        synced.client.done.clear();
        if hidden_by_null {
            synced.client.show(surface, None).unwrap();
        } else {
            synced
                .client
                .request(synced.window.toplevel, xdg_toplevel::Request::Destroy)
                .unwrap();
        }
        synced.client.roundtrip().unwrap();
        let answered: Vec<u32> = synced
            .client
            .done
            .iter()
            .copied()
            .filter(|done| waiting.contains(done))
            .collect();
        assert_eq!(answered, waiting, "shown: {shown}, null: {hidden_by_null}");
    }
}

#[test]
fn what_a_window_holds_is_answered_when_it_is_hidden_before_the_gpu_drew_it() {
    let Some((compositor, node)) = compositor() else { return };
    let mut synced = synced(&compositor, &node);
    let (surface, timeline) = (synced.window.surface, synced.timeline);
    let child = synced.client.create_surface().unwrap();
    synced.client.subsurface(child, surface).unwrap();
    synced.client.show(surface, None).unwrap();
    synced.client.request(surface, wl_surface::Request::Commit).unwrap();
    synced.client.roundtrip().unwrap();
    let buffer = dmabuf_buffer(&mut synced.client, BLUE);
    point(&mut synced.client, synced.syncobj_surface, timeline, true, 1);
    point(&mut synced.client, synced.syncobj_surface, timeline, false, 2);
    attach_and_commit(&mut synced.client, surface, buffer);
    let buffer = synced.client.shm_buffer((50, 50), RED).unwrap();
    let callback = synced.client.new_id(wl_callback::NAME);
    synced
        .client
        .request(child, wl_surface::Request::Frame { callback })
        .unwrap();
    synced.client.show(child, Some(&buffer)).unwrap();
    synced.client.roundtrip().unwrap();
    assert!(!synced.client.callback_done(callback.0));
    synced.client.show(surface, None).unwrap();
    synced.client.roundtrip().unwrap();
    assert!(synced.client.callback_done(callback.0));
}
