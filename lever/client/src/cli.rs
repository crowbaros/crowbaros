use crate::commands::{AddHarnessArgs, GenerateImageArgs, SetHarnessArgs};
use crate::talk::retry::{RetryChoice, retry_choice};
use crowbar_protocol::lever::{
    Assignment, CheckWorkFolder, CopyStart, DelegateAccess, DelegateRequest, GroupAction, HarnessKind, LaunchCopy,
    LaunchThread, LaunchWorkspace, MAX_ASSIGNMENT_BYTES, MAX_CONDITION_BYTES, NewThreadStart, PreviewRecoveryPoint,
    RecoveryAction, RecoveryScope, RecoveryStart, RestoreRecoveryPoint, ReviewCopies, Switches, TaskReport,
    VersionsRequest,
};
use std::collections::BTreeMap;

pub(crate) const USAGE: &str = "\
usage: crowbar-agent                          talk with the Agent, a line at a time
       crowbar-agent \"<request>\"              one turn, and out
       crowbar-agent --harness ID [\"<req>\"]   start a thread on harness instance ID
       crowbar-agent --list                   list the threads
       crowbar-agent activity                 show work and processes across projects
       crowbar-agent activity --stop THREAD [--confirm PREVIEW]
                                              review or stop this thread and its attached work
       crowbar-agent decisions                show decisions across projects and where to answer
       crowbar-agent projects                 list project names, IDs and folders
       crowbar-agent project PROJECT [--folder DIR] [--copy FROM | --use-copy ID]
                     [--harness ID] [--model M] [--effort E] [--switch NAME=on|off]...
                     [--mode MODE] [--key KEY] [MESSAGE]
                                              talk in the project conversation by name or ID
       crowbar-agent project PROJECT --status
       crowbar-agent project PROJECT --goal-history GOAL
       crowbar-agent project PROJECT --add-goal TEXT --from THREAD TURN
       crowbar-agent project PROJECT --edit-goal GOAL --expect REV TEXT
                                              edit wording without stopping work
       crowbar-agent project PROJECT --correct-goal GOAL --expect REV TEXT
                                              replace instructions and stop earlier work
                     [--done-when TEXT] [--stop-when TEXT]    optional on add, edit or correct
       crowbar-agent project PROJECT --for-goal GOAL --expect REV
                     [--delegate TARGET] [--key KEY] MESSAGE
                                              send one whole turn for this goal
       crowbar-agent project PROJECT --stop-goal GOAL --expect REV
                                              stop this goal and its attached work
       crowbar-agent project PROJECT --resume-goal GOAL --expect REV
                                              allow new work without repeating earlier actions
       crowbar-agent project PROJECT --finish-goal GOAL --expect REV
       crowbar-agent project PROJECT --reopen-goal GOAL --expect REV
                     [--key 32HEX]            retry a goal change with the same key
       crowbar-agent notes PROJECT [--search WORDS] [--kind KIND]
                                              print a project's notes as Markdown
       crowbar-agent notes PROJECT add KIND [--source S] TEXT
       crowbar-agent notes PROJECT edit NOTE --expect REV [--kind KIND]
                     [--source S|--no-source] [TEXT]
       crowbar-agent notes PROJECT forget NOTE --expect REV
                                              keep, correct or forget a note
       crowbar-agent copies PROJECT [--folder DIR]
                                              show folders, copies, disk use and unique work
       crowbar-agent integrate PROJECT COPY [COPY]... [--for-goal GOAL --expect N]
                     [--keep CHANGE]... [--apply PREVIEW]
                                              compare copies, preview or apply the selection
       crowbar-agent integrations PROJECT [--before POINT]
                                              list saved results and recovery points
       crowbar-agent integration PROJECT POINT [--recover PREVIEW]
                                              review the result or put those files back
       crowbar-agent integration PROJECT POINT [--for-goal GOAL --expect N]
                     --check SCRIPT --revision REV
                                              run a saved check in the destination
       crowbar-agent remove-copy PROJECT COPY
       crowbar-agent remove-copy --group GROUP
                                              review and confirm removal of finished copies
       crowbar-agent files-before THREAD TURN [--file PATH [--line LINE]]
       crowbar-agent files-before PARENT --task TASK|--group GROUP
       crowbar-agent files-before THREAD --all-turns
                     [--undo RESTORE] [--restore PREVIEW]
                                              preview an undo or put back the files shown
                     [--include FILE]...      also put back an uncertain file for a single turn
       crowbar-agent launch PROJECT|--no-project [--folder DIR]
                     [--copy current|last-commit|remote-default|branch=NAME|commit=SHA|before=THREAD:TURN|none]
                     [--exclude PATH]... [--branch NAME] [--use-copy ID]
                     [--harness ID] [--model M]
                     [--effort E] [--switch NAME=on|off]... [--mode MODE]
                     [--title TITLE] [--key KEY] [MESSAGE]
                                              start independent work by name or ID and print its link
       crowbar-agent --archive ID             hide a thread, keeping its record
       crowbar-agent --delete ID              delete a stopped thread and its session
       crowbar-agent --resume ID [--harness H]
                                              go on with a thread, optionally moving it to harness H
       crowbar-agent --resume ID [--harness H] [--model M] [--delegate TARGET] \"<request>\"
                                              one more turn of it, and out
       crowbar-agent --delegate TARGET \"<request>\"
                                              name one delegation target for this message
       crowbar-agent --resume ID [--harness H] --model M
                                              set a thread's Model, or move it to harness H
       crowbar-agent --model M \"<request>\"    start a thread with Model M
       crowbar-agent --resume ID --effort E   set a thread's effort
       crowbar-agent --resume ID --switch NAME=on|off
                                              turn a switch of a thread's Model on or off
       crowbar-agent --resume ID --mode MODE  set a thread's mode
       crowbar-agent --mode MODE \"<request>\"  start a thread in a mode
       crowbar-agent --resume ID --answer R A answer a thread's request R with A
       crowbar-agent --resume ID --unqueue Q  take back message Q that waits in a thread
       crowbar-agent --resume ID (--project N [--place DIR] | --path DIR)
                                              make a thread a project in ~/Projects/N or DIR
       crowbar-agent --stop ID                stop a thread and its attached work
       crowbar-agent home --help              manage personal instructions, skills and their history
       crowbar-agent fleet --help             pair machines, browse or move threads and link projects
       crowbar-agent harnesses                list harness instances and their state
       crowbar-agent harnesses check [ID]     re-check harness instance state
       crowbar-agent harnesses add ID KIND PROGRAM [--name N] [--accent #RRGGBB]
                     [--config-dir DIR] [--arg A]... [--env K=V]... [--off]
       crowbar-agent harnesses set ID [--name N] [--accent #RRGGBB] [--on|--off]
                     [--program P] [--config-dir DIR|--clear-config-dir]
                     [--arg A]... [--env K=V]... [--unset-env K]...
       crowbar-agent harnesses remove ID      remove a custom harness instance
       crowbar-agent harnesses reset ID       reset a built-in harness instance
       crowbar-agent modes [--harness ID]     list access choices for this folder
       crowbar-agent models [--harness ID]    list the Models a harness offers
       crowbar-agent tasks THREAD             show delegated work for a thread
       crowbar-agent retry THREAD             send an unanswered message again
                     [--at-reset]             send once when the account resets
                     [--harness ID [--model M]] confirm a move and send there
       crowbar-agent subagent THREAD ID       follow one subagent, type a message or /stop
       crowbar-agent stop-subagent THREAD ID RUN  ask one subagent to stop
       crowbar-agent steer-subagent THREAD ID RUN MESSAGE  write to one working subagent
       crowbar-agent stop-command THREAD ACT  stop one background command or server
       crowbar-agent withdraw-task THREAD TASK  stop one task before it starts
       crowbar-agent pause-group THREAD GROUP pause new starts and hold requests and results
       crowbar-agent resume-group THREAD GROUP
                                              let the group continue after access checks
       crowbar-agent stop-group THREAD GROUP  stop one task group and its pending return
       crowbar-agent recover THREAD --task TASK
                                              resume one unsent assignment
       crowbar-agent recover THREAD --remaining GROUP
                                              resume only unsent assignments in a group
       crowbar-agent recover THREAD --send-again TASK
                                              confirm repeating a possibly sent prompt
       crowbar-agent recover THREAD --return GROUP
                                              report saved work and close the group
       crowbar-agent promote THREAD           make a child or Side independent
       crowbar-agent targets THREAD [--harness ID]
                                              show who can take a task and the access
                                              each would have
       crowbar-agent delegate THREAD TURN --harness ID --model MODEL --effort LEVEL
                     [--key KEY] [--role NAME] [--purpose TEXT] [--access ACCESS] [--child ID [--messages on|off]]
                     [--copy current|last-commit|remote-default|branch=NAME|commit=SHA|before=THREAD:TURN|none|system]
                     [--exclude PATH]... [--branch NAME] [--compare-with COMMIT]
                     [--context TEXT] [--file PATH]... [--done-when TEXT]
                     [--stop-when TEXT] [--deadline UTC] BRIEF
                                              give a task to another thread
       crowbar-agent alternatives THREAD TURN --harness ID --model MODEL --effort LEVEL
                     [--key KEY] [--copy FROM] [--exclude PATH]... BRIEF BRIEF [BRIEF]
                                              try two or three versions in separate copies
       crowbar-agent versions THREAD GROUP [--review DIGEST (--choose TASK ... | --clear)]
                                              compare versions or save your choice
       ACCESS is parent, files-only, commands or commands-with-scratch
       crowbar-agent efforts [--harness ID] M list the effort levels of Model M
       crowbar-agent switches [--harness ID] M
                                              list the switches of Model M and what they cost
       crowbar-agent commands [--harness ID | --resume ID]  list commands and skills
       crowbar-agent waits                    list what the threads wait on
       crowbar-agent end-wait W               end wait W
       crowbar-agent free-models [--harness ID] [on|off]
                                              show or switch OpenCode's free hosted Models
       crowbar-agent default-mode [auto|ask-first|full-access]
                                              show or set the mode new threads start in
                                              OpenCode has no Auto and starts in Full access
       crowbar-agent default-start [--harness ID] [--model M] [--effort E]
                     [--switch NAME=on|off]... [--mode MODE] [--clear]
                                              show or set how new threads start
       crowbar-agent login [--harness ID]     sign in to a harness instance
       crowbar-agent capability-status [--json]    show specialized capability status
       crowbar-agent generate-image [--reference PATH]... [--aspect-ratio R]
                     [--size S] [--output PATH] [--provider ID | --harness ID]
                     [--model M] [--json] \"<prompt>\"
                                              generate or edit an image directly
       crowbar-agent status                   Lever's status and available harnesses

Use the mode ID shown by `crowbar-agent modes` for the selected harness.
A command of the harness's is sent as a request that begins
with / and its name. Ctrl-C stops the turn the Agent is working on. Ctrl-D
leaves.";

#[derive(Debug, PartialEq)]
pub(crate) enum Command {
    Fleet(crate::fleet::Action),
    FleetHelp,
    Talk {
        resumed: Option<String>,
        instance: Option<String>,
        model: Option<String>,
        mode: Option<String>,
    },
    Once {
        resumed: Option<String>,
        instance: Option<String>,
        model: Option<String>,
        mode: Option<String>,
        delegate: Option<String>,
        message: String,
    },
    SetModel {
        thread: String,
        instance: Option<String>,
        model: String,
    },
    SetMode {
        thread: String,
        mode: String,
    },
    SetEffort {
        thread: String,
        effort: String,
    },
    Answer {
        thread: String,
        request: String,
        answer: String,
    },
    Unqueue {
        thread: String,
        queued: String,
    },
    MakeProject {
        thread: String,
        name: Option<String>,
        place: Option<String>,
        path: Option<String>,
    },
    DefaultMode {
        mode: Option<String>,
    },
    DefaultStart {
        update: Option<NewThreadStart>,
    },
    Home {
        request: crowbar_protocol::lever::AgentHomeRequest,
        json: bool,
    },
    HomeHelp,
    HomeProjects,
    Harnesses,
    HarnessesCheck {
        instance: Option<String>,
    },
    HarnessesAdd(AddHarnessArgs),
    HarnessesSet(SetHarnessArgs),
    HarnessesRemove {
        id: String,
    },
    HarnessesReset {
        id: String,
    },
    List,
    Activity(crowbar_protocol::lever::ActivityAction),
    Decisions,
    Projects,
    Notes(crate::notes::NoteCommand),
    Launch(LaunchThread),
    Project(LaunchThread),
    Goals(crate::talk::project::goals::GoalCommand),
    Copies(CheckWorkFolder),
    RemoveCopy(ReviewCopies),
    Versions(VersionsRequest),
    Integrate(crowbar_protocol::lever::IntegrateCopies),
    FilesBefore(PreviewRecoveryPoint),
    RestoreFiles(RestoreRecoveryPoint),
    Lifecycle {
        op: String,
        thread: String,
    },
    Stop {
        thread: String,
    },
    Subagent {
        thread: String,
        id: String,
    },
    ControlSubagent {
        thread: String,
        id: String,
        run: u64,
        text: Option<String>,
    },
    StopRunning {
        thread: String,
        act: String,
    },
    WithdrawTask {
        thread: String,
        task: String,
    },
    StopGroup {
        thread: String,
        group: String,
    },
    GroupActivity {
        thread: String,
        group: String,
        action: GroupAction,
    },
    Modes {
        instance: Option<String>,
    },
    Models {
        instance: Option<String>,
    },
    Retry {
        thread: String,
        choice: RetryChoice,
    },
    Tasks {
        thread: String,
    },
    Recover {
        thread: String,
        group: Option<String>,
        action: RecoveryAction,
    },
    Promote {
        thread: String,
    },
    Delegate(DelegateRequest),
    Targets {
        thread: String,
        instance: Option<String>,
    },
    SetSwitch {
        thread: String,
        switch: String,
        on: bool,
    },
    Switches {
        instance: Option<String>,
        model: String,
    },
    Efforts {
        instance: Option<String>,
        model: String,
    },
    Commands {
        thread: Option<String>,
        instance: Option<String>,
    },
    Waits,
    EndWait {
        wait: String,
    },
    FreeModels {
        instance: Option<String>,
        enabled: Option<bool>,
    },
    Login {
        instance: Option<String>,
    },
    CapabilityStatus {
        json: bool,
    },
    GenerateImage(GenerateImageArgs),
    Status,
    Help,
    Version,
}

fn parse_kind(raw: &str) -> Result<HarnessKind, String> {
    HarnessKind::from_word(raw).ok_or_else(|| {
        let kinds = HarnessKind::ALL.map(HarnessKind::as_str).join(", ");
        format!("unknown harness kind `{raw}` (use {kinds})")
    })
}

fn parse_harnesses_subcommand(args: &[String]) -> Result<Command, String> {
    match args.first().map(String::as_str) {
        None => Ok(Command::Harnesses),
        Some("check") => match args.len() {
            1 => Ok(Command::HarnessesCheck { instance: None }),
            2 if !args[1].trim().is_empty() && !args[1].starts_with('-') => Ok(Command::HarnessesCheck {
                instance: Some(args[1].clone()),
            }),
            _ => Err("harnesses check takes at most one instance ID".to_string()),
        },
        Some("remove") => {
            if args.len() == 2 && !args[1].trim().is_empty() && !args[1].starts_with('-') {
                Ok(Command::HarnessesRemove { id: args[1].clone() })
            } else {
                Err("harnesses remove needs exactly one instance ID".to_string())
            }
        }
        Some("reset") => {
            if args.len() == 2 && !args[1].trim().is_empty() && !args[1].starts_with('-') {
                Ok(Command::HarnessesReset { id: args[1].clone() })
            } else {
                Err("harnesses reset needs exactly one instance ID".to_string())
            }
        }
        Some("add") => {
            if args.len() < 4 {
                return Err("harnesses add needs ID KIND PROGRAM".to_string());
            }
            let id = args[1].clone();
            let kind = parse_kind(&args[2])?;
            let program = args[3].clone();
            if id.trim().is_empty() || program.trim().is_empty() {
                return Err("harnesses add needs non-empty ID and PROGRAM".to_string());
            }
            let mut name = None;
            let mut accent = None;
            let mut config_dir = None;
            let mut h_args = Vec::new();
            let mut env = BTreeMap::new();
            let mut enabled = true;
            let mut iter = args[4..].iter();
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--name" => {
                        let v = iter.next().ok_or("--name needs a value")?;
                        name = Some(v.clone());
                    }
                    "--accent" => {
                        let v = iter.next().ok_or("--accent needs a color like #8a7a6a")?;
                        accent = Some(v.clone());
                    }
                    "--config-dir" => {
                        let v = iter.next().ok_or("--config-dir needs a directory path")?;
                        config_dir = Some(v.clone());
                    }
                    "--arg" => {
                        let v = iter.next().ok_or("--arg needs a value")?;
                        h_args.push(v.clone());
                    }
                    "--env" => {
                        let v = iter.next().ok_or("--env needs KEY=VALUE")?;
                        let (k, val) = v.split_once('=').ok_or("--env needs KEY=VALUE")?;
                        if k.is_empty() {
                            return Err("--env needs a non-empty variable name".to_string());
                        }
                        env.insert(k.to_string(), val.to_string());
                    }
                    "--off" => enabled = false,
                    "--on" => enabled = true,
                    other => return Err(format!("unknown option `{other}` for harnesses add")),
                }
            }
            Ok(Command::HarnessesAdd(AddHarnessArgs {
                id,
                kind,
                program,
                name,
                accent,
                config_dir,
                args: h_args,
                env,
                enabled,
            }))
        }
        Some("set") => {
            if args.len() < 3 {
                return Err("harnesses set needs an instance ID and at least one option".to_string());
            }
            let id = args[1].clone();
            if id.trim().is_empty() || id.starts_with('-') {
                return Err("harnesses set needs an instance ID".to_string());
            }
            let mut name = None;
            let mut accent = None;
            let mut enabled = None;
            let mut program = None;
            let mut config_dir = None;
            let mut h_args: Option<Vec<String>> = None;
            let mut env_set = BTreeMap::new();
            let mut env_unset = Vec::new();
            let mut iter = args[2..].iter();
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--name" => name = Some(iter.next().ok_or("--name needs a value")?.clone()),
                    "--accent" => accent = Some(iter.next().ok_or("--accent needs a color")?.clone()),
                    "--on" => enabled = Some(true),
                    "--off" => enabled = Some(false),
                    "--program" => program = Some(iter.next().ok_or("--program needs a path")?.clone()),
                    "--config-dir" => {
                        config_dir = Some(Some(iter.next().ok_or("--config-dir needs a path")?.clone()));
                    }
                    "--clear-config-dir" => config_dir = Some(None),
                    "--arg" => {
                        let v = iter.next().ok_or("--arg needs a value")?.clone();
                        h_args.get_or_insert_with(Vec::new).push(v);
                    }
                    "--env" => {
                        let v = iter.next().ok_or("--env needs KEY=VALUE")?;
                        let (k, val) = v.split_once('=').ok_or("--env needs KEY=VALUE")?;
                        if k.is_empty() {
                            return Err("--env needs a non-empty variable name".to_string());
                        }
                        env_set.insert(k.to_string(), val.to_string());
                    }
                    "--unset-env" => {
                        let k = iter.next().ok_or("--unset-env needs a variable name")?;
                        env_unset.push(k.clone());
                    }
                    other => return Err(format!("unknown option `{other}` for harnesses set")),
                }
            }
            Ok(Command::HarnessesSet(SetHarnessArgs {
                id,
                name,
                accent,
                enabled,
                program,
                config_dir,
                args: h_args,
                env_set,
                env_unset,
            }))
        }
        Some(other) => Err(format!("unknown harnesses subcommand `{other}`")),
    }
}

