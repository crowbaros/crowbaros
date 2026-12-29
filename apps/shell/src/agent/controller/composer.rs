// SPDX-License-Identifier: MIT
mod archive;
mod secrets;
pub(super) mod work_folders;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use super::project::same_destination;
use super::types::{
    AgentEffect, DiscardedDraft, DraftIntake, DraftPlace, DraftWorkspace, NewStagedQuote, QuoteSource, QuoteTarget,
    RecheckDraft, Selection, SkippedAtLimit, StagedDocument, StagedImage, StagedQuote, Submission, UnsentThreadDraft,
};
use crate::agent::slash;
use crate::agent::state::AgentState;
use crate::agent::types::{
    MAX_SEND_DOCUMENTS, MAX_SEND_IMAGES, SendDocument, SendImage, TurnDelegate, draft_after_send,
};

const UNSENT_DRAFT_PREFIX: &str = "draft:";

#[derive(Debug, Default)]
pub(super) struct IntakeNotices {
    pub(super) text: Option<String>,
    files: Option<String>,
}

impl IntakeNotices {
    pub(super) fn visible(&self) -> Option<&String> {
        self.text.as_ref().or(self.files.as_ref())
    }

    pub(super) fn dismiss(&mut self) -> bool {
        self.text.take().is_some() || self.files.take().is_some()
    }
}

#[derive(Debug)]
pub(super) struct Composer {
    pub(super) dismissed_suggestions: HashMap<String, u64>,
    pub(super) rechecks: HashMap<String, RecheckDraft>,
    pub(super) drafts: HashMap<String, String>,
    pub(super) ignored: HashMap<String, crowbar_spelling::IgnoredWords>,
    pub(super) quotes: HashMap<String, Vec<StagedQuote>>,
    pub(super) attached_images: HashMap<String, Vec<StagedImage>>,
    pub(super) attached_documents: HashMap<String, Vec<StagedDocument>>,
    pub(super) secrets: secrets::AttachedSecrets,
    pub(super) delegates: HashMap<String, TurnDelegate>,
    pub(super) goals: HashMap<String, super::StagedGoal>,
    pub(super) workspaces: HashMap<String, DraftWorkspace>,
    pub(super) notices: IntakeNotices,
    pub(super) current_draft: String,
    pub(super) caret: Option<usize>,
    pub(super) submitted: Vec<Submission>,
    pub(super) waiting_for_save: Option<AgentEffect>,
    pub(super) checking_receipt: bool,
    pub(super) save_failed: bool,
    archive: Option<archive::Archive>,
    folders: work_folders::WorkFolders,
    pub(super) said_of: Option<String>,
    pub(super) unsent_threads: Vec<UnsentThreadDraft>,
    pub(super) active_unsent: Option<String>,
    pub(super) sticky_quote_target: Option<String>,
    /// The staged quotes the person removed last, with the thread or draft
    /// they were staged on and the place each held, so they can be put back.
    removed_quotes: Option<(String, Vec<(usize, StagedQuote)>)>,
    next_quote_id: u64,
    pending_quotes: HashMap<String, Weak<str>>,
    pending_intake: Vec<(Weak<str>, DraftIntake)>,
    pub(super) file_picker: Option<Weak<str>>,
    next_image_id: u64,
    next_document_id: u64,
    next_unsent_id: u64,
    empty_drafts: Vec<UnsentThreadDraft>,
    retired_unsent: HashSet<String>,
    sent_unsent_threads: HashMap<String, Selection>,
}

impl Composer {
    pub(super) fn new() -> Self {
        Self {
            drafts: HashMap::new(),
            ignored: HashMap::new(),
            dismissed_suggestions: HashMap::new(),
            rechecks: HashMap::new(),
            quotes: HashMap::new(),
            attached_images: HashMap::new(),
            attached_documents: HashMap::new(),
            secrets: secrets::AttachedSecrets::default(),
            delegates: HashMap::new(),
            goals: HashMap::new(),
            workspaces: HashMap::new(),
            notices: IntakeNotices::default(),
            current_draft: String::new(),
            caret: Some(0),
            submitted: Vec::new(),
            waiting_for_save: None,
            checking_receipt: false,
            save_failed: false,
            archive: None,
            folders: Default::default(),
            said_of: None,
            unsent_threads: Vec::new(),
            active_unsent: None,
            sticky_quote_target: None,
            removed_quotes: None,
            next_quote_id: 1,
            pending_quotes: HashMap::new(),
            pending_intake: Vec::new(),
            file_picker: None,
            next_image_id: 1,
            next_document_id: 1,
            next_unsent_id: 1,
            empty_drafts: Vec::new(),
            retired_unsent: HashSet::new(),
            sent_unsent_threads: HashMap::new(),
        }
    }

    pub(super) fn track_quote(&mut self, state: &AgentState) -> Arc<str> {
        let target = Arc::<str>::from(self.active_key(state));
        self.pending_quotes.retain(|_, quote| quote.strong_count() > 0);
        self.pending_quotes.insert(target.to_string(), Arc::downgrade(&target));
        target
    }

    pub(super) fn tracks_quote(&self, target: &Arc<str>) -> bool {
        self.pending_quotes
            .get(target.as_ref())
            .is_some_and(|quote| quote.ptr_eq(&Arc::downgrade(target)))
    }

    pub(super) fn forget_quote(&mut self, key: &str) {
        self.pending_quotes.remove(key);
    }

    pub(super) fn writing_follow_up(&self, state: &AgentState) -> bool {
        !self.current_draft.is_empty()
            || self.has_current_content(state)
            || self.intake_progress(state).is_some()
            || self
                .pending_quotes
                .values()
                .filter_map(Weak::upgrade)
                .any(|target| self.matches_draft_target(state, &target))
    }

    pub(super) fn track_intake(&mut self, key: &str, source: DraftIntake) -> Arc<str> {
        let target = Arc::<str>::from(key);
        self.pending_intake.retain(|(pending, _)| pending.strong_count() > 0);
        if matches!(source, DraftIntake::Attach | DraftIntake::Reference) {
            self.file_picker = Some(Arc::downgrade(&target));
        }
        self.pending_intake.push((Arc::downgrade(&target), source));
        target
    }

    pub(super) fn file_picker_busy(&self) -> bool {
        self.pending_intake.iter().any(|(pending, source)| {
            matches!(source, DraftIntake::Attach | DraftIntake::Reference) && pending.strong_count() > 0
        })
    }

    pub(super) fn current_intake(&self, state: &AgentState) -> impl Iterator<Item = DraftIntake> {
        self.pending_intake
            .iter()
            .filter_map(move |(target, source)| self.matches_draft_target(state, &target.upgrade()?).then_some(*source))
    }

