// SPDX-License-Identifier: MIT

use super::compact::{focused, resize, visible};
use super::styles::reach;
use super::tests::{fake_backends, keypress};
use crate::{Settings, pages::PageId};
use crowbar_protocol::lever::{
    ClientRequest, MAX_MCP_SERVERS, McpChange, McpKeyStatus, McpServerStatus, McpSetup, McpSnapshot, McpTarget, Reply,
    SharedMcpServer,
};
use crowbar_ui::{assert_window_omits, assert_window_tree, bind_text_input_keys};
use gpui::{Role, TestAppContext, Toggled, VisualTestContext};
use std::sync::{Arc, Mutex};

const PRIVATE: &str = "sample-private-key";
const FAILED: &str = "The server refused access. Check its HTTP headers and credentials.";

fn activate(cx: &mut VisualTestContext, role: Role, name: &str) {
    reach(cx, name);
    focused(cx, role, name);
    keypress(cx, if role == Role::Switch { "space" } else { "enter" });
}

fn assert_key_status(cx: &mut VisualTestContext, expected: &str) {
    let id = assert_window_tree(cx).assert_visible(Role::Switch, "books").id;
    let tree = crowbar_ui::capture_window_tree(cx).unwrap();
    let (_, row) = tree.nodes.iter().find(|(node, _)| *node == id).unwrap();
    assert!(row.description().unwrap().contains(expected));
}

fn edit(cx: &mut VisualTestContext, name: &str, value: &str) {
    reach(cx, name);
    let role = if name.starts_with("Private value ") {
        Role::PasswordInput
    } else {
        Role::TextInput
    };
    focused(cx, role, name);
    keypress(cx, "ctrl-a");
    cx.simulate_input(value);
    cx.run_until_parked();
}

#[derive(Default)]
struct Fake {
    servers: Vec<McpServerStatus>,
    checks: usize,
    edits: usize,
}

impl Fake {
    fn request(&mut self, request: &ClientRequest) -> Result<Reply, String> {
        match request {
            ClientRequest::McpServers => Ok(Reply::McpServers(McpSnapshot {
                harnesses: vec![("work".into(), "Writing".into()), ("personal".into(), "Home".into())],
                servers: self.servers.clone(),
            })),
            ClientRequest::ChangeMcpServers(change) => {
                self.edits += 1;
                match &**change {
                    McpChange::Save {
                        expected,
                        setup,
                        values,
                    } => {
                        if expected.is_none() {
                            assert_eq!(values["Authorization"].as_str(), PRIVATE);
                            assert!(self.servers.is_empty());
                        } else {
                            assert!(values.is_empty());
                            assert_eq!(expected.as_ref(), Some(&self.servers[0].server));
                        }
                        self.servers = vec![McpServerStatus {
                            server: SharedMcpServer {
                                id: "123456789abc".into(),
                                revision: "b".repeat(32),
                                setup: setup.clone(),
                            },
                            key: McpKeyStatus::Set,
                        }];
                    }
                    McpChange::Remove { expected } => {
                        assert_eq!(&self.servers[0].server, expected);
                        self.servers.clear();
                    }
                }
                Ok(Reply::Ok)
            }
            ClientRequest::CheckMcpServer { server } => {
                assert_eq!(&**server, &self.servers[0].server);
                self.checks += 1;
                if self.checks == 1 {
                    Err(FAILED.into())
                } else {
                    Ok(Reply::McpServerChecked { tools: 2 })
                }
            }
            _ => panic!("unexpected request"),
        }
    }
}

