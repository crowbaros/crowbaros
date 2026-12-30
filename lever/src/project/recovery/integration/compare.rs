use super::*;
use crate::project::recovery::keep::Change;
use similar::TextDiff;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const AUTHOR: &str = "Lever can’t attribute this edit to the assignment alone. Only you can choose it.";
const EXCLUDED: &str = "This file was left out of the copy. Check it separately.";
const MAX_DETAIL: usize = 8192;

struct File {
    path: String,
    source: usize,
    before: Option<Entry>,
    after: Version,
    original: Version,
    parts: Vec<(String, Option<merge::Hunk>)>,
    present: BTreeSet<String>,
    unrecordable: bool,
}

pub(super) struct Comparison {
    pub(super) shown: CopyComparison,
    choices: Option<String>,
    files: Vec<File>,
    record_edits: bool,
    revisions: BTreeMap<String, String>,
    incomplete: BTreeSet<String>,
    destination_head: String,
    heads: Vec<String>,
    remaining: usize,
}

fn bind_choices(digest: String, choices: Option<&str>) -> String {
    match choices {
        Some(choices) => fingerprint((&digest, choices)),
        None => digest,
    }
}

fn verify_choice(source: &Source) -> Result<()> {
    let Some(input) = &source.version else { return Ok(()) };
    let revision = copies::version::revision(&source.copy, Instant::now() + copies::version::CHECK_TIME, &input.paths)
        .map_err(|error| ProjectError::Changed(error.message()))?;
    if revision != input.selection.chosen.revision {
        return Err(ProjectError::Changed(
            "A chosen copy changed. Compare versions and save a fresh choice.",
        ));
    }
    Ok(())
}

impl Plan {
    pub(super) fn choices_current(&self) -> bool {
        self.sources.iter().all(|source| verify_choice(source).is_ok())
    }

    pub(super) fn chosen_versions(&self) -> Vec<copies::version::Recheck<'_>> {
        self.sources
            .iter()
            .filter_map(|source| {
                let input = source.version.as_ref()?;
                Some(copies::version::Recheck::new(
                    &source.copy,
                    &input.paths,
                    &input.selection.chosen.revision,
                ))
            })
            .collect()
    }
}

pub(super) struct Selection {
    pub(super) preview: IntegrationPreview,
    pub(super) selected: Vec<CopyChange>,
    pub(super) copy_edits: BTreeMap<String, CopyEdits>,
    pub(super) revisions: BTreeMap<String, String>,
    pub(super) wanted: Vec<Wanted>,
    pub(super) expected: BTreeMap<String, Version>,
    reads: Vec<(usize, String, Version)>,
    heads: Vec<String>,
    destination_head: String,
    pub(super) destination_revision: String,
}

fn source_incomplete(current: &history::Snapshot, missing: &BTreeSet<PathBuf>, partial: bool) -> bool {
    current.is_partial()
        || current.skipped.iter().any(|path| !current.ignored.contains(path))
        || missing
            .iter()
            .any(|path| !path.ancestors().any(|part| current.ignored.contains(part)))
        || partial
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct CopyEdits {
    pub(super) contributed: BTreeSet<String>,
    pub(super) remaining: BTreeSet<String>,
    pub(super) pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) turn_watermark: Option<i64>,
}

fn entries(current: &history::Snapshot) -> BTreeMap<String, Entry> {
    current
        .files
        .iter()
        .filter_map(|(path, contents)| {
            if matches!(contents, history::Contents::WatcherProbe(_)) {
                return None;
            }
            Some((
                path.to_str()?.to_owned(),
                Entry {
                    digest: contents.digest(),
                    mode: *current.modes.get(path)?,
                },
            ))
        })
        .collect()
}

fn complete_revision(
    copy: &ProjectCopy,
    start: &str,
    branch: &str,
    current: &history::Snapshot,
    now: &BTreeMap<String, Entry>,
) -> Option<String> {
    (current.covers_project() && current.files.len() == now.len())
        .then(|| fingerprint((copy, start, branch, now, &current.groups, &current.folders)))
}

pub(super) fn matches_start(book: &Book, copy: &ProjectCopy, start: &str) -> Result<bool> {
    let Some(saved) = book.point(&start_id(copy))? else {
        return Ok(false);
    };
    Ok(saved.scope == scope(&copy.working)
        && saved.at == copy.created_at
        && saved.parent.is_none()
        && !saved.ended
        && !saved.staged
        && !saved.partial
        && !saved.stopped
        && saved.missing.is_empty()
        && fingerprint((&saved.id, book.starting(&saved.id)?)) == start)
}

