use super::*;

const FACT: &str = "The atlas lists a crossing at Laurel Road.";

impl Work {
    fn note_request(&mut self, request: Value) -> Value {
        self.svc
            .handle_request(12, true, false, &request, &mut self.log)
            .reply
            .unwrap_or_else(|| project_reply(&mut self.svc, &mut self.log, 12))
    }

    fn lookup_on_target(&mut self) -> Value {
        let kept = self.note_request(json!({"op":"keep-note","project":"p-one","draft":{"kind":"fact","text":FACT}}));
        assert_eq!(kept["reply"], "note-kept", "{kept}");
        let (auth, token) = mcp_credentials(&self.handle, &self.target);
        let lookup =
            json!({"op":"mcp-call","auth":auth,"session":token,"tool":"find_notes","arguments":{"search":"atlas"}});
        let found = payload(
            self.svc
                .handle_request(13, false, true, &lookup, &mut self.log)
                .reply
                .unwrap(),
        );
        assert_eq!(found["notes"][0]["text"], FACT, "{found}");
        json!({"op":"forget-note","project":"p-one","note":kept["note"]["note"],"expected_revision":1})
    }

    fn preview(&mut self, deferred: bool, answer: &str, forget: Option<Value>) -> Value {
        if deferred {
            assert!(self.wait(2).is_none());
        }
        if let Some(request) = forget {
            assert_eq!(self.note_request(request)["reply"], "note-forgotten");
        }
        let replies = self.events([
            HarnessEvent::TextChunk {
                thread_id: self.target.clone(),
                text: answer.into(),
            },
            HarnessEvent::PromptFinished {
                thread_id: self.target.clone(),
                turn: 1,
                outcome: TurnOutcome::Done,
            },
        ]);
        let reply = if deferred {
            only(replies, 2)
        } else {
            assert!(replies.is_empty());
            self.wait(2).unwrap()
        };
        let status = payload(reply);
        assert_eq!(status["turn"], 1);
        assert_eq!(status["state"], "done");
        assert_eq!(status["timed_out"], false);
        assert_eq!(status["thread_id"], self.target);
        status
    }

    fn received_inputs(&self) -> bool {
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM goal_note_readers WHERE thread_id=?1 AND turn_number=1)",
                [&self.caller],
                |row| row.get(0),
            )
            .unwrap()
    }
}

#[test]
fn goal_handoff_wait_thread_records_a_delivered_preview_and_rechecks_its_notes_on_every_read() {
    for deferred in [false, true] {
        let mut work = Work::start();
        let forget = work.lookup_on_target();
        let working = payload(
            work.call(2, json!({"thread_id":work.target,"timeout_ms":0}), None)
                .unwrap(),
        );
        assert_eq!(working["timed_out"], true);
        assert!(!work.received_inputs());
        let current = work.preview(deferred, FACT, None);
        assert_eq!(current["last_answer_preview"], FACT, "{current}");
        assert!(work.received_inputs(), "{deferred:?}");
        assert_eq!(work.note_request(forget)["reply"], "note-forgotten");
        let hidden = payload(work.wait(2).unwrap());
        assert_eq!(hidden["link"], current["link"]);
        assert_eq!(hidden["state"], "done");
        assert!(hidden.get("last_answer_preview").is_none(), "{hidden}");
        assert!(!hidden.to_string().contains(FACT));
    }
}

#[test]
fn goal_handoff_wait_thread_omits_a_forgotten_answer_without_inheriting_its_inputs() {
    for deferred in [false, true] {
        let mut work = Work::start();
        let forget = work.lookup_on_target();
        let hidden = work.preview(deferred, FACT, Some(forget));
        assert!(hidden.get("last_answer_preview").is_none(), "{hidden}");
        assert!(!hidden.to_string().contains(FACT));
        assert!(!work.received_inputs());
    }
}

#[test]
fn goal_handoff_wait_thread_ignores_a_preview_that_contains_only_a_private_share() {
    let mut work = Work::start();
    work.lookup_on_target();
    let hidden = work.preview(true, &format!("<shared-clipboard>{FACT}</shared-clipboard>"), None);
    assert!(hidden.get("last_answer_preview").is_none(), "{hidden}");
    assert!(!work.received_inputs());
}
