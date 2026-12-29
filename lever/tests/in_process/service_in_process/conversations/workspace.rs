use super::*;

impl Book {
    fn in_copy(&mut self) -> (String, Value) {
        self.start_in_copy(self.first(1, "Read the index"))
    }

    pub(super) fn start_in_copy(&mut self, mut send: Value) -> (String, Value) {
        let prepared = self.call(json!({"op":"create-project-copy","project":self.project,"key":"index"}));
        assert_eq!(prepared["reply"], "project-copy", "{prepared}");
        let copy = &prepared["copy"];
        send["workspace"] = json!({"type":"existing_copy","id":copy["id"]});
        let id = self.finish_first(send);
        let row = &self.rows()[0];
        assert_eq!(row["copy_id"], copy["id"]);
        assert_eq!(row["cwd"], copy["working"]["path"]);
        (
            id,
            json!({"type":"existing_copy","id":row["copy_id"],"path":row["cwd"]}),
        )
    }

    fn move_to_root(&mut self, thread: &str, workspace: &Value) {
        let identity = DirectoryIdentity::at(&self.folder).unwrap();
        let folders = json!({self.folder.to_str().unwrap():identity});
        let from = json!({"project":self.project,"cwd":workspace["path"],"folder_identity":folders});
        let to = json!({"project":self.project,"cwd":self.folder,"folder_identity":identity});
        let moved = self.call(json!({"op":"move-to-project","thread":thread,"turns":1,"from":from,"to":to}));
        assert_eq!(moved["reply"], "project-saved", "{moved}");
        let row = &self.rows()[0];
        assert_eq!(row["thread"], thread);
        assert_eq!(row["conversation"], true);
        assert_eq!(row["cwd"], json!(self.folder));
        assert!(row.get("copy_id").is_none(), "{row}");
    }

    fn assert_only_first_turn(&mut self) {
        let rows = self.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["turns"], 1);
        assert_ne!(rows[0]["queued"], true);
        self.assert_no_work();
    }
}

#[test]
fn moving_out_of_a_copy_within_the_project_cannot_redirect_a_terminal_message() {
    let mut book = Book::open();
    let (id, workspace) = book.in_copy();
    let mut message = json!({"op":"send","conversation":book.project,"thread":id,
        "draft_key":"index","workspace":workspace,"expected_mode":"ask-first","text":"Edit the index"});
    book.move_to_root(&id, &workspace);
    let refused = book.call_as(TERMINAL, &message);
    assert_eq!(refused["code"], "project-changed", "{refused}");
    let retry = json!({"op":"send","thread":id,"conversation":book.project,"workspace":workspace,"retry":{"turn":1}});
    let refused = book.call(retry);
    assert_eq!(refused["code"], "project-changed", "{refused}");
    book.assert_only_first_turn();

    message["workspace"] = json!({"type":"root","folder":book.folder});
    let sent = book.call_as(TERMINAL, &message);
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(sent["thread"], id);
    assert_eq!(sent["turn"], 2);
    message["workspace"] = workspace;
    let recovered = book.call_as(TERMINAL, &message);
    assert_eq!(recovered["reply"], "draft-resolved", "{recovered}");
    assert_eq!(recovered["thread"], id);
    message["draft_key"] = json!("later");
    let refused = book.call_as(TERMINAL, &message);
    assert_eq!(refused["code"], "project-changed", "{refused}");
    assert_ne!(book.rows()[0]["queued"], true);
}

#[test]
fn a_receipt_stays_with_the_thread_when_the_project_conversation_moves_out_of_a_copy() {
    let mut book = Book::open();
    let (id, workspace) = book.in_copy();
    book.move_to_root(&id, &workspace);
    let mut first = book.first(1, "Read the index");
    first["workspace"] = json!({"type":"existing_copy","id":workspace["id"]});
    let accepted = book.call_as(TERMINAL, &first);
    assert_eq!(accepted["reply"], "draft-resolved", "{accepted}");
    let key = &first["draft_key"];
    let mut follow = json!({"op":"send","conversation":book.project,"thread":id,
        "draft_key":key,"workspace":workspace,"text":"Read the index"});
    assert_eq!(book.call(follow.clone()), accepted);
    follow["draft_key"] = json!(format!("{:032x}", 2));
    let refused = book.call(follow);
    assert_eq!(refused["code"], "project-changed", "{refused}");
    book.assert_only_first_turn();
}

