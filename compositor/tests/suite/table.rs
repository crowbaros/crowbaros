//! The Wayland sockets as a client sees them: which of the compositor's
//! globals each kind of client is offered. An app is offered
//! every one but layer shell; the shell is offered them all.

use crate::common;

use common::Compositor;

/// Globals shared by ordinary apps and the shell. The test compositor names a GPU,
/// so linux-dmabuf is among them. Explicit sync needs a real render node.
const EVERY_CLIENT: [&str; 23] = [
    "crowbar_app_tree_v1",
    "org_kde_kwin_server_decoration_manager",
    "wl_compositor",
    "wl_data_device_manager",
    "wl_output",
    "wl_seat",
    "wl_shm",
    "wl_subcompositor",
    "wp_cursor_shape_manager_v1",
    "wp_fractional_scale_manager_v1",
    "wp_presentation",
    "wp_viewporter",
    "xdg_activation_v1",
    "xdg_wm_base",
    "zwlr_screencopy_manager_v1",
    "zwp_idle_inhibit_manager_v1",
    "zwp_linux_dmabuf_v1",
    "zwp_pointer_gestures_v1",
    "zwp_primary_selection_device_manager_v1",
    "zxdg_decoration_manager_v1",
    "zxdg_exporter_v2",
    "zxdg_importer_v2",
    "zxdg_output_manager_v1",
];

fn sorted(mut names: Vec<&'static str>) -> Vec<&'static str> {
    names.sort_unstable();
    names
}

#[test]
fn an_app_is_offered_what_a_wayland_app_expects_the_gpus_buffers_included() {
    let compositor = Compositor::start();
    let client = compositor.app();

    assert_eq!(client.interfaces(), EVERY_CLIENT);
}

#[test]
fn the_shell_is_also_offered_layer_shell() {
    let compositor = Compositor::start();
    let shell = compositor.shell();

    let mut expected = EVERY_CLIENT.to_vec();
    expected.push("zwlr_layer_shell_v1");
    assert_eq!(shell.interfaces(), sorted(expected));
}

/// A second output is a new global. It goes to every client the policy
/// offers outputs to, as it is made.
#[test]
fn a_global_made_while_clients_are_connected_still_passes_the_table() {
    let compositor = Compositor::start();
    let mut client = compositor.app();
    let mut shell = compositor.shell();

    compositor.with(|state| {
        state.add_output("TEST-2", (800, 600), 60_000);
    });
    client.roundtrip().unwrap();
    shell.roundtrip().unwrap();

    let outputs = |names: Vec<String>| names.iter().filter(|name| *name == "wl_output").count();
    assert_eq!(outputs(client.interfaces()), 2);
    assert_eq!(outputs(shell.interfaces()), 2);
    assert!(!client.interfaces().iter().any(|name| name == "zwlr_layer_shell_v1"));
}

#[test]
fn the_recorders_socket_offers_only_what_a_capture_needs() {
    let compositor = Compositor::start();
    let recorder = common::connect(&compositor.recorder_socket()).expect("the recorder's socket accepts the person");
    assert_eq!(
        recorder.interfaces(),
        [
            "crowbar_recorder_source_manager_v1",
            "ext_foreign_toplevel_image_capture_source_manager_v1",
            "ext_foreign_toplevel_list_v1",
            "ext_image_copy_capture_manager_v1",
            "ext_output_image_capture_source_manager_v1",
            "wl_output",
            "wl_shm",
            "zwp_linux_dmabuf_v1",
            "zxdg_output_manager_v1",
        ]
    );
}

#[test]
fn lever_and_thread_sockets_offer_only_their_policy_globals() {
    let compositor = Compositor::start();

    let lever_probe = common::connect(&compositor.agent_wayland_socket()).expect("Lever socket accepts person uid");
    assert_eq!(
        lever_probe.interfaces(),
        [
            "crowbar_agent_context_v1",
            "crowbar_agent_manager_v1",
            "crowbar_agent_tree_bridge_v1"
        ]
    );
    drop(lever_probe);

    let mut lever = compositor.lever_wayland();
    assert_eq!(
        lever.globals(),
        [
            "crowbar_agent_context_v1",
            "crowbar_agent_manager_v1",
            "crowbar_agent_tree_bridge_v1"
        ]
    );

    let thread_sock = lever.create_thread_socket("t-table").expect("create thread socket");
    let thread_probe = common::connect(&thread_sock.path).expect("thread socket accepts person uid");

    let mut expected = EVERY_CLIENT.to_vec();
    expected.retain(|name| *name != "zwlr_screencopy_manager_v1");
    expected.extend([
        "crowbar_agent_context_v1",
        "crowbar_agent_ops_v1",
        "crowbar_windows_v1",
        "ext_foreign_toplevel_image_capture_source_manager_v1",
        "ext_foreign_toplevel_list_v1",
        "ext_image_copy_capture_manager_v1",
        "ext_output_image_capture_source_manager_v1",
        "zwlr_foreign_toplevel_manager_v1",
        "zwlr_virtual_pointer_manager_v1",
        "zwp_virtual_keyboard_manager_v1",
    ]);
    assert_eq!(thread_probe.interfaces(), sorted(expected));

    lever.destroy_thread_socket(&thread_sock).unwrap();
}
