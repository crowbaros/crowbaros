use super::{Destination, LaunchChoice, LaunchThread, RequestOutcome, Service, Source, invalid, refused, storage};
use crate::project::{ProjectError, expand_tilde_candidate};
use crate::service::requests::can_record_scope;
use crate::service::titles::MAX_TITLE_CHARS;
use crate::service::wire::initial_title;
use crowbar_protocol::lever::{NewThreadStart, ThreadLaunch, ThreadState, thread_link};
use std::path::Path;

fn label(text: &str) -> bool {
    !text.trim().is_empty() && !text.contains(crate::mcp::unsafe_launch_character) && can_record_scope(text)
}

pub(super) fn validate(args: &LaunchThread) -> Result<(), RequestOutcome> {
    if usize::from(args.project.is_some()) + usize::from(args.cwd.is_some()) + usize::from(args.plain_talk) != 1 {
        return Err(invalid(
            "Choose exactly one destination. Give a project, a registered cwd or plain_talk set to true.",
        ));
    }
    if args.create_folder {
        return Err(invalid("Launch cannot create folders. Open the project first."));
    }
    if args.workspace.as_ref().is_some_and(|w| w.kind != "root") {
        return Err(invalid(
            "Only the project folder is supported. A separate copy cannot be launched here.",
        ));
    }
    if args
        .title
        .as_ref()
        .is_some_and(|s| !label(s) || s.chars().count() > MAX_TITLE_CHARS)
    {
        return Err(invalid("Choose a single-line title of up to 80 characters."));
    }
    if args
        .message
        .as_ref()
        .is_some_and(|s| s.len() > 16 * 1024 || !can_record_scope(s) || !crate::mcp::safe_launch_message(s))
    {
        return Err(invalid(
            "Give a plain text message of up to 16 KiB, or omit it for an idle thread.",
        ));
    }
    for text in [
        &args.project,
        &args.cwd,
        &args.instance,
        &args.model,
        &args.effort,
        &args.mode,
        &args.request_id,
    ]
    .into_iter()
    .flatten()
    {
        if !label(text) || text.len() > 4096 {
            return Err(invalid("Use nonempty, single-line launch choices."));
        }
    }
    if args.request_id.as_ref().is_some_and(|s| s.len() > 128) {
        return Err(invalid("Use a request ID of up to 128 bytes."));
    }
    Ok(())
}

pub(super) fn project_error(error: ProjectError) -> RequestOutcome {
    match error {
        ProjectError::Storage(_) => storage(),
        _ => super::error_outcome(error.code(), error.message()),
    }
}

impl Destination {
    pub(super) fn resolve(
        service: &Service,
        args: &LaunchThread,
        source: Option<&Source>,
    ) -> Result<Self, RequestOutcome> {
        let home = std::env::var("HOME")
            .ok()
            .filter(|home| Path::new(home).is_absolute() && home != "/" && label(home));
        if args.plain_talk {
            return Ok(Self {
                cwd: home.ok_or_else(|| refused("Cannot verify the home folder for a thread without a project."))?,
                project: None,
            });
        }
        let path = args
            .cwd
            .as_deref()
            .map(|raw| {
                let home = Path::new(home.as_deref().unwrap_or(""));
                expand_tilde_candidate(raw, home, "Working folder")
                    .map_err(project_error)?
                    .into_os_string()
                    .into_string()
                    .map_err(|_| invalid("Choose a registered folder."))
            })
            .transpose()?;
        let recorded = service.recorded();
        let found = recorded.launch_project(args.project.as_deref(), path.as_deref());
        let project = if let Some(source) = source {
            let owner = recorded
                .stored_project(&source.thread, &source.cwd)
                .map_err(project_error)?;
            found.ok().filter(|project| Some(&project.id) == owner.as_ref())
                .ok_or_else(|| refused("Choose this thread’s verified project by ID or a unique registered folder. Only the person can start work in another project."))?
        } else {
            found.map_err(project_error)?
        };
        if !label(&project.name) || !label(&project.folder.path) {
            return Err(refused("Choose a project with a readable name and folder."));
        }
        Ok(Self {
            cwd: project.folder.path.clone(),
            project: Some(project),
        })
    }

    pub(super) fn project_id(&self) -> Option<&str> {
        self.project.as_ref().map(|p| p.id.as_str())
    }

    pub(super) fn defaults(&self) -> NewThreadStart {
        self.project.as_ref().map_or_default(|p| p.defaults.clone())
    }

    pub(super) fn receipt(&self, args: &LaunchThread, choice: LaunchChoice) -> Result<ThreadLaunch, RequestOutcome> {
        let thread_id = format!("t-{}", crate::sys::random_hex(12));
        let title = args
            .title
            .clone()
            .unwrap_or_else(|| initial_title(args.message.as_deref().unwrap_or("")).replace('\t', " "));
        let turn = args.message.as_ref().map(|_| 1);
        Ok(ThreadLaunch {
            link: thread_link(&thread_id, &title).ok_or_else(storage)?,
            title,
            thread_id,
            project_id: self.project_id().map(str::to_owned),
            cwd: self.cwd.clone(),
            instance: choice.instance,
            harness_name: choice.name,
            model: choice.model,
            effort: choice.effort,
            mode: choice.mode,
            state: if turn.is_some() {
                ThreadState::Working
            } else {
                ThreadState::Idle
            },
            turn,
        })
    }

    pub(super) fn detail(&self, args: &LaunchThread, choice: &LaunchChoice) -> Result<String, RequestOutcome> {
        let project = self
            .project
            .as_ref()
            .map_or_else(|| "No project".into(), |p| format!("{} ({})", p.name, p.id));
        let name = &choice.name;
        let id = &choice.instance;
        let model = &choice.model;
        let effort = choice.effort.as_deref().unwrap_or("Harness default");
        let mode = crate::harness::mode_name(&choice.mode).unwrap_or(&choice.mode);
        for value in [name.as_str(), id.as_str(), model.as_str(), effort, mode, &choice.mode] {
            if !label(value) {
                return Err(refused("The starting choices cannot be shown safely."));
            }
        }
        let title = args.title.as_deref().unwrap_or("Automatic");
        let action = args.message.as_ref().map_or_else(
            || "Leave the new thread idle.".into(),
            |s| format!("First message\n    {}", s.replace('\n', "\n    ")),
        );
        let detail = format!(
            "The new thread runs independently. It receives no conversation, shares or allowances.\nProject    {project}\nFolder    {}\nHarness    {name} ({id})\nModel    {model}\nEffort    {effort}\nMode    {mode} ({})\nTitle    {title}\n\n{action}",
            self.cwd, choice.mode
        );
        if detail.len() > 16 * 1024 || !can_record_scope(&detail) {
            return Err(refused(
                "Shorten the message so the full launch fits on the approval card.",
            ));
        }
        Ok(detail)
    }
}
