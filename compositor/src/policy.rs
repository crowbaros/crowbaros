//! What each client is offered.
//!
//! This is the one place that decides it: the shell, the person's apps, Lever's manager connection,
//! clients of a thread's Wayland socket, the person's `crowbar` command
//! on the person's actions socket, and the person's screen recorder on the
//! recorder's socket. The registry advertises a global to a
//! client, and lets the client bind it, only if [`offers`] says so.
//!
//! The shell, the person's apps, and a thread's clients are each offered every
//! global the compositor has, less a short list. A global the compositor gains
//! later is offered to them unless it is added to a list here. Lever's manager
//! connection is offered only `crowbar_agent_manager_v1`,
//! `crowbar_agent_context_v1`, and `crowbar_agent_tree_bridge_v1`, the person's actions socket only
//! `crowbar_windows_v1`, and the recorder's socket only what [`RECORDER_OFFERED`]
//! lists.
//!
//! A list can name a global the compositor does not create yet.

use crate::identity::Identity;

/// The standard virtual input globals and the wlr list of windows, offered on
/// a thread's Wayland socket alone. An app the person
/// starts, and the shell, get no virtual input.
#[cfg(any(test, feature = "test-support"))]
pub const THREAD_ONLY_INPUT: [&str; 3] = [
    "zwp_virtual_keyboard_manager_v1",
    "zwlr_virtual_pointer_manager_v1",
    "zwlr_foreign_toplevel_manager_v1",
];

/// What an app is refused: layer shell, so that only the shell draws the
/// bar, the dock, the launcher, the wallpaper, and the lock screen; session
/// lock, so that no app can lock the desktop or draw its lock screen;
/// security contexts, with which a client could make another way in; the
/// capture and foreign toplevel list globals, which are offered only on a
/// thread's Wayland socket, gated by its shares, and on the recorder's; every
/// `crowbar_agent_v1` global; and
/// the actions on windows and workspaces, which an app reaches only through
/// the `crowbar` command; and the virtual keyboard, the virtual
/// pointer, and the wlr list of windows, which are a thread's alone.
pub const APPS_REFUSED: &[&str] = &[
    "zwlr_layer_shell_v1",
    "ext_session_lock_manager_v1",
    "wp_security_context_manager_v1",
    "ext_foreign_toplevel_list_v1",
    "ext_image_copy_capture_manager_v1",
    "ext_output_image_capture_source_manager_v1",
    "ext_foreign_toplevel_image_capture_source_manager_v1",
    "crowbar_recorder_source_manager_v1",
    "crowbar_agent_manager_v1",
    "crowbar_agent_context_v1",
    "crowbar_agent_ops_v1",
    "crowbar_agent_tree_bridge_v1",
    "crowbar_windows_v1",
    "zwp_virtual_keyboard_manager_v1",
    "zwlr_virtual_pointer_manager_v1",
    "zwlr_foreign_toplevel_manager_v1",
];

/// What the shell is refused: security contexts, the capture and foreign
/// toplevel list globals, which are a thread's and the recorder's, all Agent globals, the actions on windows
/// and workspaces (the shell arranges windows over its own control channel), and the thread-only
/// virtual input and wlr list of windows.
pub const SHELL_REFUSED: &[&str] = &[
    "wp_security_context_manager_v1",
    "ext_foreign_toplevel_list_v1",
    "ext_image_copy_capture_manager_v1",
    "ext_output_image_capture_source_manager_v1",
    "ext_foreign_toplevel_image_capture_source_manager_v1",
    "crowbar_recorder_source_manager_v1",
    "crowbar_agent_manager_v1",
    "crowbar_agent_context_v1",
    "crowbar_agent_ops_v1",
    "crowbar_agent_tree_bridge_v1",
    "crowbar_windows_v1",
    "zwp_virtual_keyboard_manager_v1",
    "zwlr_virtual_pointer_manager_v1",
    "zwlr_foreign_toplevel_manager_v1",
];

/// What a client of a thread's Wayland socket is refused: layer shell, session
/// lock, security contexts, the recorder's capture sources, and Lever's manager global. It is offered every
/// standard desktop global except ordinary screencopy, plus the capture, foreign toplevel list, desktop
/// context, per-thread ops, window action, virtual keyboard, virtual pointer,
/// and wlr toplevel manager globals.
pub const THREAD_REFUSED: &[&str] = &[
    "zwlr_screencopy_manager_v1",
    "zwlr_layer_shell_v1",
    "ext_session_lock_manager_v1",
    "wp_security_context_manager_v1",
    "crowbar_recorder_source_manager_v1",
    "crowbar_agent_manager_v1",
    "crowbar_agent_tree_bridge_v1",
];

