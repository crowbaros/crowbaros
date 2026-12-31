use super::{Destination, LaunchChoice, LaunchThread, RequestOutcome, Service, Source, invalid, refused, storage};
use crate::project::{ProjectError, expand_tilde_candidate};
use crate::service::requests::can_record_scope;
use crate::service::titles::MAX_TITLE_CHARS;
use crate::service::wire::initial_title;
pub(super) use crate::service::workspace::label;
use crate::service::workspace::project_refusal;
use crowbar_protocol::lever::{
    CopyExclusion, CreateProjectCopy, LaunchWorkspace, ProjectCopy, ProjectStart, ThreadLaunch, ThreadState,
    thread_link,
};
use std::path::Path;

pub(super) fn validate(args: &LaunchThread) -> Result<(), RequestOutcome> {
    if args.plain_talk == (args.project.is_some() || args.cwd.is_some()) {
        return Err(invalid(
            "Choose one destination. Give a project, one of its registered folders as cwd or plain_talk set to true.",
        ));
    }
    if matches!(args.workspace, Some(LaunchWorkspace::SystemCopy {})) {
        return Err(invalid("Only a fresh delegate can work in a system copy."));
    }
    if args.create_folder {
        return Err(invalid("Launch cannot create folders. Open the project first."));
    }
    if args.plain_talk
        && matches!(
            args.workspace,
            Some(LaunchWorkspace::Copy(_) | LaunchWorkspace::ExistingCopy { .. })
        )
    {
        return Err(invalid("Choose a registered project folder for a separate copy."));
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
    project_refusal(&error)
}

pub(super) fn detail_text(detail: String) -> Result<String, RequestOutcome> {
    if detail.len() > 16 * 1024 || !can_record_scope(&detail) {
        return Err(refused(
            "Shorten the message so the full launch fits on the approval card.",
        ));
    }
    Ok(detail)
}

fn first_message(args: &LaunchThread) -> String {
    args.message.as_ref().map_or_else(
        || "Leave the new thread idle.".into(),
        |s| format!("First message\n    {}", s.replace('\n', "\n    ")),
    )
}

pub(super) fn copy_detail(copy: &ProjectCopy) -> String {
    let mut lines = vec![
        format!("Source folder    {}", copy.source.path),
        format!("Separate copy    {}", copy.working.path),
        format!("Starting files    {}", crate::mcp::copy_start_label(&copy.start)),
    ];
    if let Some(git) = &copy.git {
        lines.push(format!("Git branch    {}", git.branch));
        if let Some(revision) = &git.source_revision {
            lines.push(format!("Source revision    {revision}"));
        }
    }
    for excluded in &copy.exclusions {
        let reason = match excluded.reason {
            CopyExclusion::Sensitive => "sensitive names",
            CopyExclusion::Generated => "generated files",
            CopyExclusion::Requested => "requested exclusions",
            CopyExclusion::GitMetadata => "Git metadata",
            CopyExclusion::Ignored => "ignored files",
            CopyExclusion::Link => "links",
            CopyExclusion::Special => "special files",
            CopyExclusion::Submodule => "submodules",
            CopyExclusion::SensitiveEdit => "edits to committed files with sensitive names",
            CopyExclusion::Uncompared => "files too large to compare",
            CopyExclusion::NotKept => "items outside the recovery point",
        };
        lines.push(format!("Excluded    {} ({reason})", excluded.count));
    }
    lines.join("\n")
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

    pub(super) fn defaults(&self) -> ProjectStart {
        self.project.as_ref().map_or_default(|p| p.defaults.clone())
    }

    pub(super) fn receipt(
        &self,
        args: &LaunchThread,
        choice: LaunchChoice,
        copy: Option<&ProjectCopy>,
        thread: Option<String>,
    ) -> Result<ThreadLaunch, RequestOutcome> {
        let thread_id = thread.unwrap_or_else(|| format!("t-{}", crate::sys::random_hex(12)));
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
            cwd: copy.map_or(&self.cwd, |copy| &copy.working.path).clone(),
            copy: copy.map(|copy| Box::new(copy.into())),
            copy_start: copy.map(|copy| copy.start.clone()),
            copy_exclusions: copy
                .into_iter()
                .flat_map(|c| &c.exclusions)
                .map(|e| (e.reason, e.count))
                .collect(),
            instance: choice.instance,
            harness_name: choice.name,
            model: choice.model,
            effort: choice.effort,
            switches: choice.switches,
            mode: choice.mode,
            state: if turn.is_some() {
                ThreadState::Working
            } else {
                ThreadState::Idle
            },
            turn,
        })
    }

    pub(super) fn prepare_detail(
        &self,
        args: &LaunchThread,
        request: &CreateProjectCopy,
    ) -> Result<String, RequestOutcome> {
        let project = self.project.as_ref().ok_or_else(|| refused(super::CHANGED))?;
        let start = crate::mcp::copy_start_label(&request.start);
        let branch = request.branch.as_deref().unwrap_or("Automatic for Git");
        let exclude = request
            .exclude
            .iter()
            .map(|path| format!("\nExclude    {path}"))
            .collect::<String>();
        detail_text(format!(
            "Prepare and keep a writable copy. Lever skips sensitive and generated files. No thread will start until you approve its folder and harness choices.\nProject    {} ({})\nSource folder    {}\nStarting files    {start}\nNew branch    {branch}{exclude}\n\n{}",
            project.name,
            project.id,
            self.cwd,
            first_message(args)
        ))
    }

    pub(super) fn detail(
        &self,
        args: &LaunchThread,
        choice: &LaunchChoice,
        copy: Option<&ProjectCopy>,
    ) -> Result<String, RequestOutcome> {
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
        let action = first_message(args);
        let folder = copy.map_or_else(|| format!("Folder    {}", self.cwd), copy_detail);
        detail_text(format!(
            "The new thread runs independently. It receives no conversation, shares or allowances.\nProject    {project}\n{folder}\nHarness    {name} ({id})\nModel    {model}\nEffort    {effort}\nMode    {mode} ({})\nTitle    {title}\n\n{action}",
            choice.mode
        ))
    }
}
