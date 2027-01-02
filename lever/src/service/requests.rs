//! Permission Request lifecycle (recording, answering, and withdrawal).

use super::Service;
pub(super) use super::secrets::can_record_scope;
use super::wire::{Effects, RequestOutcome, error_outcome, error_reply, ok_reply};
use crate::log::Log;
use crate::store::{ActPatch, NewRequest, SubagentActPatch};
use crowbar_protocol::lever::{ErrorCode, RequestQuestion, RequestState, SubagentState, TAKE_BACK};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) struct RecordedRequest<'a> {
    pub(super) thread_id: &'a str,
    pub(super) harness_subagent_id: Option<&'a str>,
    pub(super) subagent_title: Option<&'a str>,
    pub(super) handle: u64,
    pub(super) harness_call_id: &'a str,
    pub(super) kind: Option<&'a str>,
    pub(super) title: &'a str,
    pub(super) detail: Option<&'a str>,
    pub(super) path: Option<&'a str>,
    pub(super) answers: &'a [(String, String)],
    pub(super) questions: &'a [RequestQuestion],
}

pub(super) fn public_scope(secrets: &super::secrets::Secrets, thread: &str, value: &Value) -> bool {
    public_fields(value, &|text| secrets.redact_values(thread, text) == text)
}

fn public_task_text(secrets: &super::secrets::Secrets, thread: &str, text: &str) -> bool {
    !secrets.names_private_file(thread, text) && secrets.redact(thread, text) == text
}

pub(super) fn task_scope(secrets: &super::secrets::Secrets, thread: &str, value: &Value) -> bool {
    public_fields(value, &|text| public_task_text(secrets, thread, text))
}

pub(super) fn local_assignment_text(arguments: &Value) -> Vec<String> {
    fn collect(value: &Value, text: &mut Vec<String>) {
        match value {
            Value::String(s) => text.push(s.clone()),
            Value::Array(items) => items.iter().for_each(|item| collect(item, text)),
            Value::Object(items) => items.values().for_each(|item| collect(item, text)),
            _ => {}
        }
    }

    let mut text = Vec::new();
    if let Some(fields) = arguments.as_object() {
        for (name, value) in fields {
            if !matches!(name.as_str(), "op" | "thread" | "turn") {
                collect(value, &mut text);
            }
        }
    }
    text
}

pub(super) fn local_assignment_scope(secrets: &super::secrets::Secrets, request: &crate::store::DelegateGroup) -> bool {
    !request.submitted_text.is_empty()
        && request
            .submitted_text
            .iter()
            .chain(request.roles.iter().map(|role| &role.text))
            .all(|text| can_record_scope(text) && public_task_text(secrets, &request.thread, text))
}

pub(super) fn public_fields(value: &Value, allowed: &impl Fn(&str) -> bool) -> bool {
    match value {
        Value::String(text) => can_record_scope(text) && allowed(text),
        Value::Array(items) => items.iter().all(|item| public_fields(item, allowed)),
        Value::Object(items) => items
            .iter()
            .all(|(key, item)| allowed(key) && public_fields(item, allowed)),
        _ => true,
    }
}

