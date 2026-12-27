mod deadline;
mod groups;
mod place;
mod records;
mod staged;
#[cfg(test)]
pub(super) mod tests;
mod words;

use super::files::Tree;
use crowbar_ipc::root_helper::{
    ARG_NAME, ActWords, RootAction, RootErrorCode, SYSTEM_FILES_DIR, SystemFile, SystemFileMode, SystemFilesChange,
    SystemFilesGroupKept, SystemFilesInPlace, SystemFilesInstalled, SystemFilesOf, SystemFilesRequest, SystemFilesRule,
    list_text,
};
use deadline::Deadline;
use groups::{AllGroups, GroupTools, SystemGroupTools};
use place::Identity;
pub(crate) use place::is_beside;
use records::{Kept, Records, Release, UnderWay};
use serde_json::Value;
use staged::Staged;
use std::collections::BTreeSet;
use std::fs::{File, Metadata};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

type Refusal = (RootErrorCode, String);

const RECORDS: &str = "/var/lib/crowbar-root-helper/system-files";
const MAX_OTHERS: usize = 128;
const INSTALL_DEADLINE: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Groups {
    adds: Vec<String>,
    uses: Vec<String>,
    joined: Vec<String>,
    removes: Vec<String>,
    keeps: Vec<SystemFilesGroupKept>,
}

impl Groups {
    fn allow(&self, now: &Self) -> bool {
        let shows = |shown: &[String], now: &[String]| now.iter().all(|group| shown.contains(group));
        self.adds == now.adds
            && self.uses == now.uses
            && shows(&self.joined, &now.joined)
            && shows(&self.removes, &now.removes)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Change {
    Install {
        from: PathBuf,
        release: Release,
        replaces: Option<String>,
    },
    Remove {
        release: Option<Release>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SystemFilesAct {
    name: String,
    title: String,
    folder: String,
    change: Change,
    groups: Groups,
    others: Vec<String>,
}

impl SystemFilesAct {
    pub(super) fn title(&self) -> String {
        words::title(self)
    }

    pub(super) fn what_changes(&self) -> ActWords {
        words::what_changes(self)
    }

    pub(super) fn each_file(&self) -> Vec<ActWords> {
        words::each_file(self)
    }

    pub(super) fn audit_label(&self) -> &'static str {
        match self.change {
            Change::Install { .. } => "act:system-files.install",
            Change::Remove { .. } => "act:system-files.remove",
        }
    }
}

pub(super) struct SystemFiles {
    rules: PathBuf,
    tree: Tree,
    records: Records,
    person: u32,
    groups: Box<dyn GroupTools>,
    install_deadline: Duration,
}

struct Coming<'a> {
    from: &'a Path,
    release: &'a Release,
    target: PathBuf,
    aside: PathBuf,
    was: Option<Identity>,
    disk: File,
    deadline: Deadline,
}

#[derive(Clone, Copy, Debug)]
enum Unread {
    IsAnError,
    IsNotWhole,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Groups,
    Copy,
    Check,
    Own,
    Record,
    Swap,
}

const STEPS: [Step; 6] = [
    Step::Groups,
    Step::Copy,
    Step::Check,
    Step::Own,
    Step::Record,
    Step::Swap,
];

fn invalid(message: impl Into<String>) -> Refusal {
    (RootErrorCode::InvalidInput, message.into())
}

fn conflict(message: impl Into<String>) -> Refusal {
    (RootErrorCode::Conflict, message.into())
}

fn failed(what: &str, error: impl std::fmt::Display) -> Refusal {
    (RootErrorCode::IoError, format!("{what}: {error}"))
}

fn one_app(args: &Value) -> Result<&str, Refusal> {
    args.as_object()
        .filter(|args| args.len() == 1)
        .and_then(|args| args.get(ARG_NAME))
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("This act takes '{ARG_NAME}', a string, and nothing else.")))
}

fn unread_groups(error: impl std::fmt::Display) -> Refusal {
    failed("The groups cannot be read", error)
}