/// The globals offered on Lever's own Wayland manager connection.
pub const LEVER_OFFERED: &[&str] = &[
    "crowbar_agent_manager_v1",
    "crowbar_agent_context_v1",
    "crowbar_agent_tree_bridge_v1",
];

/// Drawing and output globals for an idle visit. Fulcrum handles all input.
pub const IDLE_ART_OFFERED: &[&str] = &[
    "wl_compositor",
    "wl_output",
    "wl_shm",
    "wl_subcompositor",
    "wp_fractional_scale_manager_v1",
    "wp_linux_drm_syncobj_manager_v1",
    "wp_presentation",
    "wp_viewporter",
    "xdg_wm_base",
    "zwp_linux_dmabuf_v1",
    "zxdg_decoration_manager_v1",
    "zxdg_output_manager_v1",
];

/// The globals offered on the person's actions socket.
pub const PERSON_OFFERED: &[&str] = &["crowbar_windows_v1"];

/// The globals offered on the recorder's socket: buffers to capture into, the
/// displays, the list of windows, and capture of either or of a region.
pub const RECORDER_OFFERED: &[&str] = &[
    "crowbar_recorder_source_manager_v1",
    "ext_foreign_toplevel_image_capture_source_manager_v1",
    "ext_foreign_toplevel_list_v1",
    "ext_image_copy_capture_manager_v1",
    "ext_output_image_capture_source_manager_v1",
    "wl_output",
    "wl_shm",
    "zwp_linux_dmabuf_v1",
    "zxdg_output_manager_v1",
];