fn parse_default_start(args: &[String]) -> Result<Command, String> {
    if args.is_empty() {
        return Ok(Command::DefaultStart { update: None });
    }
    let mut start = NewThreadStart::default();
    let mut clear = false;
    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--clear" => clear = true,
            "--harness" => {
                let v = iter.next().ok_or("--harness needs an instance ID")?;
                start.instance = Some(v.clone());
            }
            "--model" => {
                let v = iter.next().ok_or("--model needs a Model ID")?;
                start.model = Some(v.clone());
            }
            "--effort" => {
                let v = iter.next().ok_or("--effort needs an effort level")?;
                start.effort = Some(v.clone());
            }
            "--switch" => {
                let (switch, on) = parse_switch(iter.next())?;
                if start.switches.insert(switch.clone(), on).is_some() {
                    return Err(format!("the switch {switch} is given twice"));
                }
            }
            "--mode" => {
                let v = iter.next().ok_or("--mode needs an ID from `crowbar-agent modes`")?;
                start.mode = Some(v.clone());
            }
            other => return Err(format!("unknown option `{other}` for default-start")),
        }
    }
    if clear && !start.is_empty() {
        return Err("--clear cannot be combined with other default-start options".to_string());
    }
    Ok(Command::DefaultStart {
        update: Some(if clear { NewThreadStart::default() } else { start }),
    })
}

fn parse_switch(value: Option<&String>) -> Result<(String, bool), String> {
    value
        .and_then(|value| value.split_once('='))
        .filter(|(name, _)| !name.trim().is_empty() && !name.contains(char::is_control))
        .and_then(|(name, state)| match state {
            "on" => Some((name.to_string(), true)),
            "off" => Some((name.to_string(), false)),
            _ => None,
        })
        .ok_or_else(|| "--switch needs NAME=on or NAME=off, as `crowbar-agent switches` shows them".to_string())
}

#[derive(Default)]
struct PlaceOptions {
    copy: Option<String>,
    exclude: Vec<String>,
    branch: Option<String>,
    compare_with: Option<String>,
    existing: Option<String>,
}

fn copy_start(text: &str) -> Result<CopyStart, String> {
    match (text, text.split_once('=')) {
        ("current", _) => Ok(CopyStart::Current),
        ("last-commit", _) => Ok(CopyStart::Revision("HEAD".into())),
        ("remote-default", _) => Ok(CopyStart::RemoteDefault),
        (_, Some(("before", value))) => {
            let point = value.split_once(':').and_then(|(thread, turn)| {
                if turn.starts_with('0') || !turn.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                Some(RecoveryStart { thread: thread.to_owned(), turn: turn.parse().ok()? })
            });
            point.filter(RecoveryStart::valid).map(CopyStart::RecoveryPoint)
                .ok_or_else(|| "Use --copy before=THREAD:TURN with a thread ID and a positive turn number.".into())
        }
        (_, Some(("branch", name))) if !name.is_empty() => Ok(CopyStart::Branch(name.into())),
        (_, Some(("commit", id))) if !id.is_empty() => Ok(CopyStart::Revision(id.into())),
        _ => Err(
            "--copy takes current, last-commit, remote-default, branch=NAME, commit=SHA, before=THREAD:TURN, or none for the project's folder"
                .into(),
        ),
    }
}

impl PlaceOptions {
    fn workspace(self) -> Result<Option<LaunchWorkspace>, String> {
        let whole_id = |id: &String| id.len() == 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit());
        if self.compare_with.as_ref().is_some_and(|id| !whole_id(id)) {
            return Err(
                "--compare-with takes a full commit ID, such as the one git merge-base main HEAD prints.".into(),
            );
        }
        if self.compare_with.is_some() && self.copy.as_deref().is_some_and(|start| start.starts_with("before=")) {
            return Err("Leave out --compare-with when starting from a recovery point.".into());
        }
        let copy_options = !self.exclude.is_empty() || self.branch.is_some();
        match (self.existing, self.copy.as_deref()) {
            (Some(_), Some(_)) => Err("Use --copy for a new copy or --use-copy for one that is there.".into()),
            (Some(_), None) if copy_options => Err("--use-copy already names the folder and its files.".into()),
            (Some(id), None) => Ok(Some(LaunchWorkspace::ExistingCopy {
                id: Some(id),
                path: None,
            })),
            (None, Some(start)) if start != "none" => Ok(Some(LaunchWorkspace::Copy(Box::new(LaunchCopy {
                start: Some(copy_start(start)?),
                branch: self.branch,
                exclude: self.exclude,
                compare_with: self.compare_with,
                ..Default::default()
            })))),
            (None, _) if copy_options => Err("--exclude and --branch go with --copy.".into()),
            (None, _) if self.compare_with.is_some() => Err("--compare-with goes with --copy.".into()),
            (None, None) => Ok(None),
            (None, Some(_)) => Ok(Some(LaunchWorkspace::Root { folder: None })),
        }
    }
}

fn parse_copies(args: &[String]) -> Result<Command, String> {
    let named = |text: &str| !text.trim().is_empty() && !text.starts_with('-') && !text.contains(char::is_control);
    let (project, folder) = match args {
        [project] => (project, None),
        [project, flag, folder] if flag == "--folder" && named(folder) => (project, Some(folder.clone())),
        _ => return Err("Use copies PROJECT [--folder DIR].".into()),
    };
    if !named(project) {
        return Err("Use copies PROJECT [--folder DIR].".into());
    }
    Ok(Command::Copies(CheckWorkFolder {
        project: project.clone(),
        folder,
        request_id: None,
    }))
}

fn parse_remove_copy(args: &[String]) -> Result<Command, String> {
    let named = |s: &str| !s.trim().is_empty() && !s.starts_with('-') && !s.contains(char::is_control);
    let target = match args {
        [flag, group] if flag == "--group" && named(group) => ReviewCopies::Group { group: group.clone() },
        [project, id] if named(project) && named(id) => ReviewCopies::Copy {
            project: project.clone(),
            id: id.clone(),
        },
        _ => return Err("Use remove-copy PROJECT COPY or remove-copy --group GROUP.".into()),
    };
    Ok(Command::RemoveCopy(target))
}

fn parse_files_before(args: &[String]) -> Result<Command, String> {
    let usage = || {
        "Choose THREAD TURN [--file PATH [--line LINE]], PARENT --task TASK, PARENT --group GROUP or THREAD --all-turns. Add --undo RESTORE to review an earlier undo, or --restore PREVIEW to confirm.".to_owned()
    };
    let [thread, choice, rest @ ..] = args else {
        return Err(usage());
    };
    let id = |name: &str| !name.trim().is_empty() && !name.starts_with('-') && !name.contains(char::is_control);
    if !id(thread) {
        return Err(usage());
    }
    let (turn, scope, options) = match (choice.as_str(), rest) {
        ("--all-turns", _) => (0, RecoveryScope::Thread, rest),
        ("--group", [group, rest @ ..]) if id(group) => (0, RecoveryScope::Group { group: group.clone() }, rest),
        ("--task", [task, rest @ ..]) if id(task) => (0, RecoveryScope::Task { task: task.clone() }, rest),
        (turn, _) => {
            let turn = turn
                .parse::<u64>()
                .ok()
                .filter(|turn| *turn > 0 && *turn <= i64::MAX as u64)
                .ok_or_else(usage)?;
            if let [file, path, options @ ..] = rest
                && file == "--file"
                && !path.is_empty()
            {
                let (line, options) = match options {
                    [flag, value, tail @ ..] if flag == "--line" => (
                        Some(value.parse().ok().filter(|line| *line > 0).ok_or_else(usage)?),
                        tail,
                    ),
                    _ => (None, options),
                };
                (
                    turn,
                    RecoveryScope::Change {
                        path: path.clone(),
                        line,
                    },
                    options,
                )
            } else {
                (turn, RecoveryScope::Turn, rest)
            }
        }
    };
    if options.len() % 2 != 0 {
        return Err(usage());
    }
    let (mut undo, mut digest, mut include) = (None, None, Vec::new());
    for option in options.chunks(2) {
        let value = option[1].clone();
        match option[0].as_str() {
            "--undo" if undo.is_none() && id(&value) => undo = Some(value),
            "--restore" if digest.is_none() && id(&value) => digest = Some(value),
            "--include" if matches!(scope, RecoveryScope::Turn) && !value.is_empty() => include.push(value),
            _ => return Err(usage()),
        }
    }
    let thread = thread.clone();
    match digest {
        Some(digest) => Ok(Command::RestoreFiles(RestoreRecoveryPoint {
            scope,
            thread,
            turn,
            restore: undo,
            digest,
            include,
        })),
        None if include.is_empty() => Ok(Command::FilesBefore(PreviewRecoveryPoint {
            scope,
            thread,
            turn,
            restore: undo,
        })),
        None => Err("--include goes with --restore.".into()),
    }
}

fn parse_launch(args: &[String], conversation: bool) -> Result<Command, String> {
    let usage = if conversation {
        "Use project PROJECT [--folder DIR] [--copy FROM | --use-copy ID] [--harness ID] [--model M] [--effort E] [--switch NAME=on|off]... [--mode MODE] [--key KEY] [MESSAGE]."
    } else {
        "Use launch PROJECT|--no-project [--folder DIR] [--copy FROM] [--exclude PATH]... [--branch NAME] [--use-copy ID] [--harness ID] [--model M] [--effort E] [--switch NAME=on|off]... [--mode MODE] [--title TITLE] [--key KEY] [MESSAGE]."
    };
    let Some((destination, mut rest)) = args.split_first() else {
        return Err(usage.into());
    };
    let valid = |text: &str| !text.trim().is_empty() && !text.starts_with('-') && !text.contains(char::is_control);
    let mut switches = Switches::new();
    let mut launch = LaunchThread::default();
    let mut place = PlaceOptions::default();
    match destination.as_str() {
        "--no-project" if !conversation => launch.plain_talk = true,
        name if valid(name) => launch.project = Some(name.to_owned()),
        _ => return Err(usage.into()),
    }
    if conversation && let Some(goals) = crate::talk::project::goals::parse(destination, rest)? {
        return Ok(Command::Goals(goals));
    }
    while let [flag, value, tail @ ..] = rest {
        if flag == "--" {
            break;
        }
        if flag == "--switch" {
            let (switch, on) = parse_switch(Some(value))?;
            if switches.insert(switch, on).is_some() {
                return Err(usage.into());
            }
            rest = tail;
            continue;
        }
        if flag == "--exclude" && valid(value) {
            place.exclude.push(value.clone());
            rest = tail;
            continue;
        }
        let choice = match flag.as_str() {
            "--folder" => &mut launch.cwd,
            "--copy" => &mut place.copy,
            "--branch" => &mut place.branch,
            "--use-copy" => &mut place.existing,
            "--harness" => &mut launch.instance,
            "--model" => &mut launch.model,
            "--effort" => &mut launch.effort,
            "--mode" => &mut launch.mode,
            "--title" if !conversation => &mut launch.title,
            "--key" if value.len() <= 128 => &mut launch.request_id,
            _ => return Err(usage.into()),
        };
        if !valid(value) || choice.is_some() {
            return Err(usage.into());
        }
        *choice = Some(value.clone());
        rest = tail;
    }
    launch.switches = Some(switches);
    launch.workspace = place.workspace()?;
    if launch.cwd.is_some() && matches!(launch.workspace, Some(LaunchWorkspace::ExistingCopy { .. })) {
        return Err("--use-copy already names the folder and its files.".into());
    }
    if launch.plain_talk && (launch.workspace.is_some() || launch.cwd.is_some()) {
        return Err("Choose a project to pick a folder or a copy.".into());
    }
    launch.message = match rest {
        [] => None,
        [message] if !message.starts_with('-') && !message.trim().is_empty() => Some(message.clone()),
        [end, message] if end == "--" && !message.trim().is_empty() => Some(message.clone()),
        _ => return Err(usage.into()),
    };
    Ok(if conversation {
        Command::Project(launch)
    } else {
        Command::Launch(launch)
    })
}

