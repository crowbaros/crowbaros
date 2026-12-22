# Protocols

The XML of every protocol Fulcrum speaks. Each file carries its own license
in its `<copyright>` element. `fulcrum-codegen` turns them into
`wire/src/protocol/`.

| File | Source |
| --- | --- |
| `wayland.xml` | [Wayland](https://gitlab.freedesktop.org/wayland/wayland) 1.26.0, `protocol/wayland.xml` |
| `xdg-shell.xml` | [wayland-protocols](https://gitlab.freedesktop.org/wayland/wayland-protocols) 1.49, `stable/xdg-shell/` |
| `viewporter.xml` | wayland-protocols 1.49, `stable/viewporter/` |
| `linux-dmabuf-v1.xml` | wayland-protocols 1.49, `stable/linux-dmabuf/` |
| `fractional-scale-v1.xml` | wayland-protocols 1.49, `staging/fractional-scale/` |
| `linux-drm-syncobj-v1.xml` | wayland-protocols 1.49, `staging/linux-drm-syncobj/` |
| `presentation-time.xml` | wayland-protocols 1.49, `stable/presentation-time/` |
| `idle-inhibit-unstable-v1.xml` | wayland-protocols 1.49, `unstable/idle-inhibit/` |
| `primary-selection-unstable-v1.xml` | wayland-protocols 1.49, `unstable/primary-selection/` |
| `pointer-gestures-unstable-v1.xml` | wayland-protocols 1.49, `unstable/pointer-gestures/`. Fulcrum offers version 1 for touchpad pinch and swipe gestures |
| `server-decoration.xml` | CrowbarOS wire definitions for [KDE plasma-wayland-protocols](https://github.com/KDE/plasma-wayland-protocols/blob/cd65734cccdf2c60b2e446b0e6416400e697755d/src/protocols/server-decoration.xml), version 1. |
| `xdg-decoration-unstable-v1.xml` | wayland-protocols 1.50, `unstable/xdg-decoration/`. Fulcrum offers version 1 |
| `xdg-activation-v1.xml` | wayland-protocols 1.50, `staging/xdg-activation/`. Only a token Fulcrum gives the shell for a launch activates a window |
| `xdg-foreign-unstable-v2.xml` | wayland-protocols 1.49, `unstable/xdg-foreign/` |
| `cursor-shape-v1.xml` | wayland-protocols 1.49, `staging/cursor-shape/`. Its tablet request names `zwp_tablet_tool_v2`, which Fulcrum does not speak: no client is offered tablets, so none holds a tool to name |
| `ext-foreign-toplevel-list-v1.xml` | wayland-protocols 1.50, `staging/ext-foreign-toplevel-list/`. Offered only on a thread's Wayland socket, filtered to windows that thread may see, and on the recorder's, with every window |
| `ext-image-capture-source-v1.xml` | wayland-protocols 1.50, `staging/ext-image-capture-source/`. Offered only on a thread's Wayland socket and the recorder's |
| `ext-image-copy-capture-v1.xml` | wayland-protocols 1.50, `staging/ext-image-copy-capture/`. Offered only on a thread's Wayland socket, gated by thread Shares and lock state, and on the recorder's, gated by lock state |
| `wlr-layer-shell-unstable-v1.xml` | [wlr-protocols](https://gitlab.freedesktop.org/wlroots/wlr-protocols) `1106a4a1c57562ddd438c547da4c0d6dc150d624`, `unstable/` |
| `xdg-output-unstable-v1.xml` | wayland-protocols 1.50, `unstable/xdg-output/`. Reports logical output geometry to desktop clients |
| `wlr-screencopy-unstable-v1.xml` | wlr-protocols, `unstable/`, as distributed with wayland-protocols-wlr 0.3.12. Fulcrum serves version 1 on the shell and apps sockets |
| `virtual-keyboard-unstable-v1.xml` | wlroots' protocol, as distributed with wayland-protocols-misc 0.3.12. Offered only on a thread's Wayland socket |
| `wlr-virtual-pointer-unstable-v1.xml` | wlr-protocols, `unstable/`, as distributed with wayland-protocols-wlr 0.3.12. Offered only on a thread's Wayland socket |
| `wlr-foreign-toplevel-management-unstable-v1.xml` | wlr-protocols, `unstable/`, as distributed with wayland-protocols-wlr 0.3.12. Offered only on a thread's Wayland socket, filtered to windows that thread may see; `activate` gives the thread's Agent's keyboard |
| `crowbar-windows-v1.xml` | CrowbarOS's own protocol: the actions on windows and workspaces (`crowbar_windows_v1`), offered on each thread's Wayland socket and on the person's actions socket, never to an app, the shell, or Lever's manager connection |
| `crowbar-recorder-v1.xml` | CrowbarOS's own protocol: a capture source for a region of a display (`crowbar_recorder_source_manager_v1`) and for what a thread may have recorded (`crowbar_recorder_grant_v1`), offered on the recorder's Wayland socket alone |
| `crowbar-app-tree-v1.xml` | CrowbarOS's own protocol for an app to give Fulcrum a surface's tree of controls, acts and command names with its frames. Offered to every app. |
| `crowbar-agent-v1.xml` | CrowbarOS's own protocol: Lever's manager interface (`crowbar_agent_manager_v1`) for per-thread Wayland sockets and thread lifecycle, live desktop context (`crowbar_agent_context_v1`), per-thread Agent input ops, giving a window the thread's Agent's keyboard (version 2), descriptor-streamed clipboard reads, reads of a window's tree with its command names in version 3, and a thread's request for a recording in version 4 (`crowbar_agent_ops_v1`, `crowbar_agent_tree_v1`, `crowbar_agent_recording_v1`), and Lever's bridge that gives Fulcrum a window's tree from the accessibility bus when the app gives none (`crowbar_agent_tree_bridge_v1`, `crowbar_agent_tree_update_v1`) |

Speaking a protocol is not offering it. [`src/policy.rs`](../src/policy.rs) decides which
client is offered which global, and a global with no row is offered to
nobody. Add a file here only with the change that offers the protocol.
