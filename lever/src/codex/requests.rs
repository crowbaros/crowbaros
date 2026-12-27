use super::*;
use crowbar_protocol::lever::{RequestQuestion, RequestQuestionOption};

pub(super) struct Request {
    pub(super) id: Value,
    pub(super) kind: Kind,
    pub(super) child: Option<String>,
    options: Vec<(String, String)>,
    questions: Vec<RequestQuestion>,
}

pub(super) enum Kind {
    Decision,
    Permissions(Value),
    Questions,
    Elicitation,
    Recover,
}

impl Request {
    pub(super) fn answer(&self, answer: Option<&str>, responses: Option<&BTreeMap<String, String>>) -> Value {
        let yes = answer == Some("once");
        match &self.kind {
            Kind::Decision => {
                let decision = if yes {
                    "accept"
                } else if answer == Some("cancel") {
                    "cancel"
                } else if self.options.iter().any(|(key, _)| key == "no") {
                    "decline"
                } else {
                    "cancel"
                };
                json!({"decision":decision})
            }
            Kind::Permissions(scope) => json!({"permissions":if yes{scope.clone()}else{json!({})},"scope":"turn"}),
            Kind::Questions => {
                let mut answers = BTreeMap::new();
                if let Some(responses) = responses {
                    for q in &self.questions {
                        if let Some(value) = responses.get(&q.id) {
                            let label = q.options.iter().find(|o| &o.id == value).map_or(value, |o| &o.label);
                            answers.insert(&q.id, json!({"answers":[label]}));
                        }
                    }
                }
                json!({"answers":answers})
            }
            Kind::Elicitation => {
                if yes {
                    json!({"action":"accept","content":{}})
                } else {
                    json!({"action":"decline"})
                }
            }
            Kind::Recover => Value::Null,
        }
    }
}

fn choices() -> Vec<(String, String)> {
    vec![("once".into(), "Allow once".into()), ("no".into(), "Decline".into())]
}