pub(super) fn matches_application(
    copy: &ProjectCopy,
    registered: &[String],
    start: &str,
    revision: &str,
) -> Result<bool> {
    let working = scope(&copy.working);
    copies::verify_launch(copy)?;
    let branch = head(&copy.working)?;
    let current = history::capture(&working, registered, LOOK_LIMITS);
    Ok(
        complete_revision(copy, start, &branch, &current, &entries(&current)).as_deref() == Some(revision)
            && head(&copy.working)? == branch,
    )
}

pub(super) fn head(folder: &CopyFolder) -> Result<String> {
    copies::verify(folder)?;
    Ok(fingerprint(copies::head(Path::new(&folder.path))?))
}

fn description(file: Option<&Found>) -> String {
    match file {
        Some(file) => format!("{} bytes · {:x}", file.bytes.len(), Sha256::digest(&file.bytes)),
        None => "Absent".into(),
    }
}

fn clipped(mut detail: String) -> String {
    if detail.len() > MAX_DETAIL {
        detail.truncate(detail.floor_char_boundary(MAX_DETAIL));
        detail.push_str("\n… More in the file");
    }
    detail
}

pub(super) fn detail(before: Option<&Found>, after: Option<&Found>) -> String {
    let as_text = |file: Option<&Found>| match file {
        None => Some(String::new()),
        Some(found) => text(found).map(str::to_owned),
    };
    if let (Some(old), Some(new)) = (as_text(before), as_text(after)) {
        if old == new {
            return if old.is_empty() {
                "Empty file".into()
            } else {
                "Same contents".into()
            };
        }
        return clipped(
            TextDiff::configure()
                .timeout(Duration::from_millis(100))
                .diff_lines(&old, &new)
                .unified_diff()
                .to_string(),
        );
    }
    format!("From {}\nTo {}", description(before), description(after))
}

fn parts(before: Option<&Found>, after: Option<&Found>) -> Vec<(String, Option<merge::Hunk>)> {
    if let (Some(from), Some(to)) = (before, after)
        && let (Some(old), Some(new)) = (text(from), text(to))
        && let Some(hunks) = merge::split(old, new)
        && !hunks.is_empty()
        && hunks.len() <= MAX_CHANGES
    {
        return hunks
            .into_iter()
            .map(|hunk| {
                let mut detail = String::new();
                for (sign, lines) in [('-', &old[hunk.bytes.clone()]), ('+', hunk.replacement.as_str())] {
                    for line in lines.split_inclusive('\n') {
                        detail.push(sign);
                        detail.push_str(line);
                        if !line.ends_with('\n') {
                            detail.push_str("\n\\ No final newline\n");
                        }
                    }
                }
                (clipped(detail), Some(hunk))
            })
            .collect();
    }
    vec![(detail(before, after), None)]
}

fn personal(
    file: &File,
    source: &Source,
    evidence: &BTreeMap<String, Change>,
    protected: &BTreeSet<&'static str>,
) -> Option<String> {
    let path = &file.path;
    if file.after.entry.is_none() {
        return Some("Only you can select a deletion. Recovery keeps the file.".into());
    }
    if Path::new(path)
        .components()
        .any(|part| part.as_os_str().as_encoded_bytes().starts_with(b"."))
        || Path::new(path)
            .ancestors()
            .any(|part| protected.iter().any(|name| part.ends_with(name)))
        || file.after.entry.is_some_and(|entry| entry.mode & 0o111 != 0)
        || file.original.entry.is_some_and(|entry| entry.mode & 0o111 != 0)
        || matches!(
            Path::new(path).file_name().and_then(std::ffi::OsStr::to_str),
            Some("Makefile" | "Cargo.toml" | "build.rs" | "package.json" | "pyproject.toml" | "Justfile" | "justfile")
        )
    {
        return Some("Review this executable, instruction or settings file yourself.".into());
    }
    let Some(task) = &source.assignment else {
        return Some("Choose this change yourself. It has no current assignment.".into());
    };
    let full = Path::new(&source.copy.working.path).join(path);
    if !task.automatic
        || !task.expected.iter().any(|given| full.starts_with(given))
        || !full.to_str().is_some_and(|full| task.reported.contains(full))
        || !evidence
            .get(path)
            .is_some_and(|change| change.before == file.before && change.after == file.after.entry)
    {
        return Some(AUTHOR.into());
    }
    None
}

