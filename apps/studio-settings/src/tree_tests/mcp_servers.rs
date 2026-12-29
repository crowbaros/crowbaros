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

fn edit(cx: &mut VisualTestContext, name: &str, value: &str) {
    reach(cx, name);
    focused(cx, Role::TextInput, name);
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
    activate(cx, Role::Button, "Check books");
    let error = cx.read(|cx| view.read(cx).pages.active(PageId::McpServers).error());
    assert!(error.unwrap().contains(FAILED));
    activate(cx, Role::Button, "Check books");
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
    keypress(cx, "escape");
    focused(cx, Role::Button, "Edit books");
    activate(cx, Role::Button, "Remove books");
    focused(cx, Role::Button, "Cancel");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Remove books");
    assert_eq!(fake.lock().unwrap().edits, 2);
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
