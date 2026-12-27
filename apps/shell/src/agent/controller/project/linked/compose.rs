use super::*;

impl PeerThreads {
    pub(crate) fn start(&self) -> Option<&ProjectStart> {
        if let Some(record) = &self.record {
            let thread = &record.thread;
            return (!thread.waiting && thread.state != ThreadState::Working).then_some(&thread.start);
        }
        if self.saved_reply.is_some() {
            return None;
        }
        self.start.as_ref()
    }

    pub(crate) fn target(&self) -> Option<&OwnedThread> {
        self.record
            .as_ref()
            .map(|record| &record.thread.target)
            .or(self.saved_reply.as_ref())
    }

    pub(crate) fn can_revise(&self) -> bool {
        self.receipt != Receipt::Unchecked
    }

    pub(crate) fn can_retry(&self) -> bool {
        self.receipt == Receipt::Missing && self.saved_reply.is_none()
    }

    fn here(&self, draft: &LinkedDraft) -> bool {
        draft.belongs_to(&self.link) && draft.thread.as_ref() == self.target().map(|t| &t.thread)
    }

    pub(crate) fn draft<'a>(&self, drafts: &'a [LinkedDraft]) -> Option<&'a LinkedDraft> {
        drafts.iter().find(|draft| self.here(draft))
    }

    pub(super) fn refreshed_for_edit(&mut self, drafts: &mut [LinkedDraft]) {
        if self.composing
            && self.can_revise()
            && let Some(draft) = drafts.iter_mut().find(|draft| self.here(draft))
        {
            draft.submitted = None;
            self.receipt = Receipt::Unchecked;
        }
    }

    fn draft_mut<'a>(&self, drafts: &'a mut Vec<LinkedDraft>) -> &'a mut LinkedDraft {
        if let Some(index) = drafts.iter().position(|draft| self.here(draft)) {
            return &mut drafts[index];
        }
        let index = drafts.len();
        drafts.push(LinkedDraft {
            local: self.link.local.clone(),
            pairing: self.link.destination.pair.pairing.clone(),
            place: self.link.place.clone(),
            thread: self.target().map(|t| t.thread.clone()),
            text: String::new(),
            require_images: false,
            submitted: None,
        });
        &mut drafts[index]
    }

    fn message(&self, draft: &LinkedDraft, submission: &LinkedSubmission) -> Operation {
        let key = submission.key.clone();
        let text = draft.text.clone();
        let expected = submission.expected.clone();
        match self.target() {
            Some(target) => Operation::Reply {
                key,
                text,
                expected,
                target: target.clone(),
            },
            None => Operation::Launch {
                key,
                text,
                expected,
                require_images: draft.require_images,
            },
        }
    }
}

impl LinkedView {
    pub(super) fn compose(
        &mut self,
        action: LinkedAction,
        key: Option<String>,
        serial: u64,
        drafts: &mut Vec<LinkedDraft>,
        effects: &mut Vec<AgentEffect>,
    ) {
        let LinkedPage::Threads(peer) = &mut self.page else {
            return;
        };
        if peer.confirming_discard {
            if action == LinkedAction::DiscardDraft
                && peer.can_revise()
                && let Some(index) = drafts.iter().position(|d| peer.here(d) && d.submitted.is_some())
            {
                drafts.remove(index);
                peer.confirming_discard = false;
                self.previous();
                self.notice = Some("Draft discarded on this machine.".into());
                focus(effects);
            }
            return;
        }
        let draft = peer.draft_mut(drafts);
        let mut saving = false;
        let operation = match action {
            LinkedAction::Edit(text) if draft.submitted.is_none() => {
                if text.len() <= 16 * 1024 {
                    draft.text = text;
                } else {
                    self.error = Some("Shorten the message to 16 KiB before sending.".into());
                }
                return;
            }
            LinkedAction::Images if draft.submitted.is_none() && draft.thread.is_none() => {
                draft.require_images = !draft.require_images;
                return;
            }
            LinkedAction::CopyDraft if peer.can_revise() && draft.submitted.is_some() => {
                effects.push(AgentEffect::Copy(draft.text.clone()));
                self.notice = Some("Draft text copied.".into());
                return;
            }
            LinkedAction::ReviewDiscard if peer.can_revise() && draft.submitted.is_some() => {
                peer.confirming_discard = true;
                focus(effects);
                return;
            }
            LinkedAction::Resolve => {
                let Some(sent) = &draft.submitted else { return };
                peer.receipt = Receipt::Unchecked;
                Operation::Resolve { key: sent.key.clone() }
            }
            LinkedAction::Revise if peer.can_revise() => {
                let request = peer
                    .target()
                    .map_or_else(|| peer.search(0), |target| peer.read(target, None));
                self.begin(serial, request, false, effects);
                return;
            }
            LinkedAction::Send => {
                if draft.text.trim().is_empty() {
                    self.error = Some("Write a message to send.".into());
                    return;
                }
                if draft.submitted.is_none() {
                    let Some(expected) = peer.start().cloned() else {
                        self.error = Some("Refresh the destination before sending. Your draft stays here.".into());
                        return;
                    };
                    let Some(key) = key else {
                        self.error = Some("Could not save the draft. Check local storage before sending.".into());
                        return;
                    };
                    draft.submitted = Some(LinkedSubmission { key, expected });
                    saving = true;
                } else if !peer.can_retry() {
                    return;
                }
                peer.receipt = Receipt::Unchecked;
                let Some(sent) = draft.submitted.as_ref() else { return };
                peer.message(draft, sent)
            }
            _ => return,
        };
        let request = peer.visit(operation);
        self.begin(serial, request, saving, effects);
    }
}

impl LinkedProjects {
    pub(super) fn cancel_save(&mut self) {
        let Some(pending) = self.view.as_mut().and_then(|v| v.pending.as_mut()).filter(|p| p.saving) else {
            return;
        };
        if let Request::Visit { link, operation } = pending.request.as_ref()
            && let Some(draft) = self.drafts.iter_mut().find(|d| {
                d.belongs_to(link)
                    && d.submitted
                        .as_ref()
                        .is_some_and(|s| Some(s.key.as_str()) == operation.key())
            })
        {
            draft.submitted = None;
        }
    }

    pub(in crate::agent::controller) fn saved(
        &mut self,
        key: Option<&str>,
        saved: bool,
        connected: bool,
        effects: &mut Vec<AgentEffect>,
    ) {
        let Some(view) = &mut self.view else { return };
        let Some(pending) = view.pending.as_mut().filter(|p| p.saving) else {
            return;
        };
        let Request::Visit { operation, .. } = pending.request.as_ref() else {
            return;
        };
        if key.is_none() || operation.key() != key {
            return;
        }
        effects.push(AgentEffect::NotifyDrawer);
        if saved && connected {
            pending.saving = false;
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::LinkedProject {
                serial: pending.serial,
                request: pending.request.clone(),
            }));
        } else {
            view.error = Some(
                if saved {
                    "Lever disconnected before sending. Try again when it reconnects."
                } else {
                    "Could not save this draft. Check local storage and try again."
                }
                .into(),
            );
            self.cancel_save();
            if let Some(view) = &mut self.view {
                view.pending = None;
            }
            focus(effects);
        }
    }
}
