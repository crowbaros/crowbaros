//! Every test that can share a process, as one binary: Cargo links each file
//! in `tests/` on its own, and linking forty took most of the time the tests
//! did. Each file here is a module, and a new one takes a line below.
//!
//! The tests run side by side on threads, so each keeps to its own
//! compositor and its own files. A test that changes something the whole
//! process shares does not belong here: `tests/exhaustion.rs` lowers the
//! limit on descriptors, `tests/descriptors.rs` reads the process's whole
//! descriptor table, and `tests/shell_outputs.rs` starts a program that
//! inherits descriptors and the environment. Those stay binaries of their
//! own.

#[path = "../common/mod.rs"]
mod common;

mod activation;
mod agent_frames;
mod agent_input;
mod agent_ops;
mod agent_socket;
mod agent_workspaces;
mod ask;
mod ask_card;
mod attacks;
mod connections;
mod contract_ask;
mod contract_cgroup;
mod contract_shell;
mod contract_tree_acts;
mod contract_unlock;
mod control;
mod cursor;
mod cursor_shape;
mod damage;
mod data_device;
mod dependencies;
mod dmabuf;
mod evidence;
mod explicit_sync;
mod focus;
mod fractional_scale;
mod gles;
mod gpu_import;
mod grabs;
mod hidden_frames;
mod identity_check;
mod idle_art;
mod idle_inhibit;
mod keyboard;
mod layers;
mod layout;
mod linked;
mod lock;
mod minimize;
mod modes;
mod nested;
mod outputs;
mod person_only;
mod pointer_gestures;
mod presentation;
mod primary_selection;
mod probe_apps;
mod protocol;
mod recorder;
mod redraw;
mod root;
mod scale;
mod screencopy;
mod seat;
mod summon;
mod surfaces;
mod table;
mod thread_capture;
mod thread_recordings;
mod trees;
mod vblank_timeline;
mod viewporter;
mod virtual_input;
mod window_actions;
mod window_frames;
mod windows;
mod workspace_preview;
mod workspaces;
mod xdg_foreign;
mod yolo;