fn questions(params: &Value) -> Option<Vec<RequestQuestion>> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for q in params["questions"].as_array()? {
        let id = q["id"].as_str()?;
        if q["isSecret"] == true || id.is_empty() || !seen.insert(id) {
            return None;
        }
        let options = q["options"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, o)| {
                Some(RequestQuestionOption {
                    id: format!("choice-{}", i + 1),
                    label: o["label"].as_str()?.into(),
                    description: o["description"].as_str().map(str::to_string),
                    preview: None,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        out.push(RequestQuestion {
            id: id.into(),
            header: q["header"].as_str().map(str::to_string),
            prompt: q["question"].as_str()?.into(),
            multi_select: false,
            options,
            answer: None,
        });
    }
    (!out.is_empty()).then_some(out)
}

impl Protocol {
    pub(super) fn offer_recovery(&mut self) {
        let handle = self.next();
        let answers = vec![
            ("once".into(), "Start with history".into()),
            ("no".into(), "Keep the record only".into()),
        ];
        self.requests.insert(
            handle,
            Request {
                id: Value::Null,
                kind: Kind::Recover,
                child: None,
                options: answers.clone(),
                questions: vec![],
            },
        );
        self.events.push(Event::PermissionRequested {
            thread_id: self.thread.clone(),
            harness_subagent_id: None,
            subagent_title: None,
            handle,
            harness_call_id: String::new(),
            kind: Some("other".into()),
            title: "Start a new Codex session with this thread’s history?".into(),
            detail: Some("Codex cannot find the original session for this account. Check the instance and sign-in before sending the history to the current account.".into()),
            path: None,
            answers,
            questions: vec![],
        });
    }
}

impl Codex {
    pub(super) fn request(&mut self, id: Value, method: &str, params: &Value) {
        if self.protocol.discarding_fork.is_some() {
            return;
        }
        let p = &mut self.protocol;
        let sid = params["threadId"].as_str().unwrap_or_default();
        let child = p.children.contains_key(sid);
        if let Some(early) = p.children.get_mut(sid).and_then(|h| h.early.take()) {
            p.events.extend(early);
        }
        let mut options = choices();
        let mut prompts = Vec::new();
        let item = params["itemId"].as_str().unwrap_or_default();
        let mut detail = None;
        let mut supported = true;
        let (kind, act, title) = match method {
            "item/commandExecution/requestApproval" => {
                if let Some(available) = params["availableDecisions"].as_array() {
                    options.retain(|(key, _)| {
                        available
                            .iter()
                            .any(|d| d == if key == "once" { "accept" } else { "decline" })
                    });
                    if available.iter().any(|d| d == "cancel") {
                        options.push(("cancel".into(), "Cancel turn".into()));
                    }
                    supported = !options.is_empty();
                }
                let command = params["command"].as_str().unwrap_or_default();
                let cwd = params["cwd"].as_str().unwrap_or_default();
                supported &=
                    !command.is_empty() && !cwd.is_empty() && (params["kind"].is_null() || params["kind"] == "command");
                let mut text = format!("{cwd}\n{command}");
                for key in [
                    "environmentId",
                    "reason",
                    "additionalPermissions",
                    "networkApprovalContext",
                ] {
                    if let Some(v) = params.get(key).filter(|v| !v.is_null()) {
                        text.push('\n');
                        text.push_str(key);
                        text.push_str(": ");
                        text.push_str(&v.to_string());
                    }
                }
                detail = Some(text);
                (Kind::Decision, "command", "Run this command?")
            }
            "item/fileChange/requestApproval" => {
                detail = p.items.get(&(sid.into(), item.into())).map(Value::to_string);
                supported = detail.is_some();
                if let Some(root) = params["grantRoot"].as_str() {
                    options[0].1 = "Allow for this session".into();
                    detail = detail.map(|text| format!("Write access to {root} for the rest of this session\n{text}"));
                }
                (Kind::Decision, "edit", "Apply these changes?")
            }
            "item/permissions/requestApproval" => {
                let scope = &params["permissions"];
                let cwd = params["cwd"].as_str().unwrap_or_default();
                supported = scope.is_object() && !cwd.is_empty();
                options[0].1 = "Allow for this turn".into();
                let environment = params["environmentId"].as_str().unwrap_or("local");
                detail = Some(format!(
                    "{environment} · {cwd}\n{}\n{}",
                    params["reason"].as_str().unwrap_or_default(),
                    scope
                ));
                (Kind::Permissions(scope.clone()), "other", "Grant access for this turn?")
            }
            "item/tool/requestUserInput" => {
                prompts = questions(params).unwrap_or_default();
                supported = !prompts.is_empty();
                options.remove(0);
                (Kind::Questions, "question", "Question")
            }
            "mcpServer/elicitation/request" => {
                supported = params["mode"] == "form"
                    && params["requestedSchema"]["properties"]
                        .as_object()
                        .is_some_and(serde_json::Map::is_empty);
                if supported {
                    detail = Some(format!(
                        "{}\n{}",
                        params["serverName"].as_str().unwrap_or_default(),
                        params["message"].as_str().unwrap_or_default()
                    ));
                }
                (Kind::Elicitation, "other", "Allow this tool request?")
            }
            _ => {
                if p.turn.is_some() {
                    p.note("Codex asked for an unsupported operation. Continue in Codex.");
                }
                queue_non_archive(
                    &mut self.process,
                    p,
                    &json!({"id":id,"error":{"code":-32601,"message":"Unsupported client request"}}),
                );
                return;
            }
        };
        let req = Request {
            id,
            kind,
            child: child.then(|| sid.to_string()),
            options,
            questions: prompts,
        };
        let current = (child && p.child_turns.get(sid).is_some_and(|turn| params["turnId"] == turn.id))
            || (p.session.as_deref() == Some(sid)
                && p.turn_id.is_some()
                && params["turnId"].as_str() == p.turn_id.as_deref());
        if !supported
            || !current
            || p.stopping
            || self.unsaved
            || p.limited.is_some() && !matches!(req.kind, Kind::Questions)
            || detail.as_ref().is_some_and(|d| d.len() > 16384)
        {
            let result = req.answer(None, None);
            if current && !p.stopping {
                p.note("Lever declined a private or unsupported request. Finish it directly in Codex.");
            }
            queue_non_archive(&mut self.process, p, &json!({"id":req.id,"result":result}));
            return;
        }
        if matches!(req.kind, Kind::Questions) {
            let end = p.answer_end(sid);
            if matches!(end, AnswerEnd::Text | AnswerEnd::Line) {
                *end = AnswerEnd::Question;
            }
        }
        let handle = p.next();
        p.events.push(Event::PermissionRequested {
            thread_id: p.thread.clone(),
            harness_subagent_id: child.then(|| sid.into()),
            subagent_title: None,
            handle,
            harness_call_id: if method == "item/commandExecution/requestApproval" {
                p.command_id(sid, item)
            } else if matches!(req.kind, Kind::Questions) {
                String::new()
            } else {
                item.into()
            },
            kind: Some(act.into()),
            title: title.into(),
            detail,
            path: None,
            answers: req.options.clone(),
            questions: req.questions.clone(),
        });
        p.requests.insert(handle, req);
    }
}