    pub(super) fn intake_progress(&self, state: &AgentState) -> Option<&'static str> {
        self.current_intake(state).next().map(|source| match source {
            DraftIntake::PasteText => "Pasting text…",
            DraftIntake::PrivatePaste => "Choose how to paste the key",
            DraftIntake::SecretForm => "Finish adding the secret first",
            DraftIntake::Reference => "Inserting paths…",
            DraftIntake::PasteFiles | DraftIntake::Attach => "Preparing files…",
        })
    }

    pub(super) fn still_pending(&self, target: &Arc<str>) -> bool {
        let target = Arc::downgrade(target);
        self.pending_intake.iter().any(|(pending, _)| pending.ptr_eq(&target))
    }

    pub(super) fn active_key(&self, state: &AgentState) -> String {
        if let Some(thread) = state.thread() {
            thread.to_string()
        } else if let Some(unsent) = &self.active_unsent {
            unsent.clone()
        } else {
            String::new()
        }
    }

    pub(super) fn sent_destination(&self, id: &str) -> Option<&Selection> {
        self.sent_unsent_threads.get(id)
    }

    fn thread_for_sent_draft(&self, id: &str) -> Option<&str> {
        self.sent_destination(id).and_then(Selection::thread)
    }

    pub(super) fn matches_draft_target(&self, state: &AgentState, target_key: &str) -> bool {
        let active = self.active_key(state);
        active == target_key
            || (target_key.is_empty() && state.thread().is_none())
            || self.thread_for_sent_draft(target_key) == Some(active.as_str())
    }

    pub(super) fn allocate_unsent(&mut self) -> String {
        let id = format!("{UNSENT_DRAFT_PREFIX}{}", self.next_unsent_id);
        self.next_unsent_id += 1;
        id
    }

    pub(super) fn current_quotes(&self, state: &AgentState) -> Vec<StagedQuote> {
        let key = self.active_key(state);
        self.quotes.get(&key).cloned().unwrap_or_default()
    }

    pub(super) fn has_current_quotes(&self, state: &AgentState) -> bool {
        let key = self.active_key(state);
        self.quotes.get(&key).is_some_and(|list| !list.is_empty())
    }

    pub(super) fn current_images(&self, state: &AgentState) -> Vec<StagedImage> {
        let key = self.active_key(state);
        self.attached_images.get(&key).cloned().unwrap_or_default()
    }

    /// The images the message in view would send: its quotes' and its own.
    pub(super) fn current_image_count(&self, state: &AgentState) -> usize {
        let key = self.active_key(state);
        let quoted: usize = self
            .quotes
            .get(&key)
            .map_or(0, |list| list.iter().map(|quote| quote.images.len()).sum());
        quoted + self.attached_images.get(&key).map_or(0, Vec::len)
    }

    pub(super) fn current_documents(&self, state: &AgentState) -> Vec<StagedDocument> {
        let key = self.active_key(state);
        self.attached_documents.get(&key).cloned().unwrap_or_default()
    }

    pub(super) fn attachment_text(&self, key: &str) -> impl Iterator<Item = &str> {
        let removed = self
            .removed_quotes
            .as_ref()
            .filter(|(owner, _)| owner == key)
            .into_iter()
            .flat_map(|(_, quotes)| quotes.iter().map(|(_, quote)| quote));
        self.quotes
            .get(key)
            .into_iter()
            .flatten()
            .chain(removed)
            .flat_map(quote_text)
            .chain(self.attached_images.get(key).into_iter().flatten().flat_map(image_text))
            .chain(
                self.attached_documents
                    .get(key)
                    .into_iter()
                    .flatten()
                    .flat_map(document_text),
            )
            .chain(
                self.unsent_threads
                    .iter()
                    .find(|draft| draft.id == key)
                    .and_then(|draft| draft.fallback_title.as_deref()),
            )
    }

    pub(super) fn stage_secrets(
        &mut self,
        state: &AgentState,
        values: std::collections::BTreeMap<String, crowbar_protocol::lever::SecretValue>,
    ) {
        let key = state.thread().map_or_else(|| self.keep_draft_id(), str::to_owned);
        if key.starts_with(UNSENT_DRAFT_PREFIX) {
            self.ensure_unsent_row(state, &key, Some("Private input".into()));
        }
        self.secrets.stage(key, values);
    }

    pub(super) fn remove_secret(&mut self, state: &AgentState, id: u64) -> bool {
        let key = self.active_key(state);
        let removed = self.secrets.remove(&key, id);
        if removed {
            self.prune_unsent_if_empty(&key);
        }
        removed
    }

    pub(super) fn clear_secret_values(&mut self, owner: Option<&str>) {
        self.pending_intake.retain(|(target, source)| {
            !matches!(
                source,
                DraftIntake::PasteText | DraftIntake::PrivatePaste | DraftIntake::SecretForm
            ) || owner.is_some_and(|key| target.upgrade().is_some_and(|target| &*target != key))
        });
        self.secrets.clear(owner);
    }

    pub(super) fn take_secret_labels(&mut self, key: &str) -> Vec<super::SecretLabel> {
        self.clear_secret_values(Some(key));
        self.secrets.labels.remove(key).unwrap_or_default()
    }

    pub(super) fn waiting_for_cleared_secret(&self) -> bool {
        self.waiting_for_save.is_some()
            && self
                .submitted
                .iter()
                .any(|sent| sent.key.is_some() && self.secrets.missing(&sent.secrets))
    }

    pub(super) fn has_current_attachments(&self, state: &AgentState) -> bool {
        let key = self.active_key(state);
        self.attached_images.get(&key).is_some_and(|list| !list.is_empty())
            || self.attached_documents.get(&key).is_some_and(|list| !list.is_empty())
            || self.secrets.labels.contains_key(&key)
    }

    pub(super) fn current_delegate(&self, state: &AgentState) -> Option<TurnDelegate> {
        let key = self.active_key(state);
        self.delegates.get(&key).cloned()
    }

    pub(super) fn current_goal(&self, state: &AgentState) -> Option<&super::StagedGoal> {
        self.goals.get(state.thread()?)
    }

    pub(super) fn set_delegate(&mut self, state: &AgentState, delegate: TurnDelegate) {
        let mut key = self.active_key(state);
        if key.is_empty() {
            let id = self.allocate_unsent();
            self.active_unsent = Some(id.clone());
            key = id;
        }
        if key.starts_with(UNSENT_DRAFT_PREFIX) {
            self.ensure_unsent_row(state, &key, Some(delegate.label()));
        }
        self.delegates.insert(key, delegate);
    }

    pub(super) fn workspace(&self, state: &AgentState) -> Option<&DraftWorkspace> {
        let project = state.draft_project().filter(|_| state.thread().is_none())?;
        self.workspaces
            .get(self.active_unsent.as_deref()?)
            .filter(|workspace| workspace.project == project.id)
    }

    pub(super) fn keep_draft_id(&mut self) -> String {
        match &self.active_unsent {
            Some(id) => id.clone(),
            None => {
                let id = self.allocate_unsent();
                self.active_unsent = Some(id.clone());
                id
            }
        }
    }

    pub(super) fn set_workspace(&mut self, state: &AgentState, workspace: DraftWorkspace) {
        let key = self.keep_draft_id();
        if workspace.place != DraftPlace::Folder {
            self.ensure_unsent_row(state, &key, Some("Separate copy".into()));
        }
        self.workspaces.insert(key.clone(), workspace);
        self.prune_unsent_if_empty(&key);
    }

    pub(super) fn leave_workspace(&mut self) {
        if let Some(key) = self.active_unsent.clone()
            && self.workspaces.remove(&key).is_some()
        {
            self.prune_unsent_if_empty(&key);
        }
    }

    fn waits_in_copy(&self, key: &str) -> bool {
        self.workspaces
            .get(key)
            .is_some_and(|workspace| workspace.place != DraftPlace::Folder)
    }

    pub(super) fn remove_staged_delegate(&mut self, state: &AgentState) -> bool {
        let key = self.active_key(state);
        let removed = self.delegates.remove(&key).is_some();
        if removed {
            self.prune_unsent_if_empty(&key);
        }
        removed
    }

    pub(super) fn clear_quotes(&mut self, state: &AgentState) -> bool {
        let key = self.active_key(state);
        let Some(list) = self.quotes.remove(&key).filter(|list| !list.is_empty()) else {
            return false;
        };
        self.prune_unsent_if_empty(&key);
        self.removed_quotes = Some((key, list.into_iter().enumerate().collect()));
        true
    }

    /// How many staged quotes of the thread or draft in front can be put back.
    pub(super) fn removed_quotes(&self, state: &AgentState) -> usize {
        match &self.removed_quotes {
            Some((key, removed)) if *key == self.active_key(state) => removed.len(),
            _ => 0,
        }
    }

    /// Puts back the staged quotes removed last, each where it was.
    pub(super) fn restore_removed_quotes(&mut self, state: &AgentState) -> bool {
        if self.removed_quotes(state) == 0 {
            return false;
        }
        let Some((key, removed)) = self.removed_quotes.take() else {
            return false;
        };
        let title = removed.first().and_then(|(_, quote)| {
            quote_fallback_title(
                &quote.comment,
                quote.source.as_ref(),
                &quote.preview,
                !quote.images.is_empty(),
            )
        });
        let list = self.quotes.entry(key.clone()).or_default();
        for (place, quote) in removed {
            list.insert(place.min(list.len()), quote);
        }
        if key.starts_with(UNSENT_DRAFT_PREFIX) {
            self.ensure_unsent_row(state, &key, title);
        }
        true
    }

    /// Stops offering to put removed quotes back once another thread or
    /// draft is in front.
    pub(super) fn keep_removed_quotes_in_front(&mut self, state: &AgentState) {
        let front = self.active_key(state);
        if self.removed_quotes.as_ref().is_some_and(|(key, _)| *key != front) {
            self.removed_quotes = None;
        }
    }

    pub(super) fn forget_removed_quotes(&mut self) -> bool {
        self.removed_quotes.take().is_some()
    }

    pub(super) fn stage_attachments(
        &mut self,
        state: &AgentState,
        target_key: &str,
        images: Vec<StagedImage>,
        documents: Vec<StagedDocument>,
        mut notice: Option<String>,
    ) -> bool {
        let mut key = target_key.to_string();
        if key.is_empty() {
            if !images.is_empty() || !documents.is_empty() {
                if state.thread().is_none()
                    && let Some(active) = self.active_unsent.clone()
                {
                    key = active;
                } else {
                    let id = self.allocate_unsent();
                    if state.thread().is_none() && self.active_unsent.is_none() {
                        self.active_unsent = Some(id.clone());
                    }
                    key = id;
                }
            } else if state.thread().is_none()
                && let Some(active) = self.active_unsent.clone()
            {
                key = active;
            }
        } else if key.starts_with(UNSENT_DRAFT_PREFIX) {
            if let Some(thread_id) = self.thread_for_sent_draft(&key) {
                key = thread_id.to_owned();
                if state.thread() != Some(key.as_str()) && !state.threads().iter().any(|t| t.thread == key) {
                    return false;
                }
            } else if self.retired_unsent.contains(&key) {
                return false;
            }
        } else if state.thread() != Some(key.as_str()) && !state.threads().iter().any(|t| t.thread == key) {
            return false;
        }
        if (!images.is_empty() || !documents.is_empty())
            && !key.starts_with(UNSENT_DRAFT_PREFIX)
            && !state.accepts_attachments(&key)
        {
            return false;
        }
        let quote_image_count: usize = self
            .quotes
            .get(&key)
            .map_or(0, |list| list.iter().map(|q| q.images.len()).sum());
        let mut live_image_labels: Vec<String> = self
            .quotes
            .get(&key)
            .into_iter()
            .flat_map(|list| list.iter().flat_map(|q| q.images.iter()))
            .filter_map(|img| img.label.clone())
            .collect();
        let mut staged_images = self.attached_images.get(&key).cloned().unwrap_or_default();
        live_image_labels.extend(staged_images.iter().filter_map(|img| img.label.clone()));
        let mut staged_docs = self.attached_documents.get(&key).cloned().unwrap_or_default();
        let mut added = false;
        let mut extra_notices: Vec<String> = Vec::new();
        let mut skipped_img_cap = SkippedAtLimit::default();
        let mut skipped_doc_cap = SkippedAtLimit::default();
        let mut skipped_dup = 0usize;

        let private = |text: &str| self.secrets.contains_value(&key, text);
        let mut withheld = false;
        for mut img in images {
            if image_text(&img).any(private) {
                withheld = true;
                continue;
            }
            if let Some(src) = img.source_path.as_deref()
                && staged_images.iter().any(|e| e.source_path.as_deref() == Some(src))
            {
                skipped_dup += 1;
                continue;
            }
            if quote_image_count + staged_images.len() >= MAX_SEND_IMAGES {
                skipped_img_cap.record(img.label.as_deref().unwrap_or("image.png"));
                continue;
            }
            if img.source_path.is_none()
                && img.label.as_deref().is_some_and(|label| {
                    is_auto_clipboard_image_label(label) && live_image_labels.iter().any(|l| l == label)
                })
            {
                let renamed = next_auto_clipboard_image_label(&live_image_labels);
                if private(&renamed) {
                    withheld = true;
                    continue;
                }
                img.label = Some(renamed);
            }
            if let Some(label) = img.label.clone() {
                live_image_labels.push(label);
            }
            img.id = self.next_image_id;
            self.next_image_id += 1;
            staged_images.push(img);
            added = true;
        }

        for mut doc in documents {
            if document_text(&doc).into_iter().any(private) {
                withheld = true;
                continue;
            }
            if staged_docs.iter().any(|e| e.canonical_path == doc.canonical_path) {
                skipped_dup += 1;
                continue;
            }
            if staged_docs.len() >= MAX_SEND_DOCUMENTS {
                skipped_doc_cap.record(&doc.name);
                continue;
            }
            doc.id = self.next_document_id;
            self.next_document_id += 1;
            staged_docs.push(doc);
            added = true;
        }

        extra_notices.extend(skipped_img_cap.notice("Image", MAX_SEND_IMAGES));
        extra_notices.extend(skipped_doc_cap.notice("Document", MAX_SEND_DOCUMENTS));
        if skipped_dup > 0 {
            extra_notices.push(if skipped_dup == 1 {
                "Skipped 1 duplicate file".to_string()
            } else {
                format!("Skipped {skipped_dup} duplicate files")
            });
        }
        if !extra_notices.is_empty() {
            let joined = extra_notices.join(" · ");
            notice = match notice {
                Some(existing) if !existing.contains(&joined) => Some(format!("{existing} · {joined}")),
                Some(existing) => Some(existing),
                None => Some(joined),
            };
        }

        if withheld || notice.as_deref().is_some_and(private) {
            notice = Some("Skipped a file. Keep the secret out of file names and paths.".into());
        }
        let fallback_title = staged_images
            .first()
            .and_then(|img| img.label.clone())
            .or_else(|| staged_docs.first().map(|doc| doc.name.clone()));

        if !staged_images.is_empty() {
            self.attached_images.insert(key.clone(), staged_images);
        }
        if !staged_docs.is_empty() {
            self.attached_documents.insert(key.clone(), staged_docs);
        }
        if added && key.starts_with(UNSENT_DRAFT_PREFIX) {
            self.ensure_unsent_row(state, &key, fallback_title);
        }
        let notice_for_active = key == self.active_key(state);
        let notice_changed = notice_for_active && (self.notices.text.is_some() || notice != self.notices.files);
        if notice_for_active {
            self.notices = IntakeNotices {
                text: None,
                files: notice,
            };
        }
        added || notice_changed
    }

    pub(super) fn remove_staged_image(&mut self, state: &AgentState, id: u64) -> bool {
        let key = self.active_key(state);
        let Some(list) = self.attached_images.get_mut(&key) else {
            return false;
        };
        let before = list.len();
        list.retain(|img| img.id != id);
        let removed = list.len() != before;
        if list.is_empty() {
            self.attached_images.remove(&key);
            self.prune_unsent_if_empty(&key);
        }
        if removed {
            self.notices = IntakeNotices::default();
        }
        removed
    }

    pub(super) fn remove_staged_document(&mut self, state: &AgentState, id: u64) -> bool {
        let key = self.active_key(state);
        let Some(list) = self.attached_documents.get_mut(&key) else {
            return false;
        };
        let before = list.len();
        list.retain(|doc| doc.id != id);
        let removed = list.len() != before;
        if list.is_empty() {
            self.attached_documents.remove(&key);
            self.prune_unsent_if_empty(&key);
        }
        if removed {
            self.notices = IntakeNotices::default();
        }
        removed
    }

    pub(super) fn clear_attachments(&mut self, state: &AgentState) -> bool {
        let key = self.active_key(state);
        let removed_imgs = self.attached_images.remove(&key).is_some_and(|l| !l.is_empty());
        let removed_docs = self.attached_documents.remove(&key).is_some_and(|l| !l.is_empty());
        let removed_secrets = self.secrets.labels.contains_key(&key);
        if removed_secrets {
            self.secrets.clear(Some(&key));
            self.secrets.labels.remove(&key);
        }
        let had_notice = self.notices.visible().is_some();
        self.notices = IntakeNotices::default();
        if removed_imgs || removed_docs || removed_secrets {
            self.prune_unsent_if_empty(&key);
        }
        removed_imgs || removed_docs || removed_secrets || had_notice
    }
}