fn unusable(folder: &str, error: &io::Error) -> Refusal {
    let message = format!("{folder} cannot be used: {error}.");
    match error.kind() {
        io::ErrorKind::ResourceBusy => conflict(message),
        _ => (RootErrorCode::IoError, message),
    }
}

fn stay(groups: &[SystemFilesGroupKept]) -> Vec<String> {
    groups
        .iter()
        .map(|SystemFilesGroupKept { name, why }| format!("The group {name} stays: {why}."))
        .collect()
}

fn not_settled(what: &str, error: &io::Error) -> Refusal {
    failed(
        what,
        format!("{error}. That is tried again at the next start, and before the next act on it."),
    )
}

fn shown(name: &str) -> String {
    name.escape_debug().to_string()
}

impl SystemFiles {
    pub(super) fn of_the_system(person: u32) -> Self {
        Self {
            rules: SYSTEM_FILES_DIR.into(),
            tree: Tree {
                root: "/".into(),
                owner: (0, 0),
            },
            records: Records {
                folder: RECORDS.into(),
                owner: 0,
            },
            person,
            groups: Box::new(SystemGroupTools),
            install_deadline: INSTALL_DEADLINE,
        }
    }

    #[cfg(test)]
    pub(super) fn under(folder: &Path) -> Self {
        use std::os::unix::fs::MetadataExt;
        let owner = std::fs::metadata(folder).map_or((0, 0), |meta| (meta.uid(), meta.gid()));
        let root = folder.join("root");
        Self {
            rules: folder.join("rules"),
            records: Records {
                folder: folder.join("state/system-files"),
                owner: owner.0,
            },
            person: owner.0,
            groups: Box::new(tests::StandInGroups { root: root.clone() }),
            tree: Tree { root, owner },
            install_deadline: INSTALL_DEADLINE,
        }
    }

    pub(super) fn resolve(&self, action: RootAction, args: &Value) -> Result<SystemFilesAct, Refusal> {
        match action {
            RootAction::SystemFilesRemove => self.removal(args),
            _ => self.install(args),
        }
    }

    fn install(&self, args: &Value) -> Result<SystemFilesAct, Refusal> {
        let request: SystemFilesRequest = serde_json::from_value(args.clone())
            .map_err(|error| invalid(format!("This is no request for system files: {error}")))?;
        let SystemFilesRequest {
            name,
            version,
            from,
            files,
        } = request;
        let rule = SystemFilesRule::read(&self.rules, &name)
            .map_err(|error| failed("CrowbarOS's list of files cannot be used", error))?
            .ok_or_else(|| {
                invalid(format!(
                    "CrowbarOS lists no files for '{}', so root puts none in place.",
                    shown(&name)
                ))
            })?;
        let listed = format!("{} {}", rule.title, rule.release.version);
        if version != rule.release.version {
            return Err(conflict(format!(
                "CrowbarOS lists the files of {listed}, not of version '{}'.",
                shown(&version)
            )));
        }
        let differs = |why: String| invalid(format!("These are not the files CrowbarOS lists for {listed}: {why}."));
        rule.check_list(&files).map_err(differs)?;
        let list_sha256 =
            place::sha256_of(&list_text(&files)).map_err(|error| failed("The list could not be checked", error))?;
        if list_sha256 != rule.release.list_sha256 {
            return Err(differs("its SHA-256 is another".into()));
        }
        let from = PathBuf::from(from);
        let bytes = rule.release.bytes;
        Staged::open(&from, self.person)
            .and_then(|staged| staged.holds(&files, bytes))
            .map_err(|error| invalid(format!("The files of {listed} cannot be used: {error}.")))?;
        self.target(&rule.folder)
            .and_then(|target| place::check_room(&target, bytes))
            .map_err(|error| failed(&format!("{listed} cannot go in {}", rule.folder), error))?;
        let kept = self.records.load(&name)?;
        if let Some(elsewhere) = kept.as_ref().filter(|kept| kept.folder != rule.folder) {
            return Err(conflict(format!(
                "The files of {} are in {} now, and {listed} goes in {}. Remove it first.",
                rule.title, elsewhere.folder, rule.folder
            )));
        }
        let release = Release {
            title: rule.title.clone(),
            version,
            list_sha256,
            files,
            bytes,
        };
        let (replaces, others) = self.what_is_there(kept.as_ref(), &rule.folder)?;
        let groups = self.groups_for(kept.as_ref(), Some(&release))?;
        Ok(SystemFilesAct {
            name,
            title: rule.title.clone(),
            folder: rule.folder.clone(),
            change: Change::Install {
                from,
                release,
                replaces,
            },
            groups,
            others,
        })
    }

