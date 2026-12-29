// SPDX-License-Identifier: MIT

use super::{PROTOCOL, Result, error};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const MAX_TOOLS: usize = 2048;
pub(super) const MAX_BYTES: usize = 4 * 1024 * 1024;
const TOO_LARGE: &str = "The server’s tool list exceeds 2,048 tools or 4 MiB. Choose fewer tools on the server.";
const INCOMPLETE: &str = "The server sent an incomplete tool definition.";
pub(super) const CHANGED: &str = "notifications/tools/list_changed";
pub(super) const MISSING: &str = "This server no longer offers that tool. List its tools again and choose another.";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Tools {
    definitions: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) instructions: Option<String>,
}

impl Tools {
    pub(super) fn fingerprint(&self) -> Result<[u8; 32]> {
        let mut hash = Sha256::new();
        serde_json::to_writer(&mut hash, &self.definitions).map_err(|_| PROTOCOL)?;
        Ok(hash.finalize().into())
    }

    pub(super) fn len(&self) -> usize {
        self.definitions.len()
    }

    pub(super) fn contains(&self, name: &Value) -> bool {
        self.definitions.iter().any(|tool| &tool["name"] == name)
    }

    pub(super) fn reply(&self, request: &Value) -> Value {
        if !request["params"]["cursor"].is_null() {
            return error(&request["id"], -32602, "List the tools again without a cursor.");
        }
        json!({"jsonrpc":"2.0","id":request["id"],"result":{"tools":self.definitions}})
    }

    pub(super) fn validate(self) -> Result<Self> {
        let mut pages = Pages::default();
        for tool in self.definitions {
            pages.add(tool)?;
        }
        pages.tools.instructions = self.instructions;
        Ok(pages.tools)
    }
}

#[derive(Default)]
pub(super) struct Pages {
    pub(super) tools: Tools,
    names: HashSet<String>,
    cursors: HashSet<String>,
    bytes: usize,
    pub(super) changed: bool,
    restarted: bool,
}

impl Pages {
    fn add(&mut self, mut tool: Value) -> Result<()> {
        tool.as_object_mut().ok_or(INCOMPLETE)?.retain(|key, value| {
            !value.is_null()
                && matches!(
                    key.as_str(),
                    "name" | "title" | "description" | "inputSchema" | "outputSchema" | "annotations"
                )
        });
        let name = tool["name"].as_str().ok_or(INCOMPLETE)?;
        if name.is_empty()
            || name.len() > 256
            || name.contains(|c: char| c.is_control() || c.is_whitespace())
            || !self.names.insert(name.to_owned())
            || !tool["inputSchema"].is_object()
            || tool.get("outputSchema").is_some_and(|schema| !schema.is_object())
            || tool.get("annotations").is_some_and(|a| !a.is_object())
            || ["description", "title"]
                .iter()
                .any(|k| tool.get(k).is_some_and(|s| !s.is_string()))
        {
            return Err(INCOMPLETE);
        }
        self.bytes += serde_json::to_vec(&tool).map_err(|_| PROTOCOL)?.len() + 1;
        if self.bytes + 1 > MAX_BYTES || self.tools.len() >= MAX_TOOLS {
            return Err(TOO_LARGE);
        }
        self.tools.definitions.push(tool);
        Ok(())
    }

    pub(super) fn interrupted(&self) -> bool {
        self.changed || self.restarted
    }

    pub(super) fn list(&mut self, mut exchange: impl FnMut(Value, &mut bool) -> Result<Value>) -> Result<Tools> {
        let mut params = json!({});
        loop {
            let request = list_request(params);
            let id = request["id"].clone();
            let response = exchange(request, &mut self.changed)?;
            let Some(next) = self.accept(response, &id)? else {
                return Ok(std::mem::take(&mut self.tools));
            };
            params = next;
        }
    }