impl Composer {
    /// Where a quote of the conversation in view goes: its thread or draft,
    /// or none when there is neither and a new draft must come into view.
    pub(super) fn quote_target_in_view(&self, state: &AgentState) -> Option<QuoteTarget> {
        let key = self.active_key(state);
        if key.is_empty() {
            None
        } else if key.starts_with(UNSENT_DRAFT_PREFIX) {
            Some(QuoteTarget::Draft(key))
        } else {
            Some(QuoteTarget::Thread(key))
        }
    }

    /// Brings a new draft into view, for a quote of a conversation that has
    /// neither a thread nor a draft.
    pub(super) fn new_draft_in_view(&mut self) -> QuoteTarget {
        let id = self.allocate_unsent();
        self.active_unsent = Some(id.clone());
        QuoteTarget::Draft(id)
    }

    pub(super) fn add_quote_to_target(
        &mut self,
        state: &AgentState,
        input: NewStagedQuote,
    ) -> Result<String, &'static str> {
        let NewStagedQuote {
            target,
            preview,
            markdown,
            is_code,
            code_language,
            comment,
            source,
            mut images,
            set_sticky,
        } = input;
        let id = self.next_quote_id;
        self.next_quote_id += 1;
        for image in &mut images {
            image.id = self.next_image_id;
            self.next_image_id += 1;
        }
        let conversation = match &target {
            QuoteTarget::Conversation {
                project,
                thread: Some(_),
            } => Some(project.id.clone()),
            _ => None,
        };
        let key = match target {
            QuoteTarget::Thread(tid) => {
                let exists = state.thread() == Some(tid.as_str()) || state.threads().iter().any(|t| t.thread == tid);
                if exists { tid } else { self.allocate_unsent() }
            }
            QuoteTarget::Draft(did) => {
                if self.active_unsent.as_deref() == Some(did.as_str())
                    || self
                        .unsent_threads
                        .iter()
                        .chain(&self.empty_drafts)
                        .any(|d| d.id == did)
                {
                    did
                } else {
                    self.allocate_unsent()
                }
            }
            QuoteTarget::NewThread => self.new_quoted_draft(None),
            QuoteTarget::NewInProject(project) => self.new_quoted_draft(Some(*project)),
            QuoteTarget::Conversation { project, thread } => {
                thread.unwrap_or_else(|| self.conversation_draft(&project).id)
            }
        };
        let quote = StagedQuote {
            conversation,
            id,
            preview,
            markdown,
            is_code,
            code_language,
            comment,
            source,
            images,
        };
        if quote_text(&quote).any(|text| self.secrets.contains_value(&key, text)) {
            return Err("Keep the secret out of quotes, comments and file names.");
        }
        let fallback_title = quote_fallback_title(
            &quote.comment,
            quote.source.as_ref(),
            &quote.preview,
            !quote.images.is_empty(),
        );
        self.quotes.entry(key.clone()).or_default().push(quote);
        if key.starts_with(UNSENT_DRAFT_PREFIX) {
            self.ensure_unsent_row(state, &key, fallback_title);
        }
        if set_sticky {
            self.sticky_quote_target = Some(key.clone());
        }
        Ok(key)
    }
}

