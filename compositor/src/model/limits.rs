use fulcrum_wire::protocol::crowbar_app_tree_v1::crowbar_app_tree_v1::limit;

/// Descriptors kept free for the shell and the compositor's own work.
pub const RESERVE: usize = 64;
/// Shared-memory pools one client may hold.
pub const CLIENT_POOLS: usize = 128;
/// Live `wl_buffer` objects (shared memory or dma-buf) one client may hold at once.
pub const CLIENT_BUFFERS: usize = 256;
/// Bytes of shared-memory pools one client may hold mapped: address space,
/// room for `foot`'s sparse pools of 512 MiB for a window each.
pub const CLIENT_POOL_BYTES: usize = 8 * 1024 * 1024 * 1024;
/// Bytes of pixels the compositor may hold for one client's surfaces.
pub const CLIENT_PIXEL_BYTES: usize = 512 * 1024 * 1024;
/// Windows one client may hold exported with xdg-foreign, each with a
/// handle the compositor keeps: many more than an app that asks a portal
/// for a dialog at a time needs.
pub const CLIENT_EXPORTS: usize = 256;
/// Per-thread Wayland sockets Lever may hold open at once.
pub const MAX_THREAD_SOCKETS: usize = 64;
/// Outstanding desktop screencopy frame objects per connection.
pub const CLIENT_SCREENCOPY_FRAMES: usize = 16;
/// Active `ext_image_copy_capture_session_v1` objects one client may hold at once.
pub const CLIENT_CAPTURE_SESSIONS: usize = 16;
/// Active `ext_image_capture_source_v1` objects one client may hold at once.
pub const CLIENT_CAPTURE_SOURCES: usize = 64;
/// Active `ext_foreign_toplevel_list_v1` objects one client may hold at once.
pub const CLIENT_TOPLEVEL_LISTS: usize = 16;
/// Active `crowbar_agent_context_v1` objects one client may hold at once.
pub const CLIENT_AGENT_CONTEXT_WATCHERS: usize = 16;
/// Active `crowbar_agent_ops_v1` objects one client may hold at once.
pub const CLIENT_AGENT_OPS_WATCHERS: usize = 16;
/// Active `crowbar_agent_clipboard_read_v1` objects one client may hold at once.
pub const CLIENT_AGENT_CLIPBOARD_READS: usize = 4;
/// Live `crowbar_agent_tree_v1` reads one client may hold at once.
pub const CLIENT_TREE_READS: usize = 16;
/// Uncommitted `crowbar_agent_tree_update_v1` changes Lever's bridge may hold at once.
pub const CLIENT_TREE_UPDATES: usize = 8;
/// The most surfaces for which one connection can hold pending, held or current trees.
pub const CLIENT_APP_TREES: usize = limit::SURFACES as usize;
/// The most UTF-8 bytes of command names, including their separators, per window.
pub const TREE_COMMAND_BYTES: usize = limit::COMMAND_BYTES as usize;
/// The most nodes Fulcrum holds in one window's tree (#530).
pub const TREE_NODES: usize = limit::NODES as usize;
/// The most bytes Fulcrum holds in one window's tree: the text of its nodes,
/// and a little for each. Small enough that the whole tree, sent to a reader,
/// stays well under what a client may have waiting.
pub const TREE_BYTES: usize = limit::BYTES as usize;
/// The longest role, name, and value a node may carry.
pub const TREE_ROLE_BYTES: usize = limit::ROLE_BYTES as usize;
pub const TREE_NAME_BYTES: usize = limit::NAME_BYTES as usize;
pub const TREE_VALUE_BYTES: usize = limit::VALUE_BYTES as usize;

/// The descriptors this process may hold, as its soft limit says.
pub fn descriptor_limit() -> usize {
    let limit = rustix::process::getrlimit(rustix::process::Resource::Nofile);
    limit.current.map_or(usize::MAX, |current| current as usize)
}

/// Why something was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverBudget {
    Reserve,
    Pools,
    Buffers,
    PoolBytes,
    PixelBytes,
    Exports,
    ThreadSockets,
}

impl std::fmt::Display for OverBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OverBudget::Reserve => write!(f, "fewer than {RESERVE} descriptors are left"),
            OverBudget::Pools => write!(f, "the client holds {CLIENT_POOLS} pools"),
            OverBudget::Buffers => write!(f, "the client holds {CLIENT_BUFFERS} buffers"),
            OverBudget::PoolBytes => write!(f, "the client holds {CLIENT_POOL_BYTES} bytes of shared memory"),
            OverBudget::PixelBytes => write!(f, "the client's surfaces hold {CLIENT_PIXEL_BYTES} bytes of pixels"),
            OverBudget::Exports => write!(f, "the client holds {CLIENT_EXPORTS} exported windows"),
            OverBudget::ThreadSockets => write!(f, "already holding {MAX_THREAD_SOCKETS} thread sockets"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::json::{Value, parse_object};

    #[test]
    fn the_limits_on_a_node_s_name_and_value_are_the_two_written_once() {
        let written = parse_object(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/tree-limits/limits.json"
        )))
        .unwrap();
        let held = [("name", TREE_NAME_BYTES), ("value", TREE_VALUE_BYTES)]
            .map(|(text, bytes)| (text.to_string(), Value::Number(i64::try_from(bytes).unwrap())));
        assert_eq!(written, BTreeMap::from(held));
    }
}