    pub(super) fn accept(&mut self, mut list: Value, id: &Value) -> Result<Option<Value>> {
        if list["jsonrpc"] != "2.0" || list.get("id") != Some(id) {
            return Err(PROTOCOL);
        }
        if let Some(error) = list.get("error")
            && !(self.changed && !self.cursors.is_empty() && error["code"] == -32602)
        {
            return Err("The server could not list its tools. Check its permissions.");
        }
        if self.changed {
            if self.restarted {
                return Err("The server’s tools kept changing. Try listing them again.");
            }
            *self = Self {
                restarted: true,
                ..Self::default()
            };
            return Ok(Some(json!({})));
        }
        let definitions = list
            .get_mut("result")
            .and_then(|body| body.get_mut("tools"))
            .and_then(Value::as_array_mut)
            .ok_or(PROTOCOL)?;
        for tool in definitions.drain(..) {
            self.add(tool)?;
        }
        let cursor = &list["result"]["nextCursor"];
        if cursor.is_null() {
            return Ok(None);
        }
        let cursor = cursor.as_str().ok_or(PROTOCOL)?;
        if cursor.is_empty() || cursor.len() > 2048 || !self.cursors.insert(cursor.to_owned()) {
            return Err("The server sent an invalid or repeated page of tools.");
        }
        if self.cursors.len() >= 64 {
            return Err("The server has more than 64 pages of tools. Check its tool settings.");
        }
        Ok(Some(json!({"cursor":cursor})))
    }
}

pub(super) fn list_request(params: Value) -> Value {
    let id = format!("lever-{}", crate::sys::random_hex(16));
    json!({"jsonrpc":"2.0","id":id,"method":"tools/list","params":params})
}

pub(super) fn may_be_gone(reply: &Value) -> bool {
    matches!(reply["error"]["code"].as_i64(), Some(-32601 | -32602)) || reply["result"]["isError"] == true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_mcp_rejects_duplicate_names_across_pages_and_invalid_lists_without_partial_results() {
        let tool = json!({"name":"read","inputSchema":{"type":"object"}});
        for invalid in [
            Value::Null,
            json!(false),
            json!({"tools":[tool]}),
            json!({"tools":[{"name":"","inputSchema":{}}]}),
            json!({"tools":[{"name":"two words","inputSchema":{}}]}),
            json!({"tools":[{"name":"wrong","inputSchema":null}]}),
            json!({"tools":[],"nextCursor":"x".repeat(2049)}),
        ] {
            let result = Pages::default().list(|message, _| {
                let page = if message["params"]["cursor"].is_null() {
                    json!({"tools":[tool],"nextCursor":"more"})
                } else {
                    invalid.clone()
                };
                Ok(json!({"jsonrpc":"2.0","id":message["id"],"result":page}))
            });
            assert!(result.is_err());
        }
    }

    #[test]
    fn shared_mcp_restarts_once_if_a_change_invalidates_a_page_cursor() {
        let first =
            json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"old","inputSchema":{}}],"nextCursor":"more"}});
        let stale = json!({"jsonrpc":"2.0","id":2,"error":{"code":-32602,"message":"Invalid cursor"}});
        let mut pages = Pages::default();
        let more = Some(json!({"cursor":"more"}));
        assert_eq!(pages.accept(first.clone(), &json!(1)).unwrap(), more);
        assert!(pages.accept(stale.clone(), &json!(2)).is_err());
        pages.changed = true;
        assert!(pages.accept(stale.clone(), &json!(3)).is_err());
        let denied = json!({"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Permission denied"}});
        assert!(pages.accept(denied, &json!(2)).is_err());
        assert_eq!(pages.accept(stale.clone(), &json!(2)).unwrap(), Some(json!({})));
        assert_eq!(pages.tools.len(), 0);
        assert!(pages.accept(stale.clone(), &json!(2)).is_err());
        assert_eq!(pages.accept(first, &json!(1)).unwrap(), more);
        pages.changed = true;
        assert!(pages.accept(stale, &json!(2)).is_err());
    }

    #[test]
    fn shared_mcp_empty_optional_fields_do_not_hide_valid_tools() {
        let mut pages = Pages::default();
        pages
            .add(json!({"name":"read","inputSchema":{},"annotations":null,"description":null,"outputSchema":null}))
            .unwrap();
        let reply = pages.tools.reply(&json!({"id":2}));
        assert_eq!(reply["result"]["tools"], json!([{"name":"read","inputSchema":{}}]));
    }

    #[test]
    fn shared_mcp_bounds_the_number_of_tools_and_total_saved_bytes_across_pages() {
        let mut pages = Pages::default();
        for n in 0..MAX_TOOLS {
            pages.add(json!({"name":n.to_string(), "inputSchema":{}})).unwrap();
        }
        assert_eq!(pages.add(json!({"name":"extra","inputSchema":{}})), Err(TOO_LARGE));
        let mut pages = Pages::default();
        let text = "a".repeat(MAX_BYTES / 2);
        pages
            .add(json!({"name":"first","description":text,"inputSchema":{}}))
            .unwrap();
        assert_eq!(
            pages.add(json!({"name":"second","description":text,"inputSchema":{}})),
            Err(TOO_LARGE)
        );
    }
}