impl Composer {
    pub(super) fn conversation_draft(
        &mut self,
        project: &crowbar_protocol::lever::ProjectSummary,
    ) -> UnsentThreadDraft {
        if let Some(saved) = self
            .unsent_threads
            .iter()
            .find(|draft| draft.conversation && draft.project.as_ref().is_some_and(|saved| saved.id == project.id))
        {
            return saved.clone();
        }
        let draft = UnsentThreadDraft {
            conversation: true,
            project: Some(project.clone()),
            id: self.allocate_unsent(),
            inherited_instance: true,
            fallback_title: Some("Project conversation".into()),
            ..Default::default()
        };
        self.unsent_threads.insert(0, draft.clone());
        draft
    }

    pub(super) fn in_conversation_draft(&self) -> bool {
        self.active_unsent
            .as_deref()
            .and_then(|id| self.conversation_project(id))
            .is_some()
    }

    pub(super) fn conversation_project(&self, id: &str) -> Option<&str> {
        self.unsent_threads
            .iter()
            .find(|draft| draft.id == id && draft.conversation)?
            .project
            .as_ref()
            .map(|project| project.id.as_str())
    }

    fn new_quoted_draft(&mut self, project: Option<crowbar_protocol::lever::ProjectSummary>) -> String {
        let id = self.allocate_unsent();
        self.unsent_threads.insert(
            0,
            UnsentThreadDraft {
                project,
                id: id.clone(),
                ..Default::default()
            },
        );
        id
    }