fn same_permissions(copy: &ProjectCopy, before: Entry, after: Entry) -> bool {
    before.mode == after.mode
        || copy.git.is_some()
            && matches!(
                (before.mode, after.mode),
                (0o600, 0o640 | 0o644) | (0o700, 0o750 | 0o755)
            )
}

fn evidence(book: &Book, item: &Source) -> Result<BTreeMap<String, Change>> {
    let Some(task) = item.assignment.as_ref().filter(|task| task.automatic) else {
        return Ok(BTreeMap::new());
    };
    if let Some(point) = book.point(&task.point)?
        && point.ended
        && !point.partial
        && point.scope == scope(&item.copy.working)
    {
        return Ok(book
            .changes(&point.id)?
            .into_iter()
            .map(|change| (change.path.clone(), change))
            .collect());
    }
    Ok(BTreeMap::new())
}

impl Comparison {
    pub(super) fn read(book: &mut Book, job: &Job) -> Result<Self> {
        let plan = &job.plan;
        let destination = plan.destination()?;
        let scope = scope(destination);
        let places = Places::for_integration(&scope, &plan.registered)?;
        let choices: Vec<_> = plan
            .sources
            .iter()
            .filter_map(|source| source.version.as_ref().map(|input| (&source.copy.id, &input.selection)))
            .collect();
        let mut comparison = Self {
            choices: (!choices.is_empty()).then(|| fingerprint(choices)),
            shown: CopyComparison {
                goal: plan.goal.clone(),
                destination: destination.clone(),
                sources: Vec::new(),
                changes: Vec::new(),
                incomplete: false,
                other_acts: 0,
            },
            heads: Vec::new(),
            record_edits: matches!(job.action, IntegrationAction::Apply { .. }),
            revisions: BTreeMap::new(),
            incomplete: BTreeSet::new(),
            destination_head: head(destination)?,
            files: Vec::new(),
            remaining: MAX_DETAILS,
        };
        for (index, item) in plan.sources.iter().enumerate() {
            comparison.add(book, index, item, &places, plan)?;
        }
        if plan.parent.is_some() {
            if comparison.shown.incomplete {
                return Err(lost(PERSON));
            }
            comparison
                .shown
                .changes
                .retain(|change| change.needs_person.is_none() && change.blocked.is_none());
            if comparison.shown.changes.is_empty() {
                return Err(lost(PERSON));
            }
        }
        Ok(comparison)
    }