fn parse_versions(args: &[String]) -> Result<Command, String> {
    let usage = "Use versions THREAD GROUP to compare. To save a choice, add --review DIGEST and --choose TASK for each version, or --clear.";
    let valid =
        |s: &str| !s.trim().is_empty() && s.len() <= 128 && !s.starts_with('-') && !s.contains(char::is_control);
    let [thread, group, options @ ..] = args else {
        return Err(usage.into());
    };
    if !valid(thread) || !valid(group) {
        return Err(usage.into());
    }
    let mut request = VersionsRequest {
        thread: thread.clone(),
        group: group.clone(),
        review: None,
        selected: None,
    };
    if !options.is_empty() {
        let [flag, review, rest @ ..] = options else {
            return Err(usage.into());
        };
        if flag != "--review" || review.len() != 64 || !review.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(usage.into());
        }
        let mut chosen = Vec::new();
        if !matches!(rest, [clear] if clear == "--clear") {
            let mut remaining = rest;
            while let [flag, task, tail @ ..] = remaining {
                if flag != "--choose" || !valid(task) || chosen.contains(task) {
                    return Err(usage.into());
                }
                chosen.push(task.clone());
                remaining = tail;
            }
            if !remaining.is_empty() || !(1..=crowbar_protocol::lever::MAX_ACTIVE_DELEGATES).contains(&chosen.len()) {
                return Err(usage.into());
            }
        }
        request.review = Some(review.clone());
        request.selected = Some(chosen);
    }
    Ok(Command::Versions(request))
}

fn parse_delegate(args: &[String], alternatives: bool) -> Result<Command, String> {
    let usage = if alternatives {
        "Use alternatives THREAD TURN --harness ID --model MODEL --effort LEVEL [--key KEY] [--copy FROM] [--exclude PATH]... BRIEF BRIEF [BRIEF]."
    } else {
        "Use delegate THREAD TURN --harness ID --model MODEL --effort LEVEL [--key KEY] [--role NAME] [--purpose TEXT] [--access ACCESS] [--child ID [--messages on|off]] [--copy FROM|system] [--exclude PATH]... [--branch NAME] [--compare-with COMMIT] [--context TEXT] [--file PATH]... [--done-when TEXT] [--stop-when TEXT] [--deadline UTC] BRIEF."
    };
    let [thread, turn, rest @ ..] = args else {
        return Err(usage.into());
    };
    let options_end = rest
        .as_chunks::<2>()
        .0
        .iter()
        .take_while(|pair| pair[0].starts_with("--"))
        .count()
        * 2;
    let (options, briefs) = rest.split_at(options_end);
    let Some(turn) = turn.parse::<u64>().ok().filter(|n| (1..=i64::MAX as u64).contains(n)) else {
        return Err(usage.into());
    };
    let valid = |text: &str| !text.trim().is_empty() && !text.starts_with('-') && !text.contains(char::is_control);
    let text = |value: &str, max: usize| !value.trim().is_empty() && value.len() <= max;
    let count = if alternatives {
        2..=crowbar_protocol::lever::MAX_ACTIVE_DELEGATES
    } else {
        1..=1
    };
    if !valid(thread)
        || !count.contains(&briefs.len())
        || briefs
            .iter()
            .any(|brief| !text(brief, MAX_ASSIGNMENT_BYTES) || brief.starts_with("--"))
    {
        return Err(usage.into());
    }
    let mut access = None;
    let mut files = Vec::new();
    let mut exclude = Vec::new();
    let mut values = BTreeMap::new();
    let mut rest = options;
    while let [name, value, tail @ ..] = rest {
        rest = tail;
        if name == "--file" && valid(value) {
            files.push(value.clone());
            continue;
        }
        if name == "--exclude" && valid(value) {
            exclude.push(value.clone());
            continue;
        }
        if name == "--access" && access.is_none() {
            access = DelegateAccess::parse(value);
            if access.is_none() {
                return Err("--access takes parent, files-only, commands or commands-with-scratch.".into());
            }
            continue;
        }
        let allowed = match name.as_str() {
            "--harness" | "--model" | "--effort" | "--key" | "--purpose" | "--child" | "--copy" | "--branch"
            | "--compare-with" | "--role" => valid(value),
            "--messages" => matches!(value.as_str(), "on" | "off"),
            "--context" => text(value, MAX_ASSIGNMENT_BYTES),
            "--deadline" => valid(value) && value.len() == 20 && value.ends_with('Z'),
            "--done-when" | "--stop-when" => text(value, MAX_CONDITION_BYTES),
            _ => false,
        };
        if !allowed || values.insert(name.as_str(), value.clone()).is_some() {
            return Err(usage.into());
        }
    }
    if !rest.is_empty() {
        return Err(usage.into());
    }
    let place = PlaceOptions {
        copy: values.remove("--copy"),
        exclude,
        branch: values.remove("--branch"),
        compare_with: values.remove("--compare-with"),
        existing: None,
    };
    if alternatives && place.branch.is_some() {
        return Err("Leave out --branch. Each alternative gets its own branch.".into());
    }
    let mut workspace = if place.copy.as_deref() == Some("system") {
        if alternatives
            || !files.is_empty()
            || !place.exclude.is_empty()
            || place.branch.is_some()
            || place.compare_with.is_some()
        {
            return Err("Use --copy system for one fresh delegate without project files or branch options.".into());
        }
        Some(LaunchWorkspace::SystemCopy {})
    } else {
        place.workspace()?
    };
    if alternatives {
        if values.contains_key("--child")
            || access.is_some_and(DelegateAccess::limited)
            || matches!(workspace, Some(LaunchWorkspace::Root { .. }))
        {
            return Err("Alternatives need fresh threads with writable copies.".into());
        }
        workspace.get_or_insert_with(|| LaunchWorkspace::Copy(Box::default()));
    }
    if values.contains_key("--child")
        && workspace
            .as_ref()
            .is_some_and(|place| place.update_revision().is_none())
    {
        return Err("A child stays in the folder it works in. Leave out --copy, or use --copy commit=SHA with a full commit ID to update its copy.".into());
    }
    if matches!(
        workspace,
        Some(LaunchWorkspace::Copy(_) | LaunchWorkspace::SystemCopy {})
    ) && access.is_some_and(DelegateAccess::limited)
    {
        return Err("This asks for a copy and for read-only access. Leave out --copy or --access.".into());
    }
    let messages = values.remove("--messages");
    if messages.is_some()
        && (!values.contains_key("--child")
            || !values.contains_key("--role")
            || !access.is_some_and(DelegateAccess::limited))
    {
        return Err(
            "Use --messages only when returning to a read-only teammate with --role, --child and --access.".into(),
        );
    }
    let mut assignment = Assignment {
        role: values.remove("--role"),
        instance: values.remove("--harness").ok_or(usage)?,
        model: values.remove("--model").ok_or(usage)?,
        effort: values.remove("--effort").ok_or(usage)?,
        purpose: values.remove("--purpose"),
        brief: String::new(),
        access,
        continue_child: values.remove("--child"),
        context: values.remove("--context"),
        files,
        done_when: values.remove("--done-when"),
        stop_when: values.remove("--stop-when"),
        deadline: values.remove("--deadline"),
        after: Vec::new(),
        workspace,
    };
    let purpose = if alternatives { assignment.purpose.take() } else { None };
    let assignments = briefs
        .iter()
        .enumerate()
        .map(|(i, brief)| {
            let mut choice = assignment.clone();
            choice.brief.clone_from(brief);
            if alternatives {
                choice.purpose = Some(format!("Version {}", i + 1));
            }
            choice
        })
        .collect();
    Ok(Command::Delegate(DelegateRequest {
        team: None,
        thread: thread.clone(),
        turn,
        key: values.remove("--key").unwrap_or_default(),
        purpose,
        messages: messages.as_deref() == Some("on"),
        earlier_turns: false,
        alternatives,
        report: if alternatives {
            TaskReport::Group
        } else {
            TaskReport::Each
        },
        assignments,
    }))
}

fn parse_generate_image(args: &[String]) -> Result<Command, String> {
    let mut reference_images = Vec::new();
    let mut aspect_ratio = None;
    let mut size = None;
    let mut output_path = None;
    let mut provider = None;
    let mut harness = None;
    let mut model = None;
    let mut json = false;
    let mut prompt_words = Vec::new();
    let mut rest_are_prompt = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if rest_are_prompt {
            prompt_words.push(arg.clone());
            continue;
        }
        match arg.as_str() {
            "--" => rest_are_prompt = true,
            "--reference" | "--aspect-ratio" | "--size" | "--output" | "--provider" | "--harness" | "--model" => {
                let value = iter
                    .next()
                    .filter(|v| !v.trim().is_empty() && !v.starts_with("--"))
                    .ok_or_else(|| format!("{arg} needs a value"))?;
                let slot = match arg.as_str() {
                    "--reference" => {
                        reference_images.push(value.clone());
                        continue;
                    }
                    "--aspect-ratio" => &mut aspect_ratio,
                    "--size" => &mut size,
                    "--output" => &mut output_path,
                    "--provider" => &mut provider,
                    "--harness" => &mut harness,
                    _ => &mut model,
                };
                if slot.replace(value.clone()).is_some() {
                    return Err(format!("Specify {arg} only once."));
                }
            }
            "--json" => json = true,
            other if other.starts_with('-') => return Err(format!("unknown option `{other}` for generate-image")),
            word => prompt_words.push(word.to_string()),
        }
    }
    if provider.is_some() && harness.is_some() {
        return Err("use either --provider or --harness, not both".to_string());
    }
    let prompt = prompt_words.join(" ");
    if prompt.trim().is_empty() {
        return Err("generate-image needs a prompt".to_string());
    }
    Ok(Command::GenerateImage(GenerateImageArgs {
        prompt,
        reference_images,
        aspect_ratio,
        size,
        output_path,
        provider,
        harness,
        model,
        json,
    }))
}

fn parse_home(args: &[String]) -> Result<Command, String> {
    use crowbar_protocol::lever::{
        AgentHomeRequest as Request, DefinitionContext, DefinitionPath, is_definition_revision, is_valid_instance_id,
    };

    let args: Vec<_> = args.iter().map(String::as_str).collect();
    if matches!(args.as_slice(), [] | ["help" | "-h" | "--help"]) {
        return Ok(Command::HomeHelp);
    }
    if args == ["projects"] {
        return Ok(Command::HomeProjects);
    }
    let (args, json) = match args.as_slice() {
        [args @ .., "--json"] => (args, true),
        args => (args, false),
    };
    let usage = "Check the action and arguments with crowbar-agent home --help.";
    let path = |raw: &str| DefinitionPath::try_from(raw.to_owned());
    let revision = |id: &str| {
        is_definition_revision(id)
            .then(|| id.to_owned())
            .ok_or("Use the full commit ID shown by crowbar-agent home read or history.")
    };
    let option = |args: &[&str], flag: &str| match args {
        [] => Ok(None),
        [key, id] if *key == flag => revision(id).map(Some),
        _ => Err(usage),
    };
    let request = match args {
        ["list"] => Request::List {},
        ["resolve", rest @ ..] => {
            let mut context = DefinitionContext::default();
            for pair in rest.chunks(2) {
                let [flag, value] = pair else {
                    return Err(usage.into());
                };
                let slot = match *flag {
                    "--machine" => &mut context.machine,
                    "--harness" => &mut context.harness,
                    "--project" => &mut context.project,
                    _ => return Err(usage.into()),
                };
                if !is_valid_instance_id(value) || slot.is_some() {
                    return Err("Give one ID per scope. Use letters, digits, hyphens and underscores.".into());
                }
                *slot = Some((*value).to_owned());
            }
            Request::Resolve { context }
        }
        ["read", raw, rest @ ..] => Request::Read {
            path: path(raw)?,
            at: option(rest, "--at")?,
        },
        ["edit", raw, rest @ ..] => Request::Edit {
            path: path(raw)?,
            expected: option(rest, "--expect")?,
            text: String::new(),
        },
        ["remove", raw, "--expect", id] => Request::Remove {
            path: path(raw)?,
            expected: revision(id)?,
        },
        ["history", raw, rest @ ..] => Request::History {
            path: path(raw)?,
            before: option(rest, "--before")?,
        },
        ["recover", raw, id, rest @ ..] => Request::Recover {
            path: path(raw)?,
            revision: revision(id)?,
            expected: option(rest, "--expect")?,
        },
        _ => return Err(usage.into()),
    };
    Ok(Command::Home { request, json })
}