    fn draft_metadata(&self, state: &AgentState, id: &str) -> UnsentThreadDraft {
        let active = self.active_unsent.as_deref().unwrap_or_default() == id;
        if active && let Some(source) = state.side_draft() {
            return UnsentThreadDraft::for_side(id.to_owned(), source.clone(), String::new());
        }
        let mut draft = UnsentThreadDraft {
            id: id.to_owned(),
            ..Default::default()
        };
        if active {
            Self::save_picks(&mut draft, state);
        }
        draft
    }

    fn save_picks(draft: &mut UnsentThreadDraft, state: &AgentState) {
        if draft.side.is_some() {
            return;
        }
        let picks = state.draft_picks();
        draft.conversation &= draft.project.as_ref().map(|p| &p.id) == state.draft_project().map(|p| &p.id);
        draft.project = state.draft_project().cloned();
        draft.inherited_instance = picks.instance.is_none();
        draft.instance = state.active_instance().map(str::to_owned);
        draft.model = picks.model;
        draft.effort = picks.effort;
        draft.switches = picks.switches;
        draft.mode = picks.mode;
    }

    pub(super) fn refresh_projects(
        &mut self,
        projects: &super::ProjectFormState,
        state: &AgentState,
        visiting: Option<&mut UnsentThreadDraft>,
    ) {
        for draft in self
            .unsent_threads
            .iter_mut()
            .chain(&mut self.empty_drafts)
            .chain(visiting)
        {
            if let Some(old) = &mut draft.project
                && let Some(current) = projects.destination(old)
            {
                old.clone_from(current);
            }
            if draft.side.is_none()
                && (draft.inherited_instance || draft.instance.is_none())
                && let Some(id) = state.inherited_instance(draft.project.as_ref().map(|p| &p.start))
            {
                draft.inherited_instance = true;
                draft.instance = Some(id.to_owned());
            }
        }
    }

    pub(super) fn put_away_blank(&mut self, state: &AgentState) {
        if state.in_side() {
            return;
        }
        if let Some(id) = &self.active_unsent
            && state.thread().is_none()
            && !self.unsent_threads.iter().any(|draft| &draft.id == id)
        {
            let blank = self.draft_metadata(state, id);
            self.empty_drafts
                .retain(|d| d.id != blank.id && !same_destination(d.project.as_ref(), blank.project.as_ref()));
            self.empty_drafts.push(blank);
        }
    }

    pub(super) fn unsaved_input(&self, state: &AgentState) -> Option<Box<UnsentThreadDraft>> {
        if state.list_view()
            || state.thread().is_some()
            || (self.current_draft.is_empty() && state.side_draft().is_none() && !state.destination_chosen())
        {
            return None;
        }
        let id = self.active_key(state);
        if self.drafts.contains_key(&id) {
            return None;
        }
        let mut input = self.draft_metadata(state, &id);
        input.text.clone_from(&self.current_draft);
        Some(Box::new(input))
    }

    pub(super) fn forget_blank(&mut self, id: &str) {
        self.empty_drafts.retain(|draft| draft.id != id);
    }

    pub(super) fn blank_for(
        &mut self,
        project: Option<&crowbar_protocol::lever::ProjectSummary>,
    ) -> Option<UnsentThreadDraft> {
        let index = self
            .empty_drafts
            .iter()
            .position(|d| same_destination(d.project.as_ref(), project))?;
        Some(self.empty_drafts.swap_remove(index))
    }

    fn ensure_unsent_row(&mut self, state: &AgentState, id: &str, fallback_title: Option<String>) {
        if let Some(existing) = self.unsent_threads.iter_mut().find(|d| d.id == id) {
            if existing.fallback_title.is_none() {
                existing.fallback_title = fallback_title;
            }
        } else {
            let mut draft = match self.empty_drafts.iter().position(|d| d.id == id) {
                Some(index) => self.empty_drafts.swap_remove(index),
                None => self.draft_metadata(state, id),
            };
            draft.text = self.drafts.get(id).cloned().unwrap_or_default();
            draft.fallback_title = fallback_title;
            self.unsent_threads.insert(0, draft);
        }
    }

    fn has_staged(&self, key: &str) -> bool {
        self.quotes.get(key).is_some_and(|q| !q.is_empty())
            || self.attached_images.get(key).is_some_and(|i| !i.is_empty())
            || self.attached_documents.get(key).is_some_and(|d| !d.is_empty())
            || self.secrets.labels.contains_key(key)
            || self.delegates.contains_key(key)
            || self.waits_in_copy(key)
            || self.pending_owner() == Some(key)
    }

    pub(super) fn blank_conversation(&self, draft: &UnsentThreadDraft) -> bool {
        draft.conversation && draft.text.trim().is_empty() && !self.has_staged(&draft.id)
    }

    pub(super) fn prune_unsent_if_empty(&mut self, key: &str) {
        if !key.starts_with(UNSENT_DRAFT_PREFIX) || self.conversation_project(key).is_some() {
            return;
        }
        let has_text = self.drafts.get(key).is_some_and(|t| !t.trim().is_empty());
        if !has_text && !self.has_staged(key) {
            self.drafts.remove(key);
            self.ignored.remove(key);
            self.quotes.remove(key);
            self.attached_images.remove(key);
            self.attached_documents.remove(key);
            self.delegates.remove(key);
            self.unsent_threads.retain(|d| d.id != key);
            if self.sticky_quote_target.as_deref() == Some(key) {
                self.sticky_quote_target = None;
            }
        }
    }

    pub(super) fn update_quote(&mut self, state: &AgentState, id: u64, comment: String) -> Option<u64> {
        let key = self.active_key(state);
        let quote = self.quotes.get_mut(&key)?.iter_mut().find(|q| q.id == id)?;
        if quote.comment == comment {
            return None;
        }
        quote.id = self.next_quote_id;
        self.next_quote_id += 1;
        quote.comment = comment;
        Some(quote.id)
    }

