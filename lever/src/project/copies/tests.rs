mod giver;
mod limits;
pub(super) mod removal;
pub(super) mod repository;
mod review;
mod saved;
mod versions;

use super::*;
use std::fs;
use std::os::unix::fs::symlink;

pub(super) fn request() -> CreateProjectCopy {
    CreateProjectCopy {
        project: "p-book".into(),
        key: "draft".into(),
        folder: None,
        start: CopyStart::Current,
        branch: None,
        exclude: Vec::new(),
        compare_with: None,
    }
}

fn folder(path: &Path) -> CopyFolder {
    CopyFolder {
        path: path.to_str().unwrap().to_owned(),
        identity: DirectoryIdentity::at(path).unwrap().0,
    }
}

pub(super) struct Fixture {
    root: PathBuf,
    pub(super) source: PathBuf,
    state: PathBuf,
    pub(super) cancel: AtomicBool,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("lever-copy-{}", crate::sys::random_hex(8)));
        let source = root.join("source");
        let state = root.join("state");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&state).unwrap();
        fs::create_dir(&source).unwrap();
        fs::write(source.join("page"), "original").unwrap();
        Self {
            root,
            source,
            state,
            cancel: AtomicBool::new(false),
        }
    }

    fn start(&self, save: impl FnOnce(Box<ProjectCopy>) -> Result<()>) -> Result<()> {
        self.copy(&request(), folder(&self.source), save)
    }

    fn copy(
        &self,
        request: &CreateProjectCopy,
        source: impl Into<CopySource>,
        save: impl FnOnce(Box<ProjectCopy>) -> Result<()>,
    ) -> Result<()> {
        let mut recorded = None;
        let result = create(
            request,
            source,
            &self.state,
            &self.cancel,
            Instant::now() + TIME_LIMIT,
            &OnceLock::new(),
            |prepared| {
                let copy = prepared.copy;
                save(copy.clone())?;
                recorded = Some(copy);
                Ok(|| Ok(()))
            },
        );
        if let (Err(_), Some(copy)) = (&result, recorded)
            && let Ok(SetAside::Moved(folder)) = set_aside(&copy)
        {
            folder.remove().unwrap();
        }
        result.map(|_| ())
    }

    fn empty(&self) {
        let copies = self.state.join("copies");
        assert!(!copies.exists() || fs::read_dir(copies).unwrap().count() == 0);
        assert_eq!(fs::read(self.source.join("page")).unwrap(), b"original");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn only_the_complete_copy_becomes_visible_and_no_existing_destination_is_replaced() {
    for kind in ["file", "folder", "link"] {
        let fixture = Fixture::new();
        let mut target = PathBuf::new();
        let result = fixture.start(|copy| {
            target = PathBuf::from(&copy.working.path);
            assert!(!target.exists());
            match kind {
                "file" => fs::write(&target, b"mine")?,
                "folder" => {
                    fs::create_dir(&target)?;
                    fs::write(target.join("note"), b"mine")?;
                }
                _ => symlink(&fixture.source, &target)?,
            }
            Ok(())
        });
        assert!(result.unwrap_err().message().contains("occupied"));
        assert_eq!(fs::read_dir(fixture.state.join("copies")).unwrap().count(), 1);
        match kind {
            "file" => assert_eq!(fs::read(&target).unwrap(), b"mine"),
            "folder" => assert_eq!(fs::read(target.join("note")).unwrap(), b"mine"),
            _ => assert_eq!(fs::read_link(target).unwrap(), fixture.source),
        }
        assert_eq!(fs::read(fixture.source.join("page")).unwrap(), b"original");
    }
}

#[test]
fn a_saved_copy_stays_hidden_if_flushing_its_record_fails() {
    let fixture = Fixture::new();
    let saved = OnceLock::new();
    let result = make(
        &request(),
        &folder(&fixture.source).into(),
        &fixture.state,
        (&fixture.cancel, Instant::now() + TIME_LIMIT),
        &OnceLock::new(),
        |prepared| {
            saved.set(prepared.copy).unwrap();
            Ok(|| Ok(()))
        },
        |state| {
            let copy = saved.get().unwrap();
            assert_eq!(identity(&state).unwrap(), folder(&fixture.state).identity);
            assert!(!Path::new(&copy.working.path).exists());
            assert!(prepared_folder(copy).is_ok());
            Err(rustix::io::Errno::IO)
        },
    );
    assert_eq!(result.err(), Some(ProjectError::from(rustix::io::Errno::IO)));
    let copy = saved.get().unwrap();
    assert!(!Path::new(&copy.working.path).exists());
    let prepared = prepared_folder(copy).unwrap();
    assert_eq!(fs::read(Path::new(&prepared.path).join("page")).unwrap(), b"original");
    set_aside(copy).unwrap().folder().unwrap().unwrap().remove().unwrap();
    fixture.empty();
}

fn interrupted_copy(fixture: &Fixture) -> Box<ProjectCopy> {
    let mut saved = None;
    let result = create(
        &request(),
        folder(&fixture.source),
        &fixture.state,
        &fixture.cancel,
        Instant::now() + TIME_LIMIT,
        &OnceLock::new(),
        |prepared| {
            saved = Some(prepared.copy);
            fixture.cancel.store(true, Ordering::Relaxed);
            Ok(|| Ok(()))
        },
    );
    assert_eq!(result.err(), Some(ProjectError::Cancelled));
    saved.unwrap()
}

#[test]
fn a_removal_marker_must_reach_disk_before_a_copy_can_be_forgotten() {
    for published in [false, true] {
        let fixture = Fixture::new();
        let copy = interrupted_copy(&fixture);
        if published {
            recover(&copy, Instant::now() + TIME_LIMIT, None, || Ok(())).unwrap();
        }
        let copies = fixture.state.join("copies");
        let removing = copies.join(format!(".removing-{}", copy.id));
        let failed = stage::set_aside_with(&copy, |parent| {
            assert_eq!(identity(parent).unwrap(), folder(&copies).identity);
            assert_eq!(folder(&removing).identity, copy.working.identity);
            assert!(!Path::new(&copy.working.path).exists());
            Err(io::Error::other("marker was not saved"))
        });
        assert_eq!(failed.err(), Some(io::Error::other("marker was not saved").into()));
        assert_eq!(fs::read(removing.join("page")).unwrap(), b"original");
    }
}

#[test]
fn a_restart_must_flush_removal_markers_left_by_a_stopped_process() {
    let fixture = Fixture::new();
    let copy = interrupted_copy(&fixture);
    let prepared = prepared_folder(&copy).unwrap();
    let copies = fixture.state.join("copies");
    let removing = copies.join(format!(".removing-{}", copy.id));
    fs::rename(prepared.path, &removing).unwrap();
    let failed = stage::leftovers_with(&copies, |parent| {
        assert_eq!(identity(parent).unwrap(), folder(&copies).identity);
        assert_eq!(folder(&removing).identity, copy.working.identity);
        Err(io::Error::other("marker was not saved"))
    });
    assert_eq!(failed.err(), Some(io::Error::other("marker was not saved").into()));
    assert_eq!(fs::read(removing.join("page")).unwrap(), b"original");
    let mut found = leftovers(&copies).unwrap();
    assert_eq!(found.len(), 1);
    let folder = found.pop().unwrap();
    assert_eq!(folder.id(), copy.id);
    assert_eq!(folder.identity().unwrap(), copy.working.identity);
    folder.remove().unwrap();
    fixture.empty();
}

#[test]
fn a_retry_cannot_publish_without_flushing_the_record() {
    let fixture = Fixture::new();
    let copy = interrupted_copy(&fixture);
    let failed = publish_recorded(
        &copy,
        Instant::now() + TIME_LIMIT,
        None,
        || Ok(()),
        Instant::now,
        |state| {
            assert_eq!(identity(&state).unwrap(), folder(&fixture.state).identity);
            Err(rustix::io::Errno::IO)
        },
    );
    assert_eq!(failed, Err(ProjectError::from(rustix::io::Errno::IO)));
    assert!(prepared_folder(&copy).is_ok());
    assert!(!Path::new(&copy.working.path).exists());
    recover(&copy, Instant::now() + TIME_LIMIT, None, || Ok(())).unwrap();
    verify_launch(&copy).unwrap();
}

#[test]
fn a_retry_cannot_publish_after_the_folder_check_deadline() {
    let fixture = Fixture::new();
    let copy = interrupted_copy(&fixture);
    let failed = recover(&copy, Instant::now(), None, || Ok(()));
    assert_eq!(failed, Err(failure(crate::project::FOLDER_TIMEOUT)));
    assert!(prepared_folder(&copy).is_ok());
    assert!(!Path::new(&copy.working.path).exists());
    recover(&copy, Instant::now() + TIME_LIMIT, None, || Ok(())).unwrap();
    assert_eq!(
        fs::read(Path::new(&copy.working.path).join("page")).unwrap(),
        b"original"
    );
}

#[test]
fn a_retry_whose_deadline_expires_during_the_record_flush_stays_prepared() {
    let fixture = Fixture::new();
    let copy = interrupted_copy(&fixture);
    let deadline = Instant::now() + TIME_LIMIT;
    let now = std::cell::Cell::new(Instant::now());
    let failed = publish_recorded(
        &copy,
        deadline,
        None,
        || Ok(()),
        || now.get(),
        |_| {
            now.set(deadline);
            Ok(())
        },
    );
    assert_eq!(now.get(), deadline);
    assert_eq!(failed, Err(failure(crate::project::FOLDER_TIMEOUT)));
    assert_eq!(prepared_folder(&copy).unwrap().identity, copy.working.identity);
    assert!(!Path::new(&copy.working.path).exists());
}

#[test]
fn a_worker_stopped_while_flushing_the_record_never_publishes() {
    let fixture = Fixture::new();
    let mut saved = None;
    let result = make(
        &request(),
        &folder(&fixture.source).into(),
        &fixture.state,
        (&fixture.cancel, Instant::now() + TIME_LIMIT),
        &OnceLock::new(),
        |prepared| {
            saved = Some(prepared.copy);
            Ok(|| Ok(()))
        },
        |_| {
            fixture.cancel.store(true, Ordering::Relaxed);
            Ok(())
        },
    );
    assert_eq!(result.err(), Some(ProjectError::Cancelled));
    let copy = saved.unwrap();
    assert!(prepared_folder(&copy).is_ok());
    assert!(!Path::new(&copy.working.path).exists());
}

#[test]
fn the_worker_checks_for_stop_and_timeout_after_the_last_directory_wait() {
    for stopped in [false, true] {
        let fixture = Fixture::new();
        let mut stage = stage::Stage::new(&fixture.state, "c-test").unwrap();
        stage.prepared().unwrap();
        let path = stage.staging_path();
        let target = PathBuf::from(&stage.working.path);
        let deadline = std::cell::Cell::new(Instant::now() + TIME_LIMIT);
        let result = stage.publish(
            || check(&fixture.cancel, deadline.get()),
            |prepared, _| {
                assert_eq!(prepared, path);
                assert!(path.is_dir() && !target.exists());
                fixture.cancel.store(stopped, Ordering::Relaxed);
                deadline.set(Instant::now());
                Ok(())
            },
            |_| panic!("a stopped or late copy"),
        );
        let error = if stopped {
            ProjectError::Cancelled
        } else {
            failure(TIMEOUT)
        };
        assert_eq!(result, Err(error));
        assert!(path.is_dir() && !target.exists());
        drop(stage);
        fixture.empty();
    }
}

#[test]
fn a_replaced_staging_folder_is_neither_published_nor_erased() {
    let fixture = Fixture::new();
    let replacement = fixture.state.join("copies");
    let saved = fixture.root.join("saved");
    let mut original = PathBuf::new();
    let result = fixture.start(|copy| {
        original = replacement.join(format!(".preparing-{}", copy.id));
        fs::rename(&original, &saved)?;
        fs::create_dir(&original)?;
        fs::write(original.join("note"), b"mine")?;
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(fs::read_dir(replacement).unwrap().count(), 1);
    assert_eq!(fs::read(original.join("note")).unwrap(), b"mine");
    assert_eq!(fs::read(saved.join("page")).unwrap(), b"original");
}

#[test]
fn cancellation_after_staging_or_a_full_disk_during_recording_keeps_the_original() {
    let fixture = Fixture::new();
    let result = fixture.start(|copy| {
        assert!(!Path::new(&copy.working.path).exists());
        Err(io::Error::from(io::ErrorKind::StorageFull).into())
    });
    assert!(result.is_err());
    fixture.empty();
    let result = fixture.start(|_| {
        fixture.cancel.store(true, Ordering::Relaxed);
        Ok(())
    });
    assert_eq!(result, Err(ProjectError::Cancelled));
    fixture.empty();
    assert_eq!(fixture.start(|_| panic!("cancelled")), Err(ProjectError::Cancelled));
    fixture.empty();
}

#[test]
fn the_source_is_checked_again_after_staging_before_publishing() {
    let fixture = Fixture::new();
    let moved = fixture.root.join("moved");
    let result = fixture.start(|_| {
        fs::rename(&fixture.source, &moved)?;
        fs::create_dir(&fixture.source)?;
        fs::write(fixture.source.join("page"), "other")?;
        Ok(())
    });
    assert!(result.unwrap_err().message().contains("replaced"));
    assert_eq!(fs::read_dir(fixture.state.join("copies")).unwrap().count(), 0);
    assert_eq!(fs::read(moved.join("page")).unwrap(), b"original");
    assert_eq!(fs::read(fixture.source.join("page")).unwrap(), b"other");
}

#[test]
fn a_copy_never_uses_a_link_to_redirect_its_storage() {
    for replace_state in [false, true] {
        let fixture = Fixture::new();
        let elsewhere = fixture.root.join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        if replace_state {
            fs::remove_dir(&fixture.state).unwrap();
            symlink(&elsewhere, &fixture.state).unwrap();
        } else {
            symlink(&elsewhere, fixture.state.join("copies")).unwrap();
        }
        assert!(fixture.start(|_| Ok(())).is_err());
        assert_eq!(fs::read_dir(elsewhere).unwrap().count(), 0);
    }
}

#[test]
fn size_and_depth_limits_fail_without_leaving_a_partial_working_folder() {
    let fixture = Fixture::new();
    let large = fixture.source.join("large");
    File::create_new(&large).unwrap().set_len(MAX_FILE + 1).unwrap();
    assert!(
        fixture
            .start(|_| panic!("oversize"))
            .unwrap_err()
            .message()
            .contains("1 GiB")
    );
    fixture.empty();
    fs::remove_file(large).unwrap();
    let deep = (0..=MAX_DEPTH).fold(fixture.source.clone(), |path, _| path.join("sub"));
    fs::create_dir_all(deep).unwrap();
    assert!(
        fixture
            .start(|_| panic!("deep"))
            .unwrap_err()
            .message()
            .contains("too deep")
    );
    fixture.empty();
}