    fn removal(&self, args: &Value) -> Result<SystemFilesAct, Refusal> {
        let name = one_app(args)?;
        let kept = self
            .records
            .load(name)?
            .ok_or_else(|| invalid(format!("Root has put no files in place for '{}'.", shown(name))))?;
        let (_, others) = self.what_is_there(Some(&kept), &kept.folder)?;
        let release = kept.release_in(self.identity(&kept.folder)?).cloned();
        Ok(SystemFilesAct {
            name: name.to_string(),
            title: kept.title().to_string(),
            folder: kept.folder.clone(),
            groups: self.groups_for(Some(&kept), None)?,
            change: Change::Remove { release },
            others,
        })
    }

    fn target(&self, folder: &str) -> std::io::Result<PathBuf> {
        let _ = self.tree.folder(folder)?;
        Ok(self.tree.root.join(folder.trim_start_matches('/')))
    }

    fn identity(&self, folder: &str) -> Result<Option<Identity>, Refusal> {
        self.target(folder)
            .and_then(|target| place::identity(&target))
            .map_err(|error| unusable(folder, &error))
    }

    fn what_is_there(&self, kept: Option<&Kept>, folder: &str) -> Result<(Option<String>, Vec<String>), Refusal> {
        let unread = |error| unusable(folder, &error);
        let target = self.target(folder).map_err(unread)?;
        if let Some(kept) = kept {
            let aside = place::aside(&target, &kept.name);
            if place::is_there(&aside).map_err(unread)? {
                place::refuse_a_mount(&aside).map_err(unread)?;
            }
        }
        if !place::is_there(&target).map_err(unread)? {
            return Ok((None, Vec::new()));
        }
        let Some(kept) = kept else {
            return Err(conflict(format!(
                "{folder} is there already, and CrowbarOS did not put it there. Move it away first."
            )));
        };
        let listed: BTreeSet<&str> = kept
            .releases()
            .flat_map(|release| &release.files)
            .map(|file| file.path.as_str())
            .collect();
        let others = place::others(&target, &listed, MAX_OTHERS)
            .map_err(unread)?
            .ok_or_else(|| {
                conflict(format!(
                    "{folder} holds more than {MAX_OTHERS} files that CrowbarOS did not put there. Move them away first."
                ))
            })?;
        Ok((kept.release.as_ref().map(|release| release.version.clone()), others))
    }

    fn groups_for(&self, kept: Option<&Kept>, stays: Option<&Release>) -> Result<Groups, Refusal> {
        let all = AllGroups::read(&self.tree.root).map_err(unread_groups)?;
        let is_made_for_it = |name: &str| kept.is_some_and(|kept| kept.made_groups.contains(name));
        let mut groups = Groups::default();
        let title = stays.map_or("", |release| &release.title);
        for name in stays.map_or_default(Release::groups) {
            let Some(there) = all.named(name).map_err(unread_groups)? else {
                groups.adds.push(name.to_string());
                continue;
            };
            let is_its_own = is_made_for_it(name);
            if let Some(why) = there.why_not_an_apps_own(is_its_own) {
                return Err(conflict(format!(
                    "{title} needs a group {name} of its own. There is one already, and {why}. Rename or remove it first."
                )));
            }
            if !is_its_own {
                groups.uses.push(name.to_string());
            } else if there.is_joined {
                groups.joined.push(name.to_string());
            }
        }
        if let Some(kept) = kept {
            (groups.removes, groups.keeps) = self.leaving(kept, stays, &Ok(all));
        }
        Ok(groups)
    }