impl Service {
    pub(super) fn handle_answer(
        &mut self,
        thread_id: &str,
        request_id: &str,
        answer: &str,
        responses: Option<BTreeMap<String, String>>,
        log: &mut Log,
    ) -> RequestOutcome {
        // Query SQLite only on miss to explain why no request is held.
        let no_request = || error_outcome(ErrorCode::NoRequest, "That request no longer waits.");
        if answer == TAKE_BACK {
            return self.take_back_thread(thread_id, request_id);
        }
        let Some(waiting) = self
            .recorded()
            .waiting_request(request_id)
            .filter(|w| w.thread_id == thread_id)
        else {
            return match self.recorded().meta(thread_id) {
                Ok(Some(_)) => no_request(),
                Ok(None) => error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
                Err(err) => error_outcome(ErrorCode::StorageError, &err),
            };
        };
        if self.request_from_thread() && !matches!(self.recorded().read_only_thread(thread_id), Ok(None)) {
            return error_outcome(
                ErrorCode::Unauthorized,
                "Only the person can answer a request in a child.",
            );
        }
        if waiting.record.secret.is_some() {
            return error_outcome(
                ErrorCode::InvalidAnswer,
                "Use the private input fields or decline the request.",
            );
        }
        if waiting.record.choice.is_some() {
            return self.answer_thread_request(thread_id, request_id, answer, responses.as_ref(), log);
        }
        if waiting.record.note.is_some() {
            return self.answer_note(thread_id, request_id, answer, responses.as_ref(), log);
        }
        if (responses.is_some() || !matches!(answer, "no" | "never"))
            && let Some(id) = waiting.record.subagent.as_deref()
            && !self.recorded().can_approve_helper(thread_id, id)
        {
            return error_outcome(
                ErrorCode::Working,
                "Lever cannot confirm who sent this helper. Decline the request or wait for the harness to identify the sender.",
            );
        }
        let handle = match waiting.target {
            super::turns::RequestTarget::DeferredSecret => return no_request(),
            super::turns::RequestTarget::Access => {
                if self.request_from_thread() {
                    return error_outcome(ErrorCode::Unauthorized, "Only the person can choose access.");
                }
                if responses.is_some() || !waiting.record.answers.iter().any(|(offered, _)| offered == answer) {
                    return error_outcome(ErrorCode::InvalidAnswer, "Choose one of the modes offered here.");
                }
                return self.answer_access(thread_id, waiting.turn, request_id, answer, log);
            }
            super::turns::RequestTarget::Harness(handle) => handle,
            super::turns::RequestTarget::Bridge(peer) => {
                if self.request_from_thread() {
                    return error_outcome(ErrorCode::Unauthorized, "Only the person can confirm a bridge action.");
                }
                if responses.is_some() || !waiting.record.answers.iter().any(|(offered, _)| offered == answer) {
                    return error_outcome(
                        ErrorCode::InvalidAnswer,
                        "Choose one of the answers this request offers.",
                    );
                }
                let Some(mut broadcasts) = self.finish_confirmation(peer, request_id, answer, log) else {
                    return no_request();
                };
                broadcasts.extend(
                    self.record()
                        .request_ended(request_id, RequestState::Answered, Some(answer), log),
                );
                return RequestOutcome {
                    reply: Some(ok_reply()),
                    subscribe: None,
                    broadcasts,
                };
            }
        };
        let mut question_answers = BTreeMap::new();
        let (answered, stored_answer) = if let Some(ref map) = responses {
            if waiting.record.kind != "question" || waiting.record.questions.is_empty() {
                return error_outcome(
                    ErrorCode::InvalidAnswer,
                    "This request does not accept structured question responses.",
                );
            }
            if map.is_empty()
                || map.values().any(|v| v.trim().is_empty())
                || map
                    .keys()
                    .any(|qid| !waiting.record.questions.iter().any(|q| &q.id == qid))
                || waiting.record.questions.iter().any(|q| !map.contains_key(&q.id))
            {
                return error_outcome(ErrorCode::InvalidAnswer, "Provide an answer for each question ID.");
            }
            let summary = summarize_question_responses(&waiting.record.questions, map);
            question_answers = answers_by_question(&waiting.record.questions, map);
            let ok = self
                .thread_harness_mut(thread_id)
                .is_some_and(|h| h.answer_question(handle, map));
            (ok, summary)
        } else {
            let Some((_, answer_label)) = waiting.record.answers.iter().find(|(a, _)| a == answer) else {
                return error_outcome(
                    ErrorCode::InvalidAnswer,
                    &format!("This request does not offer {answer}."),
                );
            };
            let stored = if waiting.record.kind == "question" && answer != "no" && !answer_label.trim().is_empty() {
                if let [question] = waiting.record.questions.as_slice()
                    && question.options.iter().any(|o| o.label.trim() == answer_label.trim())
                {
                    question_answers.insert(question.id.clone(), answer_label.trim().to_string());
                }
                answer_label.trim().to_string()
            } else {
                answer.to_string()
            };
            let ok = self
                .thread_harness_mut(thread_id)
                .is_some_and(|h| h.answer_permission(handle, Some(answer)));
            (ok, stored)
        };
        if !answered {
            let broadcasts = self
                .record()
                .request_ended(request_id, RequestState::Withdrawn, None, log);
            return RequestOutcome {
                reply: Some(error_reply(ErrorCode::NoRequest, "That request no longer waits.")),
                subscribe: None,
                broadcasts,
            };
        }
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts: self.record().questions_answered(
                request_id,
                RequestState::Answered,
                Some(&stored_answer),
                &question_answers,
                log,
            ),
        }
    }

    fn mode_allows_request(&self, thread_id: &str, handle: u64) -> bool {
        let (Ok(Some(meta)), Some(harness)) = (self.recorded().meta(thread_id), self.thread_harness(thread_id)) else {
            return false;
        };
        let confirmed = harness
            .session_for_thread(thread_id)
            .and_then(|session| harness.session_current_mode(session));
        !meta.has_pending_move()
            && !self.session_change_pending(thread_id)
            && !self.turn_starting(thread_id)
            && confirmed == Some(meta.mode.as_str())
            && harness.mode_covers_request(handle, &meta.mode)
    }

    /// Keeps a request the harness asked, and tells who watches its thread.
    /// A request the database does not take is answered `cancelled`: what the
    /// record cannot hold, nobody could answer after a restart either.
    pub(super) fn record_request(&mut self, req: RecordedRequest<'_>, log: &mut Log) -> Effects {
        let RecordedRequest {
            thread_id,
            harness_subagent_id,
            subagent_title,
            handle,
            harness_call_id,
            kind,
            title,
            detail,
            path,
            answers,
            questions,
        } = req;
        let mut effects = Effects::default();
        // Reject requests on deleting/stopped turns or subagents; older-turn subagents stay allowed unless their turn stopped.
        let stopping = self.recorded().request_comes_too_late(thread_id, harness_subagent_id)
            || harness_subagent_id.is_some_and(|cid| self.subagent_owned_by_other_in_instance(thread_id, cid));
        // Main-session requests can start a wake turn after subagents ran; subagent requests stay on the current turn.
        let turn = if stopping {
            None
        } else if harness_subagent_id.is_none() {
            let opens = self
                .thread_harness(thread_id)
                .is_none_or(|h| h.runs_own_turn() || !h.capabilities().ends_its_own_turns);
            self.turn_for_session_update(thread_id, opens, &mut effects.broadcasts, log)
        } else {
            self.turn_for_update(thread_id)
        };
        let Some(turn) = turn else {
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.answer_permission(handle, None);
            }
            return effects;
        };
        // Cancel main-session requests if a held Stop caught or started this turn.
        if harness_subagent_id.is_none() && self.recorded().stop_caught(thread_id, turn) {
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.answer_permission(handle, None);
            }
            return effects;
        }
        let record = self.recorded();
        let allowed = self.mode_allows_request(thread_id, handle)
            && harness_subagent_id.is_none_or(|session| {
                record
                    .working_subagent_of_session(thread_id, session)
                    .is_some_and(|sub| record.can_approve_helper(thread_id, &sub.subagent_id))
            });
        let filtered;
        let image = kind == Some(crate::mcp::TOOL_GENERATE_IMAGE);
        let (harness_call_id, detail, path) = if image {
            (
                "",
                Some(
                    "Allow the harness to ask Lever to generate an image. Lever checks access and confirms the destination before sending the request.",
                ),
                None,
            )
        } else {
            (harness_call_id, detail, path)
        };
        let action = crate::mcp::thread_action_name(title).is_some();
        let answers = if action || image {
            filtered = answers
                .iter()
                .filter(|(id, _)| matches!(id.as_str(), "once" | "no"))
                .cloned()
                .collect::<Vec<_>>();
            filtered.as_slice()
        } else {
            answers
        };
        let wait = kind == Some(crate::mcp::TOOL_SET_WAIT)
            || matches!(kind, None | Some("" | "other")) && crate::mcp::wait_tool_title(title);
        let wait_args = detail
            .filter(|text| wait && text.len() <= crate::mcp::MAX_WAIT_DETAIL_BYTES)
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        if !allowed
            && ((image && answers.is_empty())
                || (wait
                    && wait_args
                        .as_ref()
                        .is_none_or(|args| self.check_wait_request(thread_id, args).is_err()))
                || (action
                    && (harness_subagent_id.is_some()
                        || answers.is_empty()
                        || detail.is_none_or(|text| text.is_empty() || text.len() > 16 * 1024)))
                || !public_scope(
                    self.secret_files(),
                    thread_id,
                    &serde_json::json!([title, detail, path]),
                )
                || !task_scope(
                    self.secret_files(),
                    thread_id,
                    &serde_json::json!([kind, questions, answers]),
                ))
        {
            let reason = if wait {
                "Lever declined a wait it could not show in full. Include the trigger and use a short, visible note without private or shared text."
            } else {
                "Lever declined a request it could not show in full. Ask again in the harness to approve it there."
            };
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                if wait {
                    harness.decline_tool_permission(handle, reason);
                } else {
                    harness.answer_permission(handle, None);
                }
            }
            effects
                .broadcasts
                .extend(self.record().note(thread_id, turn, "{}", reason, false, log));
            return effects;
        }
        let (recorded_turn, subagent_id, act) = if let Some(child_sid) = harness_subagent_id {
            let Some((sub_turn, sub)) = self.ensure_subagent(
                thread_id,
                child_sid,
                subagent_title,
                Some(harness_call_id),
                &mut effects.broadcasts,
                log,
            ) else {
                if let Some(harness) = self.thread_harness_mut(thread_id) {
                    harness.answer_permission(handle, None);
                }
                return effects;
            };
            // Cancel if ensure_subagent created/found it already stopped or ended.
            if sub.state != SubagentState::Working || self.recorded().subagent_stop_asked(&sub.id) {
                if let Some(harness) = self.thread_harness_mut(thread_id) {
                    harness.answer_permission(handle, None);
                }
                return effects;
            }
            let act = if harness_call_id.is_empty() {
                None
            } else {
                let patch = SubagentActPatch {
                    subagent_id: &sub.id,
                    thread_id,
                    harness_call_id,
                    kind,
                    title: Some(title),
                    state: None,
                    detail: None,
                    replace_detail: false,
                };
                self.record()
                    .subagent_harness_act(&patch, sub_turn, log)
                    .map(|(act, event)| {
                        effects.broadcasts.push(event);
                        act.id
                    })
            };
            (sub_turn, Some(sub.id), act)
        } else {
            // Link to the act via harness_call_id when non-empty (questions omit it).
            let act = if harness_call_id.is_empty() {
                None
            } else {
                let patch = ActPatch {
                    thread_id,
                    turn_number: turn,
                    harness_call_id,
                    is_new: false,
                    kind,
                    title: Some(title),
                    state: None,
                    detail: None,
                    replace_detail: false,
                };
                self.record().harness_act(&patch, log).map(|(act, event)| {
                    effects.broadcasts.push(event);
                    act.id
                })
            };
            (turn, None, act)
        };
        if let Some(args) = wait_args
            && let Err(reason) = self.recorded().check_wait_owner(thread_id, recorded_turn, &args)
        {
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.decline_tool_permission(handle, &reason);
            }
            effects
                .broadcasts
                .extend(self.record().note(thread_id, recorded_turn, "{}", &reason, false, log));
            return effects;
        }
        if allowed {
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.answer_permission(handle, Some("once"));
            }
            return effects;
        }
        let request = NewRequest {
            thread_id,
            turn_number: recorded_turn,
            act: act.as_deref(),
            subagent: subagent_id.as_deref(),
            kind: kind
                .filter(|id| *id != crowbar_protocol::lever::CHOOSE_ACCESS)
                .unwrap_or("other"),
            title,
            detail,
            path,
            answers,
            questions,
        };
        match self
            .record()
            .request_waits(&request, super::turns::RequestTarget::Harness(handle), log)
        {
            Ok(event) => effects.broadcasts.push(event),
            Err(_) => {
                if let Some(harness) = self.thread_harness_mut(thread_id) {
                    harness.answer_permission(handle, None);
                }
            }
        }
        effects
    }
}