    pub(super) fn remove_quote_image(&mut self, state: &AgentState, quote_id: u64, image_id: u64) -> bool {
        let key = self.active_key(state);
        let Some(list) = self.quotes.get_mut(&key) else {
            return false;
        };
        let Some(pos) = list.iter().position(|q| q.id == quote_id) else {
            return false;
        };
        let before = list[pos].images.len();
        list[pos].images.retain(|img| img.id != image_id);
        if list[pos].images.len() == before {
            return false;
        }
        if list[pos].images.is_empty() && list[pos].markdown.trim().is_empty() && list[pos].comment.trim().is_empty() {
            list.remove(pos);
        }
        if list.is_empty() {
            self.quotes.remove(&key);
            self.prune_unsent_if_empty(&key);
        }
        true
    }

    pub(super) fn remove_quote(&mut self, state: &AgentState, id: u64, comment: Option<String>) -> bool {
        let id = comment
            .and_then(|text| self.update_quote(state, id, text))
            .unwrap_or(id);
        let key = self.active_key(state);
        let Some(list) = self.quotes.get_mut(&key) else {
            return false;
        };
        let Some(place) = list.iter().position(|q| q.id == id) else {
            return false;
        };
        let quote = list.remove(place);
        if list.is_empty() {
            self.quotes.remove(&key);
            self.prune_unsent_if_empty(&key);
        }
        self.removed_quotes = Some((key, vec![(place, quote)]));
        true
    }

    pub(super) fn total_staged_quotes(&self) -> usize {
        self.quotes.values().map(Vec::len).sum()
    }

    pub(super) fn staged_quotes_for_key(&self, key: &str) -> usize {
        self.quotes.get(key).map_or(0, Vec::len)
    }

    pub(super) fn primary_quoted_target(&self, state: &AgentState) -> Option<String> {
        if let Some(sticky) = self.sticky_quote_target.as_deref()
            && self.quotes.get(sticky).is_some_and(|q| !q.is_empty())
        {
            return Some(sticky.to_string());
        }
        let active = self.active_key(state);
        if !active.is_empty() && self.quotes.get(&active).is_some_and(|q| !q.is_empty()) {
            return Some(active);
        }
        self.quotes
            .iter()
            .find(|(k, v)| !k.is_empty() && !v.is_empty())
            .map(|(k, _)| k.clone())
    }

    pub(super) fn save_unsent_text(&mut self, state: &AgentState, text: &str) {
        let id = match &self.active_unsent {
            Some(id) => id.clone(),
            None => {
                let id = self.allocate_unsent();
                if let Some(scope) = self.ignored.remove("") {
                    self.ignored.insert(id.clone(), scope);
                }
                self.active_unsent = Some(id.clone());
                id
            }
        };
        self.drafts.insert(id.clone(), text.to_string());
        if let Some(existing) = self.unsent_threads.iter_mut().find(|d| d.id == id) {
            text.clone_into(&mut existing.text);
        } else {
            self.ensure_unsent_row(state, &id, None);
        }
    }

    pub(super) fn sync_current_text(&mut self, state: &AgentState, text: &str) {
        if state.list_view() {
            return;
        }
        if let Some(thread) = state.thread() {
            if text.trim().is_empty() {
                self.rechecks.remove(thread);
                self.drafts.remove(thread);
                self.ignored.remove(thread);
            } else {
                self.drafts.insert(thread.to_string(), text.to_string());
            }
            return;
        }
        let trimmed = text.trim();
        let editing_command = !trimmed.is_empty()
            && !slash::is_drawer_command(trimmed)
            && self
                .active_unsent
                .as_ref()
                .is_some_and(|key| self.drafts.contains_key(key));
        if has_meaningful_draft_text(text) || editing_command {
            self.save_unsent_text(state, text);
        } else if let Some(id) = self.active_unsent.clone() {
            self.drafts.remove(&id);
            if text.trim().is_empty() {
                self.ignored.remove(&id);
            }
            if self.has_staged(&id) || self.conversation_project(&id).is_some() {
                if let Some(existing) = self.unsent_threads.iter_mut().find(|d| d.id == id) {
                    existing.text.clear();
                }
            } else {
                self.unsent_threads.retain(|d| d.id != id);
            }
        } else {
            self.drafts.remove("");
            if text.trim().is_empty() {
                self.ignored.remove("");
            }
        }
    }

    pub(super) fn discard_for_undo(&mut self, id: &str) -> Option<DiscardedDraft> {
        if self.pending_owner() == Some(id) {
            return None;
        }
        let index = self.unsent_threads.iter().position(|row| row.id == id)?;
        let draft = DiscardedDraft {
            index,
            row: self.unsent_threads[index].clone(),
            quotes: self.quotes.remove(id).unwrap_or_default(),
            images: self.attached_images.remove(id).unwrap_or_default(),
            documents: self.attached_documents.remove(id).unwrap_or_default(),
            secrets: self.take_secret_labels(id),
            delegate: self.delegates.remove(id),
            workspace: self.workspaces.remove(id),
        };
        self.discard_unsent(id);
        Some(draft)
    }

    pub(super) fn put_back(&mut self, mut draft: DiscardedDraft) {
        let key = self.allocate_unsent();
        if !draft.row.text.is_empty() {
            self.drafts.insert(key.clone(), draft.row.text.clone());
        }
        if !draft.quotes.is_empty() {
            self.quotes.insert(key.clone(), draft.quotes);
        }
        if !draft.images.is_empty() {
            self.attached_images.insert(key.clone(), draft.images);
        }
        if !draft.documents.is_empty() {
            self.attached_documents.insert(key.clone(), draft.documents);
        }
        if !draft.secrets.is_empty() {
            self.secrets.labels.insert(key.clone(), draft.secrets);
        }
        if let Some(delegate) = draft.delegate {
            self.delegates.insert(key.clone(), delegate);
        }
        if let Some(mut workspace) = draft.workspace {
            workspace.fail("The copy stopped when you discarded the draft. Try again or choose a folder.".into());
            self.workspaces.insert(key.clone(), workspace);
        }
        draft.row.id = key;
        self.unsent_threads
            .insert(draft.index.min(self.unsent_threads.len()), draft.row);
    }

    pub(super) fn discard_unsent(&mut self, id: &str) -> bool {
        if self.pending_owner() == Some(id) {
            return false;
        }
        let before = self.unsent_threads.len();
        self.retired_unsent.insert(id.to_string());
        self.forget_quote(id);
        self.unsent_threads.retain(|d| d.id != id);
        self.drafts.remove(id);
        self.ignored.remove(id);
        self.quotes.remove(id);
        self.attached_images.remove(id);
        self.attached_documents.remove(id);
        self.take_secret_labels(id);
        self.delegates.remove(id);
        self.workspaces.remove(id);
        if self.sticky_quote_target.as_deref() == Some(id) {
            self.sticky_quote_target = None;
        }
        let was_active = self.active_unsent.as_deref() == Some(id);
        if was_active {
            self.active_unsent = None;
            self.notices = IntakeNotices::default();
        }
        before != self.unsent_threads.len() || was_active
    }