#[test]
fn continuing_in_a_copy_requires_the_displayed_id_path_and_kind_to_agree() {
    let mut book = Book::open();
    let (id, workspace) = book.in_copy();
    let mut message = json!({"op":"send","conversation":book.project,"thread":id,"text":"Continue"});
    for stale in [
        json!({"type":"root","folder":workspace["path"]}),
        json!({"type":"existing_copy","id":workspace["id"],"path":book.folder}),
        json!({"type":"existing_copy","id":"c-other","path":workspace["path"]}),
    ] {
        message["workspace"] = stale;
        let refused = book.call(message.clone());
        assert_eq!(refused["code"], "project-changed", "{refused}");
    }
    book.assert_only_first_turn();
    message["workspace"] = workspace;
    let sent = book.call(message);
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(sent["thread"], id);
}

#[test]
fn an_incomplete_workspace_never_turns_into_an_unguarded_message_or_retry() {
    let mut book = Book::open();
    let id = book.idle();
    for workspace in [
        Value::Null,
        json!({}),
        json!({"type":"root"}),
        json!({"type":"root","folder":""}),
        json!({"type":"root","folder":"Book"}),
        json!({"type":"root","folder":book.folder,"id":"c-other"}),
        json!({"type":"copy"}),
        json!({"type":"existing_copy","path":book.folder}),
        json!({"type":"existing_copy","id":"c-other"}),
        json!({"type":"existing_copy","id":" ","path":book.folder}),
        json!({"type":"existing_copy","id":"c-other","path":"Book"}),
    ] {
        for retry in [false, true] {
            let mut request = json!({"op":"send","conversation":book.project,"thread":id,"workspace":workspace});
            if retry {
                request["retry"] = json!({"turn":1});
            } else {
                request["text"] = json!("Continue");
            }
            let refused = book.call(request);
            assert_eq!(refused["code"], "invalid-request", "{refused}");
        }
    }
    let root = json!({"type":"root","folder":book.folder});
    for request in [
        json!({"op":"send","thread":id,"workspace":root,"text":"Continue"}),
        json!({"op":"send","thread":id,"workspace":root,"retry":{"turn":1}}),
        json!({"op":"send","conversation":book.project,"workspace":root,"retry":{"turn":1}}),
    ] {
        let refused = book.call(request);
        assert_eq!(refused["code"], "invalid-request", "{refused}");
    }
    book.assert_only_first_turn();
    let send = json!({"op":"send","thread":id,"conversation":book.project,"text":"Continue"});
    assert_eq!(book.call(send)["reply"], "sent");
}

#[test]
fn a_retry_checks_the_folder_before_sending_the_saved_message() {
    let mut book = Book::open();
    let sent = book.call(book.first(1, "Read the index"));
    let id = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut book.svc, &book.harness, &mut book.log, id, "book", "ask-first");
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, id, 1);
    book.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: id.into(),
        turn: 1,
        outcome: TurnOutcome::Failed("Model unavailable".into()),
    });
    book.svc.on_harness_readable(&mut book.log);
    book.harness.take_calls();
    let mut retry = json!({"op":"send","conversation":book.project,"thread":id,"retry":{"turn":1,"repeat":true},
        "expected_mode":"ask-first","workspace":{"type":"root","folder":book.dir.0}});
    let refused = book.call_as(TERMINAL, &retry);
    assert_eq!(refused["code"], "project-changed", "{refused}");
    book.assert_only_first_turn();
    retry["workspace"]["folder"] = json!(book.folder);
    let sent = book.call_as(TERMINAL, &retry);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let saved = book.call(json!({"op":"resume","thread":id}));
    assert_eq!(saved["turns"][1]["message"], "Read the index");
}

#[test]
fn a_joined_first_message_and_a_later_send_recheck_the_displayed_folder_after_deferral() {
    for first in [true, false] {
        let mut book = Book::open();
        let id = book.idle();
        let message = if first {
            book.first(2, "Continue")
        } else {
            json!({"op":"send","thread":id,"conversation":book.project,"text":"Continue",
                "workspace":{"type":"root","folder":book.folder}})
        };
        assert!(book.ask(TERMINAL, &message).is_none());
        book.db
            .execute(
                "UPDATE threads SET cwd=?1 WHERE id=?2",
                [book.dir.0.to_str().unwrap(), &id],
            )
            .unwrap();
        let refused = project_reply(&mut book.svc, &mut book.log, TERMINAL);
        assert_eq!(refused["code"], "project-changed", "{refused}");
        book.assert_only_first_turn();
    }
}