    fn add(
        &mut self,
        book: &mut Book,
        index: usize,
        source: &Source,
        destination: &Places<'_>,
        plan: &Plan,
    ) -> Result<()> {
        let registered = &plan.registered;
        let copy = &source.copy;
        copies::verify_launch(copy)?;
        let (saved, basis) = match book.point(&start_id(copy))? {
            Some(point) => (point, None),
            None => older::start(book, source)?,
        };
        let working = scope(&copy.working);
        if saved.scope != working {
            return Err(stale());
        }
        let branch = head(&copy.working)?;
        let current = history::capture(&working, registered, LOOK_LIMITS);
        verify_choice(source)?;
        if current.skipped.contains(Path::new("")) || saved.missing.contains(Path::new("")) {
            return Err(lost(NO_START));
        }
        let earlier = book.starting(&saved.id)?;
        let now = entries(&current);
        let start = fingerprint((&saved.id, &earlier));
        if self.record_edits
            && basis.is_none()
            && saved.missing.is_empty()
            && !saved.partial
            && !saved.stopped
            && let Some(revision) = complete_revision(copy, &start, &branch, &current, &now)
        {
            self.revisions.insert(copy.id.clone(), revision);
        }
        let revision = fingerprint((
            &start,
            &branch,
            &now,
            &current.groups,
            &source.assignment,
            &source.thread,
            source.other_acts,
            &copy.project,
            &copy.source,
            &copy.working,
        ));
        let version = source.version.as_ref().map(|input| Box::new(input.selection.clone()));
        let revision = match &version {
            Some(selection) => fingerprint((&revision, selection)),
            None => revision,
        };
        self.shown.sources.push(IntegrationSource {
            copy: copy.id.clone(),
            version,
            folder: copy.working.clone(),
            thread: source.thread.clone(),
            task: source.assignment.as_ref().map(|task| task.task.clone()),
            start,
            basis: basis.clone(),
            revision: revision.clone(),
        });
        let revision = bind_choices(revision, self.choices.as_deref());
        let incomplete = source_incomplete(&current, &saved.missing, saved.partial);
        if incomplete {
            self.incomplete.insert(copy.id.clone());
            self.shown.incomplete = true;
        }
        self.shown.other_acts = self.shown.other_acts.saturating_add(source.other_acts);
        let original = Places::for_integration(&working, registered)?;
        let evidence = if basis.is_none() {
            evidence(book, source)?
        } else {
            BTreeMap::new()
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        for path in earlier.keys().chain(now.keys()).collect::<BTreeSet<_>>() {
            let name = Path::new(path);
            let (before, after) = (earlier.get(path).copied(), now.get(path).copied());
            let permissions_changed =
                matches!((before, after), (Some(left), Some(right)) if !same_permissions(copy, left, right));
            if !permissions_changed && before.map(|entry| entry.digest) == after.map(|entry| entry.digest) {
                continue;
            }
            if self.shown.changes.len() >= MAX_CHANGES || self.remaining == 0 || Instant::now() >= deadline {
                self.shown.incomplete = true;
                self.incomplete.insert(copy.id.clone());
                break;
            }
            if !current.covers(name)
                || name.ancestors().any(|part| saved.missing.contains(part))
                || before.is_none() && saved.stopped
                || after.is_none() && current.is_stopped()
                || path.contains(UpdateProject::unsafe_character)
                || path.len() > 1024
                || name
                    .components()
                    .any(|part| part.as_os_str().as_encoded_bytes().starts_with(b".crowbar-restore-"))
            {
                self.shown.incomplete = true;
                self.incomplete.insert(copy.id.clone());
                continue;
            }
            let new = original.look(path);
            let unavailable = matches!(new, Now::Unusable);
            let incoming = Version {
                entry: after,
                group: after.and_then(|_| current.groups.get(name).copied()),
            };
            if !unavailable && !incoming.matches(&new) {
                return Err(stale());
            }
            let destination_now = destination.look(path);
            let mut file = File {
                path: path.clone(),
                source: index,
                before,
                after: incoming,
                original: Version::observed(&destination_now),
                parts: Vec::new(),
                present: BTreeSet::new(),
                unrecordable: false,
            };
            let kind = match (before, after) {
                (None, _) => ChangeKind::Added,
                (_, None) => ChangeKind::Deleted,
                _ => ChangeKind::Modified,
            };
            let blocked = if unavailable || matches!(destination_now, Now::Unusable) {
                Some(UNAVAILABLE.to_owned())
            } else if copy
                .requested_exclusions
                .iter()
                .any(|excluded| name.starts_with(excluded))
            {
                Some(EXCLUDED.to_owned())
            } else if permissions_changed {
                Some("The copy changed file permissions. Review those separately.".into())
            } else {
                None
            };
            let needs_person = personal(&file, source, &evidence, &plan.protected);
            let mut present = Vec::new();
            let edits = if unavailable {
                vec![(UNAVAILABLE.to_owned(), None)]
            } else {
                let base = kept(book, before)?;
                let edits = parts(base.as_ref(), contents(new)?.as_ref());
                if self.record_edits
                    && blocked.is_none()
                    && !destination_now.holds(before)
                    && !destination_now.holds(after)
                    && edits.iter().any(|(_, part)| part.is_some())
                    && let Now::File(current) = &destination_now
                    && let (Some(start), Some(now)) = (base.as_ref().and_then(text), text(current))
                {
                    match merge::split(start, now) {
                        Some(hunks) => present = hunks,
                        None => {
                            file.unrecordable = true;
                        }
                    }
                }
                edits
            };
            for (detail, hunk) in edits {
                let line = hunk.as_ref().map(|hunk| hunk.line);
                let id = fingerprint((
                    &revision,
                    path,
                    before,
                    after,
                    file.original,
                    &self.destination_head,
                    line,
                    hunk.as_ref().map(|hunk| (&hunk.bytes, &hunk.replacement)),
                ));
                let id = id[..24].to_string();
                let size = detail.len() + path.len();
                if self.shown.changes.len() >= MAX_CHANGES || size > self.remaining {
                    self.shown.incomplete = true;
                    self.incomplete.insert(copy.id.clone());
                    self.remaining = 0;
                    break;
                }
                self.remaining -= size;
                if self.record_edits
                    && !file.unrecordable
                    && blocked.is_none()
                    && (destination_now.holds(after)
                        || hunk.as_ref().is_some_and(|edit| {
                            present
                                .iter()
                                .any(|old| old.bytes == edit.bytes && old.replacement == edit.replacement)
                        }))
                {
                    file.present.insert(id.clone());
                }
                file.parts.push((id.clone(), hunk));
                self.shown.changes.push(CopyChange {
                    id,
                    copy: copy.id.clone(),
                    path: path.clone(),
                    kind,
                    line,
                    detail,
                    needs_person: needs_person.clone(),
                    blocked: blocked.clone(),
                });
            }
            self.files.push(file);
        }
        copies::verify_launch(copy)?;
        if head(&copy.working)? != branch {
            return Err(stale());
        }
        self.heads.push(branch);
        Ok(())
    }

    fn copy_edits(&self, chosen: &BTreeSet<&String>, wanted: &[Wanted]) -> BTreeMap<String, CopyEdits> {
        let mut copies = BTreeMap::<String, CopyEdits>::new();
        if !self.record_edits {
            return copies;
        }
        for file in &self.files {
            let source = &self.shown.sources[file.source];
            if !self.shown.changes.iter().any(|change| change.copy == source.copy) {
                continue;
            }
            let edits = copies.entry(source.copy.clone()).or_default();
            edits.pending |= self.incomplete.contains(&source.copy) || file.unrecordable;
            let written = wanted.iter().any(|item| item.path == file.path);
            for (id, hunk) in &file.parts {
                let version = fingerprint((
                    &self.shown.destination,
                    &file.path,
                    file.before,
                    hunk.is_none().then_some(file.after),
                    hunk.as_ref().map(|edit| (&edit.bytes, &edit.replacement)),
                ));
                let present = file.present.contains(id);
                if written && chosen.contains(id) && !present && !file.unrecordable {
                    edits.contributed.insert(version);
                } else {
                    edits.pending |= !present;
                    edits.remaining.insert(version);
                }
            }
        }
        copies
    }

    pub(super) fn select(mut self, book: &Book, plan: &Plan, selected: &[String]) -> Result<Selection> {
        let chosen: BTreeSet<_> = selected.iter().collect();
        if chosen.is_empty() || chosen.len() > MAX_SELECTED || chosen.len() != selected.len() {
            return Err(ProjectError::Invalid(NO_SELECTION.into()));
        }
        self.shown.changes.retain(|change| chosen.contains(&change.id));
        let selected = &self.shown.changes;
        if selected.len() != chosen.len() {
            return Err(stale());
        }
        if selected.iter().any(|change| change.blocked.is_some()) {
            return Err(lost(UNAVAILABLE));
        }
        if let Some(parent) = &plan.parent
            && (selected.iter().any(|change| change.needs_person.is_some())
                || plan
                    .sources
                    .iter()
                    .any(|source| source.assignment.as_ref().is_none_or(|a| a.parent != *parent)))
        {
            return Err(lost(PERSON));
        }
        let mut grouped = BTreeMap::<_, Vec<_>>::new();
        let mut reads = Vec::new();
        for file in &self.files {
            if file.parts.iter().any(|(id, _)| chosen.contains(id)) {
                reads.push((file.source, file.path.clone(), file.after));
                grouped.entry(&file.path).or_default().push(file);
            }
        }
        let destination = &self.shown.destination;
        let root = scope(destination);
        let places = Places::for_integration(&root, &plan.registered)?;
        let (mut files, mut wanted, mut stamps) = (Vec::new(), Vec::new(), Vec::new());
        for (path, sources) in grouped {
            let now = contents(places.look(path))?;
            let mut then = now.clone();
            let mut conflict = None;
            for source in sources {
                if Version::of(now.as_ref()) != source.original {
                    return Err(stale());
                }
                let base = kept(book, source.before)?;
                let incoming = source.keep(plan, base.as_ref(), &chosen)?;
                let projected = join(base.as_ref(), incoming.as_ref(), now.as_ref());
                match projected.and_then(|edit| join(now.as_ref(), edit.as_ref(), then.as_ref())) {
                    Ok(result) => then = result,
                    Err(error) => {
                        conflict = Some(error.message().to_owned());
                        break;
                    }
                }
            }
            group_for_addition(&places, path, now.as_ref(), then.as_mut())?;
            let unchanged = entry(now.as_ref()) == entry(then.as_ref());
            let changes = selected
                .iter()
                .filter(|c| c.path == *path)
                .map(|c| c.id.clone())
                .collect();
            files.push(IntegrationFile {
                path: path.clone(),
                changes,
                detail: if conflict.is_none() {
                    detail(now.as_ref(), then.as_ref())
                } else {
                    String::new()
                },
                conflict,
                unchanged,
            });
            stamps.push((path, Version::of(now.as_ref()), Version::of(then.as_ref())));
            if !unchanged {
                wanted.push(Wanted {
                    path: path.clone(),
                    now,
                    then,
                });
            }
        }
        let copy_edits = self.copy_edits(&chosen, &wanted);
        let selected = self.shown.changes;
        let sources: Vec<_> = self
            .shown
            .sources
            .into_iter()
            .filter(|s| selected.iter().any(|c| c.copy == s.copy))
            .collect();
        let generation: i64 = book.conn.query_row(
            "SELECT coalesce(max(number),0) FROM integrations WHERE project=?1",
            [&plan.project.id],
            |row| row.get(0),
        )?;
        let digest = fingerprint((
            generation,
            &plan.project.id,
            destination,
            &self.destination_head,
            &selected,
            &stamps,
            &plan.parent,
            &sources,
        ));
        let digest = match &plan.goal {
            Some(goal) => fingerprint((&digest, &goal.thread, &goal.goal, goal.revision)),
            None => digest,
        };
        let digest = bind_choices(digest, self.choices.as_deref());
        let result: BTreeMap<_, _> = stamps.iter().map(|(path, _, version)| (*path, *version)).collect();
        let destination_revision = fingerprint((&self.destination_head, result));
        let mut shown = preview(destination, files, digest, &places, &wanted);
        shown.goal.clone_from(&plan.goal);
        shown.other_acts = plan
            .sources
            .iter()
            .filter(|source| sources.iter().any(|s| s.copy == source.copy.id))
            .fold(0u32, |total, source| total.saturating_add(source.other_acts));
        shown.sources = sources;
        Ok(Selection {
            preview: shown,
            selected,
            copy_edits,
            revisions: self.revisions,
            wanted,
            expected: stamps.into_iter().map(|(path, now, _)| (path.clone(), now)).collect(),
            reads,
            heads: self.heads,
            destination_head: self.destination_head,
            destination_revision,
        })
    }
}

impl File {
    fn keep(&self, plan: &Plan, base: Option<&Found>, chosen: &BTreeSet<&String>) -> Result<Option<Found>> {
        let copy = &plan.sources[self.source].copy;
        let root = scope(&copy.working);
        let places = Places::for_integration(&root, &plan.registered)?;
        let now = places.look(&self.path);
        if !self.after.matches(&now) {
            return Err(stale());
        }
        let mut result = contents(now)?;
        if matches!(self.parts.as_slice(), [(_, None)]) {
            if self.before.is_none()
                && let Some(added) = &mut result
            {
                added.entry.mode &= 0o700;
                added.group = None;
            }
            return Ok(result);
        }
        let base = base.ok_or_else(stale)?;
        let mut bytes = base.bytes.clone();
        for (_, hunk) in self.parts.iter().rev().filter(|(id, _)| chosen.contains(id)) {
            let hunk = hunk.as_ref().ok_or_else(stale)?;
            bytes.splice(hunk.bytes.clone(), hunk.replacement.bytes());
        }
        Ok(Some(changed(bytes, base.entry.mode)))
    }
}

impl Selection {
    pub(super) fn matches(&self, plan: &Plan) -> bool {
        let check = || -> Result<bool> {
            if head(plan.destination()?)? != self.destination_head {
                return Ok(false);
            }
            for (index, source) in plan.sources.iter().enumerate() {
                let copy = &source.copy;
                copies::verify_launch(copy)?;
                let root = scope(&copy.working);
                let places = Places::for_integration(&root, &plan.registered)?;
                if head(&copy.working)? != self.heads[index]
                    || self
                        .reads
                        .iter()
                        .any(|(i, name, after)| index == *i && !after.matches(&places.look(name)))
                {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        check().unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::source_incomplete;
    use crate::project::history::Snapshot;
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    #[test]
    fn an_unverified_starting_path_keeps_a_source_incomplete_until_it_is_known_ignored() {
        let current = Snapshot::default();
        let missing = BTreeSet::from([PathBuf::from("deleted")]);
        assert!(source_incomplete(&current, &missing, false));
        let mut ignored = Snapshot::default();
        ignored.ignored.insert(PathBuf::from("deleted"));
        assert!(!source_incomplete(&ignored, &missing, false));
    }
}
