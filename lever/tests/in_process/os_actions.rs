//! OS actions asked of an in-process `Service` through its tool socket's
//! requests, against a `crowbar` command of the test's.

use crate::common;

use common::TempDir;
use common::fake_root_helper::{FakeRootHelper, result_of};
use common::four_kind_crowbar::write_four_kind_crowbar;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[test]
fn subagent_os_action_mcp_call_passes_owning_threads_id() {
    use common::fake_harness::FakeHarnessHandle;
    use crowbar_lever::harness::{HarnessCapabilities, HarnessConfig, HarnessEvent};
    use crowbar_lever::log::Log;
    use crowbar_lever::service::{
        DEFAULT_DISCOVERY_DEBOUNCE, DEFAULT_IDLE_TIMEOUT, DEFAULT_STOP_TIMEOUT, DEFAULT_WAKE_QUIET, Service, unix_now,
    };
    use crowbar_lever::store::Store;
    use crowbar_protocol::lever::HarnessKind;

    let dir = TempDir::new();
    let crowbar_bin = dir.0.join("crowbar");
    let describe_log = dir.0.join("describe-env.log");
    let call_log = dir.0.join("calls.log");
    write_four_kind_crowbar(&crowbar_bin, &describe_log, &call_log);

    let db_path = dir.0.join("lever.db");
    let log_path = dir.0.join("lever.log");
    let tool_sock = dir.0.join("tool.sock");
    let store = Store::open(&db_path, unix_now()).unwrap();
    let mut log = Log::open(log_path).unwrap();
    let handle = FakeHarnessHandle::new(HarnessCapabilities {
        supports_modes: true,
        supports_steering: true,
        supports_list_sessions: true,
        supports_load_session: true,
        supports_delete_session: true,
        supports_prompt_images: false,
        supports_prompt_documents: false,
        supports_embedded_context: false,
        supports_resource_links: false,
        holds_prompt_during_subagent_request: true,
        ends_its_own_turns: false,
    });
    let cfg = HarnessConfig {
        id: "fake".into(),
        name: "Fake".into(),
        program: "fake-harness".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::Acp,
    };
    let mut svc = Service::new(
        store,
        Some(cfg),
        Box::new(handle.factory()),
        None,
        None,
        tool_sock,
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    svc.set_crowbar_bin_for_test(crowbar_bin.clone());
    let root = FakeRootHelper::always_yes(&dir.0.join("root-helper.sock"));
    svc.set_root_helper_socket(root.path.clone());

    let sent = svc.handle_request(1, true, false, &json!({ "op": "send", "text": "hello" }), &mut log);
    let tid = sent.reply.unwrap()["thread"].as_str().unwrap().to_string();
    handle.set_session_mode("s-parent", "ask-first");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-parent".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    svc.on_harness_readable(&mut log);

    let servers = handle.mcp_servers_for(&tid);
    let auth = servers[0]
        .env
        .iter()
        .find(|(k, _)| k == crowbar_lever::mcp::ENV_MCP_AUTH)
        .unwrap()
        .1
        .clone();
    let session_tok = servers[0]
        .env
        .iter()
        .find(|(k, _)| k == crowbar_lever::mcp::ENV_MCP_SESSION)
        .unwrap()
        .1
        .clone();

    handle.register_subagent("s-sub", None);
    handle.push_event(HarnessEvent::SubagentUpdated {
        thread_id: tid.clone(),
        harness_subagent_id: "s-sub".into(),
        title: Some("Helper".into()),
        state: Some("working".into()),
        error: None,
        from_launcher: false,
    });
    svc.on_harness_readable(&mut log);

    let request = json!({
        "op": "mcp-call",
        "auth": auth,
        "session": session_tok,
        "meta_session": "s-sub",
        "tool": "software_install",
        "arguments": { "packages": ["ripgrep"] }
    });
    let sub_call = svc.handle_request(99, false, true, &request, &mut log);
    assert!(sub_call.reply.is_none(), "an act as root waits for the person");
    let deadline = Instant::now() + Duration::from_secs(5);
    let reply = loop {
        let woke = svc.on_wake(&mut log);
        if let Some(reply) = woke.replies.into_iter().find(|r| r.peer_id == 99) {
            break reply.message;
        }
        assert!(Instant::now() < deadline, "the act as root was never answered");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(reply["ok"], true, "{reply}");
    let out: Value = result_of(reply["text"].as_str().unwrap());
    assert_eq!(out["action"], "software_install");
    assert_eq!(out["thread"], tid);
    assert_eq!(out["leak"], "NONE");

    let mut check_unavailable = |peer| {
        let missing = svc
            .handle_request(peer, false, true, &request, &mut log)
            .reply
            .expect("a stale action must not start another root ask");
        assert_eq!(missing["ok"], false);
        assert_eq!(missing["text"], "Unknown tool: software_install");
        assert_eq!(root.requests().len(), 1);
    };
    std::fs::write(&crowbar_bin, "#!/bin/sh\necho invalid\n").unwrap();
    check_unavailable(100);
    std::fs::remove_file(crowbar_bin).unwrap();
    check_unavailable(101);
}
