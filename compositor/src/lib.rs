//! The CrowbarOS Wayland compositor, written from the ground up.
//!
//! - [`event_loop`] waits on `epoll` on one thread.
//! - [`identity`] says who a client is: the shell or an app. The compositor
//!   decides it when the connection is made and never takes it from the
//!   client.
//! - [`policy`] is the one table that says which client is offered which
//!   global.
//! - [`connections`] is every way a client can connect: the shell's socket
//!   and the apps' socket, each for one user ID.
//!
//! The wire protocol is `fulcrum-wire`. Nothing here holds `unsafe` code.

#![forbid(unsafe_code)]

mod activation;
pub mod agent;
mod agent_answers;
mod agent_context;
mod agent_input;
mod agent_ops;
mod agent_workspaces;
mod artwork;
pub mod ask;
pub mod backend;
mod capture;
mod client;
mod clipboard;
pub mod connections;
pub mod control;
mod cursor;
mod cursor_shape;
mod damage;
pub mod data_device;
mod default_scale;
mod dispatch;
mod dmabuf;
mod drag;
mod draws;
mod edid;
pub mod event_loop;
mod evidence;
mod explicit_sync;
mod fractional_scale;
mod frames;
pub mod geometry;
mod globals;
mod grabs;
mod hit;
mod human_holds;
pub mod identity;
mod idle_art;
mod idle_inhibit;
pub mod image;
mod input;
mod json;
mod layer;
mod layout;
pub mod limits;
pub mod lock;
pub mod log;
mod mapping;
mod minimize;
mod model;
mod modes;
mod output;
pub mod policy;
mod presentation;
mod primary_selection;
mod redraw;
pub mod render;
mod scene;
mod screencopy;
mod seat;
mod selection;
mod server_decoration;
mod shares;
mod shm;
mod state;
mod surface;
mod text;
mod thread_sockets;
mod timing;
mod trees;
mod viewporter;
mod virtual_input;
mod window_actions;
mod windows;
mod wire_focus;
mod wlr_toplevels;
mod workspaces;
mod xcursor;
mod xdg;
mod xdg_foreign;

pub use ask::ASK_DWELL;
#[cfg(any(test, feature = "test-support"))]
pub use ask::{AskTestState, IdentityCheckTestState};
pub use model::human_holds::HUMAN_HOLD_DURATION;
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use model::layer::layers_for_tests;
pub use model::output::Output;
pub use model::shares::InputSource;
pub use model::xdg::ToplevelRequests;
pub use scene::{
    CAPTURE_OUTLINE_INNER, FRAME_AGENT, FRAME_AGENT_ON_LIGHT, FRAME_FOCUSED, FRAME_UNFOCUSED, FRAME_WIDTH,
};
pub use shm::MAX_POOL_SIZE;
pub use state::State;
pub use surface::MAX_SUBSURFACE_DEPTH;
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use timing::{
    enable_capture_for_tests as timing_enable_capture_for_tests,
    take_captured_lines_for_tests as timing_take_captured_lines_for_tests,
};
pub use virtual_input::MAX_QUEUED_VIRTUAL_EVENTS;
pub use window_actions::thread_of_cgroup;
pub use windows::{BACKGROUND, LEVER_SETTINGS_APP_ID, NEW_WINDOW_OFFSET};
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use xcursor::file_for_tests as xcursor_file_for_tests;