pub(super) fn resolve_question_display_value(q: &RequestQuestion, raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(opt) = q.options.iter().find(|o| o.id == trimmed) {
        return opt.label.clone();
    }
    if q.multi_select && trimmed.contains(',') {
        let parts: Vec<&str> = trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
        if !parts.is_empty()
            && parts
                .iter()
                .all(|p| q.options.iter().any(|o| o.id == *p || o.label == *p))
        {
            return parts
                .iter()
                .filter_map(|p| {
                    q.options
                        .iter()
                        .find(|o| o.id == *p || o.label == *p)
                        .map(|o| o.label.clone())
                })
                .collect::<Vec<_>>()
                .join(", ");
        }
    }
    trimmed.to_string()
}

fn answers_by_question(questions: &[RequestQuestion], map: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    questions
        .iter()
        .filter_map(|q| Some((q.id.clone(), resolve_question_display_value(q, map.get(&q.id)?))))
        .collect()
}

fn question_summary_label(q: &RequestQuestion) -> String {
    if let Some(header) = q.header.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return header.to_string();
    }
    let first_line = q.prompt.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if first_line.is_empty() {
        return q.id.clone();
    }
    let mut out = String::new();
    for (i, ch) in first_line.chars().enumerate() {
        if i >= 48 {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn summarize_question_responses(questions: &[RequestQuestion], map: &BTreeMap<String, String>) -> String {
    let mut parts = Vec::new();
    for q in questions {
        if let Some(ans) = map.get(&q.id) {
            let display = resolve_question_display_value(q, ans);
            if questions.len() == 1 {
                parts.push(display);
            } else {
                parts.push(format!("{}: {display}", question_summary_label(q)));
            }
        }
    }
    if parts.is_empty() {
        for (k, v) in map {
            parts.push(format!("{k}: {}", v.trim()));
        }
    }
    let joined = parts.join("; ");
    let mut out = String::new();
    for (i, ch) in joined.chars().enumerate() {
        if i >= 400 {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::RequestQuestionOption;

    #[test]
    fn summarize_question_responses_resolves_option_ids_and_avoids_raw_question_ids() {
        let questions = vec![
            RequestQuestion {
                id: "q-1".into(),
                header: None,
                prompt: "Pick a primary color".into(),
                multi_select: false,
                options: vec![
                    RequestQuestionOption {
                        id: "option-1".into(),
                        label: "Blue".into(),
                        description: None,
                        preview: None,
                    },
                    RequestQuestionOption {
                        id: "option-2".into(),
                        label: "Green".into(),
                        description: None,
                        preview: None,
                    },
                ],
                answer: None,
            },
            RequestQuestion {
                id: "q-2".into(),
                header: Some("Checks".into()),
                prompt: "Select checks".into(),
                multi_select: true,
                options: vec![
                    RequestQuestionOption {
                        id: "option-1".into(),
                        label: "Clippy".into(),
                        description: None,
                        preview: None,
                    },
                    RequestQuestionOption {
                        id: "option-2".into(),
                        label: "Tests".into(),
                        description: None,
                        preview: None,
                    },
                ],
                answer: None,
            },
        ];
        let map = BTreeMap::from([
            ("q-1".into(), "option-1".into()),
            ("q-2".into(), "option-1, option-2".into()),
        ]);
        let summary = summarize_question_responses(&questions, &map);
        assert_eq!(summary, "Pick a primary color: Blue; Checks: Clippy, Tests");
        assert!(!summary.contains("q-1") && !summary.contains("option-1"));
    }
}