/// Whether a client with this identity is offered the global with this
/// interface name.
pub fn offers(identity: &Identity, interface: &str) -> bool {
    match identity {
        Identity::Shell => !SHELL_REFUSED.contains(&interface),
        Identity::App => !APPS_REFUSED.contains(&interface),
        Identity::IdleArt => IDLE_ART_OFFERED.contains(&interface),
        Identity::Thread(_) => !THREAD_REFUSED.contains(&interface),
        Identity::Lever => LEVER_OFFERED.contains(&interface),
        Identity::Person => PERSON_OFFERED.contains(&interface),
        Identity::Recorder => RECORDER_OFFERED.contains(&interface),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESKTOP: [Identity; 2] = [Identity::Shell, Identity::App];
    const CAPTURE_GLOBALS: [&str; 4] = [
        "ext_foreign_toplevel_list_v1",
        "ext_image_copy_capture_manager_v1",
        "ext_output_image_capture_source_manager_v1",
        "ext_foreign_toplevel_image_capture_source_manager_v1",
    ];

    #[test]
    fn an_app_is_refused_layer_shell_session_lock_security_contexts_and_thread_capture() {
        for interface in APPS_REFUSED {
            assert!(!offers(&Identity::App, interface), "{interface}");
        }
    }

    #[test]
    fn both_decoration_protocols_are_offered_on_the_same_sockets() {
        for identity in [
            Identity::App,
            Identity::Shell,
            Identity::Thread(1),
            Identity::Lever,
            Identity::Person,
        ] {
            assert_eq!(
                offers(&identity, "org_kde_kwin_server_decoration_manager"),
                offers(&identity, "zxdg_decoration_manager_v1")
            );
        }
    }

    #[test]
    fn layer_shell_is_for_the_shell_alone() {
        assert!(offers(&Identity::Shell, "zwlr_layer_shell_v1"));
        assert!(!offers(&Identity::App, "zwlr_layer_shell_v1"));
        assert!(!offers(&Identity::Thread(1), "zwlr_layer_shell_v1"));
        assert!(!offers(&Identity::Lever, "zwlr_layer_shell_v1"));
    }

    #[test]
    fn capture_and_toplevel_list_globals_are_for_a_threads_socket_and_the_recorders_alone() {
        for interface in CAPTURE_GLOBALS {
            assert!(offers(&Identity::Thread(1), interface), "thread should get {interface}");
            assert!(
                offers(&Identity::Recorder, interface),
                "recorder should get {interface}"
            );
            assert!(!offers(&Identity::App, interface), "app must be refused {interface}");
            assert!(
                !offers(&Identity::Shell, interface),
                "shell must be refused {interface}"
            );
            assert!(
                !offers(&Identity::Lever, interface),
                "lever must be refused {interface}"
            );
        }
    }

    #[test]
    fn the_recorders_sources_are_for_its_own_socket_alone() {
        let interface = "crowbar_recorder_source_manager_v1";
        assert!(offers(&Identity::Recorder, interface));
        for identity in [
            Identity::Shell,
            Identity::App,
            Identity::IdleArt,
            Identity::Thread(1),
            Identity::Lever,
            Identity::Person,
        ] {
            assert!(!offers(&identity, interface), "{identity:?}");
        }
    }

    #[test]
    fn the_recorder_is_offered_nothing_it_could_act_with_or_a_global_gained_later() {
        for interface in APPS_REFUSED.iter().chain(&[
            "wl_compositor",
            "wl_seat",
            "wl_data_device_manager",
            "xdg_wm_base",
            "zwlr_screencopy_manager_v1",
            "a_global_the_compositor_gains_later",
        ]) {
            assert_eq!(
                offers(&Identity::Recorder, interface),
                RECORDER_OFFERED.contains(interface),
                "{interface}"
            );
        }
        assert!(!offers(&Identity::Recorder, "crowbar_windows_v1"));
        assert!(!offers(&Identity::Recorder, "wl_seat"));
    }

    #[test]
    fn agent_manager_is_for_levers_connection_alone() {
        assert!(offers(&Identity::Lever, "crowbar_agent_manager_v1"));
        assert!(!offers(&Identity::App, "crowbar_agent_manager_v1"));
        assert!(!offers(&Identity::Shell, "crowbar_agent_manager_v1"));
        assert!(!offers(&Identity::Thread(1), "crowbar_agent_manager_v1"));
        assert!(!offers(&Identity::Lever, "wl_compositor"));
    }

    #[test]
    fn the_tree_bridge_is_for_levers_connection_alone() {
        assert!(offers(&Identity::Lever, "crowbar_agent_tree_bridge_v1"));
        for identity in [Identity::App, Identity::Shell, Identity::Thread(1), Identity::Person] {
            assert!(!offers(&identity, "crowbar_agent_tree_bridge_v1"), "{identity:?}");
        }
    }

    #[test]
    fn agent_context_and_ops_globals_are_restricted_to_lever_and_threads() {
        assert!(offers(&Identity::Lever, "crowbar_agent_context_v1"));
        assert!(offers(&Identity::Thread(1), "crowbar_agent_context_v1"));
        assert!(!offers(&Identity::App, "crowbar_agent_context_v1"));
        assert!(!offers(&Identity::Shell, "crowbar_agent_context_v1"));

        assert!(offers(&Identity::Thread(1), "crowbar_agent_ops_v1"));
        assert!(!offers(&Identity::Lever, "crowbar_agent_ops_v1"));
        assert!(!offers(&Identity::App, "crowbar_agent_ops_v1"));
        assert!(!offers(&Identity::Shell, "crowbar_agent_ops_v1"));
    }

    #[test]
    fn window_actions_are_for_a_threads_socket_and_the_persons_actions_socket_alone() {
        assert!(offers(&Identity::Thread(1), "crowbar_windows_v1"));
        assert!(offers(&Identity::Person, "crowbar_windows_v1"));
        assert!(!offers(&Identity::App, "crowbar_windows_v1"));
        assert!(!offers(&Identity::Shell, "crowbar_windows_v1"));
        assert!(!offers(&Identity::Lever, "crowbar_windows_v1"));
        for interface in [
            "wl_compositor",
            "wl_seat",
            "crowbar_agent_ops_v1",
            "crowbar_agent_context_v1",
        ] {
            assert!(!offers(&Identity::Person, interface), "{interface}");
        }
    }

    #[test]
    fn virtual_input_and_the_wlr_list_are_for_a_threads_socket_alone() {
        for interface in THREAD_ONLY_INPUT {
            assert!(offers(&Identity::Thread(1), interface), "thread should get {interface}");
            for identity in [
                Identity::App,
                Identity::Shell,
                Identity::Lever,
                Identity::Person,
                Identity::Recorder,
            ] {
                assert!(
                    !offers(&identity, interface),
                    "{identity:?} must be refused {interface}"
                );
            }
        }
    }

    #[test]
    fn nobody_is_offered_security_contexts() {
        for identity in [
            Identity::Shell,
            Identity::App,
            Identity::Thread(1),
            Identity::Lever,
            Identity::Person,
            Identity::Recorder,
        ] {
            assert!(!offers(&identity, "wp_security_context_manager_v1"), "{identity:?}");
        }
    }

    #[test]
    fn the_shell_is_offered_everything_an_app_is_offered() {
        for interface in [
            "wl_compositor",
            "xdg_wm_base",
            "zwp_linux_dmabuf_v1",
            "wl_data_device_manager",
        ] {
            assert!(offers(&Identity::App, interface), "{interface}");
            assert!(offers(&Identity::Shell, interface), "{interface}");
            assert!(offers(&Identity::Thread(1), interface), "{interface}");
        }
        for interface in SHELL_REFUSED {
            assert!(APPS_REFUSED.contains(interface), "{interface}");
        }
    }

    #[test]
    fn a_global_the_compositor_gains_later_is_offered_to_desktop_clients() {
        for interface in ["xdg_activation_v1", "a_global_the_compositor_gains_later"] {
            for identity in DESKTOP {
                assert!(offers(&identity, interface), "{interface} to {identity:?}");
            }
        }
    }
}