    fn leaving(
        &self,
        kept: &Kept,
        stays: Option<&Release>,
        all: &io::Result<AllGroups>,
    ) -> (Vec<String>, Vec<SystemFilesGroupKept>) {
        let others = self.records.every();
        let needed = stays.map_or_default(Release::groups);
        let (mut goes, mut keeps) = (Vec::new(), Vec::new());
        for name in kept.made_groups.iter().filter(|name| !needed.contains(name.as_str())) {
            let is_another_s = |other: &Kept| {
                other.name != kept.name && other.releases().any(|release| release.groups().contains(name.as_str()))
            };
            let why = match all.as_ref().map(|all| all.named(name)) {
                Ok(Ok(None)) => continue,
                Ok(Ok(Some(group))) => match (group.why_not_an_apps_own(false), &others) {
                    (Some(why), _) => why,
                    (None, Ok(others)) if others.iter().any(is_another_s) => "another app uses it".into(),
                    (None, Ok(_)) => {
                        goes.push(name.clone());
                        continue;
                    }
                    (None, Err(_)) => "another app may use it, and its record cannot be read".into(),
                },
                Ok(Err(error)) => unread_groups(error).1,
                Err(error) => unread_groups(error).1,
            };
            keeps.push(SystemFilesGroupKept {
                name: name.clone(),
                why,
            });
        }
        (goes, keeps)
    }

    pub(super) fn run(&self, act: &SystemFilesAct, said: &mut dyn FnMut(String)) -> Result<SystemFilesChange, Refusal> {
        let mut kept = self.records.load(&act.name)?;
        let mut done_first = Vec::new();
        let is_install = matches!(act.change, Change::Install { .. });
        if let Some(cut_short) = kept.as_mut().filter(|kept| is_install && kept.under_way.is_some()) {
            let groups = self.settle(cut_short, Unread::IsNotWhole)?;
            let is_there = self.target(&act.folder).is_ok_and(|target| target.is_dir());
            let left = cut_short.release.as_ref().filter(|_| is_there);
            let left = left.map_or("none of its files".into(), Release::named);
            done_first.push(format!(
                "An act that was cut short was settled first, which left {left} in {}.",
                act.folder
            ));
            done_first.extend(stay(&groups));
            kept = self.records.load(&act.name)?;
        }
        self.refuse_if_changed(act, kept.as_ref()).map_err(|(code, why)| {
            let nothing = vec!["Nothing was done.".to_string()];
            let done = if done_first.is_empty() { &nothing } else { &done_first };
            (code, format!("{why} {}", done.join(" ")))
        })?;
        done_first.into_iter().for_each(&mut *said);
        let mut kept = kept.unwrap_or_else(|| Kept::new(&act.name, &act.folder));
        let (action, version, kept_groups) = match &act.change {
            Change::Install { from, release, .. } => {
                let kept_groups = self.put(&mut kept, from, release)?;
                said(format!(
                    "Put {} files of {} in {}.",
                    release.files.len(),
                    release.named(),
                    act.folder
                ));
                (RootAction::SystemFilesInstall, Some(release), kept_groups)
            }
            Change::Remove { release } => {
                let there = self.identity(&act.folder)?;
                let was = there.filter(|there| kept.is_its_own(*there));
                kept.release.clone_from(release);
                kept.under_way = Some(UnderWay::Removing { was });
                self.save(&kept)?;
                let kept_groups = self.settle(&mut kept, Unread::IsAnError)?;
                said(if was == there {
                    format!("Removed {}.", act.folder)
                } else {
                    format!("Left {} alone, since CrowbarOS did not put it there.", act.folder)
                });
                (RootAction::SystemFilesRemove, release.as_ref(), kept_groups)
            }
        };
        stay(&kept_groups).into_iter().for_each(&mut *said);
        Ok(SystemFilesChange {
            action: action.act().into(),
            name: act.name.clone(),
            version: version.map(|release| release.version.clone()),
            kept_groups,
        })
    }