/// Parses CLI arguments after argv[0]; subcommands apply only as the first word (quote or use `--` for message text).
pub(crate) fn command(args: &[String]) -> Result<Command, String> {
    if let Some(first) = args.first().map(String::as_str) {
        if matches!(first, "--archive" | "--delete") {
            return if args.len() == 2 && !args[1].trim().is_empty() && !args[1].starts_with('-') {
                Ok(Command::Lifecycle {
                    op: first.trim_start_matches('-').into(),
                    thread: args[1].clone(),
                })
            } else {
                Err(format!("{first} needs exactly one thread ID"))
            };
        }
        if first == "home" {
            return parse_home(&args[1..]);
        }
        if first == "fleet" {
            return match &args[1..] {
                [flag] if matches!(flag.as_str(), "--help" | "-h") => Ok(Command::FleetHelp),
                args => crate::fleet::parse(args).map(Command::Fleet),
            };
        }
        if first == "harnesses" {
            return parse_harnesses_subcommand(&args[1..]);
        }
        if first == "projects" {
            return if args.len() == 1 {
                Ok(Command::Projects)
            } else {
                Err("projects takes no arguments".into())
            };
        }
        if first == "notes" {
            return crate::notes::parse(&args[1..])
                .map(Command::Notes)
                .ok_or_else(|| crate::notes::USAGE.into());
        }
        if first == "files-before" {
            return parse_files_before(&args[1..]);
        }
        if matches!(first, "integrate" | "integrations" | "integration") {
            return crate::integration::parse(first, &args[1..])
                .map(Command::Integrate)
                .ok_or_else(|| "Choose copies or a saved recovery point. Check the integration arguments.".into());
        }
        if first == "remove-copy" {
            return parse_remove_copy(&args[1..]);
        }
        if first == "copies" {
            return parse_copies(&args[1..]);
        }
        if first == "launch" || first == "project" {
            return parse_launch(&args[1..], first == "project");
        }
        if matches!(first, "capabilities" | "capability-status") {
            return match &args[1..] {
                [] => Ok(Command::CapabilityStatus { json: false }),
                [flag] if flag == "--json" => Ok(Command::CapabilityStatus { json: true }),
                _ => Err(format!("{first} takes at most `--json`")),
            };
        }
        if first == "generate-image" {
            return parse_generate_image(&args[1..]);
        }
        if first == "default-start" {
            return parse_default_start(&args[1..]);
        }
        if first == "models" || first == "modes" {
            let instance = match args.len() {
                1 => None,
                3 if args[1] == "--harness" && !args[2].trim().is_empty() => Some(args[2].clone()),
                _ => return Err(format!("{first} takes at most `--harness ID`")),
            };
            return Ok(if first == "modes" {
                Command::Modes { instance }
            } else {
                Command::Models { instance }
            });
        }
        if first == "activity" {
            use crowbar_protocol::lever::ActivityAction;
            return match &args[1..] {
                [] => Ok(Command::Activity(ActivityAction::Read)),
                [stop, thread] if stop == "--stop" && !thread.trim().is_empty() => {
                    Ok(Command::Activity(ActivityAction::Preview { thread: thread.clone() }))
                }
                [stop, thread, confirm, preview]
                    if stop == "--stop"
                        && !thread.trim().is_empty()
                        && confirm == "--confirm"
                        && preview.len() == 64
                        && preview.bytes().all(|b| b.is_ascii_hexdigit()) =>
                {
                    Ok(Command::Activity(ActivityAction::Stop {
                        thread: thread.clone(),
                        preview: preview.clone(),
                    }))
                }
                _ => Err("Use activity [--stop THREAD [--confirm PREVIEW]].".into()),
            };
        }
        if first == "decisions" {
            return if args.len() == 1 {
                Ok(Command::Decisions)
            } else {
                Err("decisions takes no arguments".into())
            };
        }
        if first == "retry" {
            return match &args[1..] {
                [thread, rest @ ..] if !thread.trim().is_empty() && !thread.starts_with('-') => {
                    let args = rest.iter().map(String::as_str).collect::<Vec<_>>();
                    let choice =
                        retry_choice(&args).ok_or("Use retry THREAD [--at-reset | --harness ID [--model M]].")?;
                    Ok(Command::Retry {
                        thread: thread.clone(),
                        choice,
                    })
                }
                _ => Err("retry needs exactly one thread ID".into()),
            };
        }
        if first == "recover" {
            let usage = "Use recover THREAD with --task TASK, --remaining GROUP, --send-again TASK or --return GROUP.";
            let [thread, flag, id] = &args[1..] else {
                return Err(usage.into());
            };
            if [thread, id].iter().any(|s| s.trim().is_empty() || s.starts_with('-')) {
                return Err(usage.into());
            }
            let (group, action) = match flag.as_str() {
                "--task" => (None, RecoveryAction::Resume { task: id.clone() }),
                "--remaining" => (Some(id.clone()), RecoveryAction::ResumeRemaining {}),
                "--send-again" => (None, RecoveryAction::SendAgain { task: id.clone() }),
                "--return" => (Some(id.clone()), RecoveryAction::ReturnResults {}),
                _ => return Err(usage.into()),
            };
            return Ok(Command::Recover {
                thread: thread.clone(),
                group,
                action,
            });
        }
        if matches!(first, "subagent" | "stop-subagent" | "steer-subagent") {
            let usage = "Use subagent THREAD ID, stop-subagent THREAD ID RUN or steer-subagent THREAD ID RUN MESSAGE.";
            let [thread, id, rest @ ..] = &args[1..] else {
                return Err(usage.into());
            };
            if [thread, id]
                .iter()
                .any(|s| s.is_empty() || s.starts_with('-') || s.contains(char::is_whitespace))
            {
                return Err(usage.into());
            }
            if first == "subagent" && rest.is_empty() {
                return Ok(Command::Subagent {
                    thread: thread.clone(),
                    id: id.clone(),
                });
            }
            let [run, words @ ..] = rest else {
                return Err(usage.into());
            };
            let Some(run) = run.parse::<u64>().ok().filter(|n| *n > 0) else {
                return Err(usage.into());
            };
            let text = match first {
                "stop-subagent" if words.is_empty() => None,
                "steer-subagent" if words.iter().any(|s| !s.trim().is_empty()) => Some(words.join(" ")),
                _ => return Err(usage.into()),
            };
            return Ok(Command::ControlSubagent {
                thread: thread.clone(),
                id: id.clone(),
                run,
                text,
            });
        }
        if matches!(
            first,
            "stop-command" | "stop-group" | "pause-group" | "resume-group" | "withdraw-task"
        ) {
            let id = |value: &str| !value.is_empty() && !value.starts_with('-') && !value.contains(char::is_whitespace);
            return match &args[1..] {
                [thread, act] if first == "stop-command" && id(thread) && id(act) => Ok(Command::StopRunning {
                    thread: thread.clone(),
                    act: act.clone(),
                }),
                _ if first == "stop-command" => {
                    Err("Use stop-command THREAD ACT with the IDs beside the command.".into())
                }
                [thread, task] if first == "withdraw-task" && id(thread) && id(task) => Ok(Command::WithdrawTask {
                    thread: thread.clone(),
                    task: task.clone(),
                }),
                _ if first == "withdraw-task" => {
                    Err("Use withdraw-task THREAD TASK with a waiting task from tasks THREAD.".into())
                }
                [thread, group] if first != "stop-group" && id(thread) && id(group) => Ok(Command::GroupActivity {
                    thread: thread.clone(),
                    group: group.clone(),
                    action: if first == "pause-group" {
                        GroupAction::Pause
                    } else {
                        GroupAction::Resume
                    },
                }),
                [thread, group] if id(thread) && id(group) => Ok(Command::StopGroup {
                    thread: thread.clone(),
                    group: group.clone(),
                }),
                _ => Err(format!("Use {first} THREAD GROUP with the group ID from tasks THREAD.")),
            };
        }
        if matches!(first, "tasks" | "promote") {
            return match &args[1..] {
                [thread] if !thread.trim().is_empty() && !thread.starts_with('-') => {
                    let thread = thread.clone();
                    Ok(if first == "promote" {
                        Command::Promote { thread }
                    } else {
                        Command::Tasks { thread }
                    })
                }
                _ => Err(format!("Use {first} THREAD.")),
            };
        }
        if first == "delegate" || first == "alternatives" {
            return parse_delegate(&args[1..], first == "alternatives");
        }
        if first == "versions" {
            return parse_versions(&args[1..]);
        }
        if first == "targets" {
            let valid = |s: &str| !s.trim().is_empty() && !s.starts_with('-');
            return match &args[1..] {
                [thread] if valid(thread) => Ok(Command::Targets {
                    thread: thread.clone(),
                    instance: None,
                }),
                [thread, flag, id] if valid(thread) && flag == "--harness" && valid(id) => Ok(Command::Targets {
                    thread: thread.clone(),
                    instance: Some(id.clone()),
                }),
                _ => Err("Use targets THREAD [--harness ID].".into()),
            };
        }
        if first == "commands" {
            return match args.len() {
                1 => Ok(Command::Commands {
                    instance: None,
                    thread: None,
                }),
                3 if args[1] == "--harness" && !args[2].trim().is_empty() => Ok(Command::Commands {
                    instance: Some(args[2].clone()),
                    thread: None,
                }),
                3 if args[1] == "--resume" && !args[2].trim().is_empty() => Ok(Command::Commands {
                    instance: None,
                    thread: Some(args[2].clone()),
                }),
                _ => Err("Use commands with --harness ID or --resume ID.".to_string()),
            };
        }
        if first == "efforts" || first == "switches" {
            let (instance, model) = match args {
                [_, model] if !model.starts_with('-') => (None, model),
                [_, flag, id, model] | [_, model, flag, id] if flag == "--harness" && !id.trim().is_empty() => {
                    (Some(id.clone()), model)
                }
                _ => return Err(format!("{first} takes `[--harness ID]` and a Model ID")),
            };
            let model = model.clone();
            return Ok(if first == "efforts" {
                Command::Efforts { instance, model }
            } else {
                Command::Switches { instance, model }
            });
        }
        if first == "login" {
            return match args.len() {
                1 => Ok(Command::Login { instance: None }),
                2 => {
                    if let Some(raw) = args[1].strip_prefix("crowbar-agent-signin://") {
                        let id = raw.trim().trim_matches('/');
                        if !id.is_empty() && !id.contains('/') {
                            return Ok(Command::Login {
                                instance: Some(id.to_string()),
                            });
                        }
                    }
                    Err("login takes at most `--harness ID`".to_string())
                }
                3 if args[1] == "--harness" && !args[2].trim().is_empty() => Ok(Command::Login {
                    instance: Some(args[2].clone()),
                }),
                _ => Err("login takes at most `--harness ID`".to_string()),
            };
        }
        if first == "free-models" {
            let mut instance = None;
            let mut toggle = None;
            let mut iter = args[1..].iter();
            while let Some(arg) = iter.next() {
                match arg.as_str() {
                    "--harness" if instance.is_none() => {
                        let v = iter.next().ok_or("--harness needs an instance ID")?;
                        if v.trim().is_empty() {
                            return Err("--harness needs a non-empty instance ID".to_string());
                        }
                        instance = Some(v.clone());
                    }
                    "on" if toggle.is_none() => toggle = Some(true),
                    "off" if toggle.is_none() => toggle = Some(false),
                    other => {
                        return Err(format!(
                            "free-models takes `[--harness ID]` and `on` or `off`, not `{other}`"
                        ));
                    }
                }
            }
            return Ok(Command::FreeModels {
                instance,
                enabled: toggle,
            });
        }
    }
    let (mut resumed, mut instance, mut model, mut stop, mut list, mut words) =
        (None, None, None, None, false, Vec::new());
    let (mut mode, mut answer): (Option<String>, Option<(String, String)>) = (None, None);
    let mut effort: Option<String> = None;
    let mut switch: Option<(String, bool)> = None;
    let mut delegate: Option<String> = None;
    let mut unqueue: Option<String> = None;
    let mut project: Option<String> = None;
    let mut place: Option<String> = None;
    let mut path: Option<String> = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        // An option comes before the request. A dash inside a request is the request's.
        if !words.is_empty() {
            words.push(arg.clone());
            continue;
        }
        match arg.as_str() {
            "--help" | "-h" => return Ok(Command::Help),
            "--version" => return Ok(Command::Version),
            "--list" if !list => list = true,
            "--resume" if resumed.is_none() => {
                resumed = Some(
                    rest.next()
                        .ok_or("--resume needs a thread's ID, as --list shows it")?
                        .clone(),
                );
            }
            "--harness" if instance.is_none() => {
                let value = rest
                    .next()
                    .ok_or("--harness needs an instance ID, as `crowbar-agent harnesses` shows it")?;
                if value.trim().is_empty() {
                    return Err("--harness needs a non-empty instance ID".to_string());
                }
                instance = Some(value.clone());
            }
            "--model" if model.is_none() => {
                let value = rest
                    .next()
                    .ok_or("--model needs a Model ID, as `crowbar-agent models` shows it")?;
                if value.trim().is_empty() {
                    return Err("--model needs a non-empty Model ID".to_string());
                }
                model = Some(value.clone());
            }
            "--mode" if mode.is_none() => {
                let value = rest.next().ok_or("--mode needs an ID from `crowbar-agent modes`")?;
                if value.trim().is_empty() {
                    return Err("--mode needs a non-empty mode".to_string());
                }
                mode = Some(value.clone());
            }
            "--effort" if effort.is_none() => {
                let value = rest
                    .next()
                    .ok_or("--effort needs an effort, as `crowbar-agent efforts` shows them")?;
                if value.trim().is_empty() {
                    return Err("--effort needs a non-empty effort".to_string());
                }
                effort = Some(value.clone());
            }
            "--switch" if switch.is_none() => switch = Some(parse_switch(rest.next())?),
            "--delegate" if delegate.is_none() => {
                let value = rest
                    .next()
                    .ok_or("--delegate needs a target from `crowbar-agent targets`")?;
                if value.trim().is_empty() {
                    return Err("--delegate needs a non-empty target".to_string());
                }
                delegate = Some(value.clone());
            }
            "--answer" if answer.is_none() => {
                let request = rest
                    .next()
                    .ok_or("--answer needs a request's ID and an answer, as the request shows them")?;
                let chosen = rest.next().ok_or("--answer needs an answer after the request's ID")?;
                answer = Some((request.clone(), chosen.clone()));
            }
            "--unqueue" if unqueue.is_none() => {
                unqueue = Some(
                    rest.next()
                        .ok_or("--unqueue needs a waiting message's ID, as `[waiting]` shows it")?
                        .clone(),
                );
            }
            "--project" if project.is_none() => {
                let value = rest.next().ok_or("--project needs a project name")?;
                if value.trim().is_empty() {
                    return Err("--project needs a non-empty project name".to_string());
                }
                project = Some(value.clone());
            }
            "--place" if place.is_none() => {
                let value = rest.next().ok_or("--place needs a parent folder path")?;
                if value.trim().is_empty() {
                    return Err("--place needs a non-empty folder path".to_string());
                }
                place = Some(value.clone());
            }
            "--path" if path.is_none() => {
                let value = rest.next().ok_or("--path needs a folder path")?;
                if value.trim().is_empty() {
                    return Err("--path needs a non-empty folder path".to_string());
                }
                path = Some(value.clone());
            }
            "--stop" if stop.is_none() => {
                stop = Some(
                    rest.next()
                        .ok_or("--stop needs a thread's ID, as --list shows it")?
                        .clone(),
                );
            }
            "--" => {
                if effort.is_some() {
                    return Err("--effort takes nothing but --resume".to_string());
                }
                if switch.is_some() {
                    return Err("--switch takes nothing but --resume".to_string());
                }
                if list
                    || stop.is_some()
                    || answer.is_some()
                    || unqueue.is_some()
                    || project.is_some()
                    || place.is_some()
                    || path.is_some()
                {
                    return Err(
                        "-- cannot be combined with --list, --stop, --answer, --unqueue, --project, --place, or --path"
                            .to_string(),
                    );
                }
                words.extend(rest.by_ref().cloned());
                if words.iter().all(|word| word.trim().is_empty()) {
                    return Err("-- needs a request after it".to_string());
                }
                return Ok(Command::Once {
                    resumed,
                    instance,
                    model,
                    mode,
                    delegate,
                    message: words.join(" "),
                });
            }
            "--list" | "--resume" | "--harness" | "--model" | "--mode" | "--effort" | "--switch" | "--delegate"
            | "--answer" | "--unqueue" | "--project" | "--place" | "--path" | "--stop" => {
                return Err(format!("{arg} is given twice"));
            }
            option if option.starts_with('-') => return Err(format!("no option {option}")),
            _ => words.push(arg.clone()),
        }
    }
    if list
        || stop.is_some()
        || resumed.is_some()
        || instance.is_some()
        || model.is_some()
        || mode.is_some()
        || effort.is_some()
        || switch.is_some()
        || delegate.is_some()
        || answer.is_some()
        || unqueue.is_some()
        || project.is_some()
        || place.is_some()
        || path.is_some()
    {
        let alone = |what: &str| -> Result<(), String> {
            if resumed.is_none()
                && instance.is_none()
                && model.is_none()
                && mode.is_none()
                && effort.is_none()
                && switch.is_none()
                && delegate.is_none()
                && answer.is_none()
                && unqueue.is_none()
                && project.is_none()
                && place.is_none()
                && path.is_none()
                && words.is_empty()
            {
                Ok(())
            } else {
                Err(format!("{what} takes nothing else"))
            }
        };
        if list {
            alone("--list")?;
            return if stop.is_none() {
                Ok(Command::List)
            } else {
                Err("--list takes nothing else".to_string())
            };
        }
        if let Some(thread) = stop {
            alone("--stop")?;
            return Ok(Command::Stop { thread });
        }
        if project.is_some() || place.is_some() || path.is_some() {
            let Some(thread) = resumed else {
                return Err("--project needs --resume ID, the thread to make a project".to_string());
            };
            if path.is_some() && (project.is_some() || place.is_some()) {
                return Err("use either --path or --project [--place], not both".to_string());
            }
            if project.is_none() && path.is_none() {
                return Err("--place needs --project NAME".to_string());
            }
            if instance.is_some()
                || model.is_some()
                || mode.is_some()
                || effort.is_some()
                || switch.is_some()
                || delegate.is_some()
                || answer.is_some()
                || unqueue.is_some()
                || !words.is_empty()
            {
                return Err("--project takes nothing but --resume and an optional --place".to_string());
            }
            return Ok(Command::MakeProject {
                thread,
                name: project,
                place,
                path,
            });
        }
        if let Some((name, on)) = switch {
            let Some(thread) = resumed else {
                return Err("--switch needs --resume ID, the thread to set".to_string());
            };
            return if instance.is_none()
                && model.is_none()
                && mode.is_none()
                && effort.is_none()
                && delegate.is_none()
                && answer.is_none()
                && unqueue.is_none()
                && words.is_empty()
            {
                Ok(Command::SetSwitch {
                    thread,
                    switch: name,
                    on,
                })
            } else {
                Err("--switch takes nothing but --resume".to_string())
            };
        }
        if let Some(level) = effort {
            let Some(thread) = resumed else {
                return Err("--effort needs --resume ID, the thread to set".to_string());
            };
            return if instance.is_none()
                && model.is_none()
                && mode.is_none()
                && delegate.is_none()
                && answer.is_none()
                && words.is_empty()
            {
                Ok(Command::SetEffort { thread, effort: level })
            } else {
                Err("--effort takes nothing but --resume".to_string())
            };
        }
        if let Some(queued) = unqueue {
            let Some(thread) = resumed else {
                return Err("--unqueue needs --resume ID, the message's thread".to_string());
            };
            return if instance.is_none()
                && model.is_none()
                && mode.is_none()
                && effort.is_none()
                && delegate.is_none()
                && answer.is_none()
                && words.is_empty()
            {
                Ok(Command::Unqueue { thread, queued })
            } else {
                Err("--unqueue takes nothing but --resume".to_string())
            };
        }
        if let Some((request, chosen)) = answer {
            let Some(thread) = resumed else {
                return Err("--answer needs --resume ID, the request's thread".to_string());
            };
            return if instance.is_none() && model.is_none() && mode.is_none() && delegate.is_none() && words.is_empty()
            {
                Ok(Command::Answer {
                    thread,
                    request,
                    answer: chosen,
                })
            } else {
                Err("--answer takes nothing but --resume".to_string())
            };
        }
        if delegate.is_some() && words.is_empty() {
            return Err("--delegate needs a request to send".to_string());
        }
        if let Some(thread) = &resumed
            && words.is_empty()
        {
            match (&model, &mode) {
                (Some(_), Some(_)) => return Err("--model and --mode are set one at a time".to_string()),
                (Some(chosen), None) => {
                    return Ok(Command::SetModel {
                        thread: thread.clone(),
                        instance,
                        model: chosen.clone(),
                    });
                }
                (None, Some(chosen)) => {
                    if instance.is_some() {
                        return Err("--harness with --resume needs --model or a request".to_string());
                    }
                    return Ok(Command::SetMode {
                        thread: thread.clone(),
                        mode: chosen.clone(),
                    });
                }
                (None, None) => {}
            }
        }
        return if words.is_empty() {
            Ok(Command::Talk {
                resumed,
                instance,
                model,
                mode,
            })
        } else {
            Ok(Command::Once {
                resumed,
                instance,
                model,
                mode,
                delegate,
                message: words.join(" "),
            })
        };
    }
    match words.first().map(String::as_str) {
        None => Ok(Command::Talk {
            resumed: None,
            instance: None,
            model: None,
            mode: None,
        }),
        Some("status") if words.len() == 1 => Ok(Command::Status),
        Some("status") => Err("status takes nothing else".to_string()),
        Some("waits") if words.len() == 1 => Ok(Command::Waits),
        Some("waits") => Err("waits takes nothing else".to_string()),
        Some("end-wait") if words.len() == 2 => Ok(Command::EndWait { wait: words[1].clone() }),
        Some("end-wait") => Err("end-wait takes a wait's ID, as `crowbar-agent waits` shows it".to_string()),
        Some("default-mode") if words.len() == 1 => Ok(Command::DefaultMode { mode: None }),
        Some("default-mode") if words.len() == 2 => Ok(Command::DefaultMode {
            mode: Some(words[1].clone()),
        }),
        Some("default-mode") => Err("default-mode takes at most a mode".to_string()),
        Some(_) => Ok(Command::Once {
            resumed: None,
            instance: None,
            model: None,
            mode: None,
            delegate: None,
            message: words.join(" "),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &[&str]) -> Result<Command, String> {
        command(&line.iter().map(ToString::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn a_subagent_control_requires_one_explicit_run_and_only_messages_take_text() {
        assert_eq!(
            read(&["subagent", "t-one", "sub-one"]),
            Ok(Command::Subagent {
                thread: "t-one".into(),
                id: "sub-one".into()
            })
        );
        for (operation, words, text) in [
            ("stop-subagent", &[][..], None),
            ("steer-subagent", &["Check", "again"][..], Some("Check again".into())),
        ] {
            let mut args = vec![operation, "t-one", "sub-one", "7"];
            args.extend_from_slice(words);
            assert_eq!(
                read(&args),
                Ok(Command::ControlSubagent {
                    thread: "t-one".into(),
                    id: "sub-one".into(),
                    run: 7,
                    text
                })
            );
            for run in ["0", "-1", "seven", ""] {
                args[3] = run;
                assert!(read(&args).is_err());
            }
        }
        for args in [
            &["subagent", "t-one"][..],
            &["subagent", "t-one", "sub-one", "extra"],
            &["stop-subagent", "t-one", "sub-one", "7", "extra"],
            &["steer-subagent", "t-one", "sub-one", "7"],
            &["steer-subagent", "t-one", "sub-one", "7", " "],
        ] {
            assert!(read(args).is_err());
        }
    }

    #[test]
    fn files_before_names_one_scope_for_preview_apply_and_recovery() {
        for (args, turn, scope) in [
            (
                &["4", "--file", "a b", "--line", "2"][..],
                4,
                RecoveryScope::Change {
                    path: "a b".into(),
                    line: Some(2),
                },
            ),
            (&["--task", "t"], 0, RecoveryScope::Task { task: "t".into() }),
            (&["--group", "g"], 0, RecoveryScope::Group { group: "g".into() }),
            (&["--all-turns"], 0, RecoveryScope::Thread),
        ] {
            let start = [&["files-before", "parent"][..], args].concat();
            assert_eq!(
                read(&start),
                Ok(Command::FilesBefore(PreviewRecoveryPoint {
                    thread: "parent".into(),
                    turn,
                    scope: scope.clone(),
                    restore: None,
                }))
            );
            let finish = [&start[..], &["--undo", "last", "--restore", "digest"]].concat();
            assert_eq!(
                read(&finish),
                Ok(Command::RestoreFiles(RestoreRecoveryPoint {
                    thread: "parent".into(),
                    turn,
                    scope,
                    restore: Some("last".into()),
                    digest: "digest".into(),
                    include: vec![],
                }))
            );
            assert!(read(&[&finish[..], &["--include", "other"]].concat()).is_err());
        }
        for extra in [
            &["--task"][..],
            &["--group", "--restore"],
            &["--all-turns", "--file", "a"],
            &["1", "--line", "2"],
            &["1", "--file", "a", "--line", "0"],
            &["1", "--task", "id"],
            &["--task", "t", "--group", "g"],
            &["1", "--file", "a", "--file", "b"],
        ] {
            assert!(
                read(&[&["files-before", "parent"][..], extra].concat()).is_err(),
                "{extra:?}"
            );
        }
    }

    #[test]
    fn usage_limit_retry_selects_one_action_and_never_bypasses_confirmation() {
        for (args, choice) in [
            (&["retry", "t-1"][..], RetryChoice::Now),
            (&["retry", "t-1", "--at-reset"], RetryChoice::AtReset),
            (
                &["retry", "t-1", "--harness", "work"],
                RetryChoice::Harness {
                    instance: "work".into(),
                    model: None,
                },
            ),
            (
                &["retry", "t-1", "--harness", "work", "--model", "reader"],
                RetryChoice::Harness {
                    instance: "work".into(),
                    model: Some("reader".into()),
                },
            ),
        ] {
            assert_eq!(
                read(args),
                Ok(Command::Retry {
                    thread: "t-1".into(),
                    choice
                })
            );
        }
        for args in [
            &["retry", "--at-reset"][..],
            &["retry", "t-1", "--harness", "--yes"],
            &["retry", "t-1", "--harness", "work", "--yes"],
            &["retry", "t-1", "--harness", "work", "--model", ""],
            &["retry", "t-1", "--at-reset", "--harness", "work"],
            &["retry", "t-1", "--at-reset", "--always"],
        ] {
            assert!(read(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn removal_names_one_copy_or_group_and_has_no_shortcut_past_confirmation() {
        assert_eq!(
            read(&["remove-copy", "Book", "c-page"]),
            Ok(Command::RemoveCopy(ReviewCopies::Copy {
                project: "Book".into(),
                id: "c-page".into()
            }))
        );
        assert_eq!(
            read(&["remove-copy", "--group", "g-book"]),
            Ok(Command::RemoveCopy(ReviewCopies::Group { group: "g-book".into() }))
        );
        for args in [
            &["remove-copy"][..],
            &["remove-copy", "Book"],
            &["remove-copy", "--group"],
            &["remove-copy", "Book", "--all"],
            &["remove-copy", "--yes", "g-book"],
            &["remove-copy", "--group", "g-book", "--yes"],
            &["remove-copy", "Book", "c-page", "--force"],
        ] {
            assert!(read(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn launch_keeps_only_the_explicit_choices_and_never_moves_or_delegates() {
        assert_eq!(read(&["projects"]), Ok(Command::Projects));
        assert_eq!(
            read(&["launch", "My book"]),
            Ok(Command::Launch(LaunchThread {
                project: Some("My book".into()),
                switches: Some(Switches::new()),
                ..Default::default()
            }))
        );
        assert_eq!(
            read(&[
                "launch",
                "--no-project",
                "--harness",
                "work",
                "--model",
                "writer",
                "--effort",
                "high",
                "--mode",
                "ask-first",
                "--key",
                "retry",
                "--title",
                "Check",
                "--",
                "- read this"
            ]),
            Ok(Command::Launch(LaunchThread {
                plain_talk: true,
                instance: Some("work".into()),
                model: Some("writer".into()),
                effort: Some("high".into()),
                mode: Some("ask-first".into()),
                request_id: Some("retry".into()),
                title: Some("Check".into()),
                message: Some("- read this".into()),
                switches: Some(Switches::new()),
                ..Default::default()
            }))
        );
        for option in ["--harness", "--model", "--effort", "--mode", "--key", "--title"] {
            assert!(read(&["launch", "Book", option]).is_err());
            assert!(read(&["launch", "Book", option, " "]).is_err());
            assert!(read(&["launch", "Book", option, "one", option, "two"]).is_err());
        }
        for option in ["--project", "--path", "--resume", "--delegate", "--no-project"] {
            assert!(read(&["launch", "Book", option, "other"]).is_err());
        }
        for option in [["--copy", "current"], ["--folder", "/work"]] {
            assert!(read(&["launch", "--no-project", option[0], option[1]]).is_err());
        }
        assert!(read(&["launch"]).is_err());
        assert!(read(&["launch", " ", "message"]).is_err());
        assert!(read(&["launch", "Book", "--key", &"é".repeat(65)]).is_err());
        assert!(read(&["projects", "message"]).is_err());
    }

    #[test]
    fn launch_reads_one_place_to_work_and_refuses_choices_that_contradict() {
        let place = |options: &[&str]| {
            let line: Vec<_> = ["launch", "Book"].iter().chain(options).copied().collect();
            read(&line).map(|command| match command {
                Command::Launch(request) => (
                    request.cwd,
                    request
                        .workspace
                        .map(|workspace| serde_json::to_string(&workspace).unwrap()),
                ),
                other => panic!("{other:?}"),
            })
        };
        assert_eq!(place(&[]), Ok((None, None)));
        let folder = Some("/work/art".to_owned());
        assert_eq!(place(&["--folder", "/work/art"]), Ok((folder.clone(), None)));
        assert_eq!(
            place(&["--folder", "/work/art", "--copy", "none"]),
            Ok((folder.clone(), Some(r#"{"type":"root"}"#.into())))
        );
        assert_eq!(
            place(&["--copy", "current", "--folder", "/work/art"]),
            Ok((folder, Some(r#"{"type":"copy","start":"current"}"#.into())))
        );
        for (options, wire) in [
            (&["--copy", "none"][..], r#"{"type":"root"}"#),
            (&["--copy", "current"], r#"{"type":"copy","start":"current"}"#),
            (
                &["--copy", "remote-default"],
                r#"{"type":"copy","start":"remote-default"}"#,
            ),
            (
                &["--copy", "last-commit"],
                r#"{"type":"copy","start":{"revision":"HEAD"}}"#,
            ),
            (
                &["--copy", "commit=abc"],
                r#"{"type":"copy","start":{"revision":"abc"}}"#,
            ),
            (
                &["--copy", "before=t-book:3"],
                r#"{"type":"copy","start":{"recovery-point":{"thread":"t-book","turn":3}}}"#,
            ),
            (
                &[
                    "--copy",
                    "branch=edition",
                    "--exclude",
                    "a",
                    "--exclude",
                    "b",
                    "--branch",
                    "proof",
                ],
                r#"{"type":"copy","start":{"branch":"edition"},"branch":"proof","exclude":["a","b"]}"#,
            ),
            (&["--use-copy", "c-one"], r#"{"type":"existing_copy","id":"c-one"}"#),
        ] {
            assert_eq!(place(options), Ok((None, Some(wire.into()))), "{options:?}");
        }
        for options in [
            &["--copy", "branch="][..],
            &["--copy", "main"],
            &["--copy", "before=t-book"],
            &["--copy", "before=t-book:0"],
            &["--copy", "before=t-book:01"],
            &["--copy", "before=t-book:9223372036854775808"],
            &["--copy", "before=t-book:1:2"],
            &["--copy", "before=../book:1"],
            &["--copy", "current", "--use-copy", "c-one"],
            &["--copy", "none", "--exclude", "notes"],
            &["--exclude", "notes"],
            &["--branch", "proof"],
            &["--use-copy", "c-one", "--exclude", "notes"],
            &["--use-copy", "c-one", "--folder", "/work"],
            &["--folder", "/one", "--folder", "/two"],
        ] {
            assert!(place(options).is_err(), "{options:?}");
        }
        assert_eq!(
            read(&["copies", "Book", "--folder", "/work/art"]),
            Ok(Command::Copies(CheckWorkFolder {
                project: "Book".into(),
                folder: Some("/work/art".into()),
                request_id: None,
            }))
        );
        let preview = PreviewRecoveryPoint {
            scope: Default::default(),
            thread: "t-1".into(),
            turn: 3,
            restore: None,
        };
        assert_eq!(read(&["files-before", "t-1", "3"]), Ok(Command::FilesBefore(preview)));
        assert_eq!(
            read(&[
                "files-before",
                "t-1",
                "3",
                "--undo",
                "r-1",
                "--restore",
                "ab12",
                "--include",
                "a",
                "--include",
                "-b"
            ]),
            Ok(Command::RestoreFiles(RestoreRecoveryPoint {
                scope: Default::default(),
                thread: "t-1".into(),
                turn: 3,
                restore: Some("r-1".into()),
                digest: "ab12".into(),
                include: vec!["a".into(), "-b".into()],
            }))
        );
        for line in [
            &["files-before"][..],
            &["files-before", "t-1"],
            &["files-before", "t-1", "0"],
            &["files-before", "t-1", "3", "--restore"],
            &["files-before", "t-1", "3", "--include", "a"],
            &["files-before", "t-1", "3", "--restore", "a", "--restore", "b"],
        ] {
            assert!(read(line).is_err(), "{line:?}");
        }
        for line in [&["copies"][..], &["copies", "--folder"], &["copies", "Book", "extra"]] {
            assert!(read(line).is_err());
        }
    }

    #[test]
    fn home_requires_explicit_paths_scopes_and_full_revisions() {
        let path = "global/instructions/style.md";
        assert_eq!(read(&["home", "--help"]), Ok(Command::HomeHelp));
        assert_eq!(read(&["home", "projects"]), Ok(Command::HomeProjects));
        assert!(matches!(read(&["--", "home", "list"]), Ok(Command::Once { .. })));
        for args in [
            &["home", "edit", "AGENTS.md"][..],
            &["home", "edit", path, "--expect", "HEAD"],
            &["home", "remove", path],
            &["home", "recover", path, "--expect"],
            &["home", "read", path, "--at", "ab12"],
            &["home", "history", path, "--before", "../main"],
            &["home", "resolve", "--harness", "one", "--harness", "two"],
            &["home", "resolve", "--project", "/work"],
            &["home", "resolve", "--machine"],
            &["home", "resolve", "--folder", "book"],
        ] {
            assert!(read(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn version_review_requires_separate_branch_names_for_alternatives() {
        let options = [
            "parent",
            "1",
            "--harness",
            "work",
            "--model",
            "example",
            "--effort",
            "high",
            "--copy",
            "current",
            "--branch",
            "ending",
        ];
        assert!(read(&[&["delegate"][..], &options, &["Brief"]].concat()).is_ok());
        let refused = read(&[&["alternatives"][..], &options, &["Brief", "Long"]].concat()).unwrap_err();
        assert!(refused.contains("--branch"), "{refused}");
    }

    #[test]
    fn alternatives_give_each_brief_a_fresh_copy_of_the_same_start() {
        let ask = |rest: &[&str]| {
            let mut args = vec![
                "alternatives",
                "parent",
                "7",
                "--harness",
                "work",
                "--model",
                "example",
                "--effort",
                "high",
            ];
            args.extend_from_slice(rest);
            read(&args)
        };
        for (flags, briefs) in [
            (&[][..], &["Brief", "Long"][..]),
            (
                &["--copy", "last-commit", "--purpose", "Endings"][..],
                &["Long", "Short", "Quiet"][..],
            ),
        ] {
            let Command::Delegate(request) = ask(&[flags, briefs].concat()).unwrap() else {
                panic!()
            };
            assert!(request.alternatives);
            assert_eq!(request.report, TaskReport::Group);
            assert_eq!(request.purpose.as_deref(), (!flags.is_empty()).then_some("Endings"));
            assert_eq!(request.assignments.len(), briefs.len());
            for (i, assignment) in request.assignments.iter().enumerate() {
                assert_eq!(assignment.brief, briefs[i]);
                assert_eq!(assignment.purpose, Some(format!("Version {}", i + 1)));
                assert!(assignment.continue_child.is_none());
                assert!(matches!(assignment.workspace, Some(LaunchWorkspace::Copy(_))));
                assert_eq!(assignment.workspace, request.assignments[0].workspace);
            }
        }
        for bad in [
            &["Only one"][..],
            &["One", "Two", "Three", "Four"],
            &["One", " "],
            &["--child", "old", "One", "Two"],
            &["--copy", "none", "One", "Two"],
            &["--access", "files-only", "One", "Two"],
            &["One", "Two", "--key"],
        ] {
            assert!(ask(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn versions_only_saves_a_reviewed_set_or_an_explicit_clear() {
        let review = "a".repeat(64);
        let compare = |rest: &[&str]| {
            let mut args = vec!["versions", "parent", "group"];
            args.extend_from_slice(rest);
            read(&args)
        };
        let request = |selected: Option<Vec<String>>| {
            Command::Versions(VersionsRequest {
                thread: "parent".into(),
                group: "group".into(),
                review: selected.as_ref().map(|_| review.clone()),
                selected,
            })
        };
        assert_eq!(compare(&[]), Ok(request(None)));
        assert_eq!(compare(&["--review", &review, "--clear"]), Ok(request(Some(vec![]))));
        assert_eq!(
            compare(&["--review", &review, "--choose", "b", "--choose", "a"]),
            Ok(request(Some(vec!["b".into(), "a".into()])))
        );
        for bad in [
            &["--choose", "a"][..],
            &["--clear"],
            &["--review", "bad", "--clear"],
            &["--review", &review],
            &["--review", &review, "--choose", "a", "--choose", "a"],
            &["--review", &review, "--choose", "a", "--clear"],
            &["--review", &review, "--clear", "--choose", "b"],
            &["--review", &review, "--apply", "a"],
        ] {
            assert!(compare(bad).is_err(), "{bad:?}");
        }
    }

    fn delegate(flags: &[&str]) -> Result<DelegateRequest, String> {
        let mut args = vec!["delegate", "parent", "7", "--harness", "work", "--model", "example"];
        args.extend_from_slice(&["--effort", "high"]);
        args.extend_from_slice(flags);
        args.push("Check the count");
        read(&args).map(|command| match command {
            Command::Delegate(request) => request,
            other => panic!("expected a task: {other:?}"),
        })
    }

    #[test]
    fn a_role_leaves_the_access_and_brief_alone() {
        let request = delegate(&["--role", "reviewer"]).unwrap();
        let choice = &request.assignments[0];
        assert_eq!(choice.role.as_deref(), Some("reviewer"));
        assert_eq!(choice.brief, "Check the count");
        assert_eq!(choice.access, None);
        assert!(delegate(&["--role", "one", "--role", "two"]).is_err());
    }

    #[test]
    fn returning_to_a_read_only_role_keeps_its_message_setting() {
        let mut options = vec!["--role", "reviewer", "--access", "commands", "--child", "t-child"];
        let expected = delegate(&options).unwrap();
        assert!(!expected.messages);
        options.extend(["--messages", "on"]);
        let mut with_messages = expected.clone();
        with_messages.messages = true;
        assert_eq!(delegate(&options).unwrap(), with_messages);
        options[7] = "off";
        assert_eq!(delegate(&options).unwrap(), expected);
        options[7] = "other";
        assert!(delegate(&options).is_err());
        options[7] = "on";
        options[3] = "parent";
        assert!(delegate(&options).is_err());
        options[3] = "commands";
        options.extend(["--messages", "off"]);
        assert!(delegate(&options).is_err());
        for omit in [0, 2, 4] {
            let mut incomplete = options[..8].to_vec();
            incomplete.drain(omit..omit + 2);
            assert!(delegate(&incomplete).is_err());
        }
    }

    #[test]
    fn a_task_asks_only_for_what_was_written() {
        let mut expected = DelegateRequest {
            team: None,
            thread: "parent".into(),
            turn: 7,
            key: String::new(),
            purpose: None,
            messages: false,
            earlier_turns: false,
            alternatives: false,
            report: TaskReport::Each,
            assignments: vec![Assignment {
                role: None,
                instance: "work".into(),
                model: "example".into(),
                effort: "high".into(),
                purpose: None,
                brief: "Check the count".into(),
                access: None,
                continue_child: None,
                context: None,
                files: Vec::new(),
                done_when: None,
                stop_when: None,
                deadline: None,
                after: Vec::new(),
                workspace: None,
            }],
        };
        assert_eq!(delegate(&[]).as_ref(), Ok(&expected));
        let all = [
            ("--stop-when", "No source"),
            ("--deadline", "2030-06-01T18:00:00Z"),
            ("--file", "src"),
            ("--access", "parent"),
            ("--key", "again"),
            ("--child", "t-child"),
            ("--file", "docs/a.md"),
            ("--purpose", "Count the pears"),
            ("--context", "Twelve pears"),
            ("--done-when", "Give a total"),
        ];
        expected.key = "again".into();
        let task = &mut expected.assignments[0];
        task.stop_when = Some("No source".into());
        task.deadline = Some("2030-06-01T18:00:00Z".into());
        task.access = Some(DelegateAccess::Parent);
        task.continue_child = Some("t-child".into());
        task.purpose = Some("Count the pears".into());
        task.context = Some("Twelve pears".into());
        task.done_when = Some("Give a total".into());
        for turn in 0..all.len() {
            let mut flags = all;
            flags.rotate_left(turn);
            let named = flags.iter().filter(|(name, _)| *name == "--file");
            expected.assignments[0].files = named.map(|(_, file)| (*file).to_owned()).collect();
            let flags: Vec<_> = flags.iter().flat_map(|(name, value)| [*name, *value]).collect();
            assert_eq!(delegate(&flags).as_ref(), Ok(&expected), "{flags:?}");
        }
    }

    #[test]
    fn a_task_reads_the_places_a_launch_does_and_a_commit_to_compare_with() {
        let base = "0123456789abcdefABCDEF0123456789abcdef01";
        let place = |options: &[&str]| {
            delegate(options).map(|request| {
                let place = request.assignments[0].workspace.as_ref();
                place.map(|place| serde_json::to_value(place).unwrap())
            })
        };
        assert_eq!(
            place(&["--copy", "system"]),
            Ok(Some(serde_json::json!({"type":"system_copy"})))
        );
        assert!(read(&["launch", "Book", "--copy", "system"]).is_err());
        for extra in [
            ["--exclude", "notes"],
            ["--branch", "test"],
            ["--compare-with", base],
            ["--child", "t-child"],
            ["--file", "motd"],
        ] {
            assert!(place(&["--copy", "system", extra[0], extra[1]]).is_err(), "{extra:?}");
        }
        assert_eq!(place(&[]), Ok(None));
        for from in [
            "none",
            "current",
            "last-commit",
            "remote-default",
            "branch=edition",
            "commit=abc",
            "before=t-book:3",
        ] {
            let Ok(Command::Launch(launch)) = read(&["launch", "Book", "--copy", from]) else {
                panic!("{from}");
            };
            let launched = launch.workspace.map(|place| serde_json::to_value(place).unwrap());
            assert!(launched.is_some());
            assert_eq!(place(&["--copy", from]), Ok(launched), "{from}");
        }
        let commit = format!("commit={base}");
        assert_eq!(
            place(&["--copy", &commit, "--child", "t-child"]),
            Ok(Some(serde_json::json!({"type":"copy","start":{"revision":base}})))
        );
        for extra in [["--compare-with", base], ["--branch", "other"], ["--exclude", "text"]] {
            assert!(place(&["--child", "t-child", "--copy", &commit, extra[0], extra[1]]).is_err());
        }
        let all = [
            ("--copy", "branch=edition"),
            ("--exclude", "a"),
            ("--branch", "proof"),
            ("--exclude", "b"),
            ("--compare-with", base),
            ("--access", "parent"),
        ];
        for turn in 0..all.len() {
            let mut options = all;
            options.rotate_left(turn);
            let named = options.iter().filter(|(name, _)| *name == "--exclude");
            let exclude: Vec<_> = named.map(|(_, path)| *path).collect();
            let options: Vec<_> = options.iter().flat_map(|(name, value)| [*name, *value]).collect();
            assert_eq!(
                place(&options),
                Ok(Some(serde_json::json!({
                    "type":"copy","start":{"branch":"edition"},"branch":"proof","exclude":exclude,"compare_with":base
                }))),
                "{options:?}"
            );
        }
    }

    #[test]
    fn a_task_refuses_a_place_that_contradicts_the_rest() {
        let base = "0123456789abcdef0123456789abcdef01234567";
        for (options, why) in [
            (&["--copy", "main"][..], "--copy takes"),
            (&["--copy", "branch="], "--copy takes"),
            (
                &["--copy", "before=t-book:2", "--compare-with", base],
                "Leave out --compare-with",
            ),
            (
                &["--copy", "none", "--exclude", "notes"],
                "--exclude and --branch go with",
            ),
            (&["--exclude", "notes"], "--exclude and --branch go with"),
            (&["--branch", "proof"], "--exclude and --branch go with"),
            (&["--compare-with", base], "--compare-with goes with"),
            (&["--copy", "none", "--compare-with", base], "--compare-with goes with"),
            (&["--copy", "current", "--compare-with", "main"], "full commit ID"),
            (&["--copy", "current", "--compare-with", &base[1..]], "full commit ID"),
            (&["--copy", "current", "--child", "t-child"], "stays in the folder"),
            (&["--copy", "none", "--child", "t-child"], "stays in the folder"),
            (&["--use-copy", "c-one"], "Use delegate"),
        ] {
            let refused = delegate(options).unwrap_err();
            assert!(refused.contains(why), "{options:?}: {refused}");
        }
        for access in DelegateAccess::ALL {
            let copied = delegate(&["--copy", "current", "--access", access.id()]);
            assert_eq!(copied.is_err(), access.limited(), "{access:?}");
            assert_eq!(
                delegate(&["--copy", "system", "--access", access.id()]).is_err(),
                access.limited(),
                "{access:?}"
            );
            assert!(delegate(&["--copy", "none", "--access", access.id()]).is_ok());
        }
        assert!(read(&["launch", "Book", "--copy", "current", "--compare-with", base]).is_err());
    }

    #[test]
    fn every_option_of_a_task_needs_one_usable_value() {
        for (name, value) in [
            ("--key", "again"),
            ("--purpose", "Count the pears"),
            ("--access", "commands"),
            ("--child", "t-child"),
            ("--context", "Twelve pears"),
            ("--done-when", "Give a total"),
            ("--stop-when", "No source"),
            ("--deadline", "2030-06-01T18:00:00Z"),
            ("--copy", "current"),
        ] {
            assert!(delegate(&[name, value]).is_ok(), "{name}");
            assert!(delegate(&[name, value, name, value]).is_err(), "{name}");
            assert!(delegate(&[name]).is_err(), "{name}");
            assert!(delegate(&[name, " "]).is_err(), "{name}");
        }
        for name in ["--done-when", "--stop-when"] {
            assert!(delegate(&[name, &"é".repeat(2048)]).is_ok());
            assert!(delegate(&[name, &"é".repeat(2049)]).is_err());
        }
        assert!(delegate(&["--context", &"x".repeat(65536)]).is_ok());
        assert!(delegate(&["--context", &"x".repeat(65537)]).is_err());
        for flags in [
            ["--child", "--key"],
            ["--file", " "],
            ["--exclude", " "],
            ["--tools", "commands"],
            ["--messages", "on"],
            ["--deadline", "soon"],
            ["--deadline", "2030-06-01T18:00:00"],
        ] {
            assert!(delegate(&flags).is_err(), "{flags:?}");
        }
    }

    #[test]
    fn a_task_can_ask_for_every_access_a_request_may_name() {
        for access in DelegateAccess::ALL {
            let asked = delegate(&["--access", access.id()]).map(|request| request.assignments[0].access);
            assert_eq!(asked, Ok(Some(access)));
        }
        for unknown in ["write", "read-only"] {
            assert!(delegate(&["--access", unknown]).unwrap_err().contains("files-only"));
        }
    }

    #[test]
    fn selected_text_can_look_like_an_option() {
        for sample in ["--- a/old\n+++ b/new", "--model", "-- SQL comment"] {
            let request = delegate(&["--context", sample]).unwrap();
            assert_eq!(request.assignments[0].context.as_deref(), Some(sample));
        }
    }

    #[test]
    fn archive_and_delete_take_exactly_one_thread() {
        for op in ["archive", "delete"] {
            let flag = format!("--{op}");
            assert_eq!(
                read(&[&flag, "t-example"]),
                Ok(Command::Lifecycle {
                    op: op.into(),
                    thread: "t-example".into()
                })
            );
            assert!(read(&[&flag]).is_err());
            assert!(read(&[&flag, "t-example", "extra"]).is_err());
            assert!(read(&[&flag, "--list"]).is_err());
        }
    }

    #[test]
    fn a_project_conversation_takes_launch_choices_and_keeps_independent_launches_distinct() {
        for args in [
            &["Book"][..],
            &[
                "p-book",
                "--key",
                "chapter",
                "--folder",
                "/work/book",
                "--mode",
                "ask-first",
                "Read",
            ],
            &[
                "Book",
                "--harness",
                "work",
                "--model",
                "writer",
                "--effort",
                "high",
                "--switch",
                "fast=on",
                "Go",
            ],
            &["p-book", "--use-copy", "c-one", "Continue"],
            &["Book", "--copy", "current", "--exclude", "large", "--", "--help"],
        ] {
            let Ok(Command::Launch(expected)) = read(&[&["launch"][..], args].concat()) else {
                panic!()
            };
            assert_eq!(read(&[&["project"][..], args].concat()), Ok(Command::Project(expected)));
        }
        for args in [
            &["project"][..],
            &["project", "--no-project"],
            &["project", "Book", "--title", "New"],
        ] {
            assert!(read(args).is_err());
        }
    }

    #[test]
    fn project_goal_controls_never_turn_into_a_launch_or_send() {
        for args in [
            &["--status"][..],
            &["--goal-history", "g-1"],
            &["--add-goal", "Review", "--from", "t-1", "1"],
            &["--edit-goal", "g-1", "--expect", "2", "Edit", "--stop-when", ""],
            &[
                "--correct-goal",
                "g-1",
                "--expect",
                "2",
                "Revise",
                "--done-when",
                "Read",
            ],
            &[
                "--for-goal",
                "g-1",
                "--expect",
                "6",
                "--delegate",
                "Reviewer",
                "--key",
                "chapter",
                "Check",
            ],
            &[
                "--for-goal",
                "g-1",
                "--expect",
                "6",
                "--key",
                "chapter",
                "--delegate",
                "Reviewer",
                "Check",
            ],
            &[
                "--finish-goal",
                "g-1",
                "--expect",
                "2",
                "--key",
                "00000000000000000000000000000001",
            ],
            &["--reopen-goal", "g-1", "--expect", "3"],
            &["--stop-goal", "g-1", "--expect", "4"],
            &["--resume-goal", "g-1", "--expect", "5"],
            &[
                "--for-goal",
                "g-1",
                "--expect",
                "6",
                "--key",
                "chapter",
                "Check one chapter",
            ],
        ] {
            assert!(matches!(
                read(&[&["project", "Book"][..], args].concat()),
                Ok(Command::Goals(_))
            ));
            assert!(read(&[&["launch", "Book"][..], args].concat()).is_err());
        }
        for args in [
            &["--status", "Send"][..],
            &["--model", "writer", "--status"],
            &["--goal-history"],
            &["--add-goal", "Review"],
            &["--add-goal", "Review", "--from", "t-1", "0"],
            &["--edit-goal", "g-1", "Review"],
            &["--correct-goal", "g-1", "--expect", "0", "Revise"],
            &["--correct-goal", "g-1", "--expect", "2", "  "],
            &[
                "--correct-goal",
                "g-1",
                "--expect",
                "2",
                "Revise",
                "--delegate",
                "Reviewer",
            ],
            &["--for-goal", "g-1", "--expect", "6", "--delegate", "Reviewer"],
            &[
                "--for-goal",
                "g-1",
                "--expect",
                "6",
                "--delegate",
                "First",
                "--delegate",
                "Second",
                "Check",
            ],
            &[
                "--edit-goal",
                "g-1",
                "--expect",
                "1",
                "Review",
                "--done-when",
                "",
                "--done-when",
                "",
            ],
            &["--finish-goal", "g-1", "--expect", "2", "--key", "short"],
            &["--finish-goal", "g-1", "--expect", "2", "--stop-when", "Later"],
            &["--reopen-goal", "g-1", "--expect", "18446744073709551615"],
            &["--stop-goal", "g-1"],
            &["--resume-goal", "g-1", "--expect", "0"],
            &["--for-goal", "g-1", "--expect", "7"],
            &["--for-goal", "g-1", "--expect", "7", "--mode", "full-access", "Start"],
            &[
                "--for-goal",
                "g-1",
                "--expect",
                "7",
                "--key",
                "first",
                "--key",
                "second",
                "Start",
            ],
        ] {
            assert!(read(&[&["project", "Book"][..], args].concat()).is_err(), "{args:?}");
        }
        assert!(
            matches!(read(&["project","Book","--","--status"]), Ok(Command::Project(command)) if command.message.as_deref() == Some("--status"))
        );
    }

    #[test]
    fn the_command_line_is_read_as_the_usage_has_it() {
        let id = || Some("t-k3f9q2xz".to_string());
        assert_eq!(
            read(&[]),
            Ok(Command::Talk {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
            })
        );
        assert_eq!(
            read(&["what is my hostname?"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                delegate: None,
                message: "what is my hostname?".into()
            })
        );
        assert_eq!(
            read(&["what", "time", "is", "it"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                delegate: None,
                message: "what time is it".into()
            })
        );
        assert_eq!(
            read(&["--harness", "work-oc", "hello"]),
            Ok(Command::Once {
                resumed: None,
                instance: Some("work-oc".into()),
                model: None,
                mode: None,
                delegate: None,
                message: "hello".into(),
            })
        );
        assert_eq!(
            read(&["--harness", "work-oc"]),
            Ok(Command::Talk {
                resumed: None,
                instance: Some("work-oc".into()),
                model: None,
                mode: None,
            })
        );
        assert_eq!(read(&["--list"]), Ok(Command::List));
        assert_eq!(
            read(&["activity"]),
            Ok(Command::Activity(crowbar_protocol::lever::ActivityAction::Read))
        );
        assert_eq!(
            read(&["activity", "--stop", "t-a"]),
            Ok(Command::Activity(crowbar_protocol::lever::ActivityAction::Preview {
                thread: "t-a".into()
            }))
        );
        assert!(read(&["activity", "--stop", "t-a", "--confirm", "yes"]).is_err());
        assert!(read(&["activity", "--confirm", &"a".repeat(64)]).is_err());
        assert_eq!(read(&["decisions"]), Ok(Command::Decisions));
        assert!(read(&["decisions", "yes"]).is_err());
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz"]),
            Ok(Command::Talk {
                resumed: id(),
                instance: None,
                model: None,
                mode: None,
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "and then?"]),
            Ok(Command::Once {
                resumed: id(),
                instance: None,
                model: None,
                mode: None,
                delegate: None,
                message: "and then?".into()
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--model", "stub/stub-2"]),
            Ok(Command::SetModel {
                thread: "t-k3f9q2xz".into(),
                instance: None,
                model: "stub/stub-2".into(),
            })
        );
        assert_eq!(
            read(&[
                "--resume",
                "t-k3f9q2xz",
                "--harness",
                "claude-code",
                "--model",
                "sonnet"
            ]),
            Ok(Command::SetModel {
                thread: "t-k3f9q2xz".into(),
                instance: Some("claude-code".into()),
                model: "sonnet".into(),
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--harness", "claude-code"]),
            Ok(Command::Talk {
                resumed: id(),
                instance: Some("claude-code".into()),
                model: None,
                mode: None,
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--harness", "claude-code", "continue here"]),
            Ok(Command::Once {
                resumed: id(),
                instance: Some("claude-code".into()),
                model: None,
                mode: None,
                delegate: None,
                message: "continue here".into(),
            })
        );
        assert_eq!(
            read(&[
                "--resume",
                "t-k3f9q2xz",
                "--harness",
                "claude-code",
                "--model",
                "sonnet",
                "continue here",
            ]),
            Ok(Command::Once {
                resumed: id(),
                instance: Some("claude-code".into()),
                model: Some("sonnet".into()),
                mode: None,
                delegate: None,
                message: "continue here".into(),
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--harness", "claude-code", "--", "--list"]),
            Ok(Command::Once {
                resumed: id(),
                instance: Some("claude-code".into()),
                model: None,
                mode: None,
                delegate: None,
                message: "--list".into(),
            })
        );
        assert_eq!(
            read(&["--model", "stub/stub-2", "hello"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: Some("stub/stub-2".into()),
                mode: None,
                delegate: None,
                message: "hello".into(),
            })
        );
        assert_eq!(
            read(&["--stop", "t-k3f9q2xz"]),
            Ok(Command::Stop {
                thread: "t-k3f9q2xz".into()
            })
        );
        assert_eq!(
            read(&["stop-command", "parent", "act-1"]),
            Ok(Command::StopRunning {
                thread: "parent".into(),
                act: "act-1".into(),
            })
        );
        assert_eq!(
            read(&["withdraw-task", "parent", "task-1"]),
            Ok(Command::WithdrawTask {
                thread: "parent".into(),
                task: "task-1".into(),
            })
        );
        for (op, action) in [
            ("pause-group", GroupAction::Pause),
            ("resume-group", GroupAction::Resume),
        ] {
            assert_eq!(
                read(&[op, "parent", "g-1"]),
                Ok(Command::GroupActivity {
                    thread: "parent".into(),
                    group: "g-1".into(),
                    action,
                })
            );
            for args in [
                &[op][..],
                &[op, "parent"],
                &[op, "parent", ""],
                &[op, "parent", "--stop"],
                &[op, "parent", "two", "groups"],
            ] {
                assert!(read(args).is_err(), "{args:?}");
            }
        }
        assert_eq!(
            read(&["stop-group", "parent", "g-1"]),
            Ok(Command::StopGroup {
                thread: "parent".into(),
                group: "g-1".into(),
            })
        );
        for args in [
            &["stop-command"][..],
            &["stop-command", "parent"],
            &["stop-command", "parent", ""],
            &["stop-command", "parent", "--stop"],
            &["stop-command", "parent", "one", "two"],
            &["withdraw-task", "parent"],
            &["withdraw-task", "parent", "--stop"],
            &["withdraw-task", "parent", "task-1", "task-2"],
            &["stop-group"][..],
            &["stop-group", "parent"],
            &["stop-group", "parent", ""],
            &["stop-group", "parent", "--stop"],
            &["stop-group", "parent", "one", "two"],
        ] {
            assert!(read(args).is_err());
        }
        assert_eq!(read(&["modes"]), Ok(Command::Modes { instance: None }));
        assert_eq!(
            read(&["modes", "--harness", "work"]),
            Ok(Command::Modes {
                instance: Some("work".into())
            })
        );
        assert!(read(&["modes", "--harness", ""]).is_err());
        assert_eq!(read(&["models"]), Ok(Command::Models { instance: None }));
        assert_eq!(
            read(&["models", "--harness", "work"]),
            Ok(Command::Models {
                instance: Some("work".into())
            })
        );
        assert_eq!(
            read(&["switches", "stub/stub-1", "--harness", "work"]),
            Ok(Command::Switches {
                instance: Some("work".into()),
                model: "stub/stub-1".into()
            })
        );
        assert!(read(&["switches"]).is_err());
        assert_eq!(
            read(&["efforts", "stub/stub-1"]),
            Ok(Command::Efforts {
                instance: None,
                model: "stub/stub-1".into()
            })
        );
        assert_eq!(
            read(&["efforts", "--harness", "work", "stub/stub-1"]),
            Ok(Command::Efforts {
                instance: Some("work".into()),
                model: "stub/stub-1".into()
            })
        );
        assert_eq!(
            read(&["commands"]),
            Ok(Command::Commands {
                instance: None,
                thread: None
            })
        );
        assert_eq!(
            read(&["commands", "--harness", "work"]),
            Ok(Command::Commands {
                thread: None,
                instance: Some("work".into())
            })
        );
        assert_eq!(
            read(&["commands", "--resume", "t-one"]),
            Ok(Command::Commands {
                instance: None,
                thread: Some("t-one".into())
            })
        );
        assert_eq!(read(&["harnesses"]), Ok(Command::Harnesses));
        assert_eq!(
            read(&["harnesses", "check"]),
            Ok(Command::HarnessesCheck { instance: None })
        );
        assert_eq!(
            read(&["harnesses", "check", "opencode"]),
            Ok(Command::HarnessesCheck {
                instance: Some("opencode".into())
            })
        );
        assert_eq!(
            read(&["harnesses", "remove", "custom"]),
            Ok(Command::HarnessesRemove { id: "custom".into() })
        );
        assert_eq!(
            read(&["harnesses", "reset", "opencode"]),
            Ok(Command::HarnessesReset { id: "opencode".into() })
        );
        assert_eq!(
            read(&[
                "harnesses",
                "add",
                "my-acp",
                "acp",
                "/usr/local/bin/my-acp",
                "--name",
                "My ACP",
                "--arg",
                "--stdio",
                "--env",
                "FOO=bar",
                "--off",
            ]),
            Ok(Command::HarnessesAdd(AddHarnessArgs {
                id: "my-acp".into(),
                kind: HarnessKind::Acp,
                program: "/usr/local/bin/my-acp".into(),
                name: Some("My ACP".into()),
                accent: None,
                config_dir: None,
                args: vec!["--stdio".into()],
                env: BTreeMap::from([("FOO".into(), "bar".into())]),
                enabled: false,
            }))
        );
        assert_eq!(read(&["default-start"]), Ok(Command::DefaultStart { update: None }));
        assert_eq!(
            read(&["default-start", "--harness", "work", "--model", "m/1"]),
            Ok(Command::DefaultStart {
                update: Some(NewThreadStart {
                    remembered_modes: Default::default(),
                    instance: Some("work".into()),
                    model: Some("m/1".into()),
                    effort: None,
                    switches: Default::default(),
                    mode: None,
                })
            })
        );
        assert_eq!(read(&["waits"]), Ok(Command::Waits));
        assert_eq!(read(&["end-wait", "w-1"]), Ok(Command::EndWait { wait: "w-1".into() }));
        assert!(read(&["end-wait"]).is_err());
        assert!(read(&["waits", "now"]).is_err());
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--effort", "high"]),
            Ok(Command::SetEffort {
                thread: "t-k3f9q2xz".into(),
                effort: "high".into()
            })
        );
        assert!(read(&["--effort", "high"]).is_err());
        for (value, on) in [("fast=on", true), ("fast=off", false)] {
            assert_eq!(
                read(&["--resume", "t-k3f9q2xz", "--switch", value]),
                Ok(Command::SetSwitch {
                    thread: "t-k3f9q2xz".into(),
                    switch: "fast".into(),
                    on
                })
            );
        }
        for args in [
            &["--switch", "fast=on"][..],
            &["--resume", "t-k3f9q2xz", "--switch", "fast"],
            &["--resume", "t-k3f9q2xz", "--switch", "=on"],
            &["--resume", "t-k3f9q2xz", "--switch", "fast=yes"],
            &["--resume", "t-k3f9q2xz", "--switch", "fast=on", "and a request"],
            &["--resume", "t-k3f9q2xz", "--switch", "fast=on", "--", "and a request"],
            &["--resume", "t-k3f9q2xz", "--switch", "fast=on", "--effort", "high"],
        ] {
            assert!(read(args).is_err(), "{args:?}");
        }
        assert!(read(&["--resume", "t-k3f9q2xz", "--effort", "high", "and a request"]).is_err());
        assert!(read(&["efforts"]).is_err());
        assert_eq!(
            read(&["free-models"]),
            Ok(Command::FreeModels {
                instance: None,
                enabled: None
            })
        );
        assert_eq!(
            read(&["free-models", "on"]),
            Ok(Command::FreeModels {
                instance: None,
                enabled: Some(true)
            })
        );
        assert_eq!(
            read(&["free-models", "off"]),
            Ok(Command::FreeModels {
                instance: None,
                enabled: Some(false)
            })
        );
        assert_eq!(
            read(&["free-models", "--harness", "work", "on"]),
            Ok(Command::FreeModels {
                instance: Some("work".into()),
                enabled: Some(true)
            })
        );
        assert_eq!(read(&["login"]), Ok(Command::Login { instance: None }));
        assert_eq!(
            read(&["login", "--harness", "work"]),
            Ok(Command::Login {
                instance: Some("work".into())
            })
        );
        assert_eq!(
            read(&["login", "crowbar-agent-signin://claude-work"]),
            Ok(Command::Login {
                instance: Some("claude-work".into())
            })
        );
        assert_eq!(read(&["status"]), Ok(Command::Status));
        assert_eq!(read(&["--help"]), Ok(Command::Help));
        assert_eq!(read(&["--version"]), Ok(Command::Version));
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--mode", "full-access"]),
            Ok(Command::SetMode {
                thread: "t-k3f9q2xz".into(),
                mode: "full-access".into(),
            })
        );
        assert_eq!(
            read(&["--mode", "plan", "look around"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: Some("plan".into()),
                delegate: None,
                message: "look around".into(),
            })
        );
        assert_eq!(
            read(&["--mode", "full-access"]),
            Ok(Command::Talk {
                resumed: None,
                instance: None,
                model: None,
                mode: Some("full-access".into()),
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--answer", "r-1a2b3c4d5e6f", "once"]),
            Ok(Command::Answer {
                thread: "t-k3f9q2xz".into(),
                request: "r-1a2b3c4d5e6f".into(),
                answer: "once".into(),
            })
        );
        for mode in ["ask-first", "remember-plan"] {
            assert_eq!(
                read(&["--resume", "t-k3f9q2xz", "--answer", "r-1a2b3c4d5e6f", mode]),
                Ok(Command::Answer {
                    thread: "t-k3f9q2xz".into(),
                    request: "r-1a2b3c4d5e6f".into(),
                    answer: mode.to_owned(),
                })
            );
        }
        assert_eq!(read(&["default-mode"]), Ok(Command::DefaultMode { mode: None }));
        assert_eq!(
            read(&["default-mode", "full-access"]),
            Ok(Command::DefaultMode {
                mode: Some("full-access".into())
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--project", "alpha"]),
            Ok(Command::MakeProject {
                thread: "t-k3f9q2xz".into(),
                name: Some("alpha".into()),
                place: None,
                path: None,
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--project", "beta", "--place", "~/Code"]),
            Ok(Command::MakeProject {
                thread: "t-k3f9q2xz".into(),
                name: Some("beta".into()),
                place: Some("~/Code".into()),
                path: None,
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--path", "~/Work/existing"]),
            Ok(Command::MakeProject {
                thread: "t-k3f9q2xz".into(),
                name: None,
                place: None,
                path: Some("~/Work/existing".into()),
            })
        );
        assert_eq!(
            read(&[
                "--resume",
                "t-k3f9q2xz",
                "--delegate",
                "codex/gpt-5.4/high",
                "check this diff",
            ]),
            Ok(Command::Once {
                resumed: id(),
                instance: None,
                model: None,
                mode: None,
                delegate: Some("codex/gpt-5.4/high".into()),
                message: "check this diff".into(),
            })
        );
        assert_eq!(
            read(&["--delegate", "codex", "review this"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                delegate: Some("codex".into()),
                message: "review this".into(),
            })
        );
        assert!(read(&["--delegate", "codex"]).is_err());
        assert!(read(&["--delegate"]).is_err());
        assert!(read(&["--delegate", " ", "hi"]).is_err());
        assert!(read(&["--delegate", "a", "--delegate", "b", "hi"]).is_err());
    }

    #[test]
    fn a_request_that_starts_with_a_commands_name_goes_after_two_dashes_or_in_quotes() {
        assert_eq!(
            read(&["--", "status", "of", "my", "disk"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                delegate: None,
                message: "status of my disk".into()
            })
        );
        assert_eq!(
            read(&["status of my disk"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                delegate: None,
                message: "status of my disk".into()
            })
        );
        assert_eq!(
            read(&["--", "login", "to", "what"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                delegate: None,
                message: "login to what".into()
            })
        );
        assert_eq!(
            read(&["--", "--list"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                delegate: None,
                message: "--list".into()
            })
        );
        assert_eq!(
            read(&["what", "does", "-h", "do"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                delegate: None,
                message: "what does -h do".into()
            })
        );
    }

    #[test]
    fn a_command_line_that_asks_for_nothing_the_client_does_is_refused() {
        for line in [
            &["--resume"][..],
            &["tasks"][..],
            &["tasks", " "][..],
            &["tasks", "thread", "other"][..],
            &["recover"][..],
            &["recover", "parent", "--remaining"][..],
            &["recover", "parent", "--task", ""][..],
            &["recover", "parent", "--send-again", "t", "--yes"][..],
            &["recover", "parent", "--return", "--task"][..],
            &["recover", "parent", "--all", "group"][..],
            &["promote"][..],
            &["promote", " "][..],
            &["promote", "--yes"][..],
            &["promote", "thread", "yes"][..],
            &["delegate"][..],
            &[
                "delegate",
                "parent",
                "0",
                "--harness",
                "h",
                "--model",
                "m",
                "--effort",
                "e",
                "Check.",
            ][..],
            &["delegate", "parent", "1", "--harness", "h", "--model", "m", "Check."][..],
            &[
                "delegate",
                "parent",
                "1",
                "--harness",
                "h",
                "--model",
                "m",
                "--effort",
                "e",
                "--key",
                "Check.",
            ][..],
            &[
                "delegate",
                "parent",
                "1",
                "--harness",
                "h",
                "--model",
                "m",
                "--effort",
                "e",
                "--effort",
                "e",
                "Check.",
            ][..],
            &["targets"][..],
            &["targets", "--harness"][..],
            &["targets", "thread", "--harness"][..],
            &["targets", "thread", "--harness", " "][..],
            &["targets", "thread", "extra"][..],
            &["targets", "thread", "--work"][..],
            &["--harness"][..],
            &["--harness", " "][..],
            &["--harness", "a", "--harness", "b"][..],
            &["--resume", "t-k3f9q2xz", "--harness", "a", "--mode", "plan"][..],
            &[
                "--resume",
                "t-k3f9q2xz",
                "--harness",
                "a",
                "--model",
                "m",
                "--mode",
                "plan",
            ][..],
            &["--resume", "t-k3f9q2xz", "--harness", "a", "--effort", "high"][..],
            &["--resume", "t-k3f9q2xz", "--harness", "a", "--project", "alpha"][..],
            &["--resume", "t-k3f9q2xz", "--harness", "a", "--unqueue", "q-1"][..],
            &["--resume", "t-k3f9q2xz", "--harness", "a", "--answer", "r-1", "once"][..],
            &["--model"][..],
            &["--model", " "][..],
            &["--stop"][..],
            &["--list", "now"],
            &["--list", "--resume", "t-k3f9q2xz"],
            &["--list", "--model", "stub/stub-1"],
            &["--stop", "t-k3f9q2xz", "extra"],
            &["--stop", "t-k3f9q2xz", "--resume", "t-k3f9q2xz"],
            &["--stop", "t-k3f9q2xz", "--model", "stub/stub-1"],
            &["--frobnicate"],
            &["status", "now"],
            &["models", "now"],
            &["login", "now"],
            &["free-models", "maybe"],
            &["harnesses", "bogus"],
            &["harnesses", "remove"],
            &["harnesses", "reset"],
            &["harnesses", "add", "only-one"],
            &["--mode"][..],
            &["--answer", "r-1"][..],
            &["--answer", "r-1", "once"][..],
            &["--resume", "t-k3f9q2xz", "--answer", "r-1", "once", "extra"][..],
            &["--resume", "t-k3f9q2xz", "--model", "m", "--mode", "plan"][..],
            &["--list", "--mode", "plan"][..],
            &["default-mode", "plan", "now"][..],
            &["default-start", "--clear", "--harness", "work"][..],
            &["free-models", "on", "extra"],
            &["--"],
            &["--resume", "t-k3f9q2xz", "--"],
            &["--", " "],
            &["--resume", "t-k3f9q2xz", "--resume", "t-other"],
            &["--model", "a", "--model", "b"],
            &["--stop", "t-k3f9q2xz", "--stop", "t-other"],
            &["--list", "--list"],
            &["--project", "alpha"],
            &["--resume", "t-k3f9q2xz", "--project"],
            &["--resume", "t-k3f9q2xz", "--project", " "],
            &["--resume", "t-k3f9q2xz", "--place", "~/Code"],
            &["--resume", "t-k3f9q2xz", "--project", "a", "--path", "~/x"],
            &[
                "--resume",
                "t-k3f9q2xz",
                "--project",
                "a",
                "--place",
                "~/Code",
                "--path",
                "~/x",
            ],
            &["--resume", "t-k3f9q2xz", "--project", "a", "hello"],
        ] {
            assert!(read(line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn parse_kind_accepts_known_words_and_names_expected_ones_otherwise() {
        assert_eq!(parse_kind("opencode"), Ok(HarnessKind::OpenCode));
        assert_eq!(parse_kind("claude-code"), Ok(HarnessKind::ClaudeCode));
        assert_eq!(parse_kind("antigravity"), Ok(HarnessKind::Antigravity));
        assert_eq!(parse_kind("acp"), Ok(HarnessKind::Acp));
        assert_eq!(
            parse_kind("unknown"),
            Err("unknown harness kind `unknown` (use opencode, claude-code, codex, antigravity, acp)".to_string())
        );
        assert_eq!(
            parse_kind("OpenCode"),
            Err("unknown harness kind `OpenCode` (use opencode, claude-code, codex, antigravity, acp)".to_string())
        );
        assert_eq!(
            parse_kind(""),
            Err("unknown harness kind `` (use opencode, claude-code, codex, antigravity, acp)".to_string())
        );
    }

    #[test]
    fn capability_status_and_generate_image_parse_flags_cleanly() {
        assert_eq!(read(&["capabilities"]), Ok(Command::CapabilityStatus { json: false }));
        assert_eq!(
            read(&["capability-status", "--json"]),
            Ok(Command::CapabilityStatus { json: true })
        );
        assert!(read(&["capabilities", "--bogus"]).is_err());

        let parsed = read(&[
            "generate-image",
            "--reference",
            "a.png",
            "--reference",
            "b.jpg",
            "--aspect-ratio",
            "16:9",
            "--size",
            "2K",
            "--output",
            "out.png",
            "--provider",
            "openai",
            "--model",
            "gpt-image-1",
            "--json",
            "A",
            "mountain",
            "sunrise",
        ])
        .unwrap();
        assert_eq!(
            parsed,
            Command::GenerateImage(GenerateImageArgs {
                prompt: "A mountain sunrise".to_string(),
                reference_images: vec!["a.png".to_string(), "b.jpg".to_string()],
                aspect_ratio: Some("16:9".to_string()),
                size: Some("2K".to_string()),
                output_path: Some("out.png".to_string()),
                provider: Some("openai".to_string()),
                harness: None,
                model: Some("gpt-image-1".to_string()),
                json: true,
            })
        );
        for flag in [
            "--reference",
            "--aspect-ratio",
            "--size",
            "--output",
            "--provider",
            "--harness",
            "--model",
        ] {
            for value in ["", " ", "--json"] {
                assert!(read(&["generate-image", flag, value, "prompt"]).is_err());
            }
            if flag != "--reference" {
                assert!(read(&["generate-image", flag, "first", flag, "second", "prompt"]).is_err());
            }
        }
        let parsed_harness = read(&["generate-image", "--harness", "builtin-antigravity", "A", "bridge"]).unwrap();
        assert_eq!(
            parsed_harness,
            Command::GenerateImage(GenerateImageArgs {
                prompt: "A bridge".to_string(),
                reference_images: Vec::new(),
                aspect_ratio: None,
                size: None,
                output_path: None,
                provider: None,
                harness: Some("builtin-antigravity".to_string()),
                model: None,
                json: false,
            })
        );
        assert!(read(&["generate-image", "--provider", "x", "--harness", "x", "prompt"]).is_err());
        assert!(read(&["generate-image"]).is_err());
        assert!(read(&["generate-image", "--unknown", "prompt"]).is_err());
    }
}