#[gpui::test]
fn shared_mcp_keyboard_setup_masks_values_excludes_an_instance_checks_and_confirms_removal(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let fake = Arc::new(Mutex::new(Fake::default()));
    let saved = fake.clone();
    backends.mcp = Arc::new(move |req| saved.lock().unwrap().request(req));
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::McpServers, w, cx));
    resize(cx, 920., 760.);
    visible(cx, Role::Button, "Add server");
    activate(cx, Role::Button, "Add server");
    focused(cx, Role::TextInput, "Server name");
    edit(cx, "Server name", "books");
    edit(cx, "Command or address", "https://example.org/mcp");
    activate(cx, Role::Button, "Add field");
    focused(cx, Role::TextInput, "Variable or header 1");
    edit(cx, "Variable or header 1", "Authorization");
    edit(cx, "Private value 1", PRIVATE);
    assert_window_omits(cx, PRIVATE);
    activate(cx, Role::Switch, "Writing · work");
    activate(cx, Role::Button, "Save server");
    assert_window_omits(cx, PRIVATE);
    let item = fake.lock().unwrap().servers[0].clone();
    assert_eq!(item.server.setup.excluded, ["work"]);
    assert_eq!(
        item.server.setup.target,
        McpTarget::Http {
            address: "https://example.org/mcp".into()
        }
    );
    assert!(item.server.setup.enabled);
    assert!(!item.server.setup.start_with_session);
    assert_key_status(cx, "Starts on first use");
    activate(cx, Role::Button, "Edit books");
    activate(cx, Role::Switch, "Start with each session");
    focused(cx, Role::Switch, "Start with each session");
    activate(cx, Role::Button, "Save server");
    assert!(fake.lock().unwrap().servers[0].server.setup.start_with_session);
    assert_key_status(cx, "Starts with each session");
    activate(cx, Role::Button, "Check books");
    let error = cx.read(|cx| view.read(cx).pages.active(PageId::McpServers).error());
    assert!(error.unwrap().contains(FAILED));
    fake.lock().unwrap().servers[0].key = McpKeyStatus::Locked;
    keypress(cx, "f5");
    assert_key_status(cx, "Keyring locked");
    fake.lock().unwrap().servers[0].key = McpKeyStatus::Set;
    activate(cx, Role::Button, "Check books");
    assert_key_status(cx, "Values in keyring");
    assert_window_omits(cx, "Keyring locked");
    assert_eq!(
        cx.read(|cx| view.read(cx).pages.active(PageId::McpServers).footer_status()),
        "books connected and listed 2 tools."
    );
    activate(cx, Role::Switch, "books");
    assert_eq!(
        assert_window_tree(cx).assert_visible(Role::Switch, "books").toggled,
        Some(Toggled::False)
    );
    activate(cx, Role::Button, "Edit books");
    assert_window_omits(cx, PRIVATE);
    reach(cx, "Start with each session");
    assert_eq!(
        assert_window_tree(cx)
            .assert_visible(Role::Switch, "Start with each session")
            .toggled,
        Some(Toggled::True)
    );
    keypress(cx, "space");
    keypress(cx, "escape");
    assert!(fake.lock().unwrap().servers[0].server.setup.start_with_session);
    focused(cx, Role::Button, "Edit books");
    activate(cx, Role::Button, "Remove books");
    focused(cx, Role::Button, "Cancel");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Remove books");
    assert_eq!(fake.lock().unwrap().edits, 3);
    activate(cx, Role::Button, "Remove books");
    activate(cx, Role::Button, "Remove server");
    focused(cx, Role::Button, "Add server");
    assert!(fake.lock().unwrap().servers.is_empty());
}

#[gpui::test]
fn shared_mcp_compact_editor_keeps_every_control_in_reach_and_cancels_with_escape(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    backends.mcp = Arc::new(|request| Fake::default().request(request));
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::McpServers, w, cx));
    for (width, height) in [(390., 360.), (244., 220.)] {
        resize(cx, width, height);
        activate(cx, Role::Button, "Add server");
        edit(cx, "Server name", "books");
        edit(cx, "Command or address", "sample 'two words'");
        activate(cx, Role::Button, "Add field");
        edit(cx, "Variable or header 1", "KEY");
        edit(cx, "Private value 1", PRIVATE);
        assert_window_omits(cx, PRIVATE);
        activate(cx, Role::Button, "Drop field 1");
        focused(cx, Role::Button, "Add field");
        activate(cx, Role::Switch, "Start with each session");
        focused(cx, Role::Switch, "Start with each session");
        activate(cx, Role::Switch, "Share this server");
        reach(cx, "Save server");
        focused(cx, Role::Button, "Save server");
        keypress(cx, "escape");
        focused(cx, Role::Button, "Add server");
    }
}

#[gpui::test]
fn shared_mcp_refresh_recovers_and_a_full_list_returns_focus_to_a_visible_row(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let mut fake = Fake::default();
    for index in 0..MAX_MCP_SERVERS {
        fake.servers.push(McpServerStatus {
            key: McpKeyStatus::Locked,
            server: SharedMcpServer {
                id: format!("{index:012x}"),
                revision: "a".repeat(32),
                setup: McpSetup {
                    name: format!("catalog-{index}"),
                    target: McpTarget::Command {
                        program: "catalog".into(),
                        args: vec![],
                    },
                    variables: vec!["KEY".into()],
                    enabled: true,
                    start_with_session: false,
                    excluded: vec![],
                },
            },
        });
    }
    let first = Mutex::new(Some("Lever is unavailable.".to_owned()));
    let saved = Mutex::new(fake);
    backends.mcp = Arc::new(move |req| {
        if let Some(error) = first.lock().unwrap().take() {
            return Err(error);
        }
        saved.lock().unwrap().request(req)
    });
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::McpServers, w, cx));
    resize(cx, 920., 760.);
    let error = cx.read(|cx| view.read(cx).pages.active(PageId::McpServers).error());
    assert_eq!(error.as_deref(), Some("Lever is unavailable."));
    keypress(cx, "f5");
    assert!(assert_window_tree(cx).find(Role::Button, "Add server").is_none());
    activate(cx, Role::Button, "Edit catalog-0");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Edit catalog-0");
}