    fn refuse_if_changed(&self, act: &SystemFilesAct, kept: Option<&Kept>) -> Result<(), Refusal> {
        let (version, others) = self.what_is_there(kept, &act.folder)?;
        let is_as_shown = match &act.change {
            Change::Install { replaces, release, .. } => {
                version == *replaces && act.groups.allow(&self.groups_for(kept, Some(release))?)
            }
            Change::Remove { release } => {
                let there = self.identity(&act.folder)?;
                kept.is_some_and(|kept| kept.release_in(there) == release.as_ref())
                    && act.groups.allow(&self.groups_for(kept, None)?)
            }
        };
        if is_as_shown && others == act.others {
            return Ok(());
        }
        Err(conflict(format!(
            "What root has of {} changed since the ask, so ask again.",
            act.title
        )))
    }

    fn put(&self, kept: &mut Kept, from: &Path, release: &Release) -> Result<Vec<SystemFilesGroupKept>, Refusal> {
        let coming = self.coming(kept, from, release)?;
        self.record(kept, &coming, None)?;
        let ran = STEPS.into_iter().try_for_each(|step| self.step(step, kept, &coming));
        if let Err(refusal) = ran {
            return self.settle_a_failed_put(kept, &coming, refusal);
        }
        kept.release = Some(release.clone());
        self.finish(kept)
            .map_err(|(code, why)| (code, format!("{} is in {} now. {why}", release.named(), kept.folder)))
    }

    fn settle_a_failed_put(
        &self,
        kept: &mut Kept,
        coming: &Coming<'_>,
        (code, why): Refusal,
    ) -> Result<Vec<SystemFilesGroupKept>, Refusal> {
        let was_taken = place::identity(&coming.target).is_ok_and(|there| there.is_none());
        let kept_groups = self
            .settle(kept, Unread::IsAnError)
            .map_err(|(_, unsettled)| (code, format!("{why} {unsettled}")))?;
        let there = self.identity(&kept.folder)?;
        let left = if there == coming.was {
            "is as it was"
        } else if there.is_some() && kept.release.as_ref() == Some(coming.release) {
            return Ok(kept_groups);
        } else if there.is_some() {
            "is there now, and CrowbarOS did not put it there. It is left alone"
        } else if was_taken {
            "is gone, since something else took it away"
        } else {
            "is gone, since what was put there did not stay whole"
        };
        let left = std::iter::once(format!("{why} {} {left}.", kept.folder));
        Err((code, left.chain(stay(&kept_groups)).collect::<Vec<_>>().join(" ")))
    }

    fn record(&self, kept: &mut Kept, coming: &Coming<'_>, new: Option<Identity>) -> Result<(), Refusal> {
        kept.under_way = Some(UnderWay::Installing {
            release: coming.release.clone(),
            was: coming.was,
            new,
        });
        self.save(kept)
    }

    fn coming<'a>(&self, kept: &Kept, from: &'a Path, release: &'a Release) -> Result<Coming<'a>, Refusal> {
        let ready = || {
            let target = self.target(&kept.folder)?;
            Ok(Coming {
                from,
                release,
                aside: place::aside(&target, &kept.name),
                was: place::identity(&target)?,
                disk: File::open(target.parent().unwrap_or(&target))?,
                target,
                deadline: Deadline::after(self.install_deadline),
            })
        };
        ready().map_err(|error| unusable(&kept.folder, &error))
    }

    fn step(&self, step: Step, kept: &mut Kept, coming: &Coming<'_>) -> Result<(), Refusal> {
        let Coming {
            release,
            target,
            aside,
            deadline,
            ..
        } = coming;
        let done = match step {
            Step::Groups => return self.make_groups(kept, release),
            Step::Copy => place::check_room(target, release.bytes)
                .and_then(|()| Staged::open(coming.from, self.person))
                .and_then(|staged| staged.copy(&release.files, release.bytes, aside, *deadline)),
            Step::Check => place::check(&release.files, aside, *deadline),
            Step::Own => self.own(release, aside),
            Step::Record => {
                let new = place::identity(aside).map_err(|error| unusable(&kept.folder, &error))?;
                return self.record(kept, coming, new);
            }
            Step::Swap => place::swap(aside, target, coming.was, &coming.disk, *deadline),
        };
        done.map_err(|error| {
            failed(
                &format!("{} was not put in place", release.named()),
                format!("{error}."),
            )
        })
    }

