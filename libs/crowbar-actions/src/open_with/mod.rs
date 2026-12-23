// SPDX-License-Identifier: MIT
//! Which installed apps open a choice of files, which of them the files open
//! in when the person names none, and starting one for this time only.
//!
//! The type of a file and its default app are the ones `xdg-open` arrives at
//! on Base, because that is how an app opens a file without asking. There it
//! takes the type from `mimetype` and the default from `xdg-mime`, and where
//! `xdg-mime` has none it lets `mimeopen` look at the types this one is a kind
//! of. Nothing here changes a default app: [`crate::default_apps`] does.

mod mime;
#[cfg(test)]
mod tests;

use crate::ActionError;
#[cfg(feature = "icons")]
use crate::apps::IconFolders;
use crate::apps::{
    self, AppStartResult, AppsStartArgs, Caller, DesktopEntry, FolderApps, Launch, LaunchEnd, MAX_START_ARGS,
    PERSONAL_APPLICATIONS, valid_id,
};
use crate::default_apps::{AppCandidate, tell_apart};
use crate::windows::SocketWindows;
use crowbar_fs::{ReadError, open_regular_nonblock};
use mime::{Associations, MimeTypes};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MIMETYPE: &str = "mimetype";
const XDG_MIME: &str = "xdg-mime";
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(8);
const UNKNOWN_TYPE: &str = "application/octet-stream";
const MAX_LIST_BYTES: u64 = 4 << 20;

/// An installed app a file can be opened in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileApp {
    /// Its desktop entry ID.
    pub id: String,
    /// Its name, with the ID added where another app has the same one.
    pub name: String,
    /// The icon its entry names, if any, for `draw_icon`.
    pub icon: Option<String>,
}

/// The installed apps for one choice of files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileApps {
    /// The app every one of the files opens in by default, if it is one app.
    pub default: Option<FileApp>,
    /// The other apps that take the type of every one of the files, by name.
    pub handlers: Vec<FileApp>,
    /// The rest of the apps the launcher lists that can be given files, by name.
    pub others: Vec<FileApp>,
}

/// The apps `files`, each a full path, can be opened in.
pub fn apps_for(files: &[String]) -> Result<FileApps, ActionError> {
    let lookup = Lookup {
        paths: &FolderApps::for_user()?,
        path: &std::env::var_os("PATH").unwrap_or_default(),
        locale: &apps::current_locale(),
        deadline: Instant::now() + LOOKUP_TIMEOUT,
    };
    lookup.apps_for(files)
}

struct Lookup<'a> {
    paths: &'a FolderApps,
    path: &'a OsStr,
    locale: &'a str,
    deadline: Instant,
}

impl Lookup<'_> {
    fn apps_for(&self, files: &[String]) -> Result<FileApps, ActionError> {
        if files.is_empty() {
            return Err(ActionError::invalid_input("Choose a file to open."));
        }
        if files.len() > MAX_START_ARGS {
            return Err(ActionError::invalid_input(format!(
                "At most {MAX_START_ARGS} files can be opened at once. Choose fewer files."
            )));
        }
        let types = self.file_types(files)?;
        let mimes = MimeTypes::read(&data_dirs(self.paths));
        let [personal, system] = self.paths.mimeapps().map(Option::unwrap_or_default);
        let associations = Associations::read(&personal, &system, &mimes);
        let mut installed = self.paths.catalog(self.path, self.locale).entries;

        let older = self.paths.home.join(PERSONAL_APPLICATIONS);
        let chosen = [
            personal,
            text_of(&older.join("mimeapps.list")),
            text_of(&older.join("defaults.list")),
        ]
        .join("\n");
        let default = self.shared_default(&types, &mimes, &chosen)?;
        if let Some(app) = &default
            && !installed.iter().any(|entry| entry.id == app.id)
        {
            installed.push(app.clone());
            installed.sort_by_key(|entry| entry.name.to_lowercase());
        }
        installed.retain(|entry| valid_id(&entry.id) && entry.takes_files);

        let kinds: Vec<_> = types.iter().map(|mime| mimes.kinds(mime)).collect();
        let mut named: Vec<_> = installed
            .iter()
            .map(|entry| AppCandidate {
                id: entry.id.clone(),
                name: entry.name.clone(),
            })
            .collect();
        tell_apart(&mut named, &[]);
        let mut found = FileApps::default();
        for (entry, AppCandidate { id, name }) in installed.iter().zip(named) {
            let app = FileApp {
                id,
                name,
                icon: Some(entry.icon_name.clone()).filter(|icon| !icon.is_empty()),
            };
            if default.as_ref().is_some_and(|default| default.id == entry.id) {
                found.default = Some(app);
            } else if kinds.iter().all(|kinds| associations.handles(entry, kinds, &mimes)) {
                found.handlers.push(app);
            } else {
                found.others.push(app);
            }
        }
        Ok(found)
    }

    fn printed(&self, command: &mut Command) -> Result<Option<String>, ActionError> {
        let Ok(mut child) = command
            .env("PATH", self.path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return Ok(None);
        };
        let left = self.deadline.saturating_duration_since(Instant::now());
        match apps::wait_for_launch(&mut child, left) {
            Ok(LaunchEnd::Exited(status)) if status.success() => {
                let mut text = String::new();
                let read = child.stdout.take().map(|mut stdout| stdout.read_to_string(&mut text));
                Ok(matches!(read, Some(Ok(_))).then_some(text))
            }
            Ok(LaunchEnd::TimedOut) => Err(ActionError::unavailable("Finding the apps took too long. Try again.")),
            _ => Ok(None),
        }
    }

    fn file_types(&self, files: &[String]) -> Result<BTreeSet<String>, ActionError> {
        let text = self
            .printed(
                Command::new(MIMETYPE)
                    .args(["--brief", "--dereference", "--"])
                    .args(files),
            )?
            .filter(|text| text.lines().count() == files.len());
        let Some(text) = text else {
            files.iter().try_for_each(|file| readable(Path::new(file)))?;
            return Err(ActionError::unavailable(
                "Could not find out what kind of file this is. Try again.",
            ));
        };
        text.lines()
            .zip(files)
            .map(|(mime, file)| {
                if mime.is_empty() {
                    readable(Path::new(file)).map(|()| UNKNOWN_TYPE.to_owned())
                } else {
                    Ok(mime.to_owned())
                }
            })
            .collect()
    }

    fn shared_default(
        &self,
        types: &BTreeSet<String>,
        mimes: &MimeTypes,
        personal: &str,
    ) -> Result<Option<DesktopEntry>, ActionError> {
        let mut shared: Option<DesktopEntry> = None;
        for mime in types {
            let app = self.default_app(mimes, personal, mime)?;
            let Some(app) = app.filter(|app| shared.as_ref().is_none_or(|shared| shared.id == app.id)) else {
                return Ok(None);
            };
            shared = Some(app);
        }
        Ok(shared)
    }

    fn default_app(&self, mimes: &MimeTypes, personal: &str, mime: &str) -> Result<Option<DesktopEntry>, ActionError> {
        let installed = |id: &str| self.paths.installed(id, self.path, self.locale);
        let printed = self.printed(Command::new(XDG_MIME).args(["query", "default", mime]))?;
        if let Some(app) = printed.and_then(|id| installed(id.trim())) {
            return Ok(Some(app));
        }
        let caches: Vec<_> = data_dirs(self.paths)
            .iter()
            .map(|dir| dir.join("applications"))
            .map(|applications| (text_of(&applications.join("mimeinfo.cache")), applications))
            .collect();
        for kind in std::iter::once(mimes.canonical(mime)).chain(mimes.parents(mime)) {
            let mut chosen: Vec<_> = mime::apps_on_lines(personal, kind).collect();
            chosen.reverse();
            let chosen = chosen
                .into_iter()
                .find_map(|id| self.paths.copies(id, self.path, self.locale).next());
            let cached = || {
                caches
                    .iter()
                    .flat_map(|(cache, applications)| {
                        mime::apps_on_lines(cache, kind).filter(|id| valid_id(id) && applications.join(id).is_file())
                    })
                    .next()
                    .map(installed)
            };
            if let Some(app) = chosen.or_else(cached) {
                return Ok(app);
            }
        }
        Ok(None)
    }
}

