//! Non-blocking stdio JSON-RPC 2.0 transport and child-process lifecycle for ACP.

use crate::cgroup;
use crate::harness::HarnessSpawnError;
use crate::harness_process::HarnessProcess;
use crate::sys::{self, SpawnHarnessError};
use agent_client_protocol_schema::v1::{Error as AcpError, JsonRpcMessage, Notification, Request, RequestId, Response};
use serde_json::Value;
use std::path::Path;

/// Non-blocking stdio JSON-RPC 2.0 transport owning the harness child process.
pub(super) struct AcpTransport {
    pub(super) process: HarnessProcess,
    next_id: i64,
}

impl AcpTransport {
    pub(super) fn spawn(
        name: &str,
        program: &str,
        args: &[String],
        env_set: &[(String, String)],
        env_remove: &[&str],
        cgroup_dir: Option<&Path>,
    ) -> Result<Self, HarnessSpawnError> {
        let cgroup_procs = cgroup_dir
            .map(cgroup::open_procs_for_exec)
            .transpose()
            .map_err(HarnessSpawnError::Cgroup)?;
        let child =
            sys::spawn_harness_in_cgroup(program, args, env_set, env_remove, cgroup_procs).map_err(|e| match e {
                SpawnHarnessError::Cgroup(err) => HarnessSpawnError::Cgroup(err),
                SpawnHarnessError::Spawn(err) => {
                    HarnessSpawnError::Harness(format!("could not start harness {name}: {err}"))
                }
            })?;
        Ok(Self {
            process: HarnessProcess::from_child(name, child)?,
            next_id: 1,
        })
    }

    pub(super) fn send_request<P: serde::Serialize>(&mut self, method: &str, params: &P) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        let msg = JsonRpcMessage::wrap(Request {
            id: RequestId::Number(id),
            method: method.into(),
            params: Some(params),
        });
        self.queue_serialized(&msg);
        id
    }

    pub(super) fn send_notification<P: serde::Serialize>(&mut self, method: &str, params: &P) {
        let msg = JsonRpcMessage::wrap(Notification {
            method: method.into(),
            params: Some(params),
        });
        self.queue_serialized(&msg);
    }

    pub(super) fn send_result_response<R: serde::Serialize>(&mut self, id: RequestId, result: R) {
        let msg = JsonRpcMessage::wrap(Response::<R, AcpError>::new(id, Ok(result)));
        self.queue_serialized(&msg);
    }

    pub(super) fn send_error_response(&mut self, id: RequestId, err: AcpError) {
        let msg = JsonRpcMessage::wrap(Response::<Value, AcpError>::new(id, Err(err)));
        self.queue_serialized(&msg);
    }

    #[expect(
        clippy::expect_used,
        reason = "JSON-RPC protocol messages are always JSON-serializable"
    )]
    fn queue_serialized<T: serde::Serialize>(&mut self, msg: &T) {
        let value = serde_json::to_value(msg).expect("serialize JSON-RPC message");
        self.process.queue_line(&value);
    }
}