    pub(super) fn acknowledge(&mut self, from: Option<&str>, destination: Option<&str>, open: bool) -> Option<String> {
        let sent = self.forget_submission(from)?;
        if sent.key.is_some() {
            self.checking_receipt = false;
        }
        let owner = sent.owner;
        let thread = destination.unwrap_or(&owner);
        self.rechecks.remove(&owner);
        self.ignored.remove(&owner);
        self.workspaces.remove(&owner);
        reconcile_quotes_on_sent(&mut self.quotes, &owner, thread, &sent.quotes);
        reconcile_staged_images_on_sent(&mut self.attached_images, &owner, thread, &sent.images);
        reconcile_staged_documents_on_sent(&mut self.attached_documents, &owner, thread, &sent.documents);
        self.secrets.acknowledge(&owner, thread, &sent.secrets);
        reconcile_staged_delegate_on_sent(&mut self.delegates, &owner, thread, sent.delegate.as_ref());
        if self
            .goals
            .get(&owner)
            .is_some_and(|target| Some(&target.work) == sent.goal.as_ref())
        {
            self.goals.remove(&owner);
        }
        let input = open.then_some(self.current_draft.as_str());
        let next = reconcile_draft_on_sent(&mut self.drafts, &owner, thread, &sent.text, input);
        if let Some(thread) = destination {
            self.finish_sent_unsent(&owner, thread);
        } else if let Some(draft) = self.unsent_threads.iter_mut().find(|draft| draft.id == owner) {
            draft.text = self.drafts.get(&owner).cloned().unwrap_or_default();
            return Some(draft.text.clone());
        }
        next
    }

    /// Drops only the virtual unsent-thread row after Lever acknowledges `Sent`,
    /// never removing reconciled drafts or quotes on real threads.
    pub(super) fn finish_sent_unsent(&mut self, key: &str, new_thread_key: &str) {
        if !key.starts_with(UNSENT_DRAFT_PREFIX) {
            return;
        }
        if !new_thread_key.is_empty() {
            let sent = Selection::for_thread(new_thread_key, self.conversation_project(key));
            self.sent_unsent_threads.insert(key.to_string(), sent);
        } else {
            self.retired_unsent.insert(key.to_string());
        }
        self.unsent_threads.retain(|d| d.id != key);
        if self.active_unsent.as_deref() == Some(key) {
            self.active_unsent = None;
        }
        if self.sticky_quote_target.as_deref() == Some(key) {
            self.sticky_quote_target = (!new_thread_key.is_empty()).then(|| new_thread_key.to_string());
        }
    }

    /// Refreshes the active unsent draft row's harness/Model metadata after a picker change.
    pub(super) fn refresh_active_unsent_meta(&mut self, state: &AgentState) {
        if state.thread().is_some() {
            return;
        }
        let Some(id) = self.active_unsent.as_deref() else {
            return;
        };
        if let Some(entry) = self.unsent_threads.iter_mut().find(|d| d.id == id) {
            Self::save_picks(entry, state);
        }
    }

    pub(super) fn has_current_content(&self, state: &AgentState) -> bool {
        self.active_unsent
            .as_ref()
            .is_some_and(|id| self.unsent_threads.iter().any(|d| &d.id == id))
            || has_meaningful_draft_text(&self.current_draft)
            || self.has_current_quotes(state)
            || self.has_current_attachments(state)
            || self.current_delegate(state).is_some()
            || self.current_goal(state).is_some()
    }

    pub(super) fn replace_draft(&mut self, text: &str) {
        text.clone_into(&mut self.current_draft);
        self.caret = Some(text.len());
    }

    pub(super) fn set_composer_text_only(&mut self, text: impl Into<String>, effects: &mut Vec<AgentEffect>) {
        self.pending_intake.retain(|(_, source)| {
            !matches!(
                source,
                DraftIntake::PasteText | DraftIntake::PrivatePaste | DraftIntake::SecretForm
            )
        });
        let text = text.into();
        self.replace_draft(&text);
        if let Some(prev) = effects
            .iter_mut()
            .rev()
            .find(|e| matches!(e, AgentEffect::SetComposerText(_)))
        {
            *prev = AgentEffect::SetComposerText(text);
        } else {
            effects.push(AgentEffect::SetComposerText(text));
        }
    }
}

pub(super) fn has_meaningful_draft_text(text: &str) -> bool {
    let trimmed = text.trim();
    match slash::leading(trimmed) {
        slash::Typed::Words => !trimmed.is_empty(),
        slash::Typed::Command { name, arg } => !arg.is_empty() && name.eq_ignore_ascii_case(slash::Own::Launch.name()),
        slash::Typed::Name(_) => false,
    }
}

fn image_text(image: &StagedImage) -> impl Iterator<Item = &str> {
    [image.label.as_deref(), image.source_path.as_deref()]
        .into_iter()
        .flatten()
}

fn document_text(document: &StagedDocument) -> [&str; 3] {
    [&document.name, &document.path, &document.canonical_path]
}

fn quote_text(quote: &StagedQuote) -> impl Iterator<Item = &str> {
    [quote.preview.as_str(), quote.markdown.as_str(), quote.comment.as_str()]
        .into_iter()
        .chain(quote.images.iter().flat_map(image_text))
        .chain(quote.code_language.as_deref())
        .chain(quote.source.iter().flat_map(|source| {
            [
                source.app_id.as_deref(),
                source.title.as_deref(),
                source.url.as_deref(),
                source.file_path.as_deref(),
            ]
            .into_iter()
            .flatten()
        }))
}

/// The key a thread's unsent words are kept under: its ID, or nothing for
/// the thread that has not begun.
pub(super) fn draft_key(state: &AgentState) -> String {
    state.thread().map_or_default(str::to_string)
}

/// Composes staged quote+comment cards and optional overall message text into
/// clean Markdown for Lever and every harness.
pub(crate) fn compose_message_with_quotes(quotes: &[StagedQuote], draft: &str) -> String {
    let trimmed_draft = draft.trim();
    if quotes.is_empty() {
        return trimmed_draft.to_string();
    }
    let mut sections: Vec<String> = Vec::with_capacity(quotes.len() + usize::from(!trimmed_draft.is_empty()));
    for quote in quotes {
        let header = quote.source.as_ref().and_then(QuoteSource::markdown_header);
        let body = if quote.markdown.trim().is_empty() {
            None
        } else if quote.is_code {
            Some(quote.markdown.trim_end().to_string())
        } else if quote.source.as_ref().is_some_and(QuoteSource::is_native_document) {
            Some(blockquote_lines(&quote.markdown))
        } else {
            Some(blockquote_lines(quote.markdown.trim_end()))
        };
        let from_thread = quote.source.as_ref().is_some_and(|source| source.thread.is_some());
        let header = header.filter(|_| body.is_some() || !from_thread);
        let comment = quote.comment.trim();
        let mut parts: Vec<String> = Vec::new();
        match (header, body) {
            (Some(h), Some(b)) => parts.push(format!("{h}\n{b}")),
            (Some(h), None) => parts.push(h),
            (None, Some(b)) => parts.push(b),
            (None, None) => {}
        }
        if !comment.is_empty() {
            parts.push(comment.to_string());
        }
        if !parts.is_empty() {
            sections.push(parts.join("\n\n"));
        }
    }
    if !trimmed_draft.is_empty() {
        sections.push(trimmed_draft.to_string());
    }
    sections.join("\n\n")
}