/// The icon a [`FileApp`] names, drawn as [`IconFolders::draw`] draws it.
#[cfg(feature = "icons")]
pub fn draw_icon(icon: &str) -> Option<Vec<u8>> {
    IconFolders::for_person(FolderApps::for_user().ok()?.home).draw(icon)
}

/// Opens `files`, each a full path, together in the app with this desktop
/// entry ID, this time only. The app is the caller's, as `apps start` starts it.
pub fn open(id: &str, files: &[String]) -> Result<AppStartResult, ActionError> {
    let windows = SocketWindows::from_env();
    open_in(
        &FolderApps::for_user()?,
        &std::env::var_os("PATH").unwrap_or_default(),
        id,
        files,
        &Caller::from_env(|name| std::env::var_os(name))?,
        &Launch::at(&apps::default_launcher_socket_path(), &windows),
    )
}

fn open_in(
    paths: &FolderApps,
    path: &OsStr,
    id: &str,
    files: &[String],
    caller: &Caller,
    launch: &Launch<'_>,
) -> Result<AppStartResult, ActionError> {
    let args = AppsStartArgs {
        id: id.to_owned(),
        files: files.to_vec(),
        link: None,
        start_for: None,
    };
    let launch_args = apps::launch_args(&args, Path::new("/"))?;
    let locale = apps::current_locale();
    let listed = paths.catalog(path, &locale).entries;
    let app = listed
        .into_iter()
        .find(|entry| entry.id == id && valid_id(id))
        .or_else(|| paths.installed(id, path, &locale))
        .ok_or_else(|| ActionError::unavailable("The app is no longer installed. Choose another app."))?;
    if !app.takes_files {
        return Err(ActionError::invalid_input(
            "The app does not open files. Choose another app.",
        ));
    }
    apps::start_entry(&app, &launch_args, caller, apps::start_for(caller, None)?, launch)
}

fn data_dirs(paths: &FolderApps) -> Vec<PathBuf> {
    std::iter::once(paths.home.join(PERSONAL_APPLICATIONS))
        .chain(paths.system_applications.iter().cloned())
        .filter_map(|applications| Some(applications.parent()?.to_owned()))
        .collect()
}

fn readable(file: &Path) -> Result<(), ActionError> {
    let name = file.file_name().unwrap_or(file.as_os_str()).display();
    match open_regular_nonblock(file, None) {
        Ok(_) | Err(ReadError::NotRegularFile | ReadError::TooLarge { .. }) => Ok(()),
        Err(ReadError::NotFound(_)) => Err(ActionError::unavailable(format!(
            "Cannot find “{name}”. It may have been moved or deleted."
        ))),
        Err(ReadError::PermissionDenied(_)) => Err(ActionError::permission_denied(format!(
            "Cannot read “{name}”. Check its permissions and try again."
        ))),
        Err(ReadError::Io(error)) => Err(ActionError::io(format!("Cannot read “{name}”: {error}."))),
    }
}

fn text_of(file: &Path) -> String {
    crowbar_fs::read_regular_bounded(file, MAX_LIST_BYTES)
        .ok()
        .and_then(|text| String::from_utf8(text).ok())
        .unwrap_or_default()
}