    fn own(&self, release: &Release, aside: &Path) -> io::Result<()> {
        let (user, of_folders) = self.tree.owner;
        for (file, group) in self.with_groups(release)? {
            let group = group.ok_or_else(|| io::Error::other(format!("there is no group {}", file.group)))?;
            place::own(&aside.join(&file.path), (user, group), file.mode.bits())?;
        }
        place::own_folders(aside, (user, of_folders))
    }

    fn with_groups<'a>(&self, release: &'a Release) -> io::Result<Vec<(&'a SystemFile, Option<u32>)>> {
        let all = AllGroups::read(&self.tree.root)?;
        let with_group = |file: &'a SystemFile| {
            let group = match file.mode {
                SystemFileMode::GroupProgram => all.named(&file.group)?.map(|group| group.id),
                SystemFileMode::File | SystemFileMode::Program => Some(self.tree.owner.1),
            };
            Ok((file, group))
        };
        release.files.iter().map(with_group).collect()
    }

    fn make_groups(&self, kept: &mut Kept, release: &Release) -> Result<(), Refusal> {
        for group in self.groups_for(Some(kept), Some(release))?.adds {
            kept.made_groups.insert(group.clone());
            self.save(kept)?;
            self.groups
                .add(&group)
                .map_err(|error| failed(&format!("The group {group} could not be made"), format!("{error}.")))?;
        }
        Ok(())
    }

    fn save(&self, kept: &Kept) -> Result<(), Refusal> {
        self.records.save(kept).map_err(|error| {
            failed(
                &format!("The record of {} could not be saved", kept.folder),
                format!("{error}."),
            )
        })
    }

    fn settle(&self, kept: &mut Kept, unread: Unread) -> Result<Vec<SystemFilesGroupKept>, Refusal> {
        kept.release = self
            .put_right(kept, unread)
            .map_err(|error| not_settled(&format!("{} could not be put right", kept.folder), &error))?;
        self.finish(kept)
    }

    fn put_right(&self, kept: &Kept, unread: Unread) -> io::Result<Option<Release>> {
        let target = self.target(&kept.folder)?;
        let there = place::identity(&target)?;
        let had = kept.release.as_ref();
        let (release, was, new) = match &kept.under_way {
            Some(UnderWay::Installing { release, was, new }) => (release, was, new),
            Some(UnderWay::Removing { was }) => {
                if there == *was {
                    place::clear(&target)?;
                }
                return Ok(None);
            }
            None => return Ok(had.cloned()),
        };
        if there.is_none() || there == *was {
            return Ok(had.cloned());
        }
        if there != *new {
            return Ok(None);
        }
        if self.is_whole(release, &target, unread)? {
            return Ok(Some(release.clone()));
        }
        let aside = place::aside(&target, &kept.name);
        match had {
            Some(had) if self.is_whole(had, &aside, unread)? => {
                let disk = File::open(target.parent().unwrap_or(&target))?;
                place::swap(&aside, &target, there, &disk, Deadline::NONE)?;
            }
            _ => place::clear(&target)?,
        }
        Ok(had.cloned())
    }

    fn is_whole(&self, release: &Release, folder: &Path, unread: Unread) -> io::Result<bool> {
        let is_whole = place::is_whole(folder, &self.with_groups(release)?, self.tree.owner.0);
        match unread {
            Unread::IsAnError => is_whole,
            Unread::IsNotWhole => Ok(is_whole.unwrap_or(false)),
        }
    }

    fn finish(&self, kept: &mut Kept) -> Result<Vec<SystemFilesGroupKept>, Refusal> {
        self.target(&kept.folder)
            .and_then(|target| place::clear(&place::aside(&target, &kept.name)))
            .map_err(|error| {
                not_settled(
                    &format!("What {} held before could not be removed", kept.folder),
                    &error,
                )
            })?;
        let kept_groups = self.remove_groups(kept);
        kept.under_way = None;
        match kept.release {
            Some(_) => self.records.save(kept),
            None => self.records.forget(&kept.name),
        }
        .map_err(|error| not_settled(&format!("The record of {} could not be changed", kept.folder), &error))?;
        Ok(kept_groups)
    }

    fn remove_groups(&self, kept: &mut Kept) -> Vec<SystemFilesGroupKept> {
        let all = AllGroups::read(&self.tree.root);
        let (goes, mut keeps) = self.leaving(kept, kept.release.as_ref(), &all);
        for name in goes {
            if let Err(why) = self.groups.remove(&name) {
                keeps.push(SystemFilesGroupKept { name, why });
            }
        }
        for SystemFilesGroupKept { name, why } in &keeps {
            println!("ROOT_HELPER caller=none op=system-files.group group={name} outcome=kept detail={why}");
        }
        let needed = kept.release.as_ref().map_or_default(Release::groups);
        kept.made_groups.retain(|name| needed.contains(name.as_str()));
        keeps
    }

    pub(super) fn recover(&self) {
        let log = |name: &str, outcome: &str| {
            println!("ROOT_HELPER caller=none op=system-files.recover app={name} outcome={outcome}");
        };
        match self.records.clear_unnamed() {
            Err(error) => return log("none", &format!("error:{error}")),
            Ok(left) => {
                for (name, error) in left {
                    log(&name, &format!("error:{error}"));
                }
            }
        }
        let each = self
            .records
            .each()
            .unwrap_or_else(|unread| vec![("none".into(), Err(unread))]);
        for (name, kept) in each {
            let settled = kept.and_then(|mut kept| match kept.under_way {
                Some(_) => self.settle(&mut kept, Unread::IsAnError).map(|_| Some(kept)),
                None => Ok(None),
            });
            match settled {
                Ok(Some(kept)) => log(&name, &kept.release.map_or("removed".into(), |release| release.version)),
                Ok(None) => {}
                Err((_, message)) => log(&name, &format!("error:{message}")),
            }
        }
    }

    pub(super) fn program_in_place(&self, name: &str, program: &str) -> Result<Metadata, String> {
        let kept = self.records.load(name).map_err(|(_, why)| why)?;
        let Kept {
            folder,
            release,
            under_way,
            ..
        } = kept.ok_or("root has put none of its files in place")?;
        if under_way.is_some() {
            return Err("root is changing its files".into());
        }
        let mut listed = release.iter().flat_map(|release| &release.files);
        let listed = listed
            .find(|file| file.path == program && file.mode != SystemFileMode::File)
            .ok_or("it is no program that root put in place")?;
        let meta = self
            .tree
            .file(&format!("{folder}/{program}"))
            .map_err(|error| format!("{folder}/{program} cannot be trusted: {error}"))?;
        if meta.permissions().mode() & 0o7777 == listed.mode.bits() {
            Ok(meta)
        } else {
            Err(format!("{folder}/{program} has other permissions than root gave it"))
        }
    }

    pub(super) fn installed(&self, args: &Value) -> Result<SystemFilesInstalled, Refusal> {
        let told = |kept: Kept| {
            let is_there = self
                .target(&kept.folder)
                .and_then(|target| place::is_there(&target))
                .map_err(|error| failed(&format!("{} cannot be read", kept.folder), error))?;
            Ok(SystemFilesOf {
                changing: kept.under_way.is_some(),
                in_place: kept.release.filter(|_| is_there).map(|release| SystemFilesInPlace {
                    version: release.version,
                    list_sha256: release.list_sha256,
                }),
                name: kept.name,
                folder: kept.folder,
            })
        };
        let app = self.records.load(one_app(args)?)?.map(told).transpose()?;
        Ok(SystemFilesInstalled { app })
    }
}