/// Collects staged images from quote cards and composer attachments into `SendImage` payloads (capped at `MAX_SEND_IMAGES`).
pub(crate) fn collect_send_images(quotes: &[StagedQuote], draft_images: &[StagedImage]) -> Vec<SendImage> {
    let mut out = Vec::new();
    for quote in quotes {
        let source_label = quote.source.as_ref().map(QuoteSource::card_label);
        for img in &quote.images {
            if out.len() >= MAX_SEND_IMAGES {
                return out;
            }
            out.push(SendImage {
                mime_type: img.mime_type.clone(),
                data_base64: img.data_base64.to_string(),
                label: img.label.clone().or_else(|| source_label.clone()),
            });
        }
    }
    for img in draft_images {
        if out.len() >= MAX_SEND_IMAGES {
            return out;
        }
        out.push(SendImage {
            mime_type: img.mime_type.clone(),
            data_base64: img.data_base64.to_string(),
            label: img.label.clone(),
        });
    }
    out
}

/// Collects staged documents into `SendDocument` payloads (capped at `MAX_SEND_DOCUMENTS`).
pub(crate) fn collect_send_documents(draft_documents: &[StagedDocument]) -> Vec<SendDocument> {
    draft_documents
        .iter()
        .take(MAX_SEND_DOCUMENTS)
        .map(|doc| SendDocument {
            path: doc.path.clone(),
            name: Some(doc.name.clone()),
        })
        .collect()
}

fn quote_fallback_title(
    comment: &str,
    source: Option<&QuoteSource>,
    preview: &str,
    has_images: bool,
) -> Option<String> {
    if let Some(line) = comment.lines().map(str::trim).find(|l| !l.is_empty()) {
        return Some(line.to_string());
    }
    if let Some(line) = preview.lines().map(str::trim).find(|l| !l.is_empty()) {
        return Some(line.to_string());
    }
    if let Some(src) = source {
        return Some(src.card_label());
    }
    has_images.then(|| "Quoted image".to_string())
}

fn blockquote_lines(text: &str) -> String {
    text.split('\n')
        .map(|line| {
            if line.is_empty() {
                ">".to_string()
            } else {
                format!("> {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Reconciles staged quotes when Lever acknowledges `Sent`, removing only the
/// quote IDs included in the sent message and preserving any added in flight.
pub(crate) fn reconcile_quotes_on_sent(
    quotes: &mut HashMap<String, Vec<StagedQuote>>,
    submitted_key: &str,
    new_thread_key: &str,
    sent_ids: &[u64],
) {
    let Some(mut remaining) = quotes.remove(submitted_key) else {
        return;
    };
    remaining.retain(|q| !sent_ids.contains(&q.id));
    if remaining.is_empty() {
        return;
    }
    if submitted_key == new_thread_key {
        quotes.insert(submitted_key.to_string(), remaining);
    } else {
        quotes.entry(new_thread_key.to_string()).or_default().extend(remaining);
    }
}

pub(crate) fn reconcile_staged_images_on_sent(
    images: &mut HashMap<String, Vec<StagedImage>>,
    submitted_key: &str,
    new_thread_key: &str,
    sent_ids: &[u64],
) {
    let Some(mut remaining) = images.remove(submitted_key) else {
        return;
    };
    remaining.retain(|img| !sent_ids.contains(&img.id));
    if remaining.is_empty() {
        return;
    }
    if submitted_key == new_thread_key {
        images.insert(submitted_key.to_string(), remaining);
    } else {
        images.entry(new_thread_key.to_string()).or_default().extend(remaining);
    }
}

pub(crate) fn reconcile_staged_documents_on_sent(
    documents: &mut HashMap<String, Vec<StagedDocument>>,
    submitted_key: &str,
    new_thread_key: &str,
    sent_ids: &[u64],
) {
    let Some(mut remaining) = documents.remove(submitted_key) else {
        return;
    };
    remaining.retain(|doc| !sent_ids.contains(&doc.id));
    if remaining.is_empty() {
        return;
    }
    if submitted_key == new_thread_key {
        documents.insert(submitted_key.to_string(), remaining);
    } else {
        documents
            .entry(new_thread_key.to_string())
            .or_default()
            .extend(remaining);
    }
}

pub(crate) fn reconcile_staged_delegate_on_sent(
    delegates: &mut HashMap<String, TurnDelegate>,
    submitted_key: &str,
    new_thread_key: &str,
    sent: Option<&TurnDelegate>,
) {
    let Some(remaining) = delegates.remove(submitted_key) else {
        return;
    };
    if sent == Some(&remaining) {
        return;
    }
    if submitted_key == new_thread_key {
        delegates.insert(submitted_key.to_string(), remaining);
    } else {
        delegates.entry(new_thread_key.to_string()).or_insert(remaining);
    }
}

/// Reconciles `drafts` when Lever acknowledges `Sent` for
/// `(submitted_key, submitted_text)`.
pub(crate) fn reconcile_draft_on_sent(
    drafts: &mut HashMap<String, String>,
    submitted_key: &str,
    new_thread_key: &str,
    submitted_text: &str,
    open_input: Option<&str>,
) -> Option<String> {
    let store = |drafts: &mut HashMap<String, String>, key: &str, text: &str| {
        if !has_meaningful_draft_text(text) {
            drafts.remove(key);
        } else {
            drafts.insert(key.to_string(), text.to_string());
        }
    };
    match open_input {
        Some(current) => {
            if let Some(next) = draft_after_send(current, submitted_text) {
                drafts.remove(submitted_key);
                store(drafts, new_thread_key, &next);
                Some(next)
            } else {
                if submitted_key != new_thread_key {
                    drafts.remove(submitted_key);
                }
                store(drafts, new_thread_key, current);
                None
            }
        }
        None => {
            let stored = drafts.remove(submitted_key)?;
            let mut next = draft_after_send(&stored, submitted_text).unwrap_or(stored);
            if has_meaningful_draft_text(&next) {
                if let Some(later) = drafts.get(new_thread_key) {
                    next.push('\n');
                    next.push_str(later);
                }
                drafts.insert(new_thread_key.to_owned(), next);
            }
            None
        }
    }
}

fn is_auto_clipboard_image_label(label: &str) -> bool {
    if label == "image.png" {
        return true;
    }
    label
        .strip_prefix("image-")
        .and_then(|rest| rest.strip_suffix(".png"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn next_auto_clipboard_image_label(existing: &[String]) -> String {
    if !existing.iter().any(|l| l == "image.png") {
        return "image.png".to_string();
    }
    for idx in 2..=10_000 {
        let candidate = format!("image-{idx}.png");
        if !existing.iter().any(|l| l == &candidate) {
            return candidate;
        }
    }
    "image-extra.png".to_string()
}