#[gpui::test]
fn shared_mcp_import_is_explicit_and_keyboard_selection_resolves_conflicts(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::{McpPreview, McpPreviewEntry};
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let counts = Arc::new(Mutex::new((0, 0)));
    let seen = counts.clone();
    backends.mcp = Arc::new(move |request| {
        let mut seen = seen.lock().unwrap();
        match request {
            ClientRequest::McpServers => Fake::default().request(request),
            ClientRequest::PreviewMcpServers => {
                seen.0 += 1;
                let entries = ["Claude Code", "Codex", "OpenCode", "Antigravity"]
                    .into_iter()
                    .map(|source| {
                        let available = source != "Antigravity";
                        McpPreviewEntry {
                            name: if source == "OpenCode" {
                                "notes".into()
                            } else {
                                "books".into()
                            },
                            sources: vec![source.into()],
                            detail: if available {
                                "books · 1 argument · 1 private value · On"
                            } else {
                                "Keep this tool rule in the harness."
                            }
                            .into(),
                            selectable: available,
                            conflict: matches!(source, "Claude Code" | "Codex"),
                        }
                    })
                    .collect();
                Ok(Reply::McpPreview(McpPreview {
                    id: "available".into(),
                    entries,
                }))
            }
            ClientRequest::ImportMcpServers(selection) => {
                assert_eq!(selection.preview, "available");
                let choices: Vec<_> = selection
                    .selected
                    .iter()
                    .map(|row| (row.index, row.name.as_str()))
                    .collect();
                assert_eq!(choices, [(0, "books"), (1, "collection")]);
                seen.1 += 1;
                Ok(Reply::Ok)
            }
            _ => panic!("unexpected request"),
        }
    });
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::McpServers, w, cx));
    resize(cx, 760., 550.);
    keypress(cx, "f5");
    assert_eq!(*counts.lock().unwrap(), (0, 0));
    activate(cx, Role::Button, "Import");
    focused(cx, Role::Switch, "Import books from Claude Code");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Import");
    assert_eq!(*counts.lock().unwrap(), (1, 0));
    resize(cx, 244., 220.);
    activate(cx, Role::Button, "Import");
    assert!(
        assert_window_tree(cx)
            .find(Role::Switch, "Import books from Antigravity")
            .is_none()
    );
    activate(cx, Role::Switch, "Import books from Claude Code");
    activate(cx, Role::Switch, "Import books from Codex");
    activate(cx, Role::Button, "Import selected");
    let error = cx.read(|cx| view.read(cx).pages.active(PageId::McpServers).error());
    assert!(error.unwrap().contains("Rename"));
    assert_eq!(*counts.lock().unwrap(), (2, 0));
    edit(cx, "Shared name 2 · books", "collection");
    activate(cx, Role::Button, "Import selected");
    assert_eq!(*counts.lock().unwrap(), (2, 1));
    focused(cx, Role::Button, "Import");
}

#[gpui::test]
fn shared_mcp_empty_import_keeps_cancel_in_reach_without_offering_a_save(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::McpPreview;
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    backends.mcp = Arc::new(|request| match request {
        ClientRequest::McpServers => Fake::default().request(request),
        ClientRequest::PreviewMcpServers => Ok(Reply::McpPreview(McpPreview {
            id: "empty".into(),
            entries: vec![],
        })),
        _ => panic!("unexpected request"),
    });
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::McpServers, w, cx));
    resize(cx, 244., 220.);
    activate(cx, Role::Button, "Import");
    focused(cx, Role::Button, "Cancel");
    keypress(cx, "enter");
    focused(cx, Role::Button, "Import");
}

#[gpui::test]
fn shared_mcp_failed_check_refreshes_the_row_when_the_keyring_locks(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let reads = Arc::new(Mutex::new(Vec::new()));
    let seen = reads.clone();
    let locked = Mutex::new(false);
    backends.mcp = Arc::new(move |request| match request {
        ClientRequest::McpServers => {
            let key = if *locked.lock().unwrap() {
                McpKeyStatus::Locked
            } else {
                McpKeyStatus::Set
            };
            seen.lock().unwrap().push(key);
            Ok(Reply::McpServers(McpSnapshot {
                harnesses: vec![],
                servers: vec![McpServerStatus {
                    key,
                    server: SharedMcpServer {
                        id: "123456789abc".into(),
                        revision: "a".repeat(32),
                        setup: McpSetup {
                            name: "books".into(),
                            enabled: true,
                            start_with_session: false,
                            excluded: vec![],
                            variables: vec!["KEY".into()],
                            target: McpTarget::Command {
                                program: "books".into(),
                                args: vec![],
                            },
                        },
                    },
                }],
            }))
        }
        ClientRequest::CheckMcpServer { .. } => {
            *locked.lock().unwrap() = true;
            Err("Unlock the keyring.".into())
        }
        _ => panic!("unexpected request"),
    });
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::McpServers, w, cx));
    resize(cx, 920., 760.);
    activate(cx, Role::Button, "Check books");
    let error = cx.read(|cx| view.read(cx).pages.active(PageId::McpServers).error());
    assert!(error.unwrap().contains("Unlock the keyring."));
    assert_eq!(*reads.lock().unwrap(), [McpKeyStatus::Set, McpKeyStatus::Locked]);
    assert_key_status(cx, "Keyring locked");
    focused(cx, Role::Button, "Check books");
}
