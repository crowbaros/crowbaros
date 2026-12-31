use crate::common;

use common::TempDir;
use common::fake_harness::FakeHarnessHandle;
use crowbar_lever::harness::{HarnessCapabilities, HarnessConfig};
use crowbar_lever::log::Log;
use crowbar_lever::service::{
    DEFAULT_DISCOVERY_DEBOUNCE, DEFAULT_IDLE_TIMEOUT, DEFAULT_STOP_TIMEOUT, DEFAULT_WAKE_QUIET, Service, unix_now,
};
use crowbar_lever::store::Store;
use crowbar_protocol::lever::{
    CapabilitySettings, ClientRequest, FindNotes, ForgetNote, HarnessInstanceConfig, HarnessKind, InstanceModelsConfig,
    KeepNote, LastPick, NewThreadStart, NoteDraft, NoteKind, ProviderConfig, ProviderKind, SecretValue, TitleModel,
    TurnText,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const NO_SUCH_OP: &str = "no-such-op";
const NO_SUCH_THREAD: &str = "no-such-thread";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Socket {
    Surface,
    Person,
    Tool,
}

const EVERY_SOCKET: [Socket; 3] = [Socket::Surface, Socket::Person, Socket::Tool];
const SURFACE_AND_PERSON: &[Socket] = &[Socket::Surface, Socket::Person];
const SURFACE: &[Socket] = &[Socket::Surface];
const PERSON: &[Socket] = &[Socket::Person];
const TOOL: &[Socket] = &[Socket::Tool];

fn sockets_that_take(request: &ClientRequest) -> &'static [Socket] {
    match request {
        ClientRequest::Status
        | ClientRequest::Watch
        | ClientRequest::List { .. }
        | ClientRequest::InspectActivity { .. }
        | ClientRequest::Decisions { .. }
        | ClientRequest::Resume { .. }
        | ClientRequest::PromoteSide { .. }
        | ClientRequest::RecoverTasks(_)
        | ClientRequest::Promote { .. }
        | ClientRequest::Tasks { .. }
        | ClientRequest::ReadTurns { .. }
        | ClientRequest::ReadChanges { .. }
        | ClientRequest::ReadText { .. }
        | ClientRequest::LaunchThread(_)
        | ClientRequest::Send { .. }
        | ClientRequest::ReadAttachment { .. }
        | ClientRequest::Stop { .. }
        | ClientRequest::StopSubagent { .. }
        | ClientRequest::SteerSubagent { .. }
        | ClientRequest::StopCommand { .. }
        | ClientRequest::WithdrawTask { .. }
        | ClientRequest::PauseGroup { .. }
        | ClientRequest::ResumeGroup { .. }
        | ClientRequest::StopGroup { .. }
        | ClientRequest::StopAll
        | ClientRequest::Answer { .. }
        | ClientRequest::AnswerSecret { .. }
        | ClientRequest::AnswerShare { .. }
        | ClientRequest::Unqueue { .. }
        | ClientRequest::Archive { .. }
        | ClientRequest::FinishThread { .. }
        | ClientRequest::AnswerClosing { .. }
        | ClientRequest::Delete { .. }
        | ClientRequest::Rename { .. }
        | ClientRequest::RegenerateTitle { .. }
        | ClientRequest::MarkUnread { .. }
        | ClientRequest::Seen { .. }
        | ClientRequest::Transcript { .. }
        | ClientRequest::ListProjects(_)
        | ClientRequest::UpdateProject(_)
        | ClientRequest::ProjectGoals(_)
        | ClientRequest::ChangeGoal(_)
        | ClientRequest::ProjectNotes(_)
        | ClientRequest::LinkedProject(_)
        | ClientRequest::PairedThreads(_)
        | ClientRequest::KeepNote(_)
        | ClientRequest::ForgetNote(_)
        | ClientRequest::RemoveProject { .. }
        | ClientRequest::PreviewProjectArchive { .. }
        | ClientRequest::ArchiveProject { .. }
        | ClientRequest::RestoreProject { .. }
        | ClientRequest::RunProjectScript(_)
        | ClientRequest::CancelProjectScript(_)
        | ClientRequest::Projects { .. }
        | ClientRequest::ForkThread(_)
        | ClientRequest::ChooseForkCopy(_)
        | ClientRequest::CreateProjectCopy(_)
        | ClientRequest::ProjectCopies(_)
        | ClientRequest::IntegrateCopies(_)
        | ClientRequest::ReviewCopies(_)
        | ClientRequest::Versions(_)
        | ClientRequest::RemoveCopies(_)
        | ClientRequest::CheckWorkFolder(_)
        | ClientRequest::PreviewRecoveryPoint(_)
        | ClientRequest::RestoreRecoveryPoint(_)
        | ClientRequest::CancelProjectCopy(_)
        | ClientRequest::OpenProject { .. }
        | ClientRequest::AddProjectFolder { .. }
        | ClientRequest::ChooseProject { .. }
        | ClientRequest::RecoverProjectFolder(_)
        | ClientRequest::MoveToProject(_)
        | ClientRequest::MakeProject { .. }
        | ClientRequest::ListDirs { .. }
        | ClientRequest::DelegateTargets { .. }
        | ClientRequest::Models { .. }
        | ClientRequest::SetFreeModels { .. }
        | ClientRequest::SetModel { .. }
        | ClientRequest::Efforts { .. }
        | ClientRequest::SetEffort { .. }
        | ClientRequest::SetSwitch { .. }
        | ClientRequest::Commands { .. }
        | ClientRequest::RememberMode { .. }
        | ClientRequest::SetMode { .. }
        | ClientRequest::SetDefaultMode { .. }
        | ClientRequest::Instances
        | ClientRequest::CheckInstances { .. }
        | ClientRequest::SetLastPick { .. }
        | ClientRequest::Waits { .. }
        | ClientRequest::SearchHistory(_)
        | ClientRequest::TaskEvidence { .. }
        | ClientRequest::Guidance(_)
        | ClientRequest::EndWait { .. } => SURFACE_AND_PERSON,
        ClientRequest::AddInstance { .. }
        | ClientRequest::UpdateInstance { .. }
        | ClientRequest::InstanceAccess { .. }
        | ClientRequest::InstanceRevision { .. }
        | ClientRequest::UpdateInstanceIfUnchanged { .. }
        | ClientRequest::RemoveInstance { .. }
        | ClientRequest::ResetInstance { .. }
        | ClientRequest::SetInstanceSecret { .. }
        | ClientRequest::RemoveInstanceSecret { .. }
        | ClientRequest::SetNewThread { .. }
        | ClientRequest::Delegate(_)
        | ClientRequest::SetProjectDelegation { .. }
        | ClientRequest::SetProjectStart(_)
        | ClientRequest::CopyStorage
        | ClientRequest::SetCopyRetention(_)
        | ClientRequest::SetDelegation { .. }
        | ClientRequest::SetTitleModel { .. }
        | ClientRequest::McpServers
        | ClientRequest::PreviewMcpServers
        | ClientRequest::ImportMcpServers(_)
        | ClientRequest::CheckMcpServer { .. }
        | ClientRequest::ChangeMcpServers(_)
        | ClientRequest::AgentHome(_)
        | ClientRequest::Fleet(_)
        | ClientRequest::RemoteStatus
        | ClientRequest::CapabilityStatus
        | ClientRequest::ThreadImageStatus { .. }
        | ClientRequest::ProjectCapabilityStatus(_)
        | ClientRequest::SetProjectCapabilities { .. }
        | ClientRequest::AddProvider { .. }
        | ClientRequest::UpdateProvider { .. }
        | ClientRequest::RemoveProvider { .. }
        | ClientRequest::SetProviderSecret { .. }
        | ClientRequest::RemoveProviderSecret { .. }
        | ClientRequest::SetCapabilities { .. }
        | ClientRequest::GenerateImage(_)
        | ClientRequest::CancelCapability(_)
        | ClientRequest::TerminalText { .. } => PERSON,
        ClientRequest::OpenGeneratedImage(_)
        | ClientRequest::ReadViewedImage(_)
        | ClientRequest::OpenViewedImage(_)
        | ClientRequest::OpenVideo(_)
        | ClientRequest::ResolveDraft { .. }
        | ClientRequest::Notified { .. }
        | ClientRequest::OpenHistory { .. }
        | ClientRequest::OpenGoalSource(_)
        | ClientRequest::OpenRequest { .. }
        | ClientRequest::OpenDecision { .. }
        | ClientRequest::SideParent { .. }
        | ClientRequest::AskSide(_)
        | ClientRequest::TaskParent { .. }
        | ClientRequest::DrawerThread { .. }
        | ClientRequest::Recheck { .. } => SURFACE,
        ClientRequest::McpListTools { .. } | ClientRequest::McpCall { .. } => TOOL,
    }
}

fn an_instance() -> HarnessInstanceConfig {
    HarnessInstanceConfig {
        id: "added".into(),
        kind: HarnessKind::Acp,
        name: "Added".into(),
        accent: "#6D8191".into(),
        enabled: false,
        program: "no-such-harness".into(),
        config_dir: None,
        args: Vec::new(),
        env: BTreeMap::new(),
        sensitive_env: Vec::new(),
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: true,
        models: InstanceModelsConfig::default(),
        watch_paths: Vec::new(),
    }
}

fn one_request_of_each_kind(folder: &Path) -> Vec<ClientRequest> {
    let thread = || NO_SUCH_THREAD.to_string();
    let server = crowbar_protocol::lever::SharedMcpServer {
        id: "123456789abc".into(),
        revision: "a".repeat(32),
        setup: crowbar_protocol::lever::McpSetup {
            name: "books".into(),
            target: crowbar_protocol::lever::McpTarget::Http {
                address: "https://example.org/mcp".into(),
            },
            variables: Vec::new(),
            enabled: true,
            start_with_session: false,
            excluded: Vec::new(),
        },
    };
    vec![
        ClientRequest::McpServers,
        ClientRequest::PreviewMcpServers,
        ClientRequest::ImportMcpServers(crowbar_protocol::lever::McpSelection {
            preview: "example".into(),
            selected: vec![crowbar_protocol::lever::McpChoice {
                index: 0,
                name: "books".into(),
            }],
        }),
        ClientRequest::CheckMcpServer {
            server: Box::new(server.clone()),
        },
        ClientRequest::ChangeMcpServers(Box::new(crowbar_protocol::lever::McpChange::Remove {
            expected: server,
        })),
        ClientRequest::Status,
        ClientRequest::RemoteStatus,
        ClientRequest::Watch,
        ClientRequest::List {
            watch: false,
            archived: false,
        },
        ClientRequest::Resume {
            thread: thread(),
            conversation: None,
        },
        ClientRequest::SearchHistory(crowbar_protocol::lever::HistoryQuery {
            request: 1,
            text: "summer".into(),
            project: Some("p-1".into()),
            cursor: Some(crowbar_protocol::lever::HistoryCursor { record: 2, part: 1 }),
        }),
        ClientRequest::OpenGoalSource(Box::new(crowbar_protocol::lever::OpenGoalSource {
            version: 1,
            request: 3,
            project: "p-book".into(),
            thread: thread(),
            goal: "g-book".into(),
            revision: 1,
            link: crowbar_protocol::lever::GoalLink {
                thread: thread(),
                turn: 2,
                target: crowbar_protocol::lever::GoalDestination::Source,
            },
        })),
        ClientRequest::OpenHistory {
            request: 2,
            link: crowbar_protocol::lever::HistoryLink {
                thread: thread(),
                project: None,
                position: None,
                point: None,
            },
        },
        ClientRequest::InspectActivity {
            request: 1,
            query: crowbar_protocol::lever::ActivityAction::Read,
        },
        ClientRequest::Decisions { version: 1 },
        ClientRequest::OpenDecision {
            version: 1,
            link: crowbar_protocol::lever::DecisionLink {
                thread: thread(),
                turn: 1,
                target: crowbar_protocol::lever::DecisionTarget::Recovery {
                    group: "g-1".into(),
                    revision: 2,
                },
            },
        },
        ClientRequest::OpenRequest {
            link: crowbar_protocol::lever::RequestLink {
                thread: thread(),
                turn: 1,
                request: "r-1".into(),
                share: true,
            },
        },
        ClientRequest::AskSide(crowbar_protocol::lever::AskSide {
            source: crowbar_protocol::lever::SideSource {
                thread: thread(),
                cwd: "/tmp".into(),
                project: None,
                instance: "fixture".into(),
                model: "fixture".into(),
                effort: "high".into(),
            },
            text: "Why?".into(),
            has_quotes: false,
            draft_key: "1".repeat(32),
        }),
        ClientRequest::PromoteSide {
            thread: thread(),
            parent: "source".into(),
        },
        ClientRequest::SideParent { thread: thread() },
        ClientRequest::TaskParent { thread: thread() },
        ClientRequest::RecoverTasks(crowbar_protocol::lever::RecoverTasks {
            thread: thread(),
            group: "group".into(),
            revision: 1,
            action: crowbar_protocol::lever::RecoveryAction::ResumeRemaining {},
        }),
        ClientRequest::Promote {
            thread: thread(),
            task: "assigned".into(),
        },
        ClientRequest::TaskEvidence { thread: thread() },
        ClientRequest::Recheck {
            thread: thread(),
            task: "assigned".into(),
            text: "Check again".into(),
            has_quotes: false,
            request: None,
        },
        ClientRequest::Tasks {
            thread: thread(),
            before: None,
            watch: false,
        },
        ClientRequest::ReadTurns {
            thread: thread(),
            before: 2,
        },
        ClientRequest::ReadChanges {
            thread: thread(),
            turn: 1,
            file: None,
        },
        ClientRequest::PreviewRecoveryPoint(crowbar_protocol::lever::PreviewRecoveryPoint {
            scope: Default::default(),
            thread: thread(),
            turn: 1,
            restore: None,
        }),
        ClientRequest::RestoreRecoveryPoint(crowbar_protocol::lever::RestoreRecoveryPoint {
            scope: Default::default(),
            thread: thread(),
            turn: 1,
            restore: Some("r-1".into()),
            digest: "0".repeat(32),
            include: vec!["chapter".into()],
        }),
        ClientRequest::ReadText {
            thread: thread(),
            turn: 1,
            text: TurnText::Answer,
            act: None,
            thought: None,
            subagent: None,
            index: None,
            offset: 0,
        },
        ClientRequest::ChooseForkCopy(crowbar_protocol::lever::ChooseForkCopy {
            thread: "t-one".into(),
            project: "p-book".into(),
            copy: "c-edits".into(),
            original: false,
        }),
        ClientRequest::ForkThread(crowbar_protocol::lever::ForkThread {
            thread: thread(),
            key: "example".into(),
            point: Some(crowbar_protocol::lever::ForkPoint {
                turn: 2,
                message: crowbar_protocol::lever::ForkMessage::Message,
            }),
            before: true,
        }),
        ClientRequest::ResolveDraft { key: "a".repeat(32) },
        ClientRequest::Send {
            secrets: Default::default(),
            goal: None,
            conversation: None,
            request: None,
            draft_key: None,
            expected_mode: None,
            expected_start: None,
            project: None,
            thread: Some(thread()),
            retry: None,
            text: "hello".into(),
            has_quotes: false,
            cwd: None,
            workspace: None,
            instance: None,
            mode: None,
            model: None,
            effort: None,
            switches: Default::default(),
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
        },
        ClientRequest::OpenGeneratedImage(crowbar_protocol::lever::OpenGeneratedImage {
            thread: thread(),
            id: "image-1".into(),
            target: crowbar_protocol::lever::GeneratedImageTarget::Viewer,
        }),
        ClientRequest::ReadViewedImage(crowbar_protocol::lever::ViewedImageRequest {
            thread: thread(),
            id: "viewed-1".into(),
        }),
        ClientRequest::OpenViewedImage(crowbar_protocol::lever::ViewedImageRequest {
            thread: thread(),
            id: "viewed-1".into(),
        }),
        ClientRequest::OpenVideo(crowbar_protocol::lever::VideoRequest {
            thread: thread(),
            id: "video-1".into(),
        }),
        ClientRequest::ReadAttachment {
            thread: thread(),
            id: "img-missing".into(),
        },
        ClientRequest::Stop {
            thread: thread(),
            turn: None,
        },
        ClientRequest::StopSubagent {
            thread: thread(),
            subagent: "sub-1".into(),
            run: 1,
        },
        ClientRequest::SteerSubagent {
            thread: thread(),
            subagent: "sub-1".into(),
            run: 1,
            text: "Read chapter two.".into(),
        },
        ClientRequest::StopCommand {
            thread: thread(),
            act: "a-1".into(),
        },
        ClientRequest::WithdrawTask {
            thread: thread(),
            task: "task-missing".into(),
        },
        ClientRequest::PauseGroup {
            thread: thread(),
            group: "g-missing".into(),
        },
        ClientRequest::ResumeGroup {
            thread: thread(),
            group: "g-missing".into(),
        },
        ClientRequest::StopGroup {
            thread: thread(),
            group: "g-missing".into(),
        },
        ClientRequest::StopAll,
        ClientRequest::Answer {
            thread: thread(),
            request: "no-such-request".into(),
            answer: "allow".into(),
            responses: None,
        },
        ClientRequest::AnswerSecret {
            thread: thread(),
            request: "no-such-request".into(),
            values: None,
        },
        ClientRequest::AnswerShare {
            thread: thread(),
            request: "no-such-request".into(),
            answer: "deny".into(),
        },
        ClientRequest::Unqueue {
            thread: thread(),
            queued: "no-such-message".into(),
        },
        ClientRequest::Archive {
            thread: thread(),
            archived: None,
        },
        ClientRequest::FinishThread {
            thread: thread(),
            turns: 1,
            finished: true,
        },
        ClientRequest::Delete {
            thread: thread(),
            reviewed_archive: false,
        },
        ClientRequest::AnswerClosing {
            thread: thread(),
            revision: "r1".into(),
            end: false,
        },
        ClientRequest::Rename {
            thread: thread(),
            title: "A title".into(),
        },
        ClientRequest::RegenerateTitle { thread: thread() },
        ClientRequest::MarkUnread { thread: thread() },
        ClientRequest::Seen { thread: thread() },
        ClientRequest::DrawerThread { thread: Some(thread()) },
        ClientRequest::Transcript { thread: thread() },
        ClientRequest::ListProjects(Default::default()),
        ClientRequest::RunProjectScript(crowbar_protocol::lever::RunProjectScript {
            project: "p-book".into(),
            script_id: "pdf".into(),
            expected_revision: None,
            thread_id: None,
            copy_path: None,
            setup: false,
            request_id: Some("run-1".into()),
        }),
        ClientRequest::CancelProjectScript(crowbar_protocol::lever::CancelProjectScript {
            run_id: "a-test".into(),
        }),
        ClientRequest::RemoveProject {
            project: "p-book".into(),
        },
        ClientRequest::PreviewProjectArchive {
            project: "p-book".into(),
            request: None,
        },
        ClientRequest::ArchiveProject {
            project: "p-book".into(),
            revision: "one".into(),
            request: None,
        },
        ClientRequest::RestoreProject {
            project: "p-book".into(),
            archive: "one".into(),
            request: None,
        },
        ClientRequest::ProjectGoals(crowbar_protocol::lever::ProjectGoals {
            version: 1,
            project: "p-book".into(),
            thread: thread(),
            goal: None,
            source_turn: Some(1),
            after: None,
            request: None,
        }),
        ClientRequest::ChangeGoal(Box::new(crowbar_protocol::lever::ChangeGoal {
            version: 1,
            project: "p-book".into(),
            thread: thread(),
            key: "1".repeat(32),
            change: crowbar_protocol::lever::GoalChange::Add {
                turn: 1,
                text: "Check the references".into(),
                done_when: None,
                stop_when: None,
            },
        })),
        ClientRequest::ProjectNotes(FindNotes {
            project: "p-book".into(),
            search: Some("sqlite".into()),
            kind: Some(NoteKind::Decision),
        }),
        ClientRequest::KeepNote(KeepNote {
            project: "p-book".into(),
            note: Some("n-1".into()),
            expected_revision: Some(1),
            draft: NoteDraft::default(),
            from_agent: true,
            request: Some("note-1".into()),
        }),
        ClientRequest::ForgetNote(ForgetNote {
            project: "p-book".into(),
            note: "n-1".into(),
            expected_revision: 1,
            request: Some("note-2".into()),
        }),
        ClientRequest::UpdateProject(crowbar_protocol::lever::UpdateProject {
            project: "p-book".into(),
            expected_revision: None,
            name: Some("Book".into()),
            pinned: Some(true),
            defaults: None,
            scripts: Some(Vec::new()),
            trusted_setup: None,
            icon: Some(crowbar_protocol::lever::ProjectIcon::Pencil),
        }),
        ClientRequest::Projects { watch: true },
        ClientRequest::CreateProjectCopy(crowbar_protocol::lever::CreateProjectCopy {
            project: "p-book".into(),
            key: "draft".into(),
            folder: None,
            start: Default::default(),
            branch: None,
            exclude: vec![],
            compare_with: None,
        }),
        ClientRequest::ReviewCopies(crowbar_protocol::lever::ReviewCopies::Copy {
            project: "p-book".into(),
            id: "c-draft".into(),
        }),
        ClientRequest::Versions(crowbar_protocol::lever::VersionsRequest {
            thread: NO_SUCH_THREAD.into(),
            group: "g-book".into(),
            review: None,
            selected: None,
        }),
        ClientRequest::IntegrateCopies(crowbar_protocol::lever::IntegrateCopies {
            project: "project".into(),
            goal: None,
            action: crowbar_protocol::lever::IntegrationAction::History { before: None },
        }),
        ClientRequest::RemoveCopies(crowbar_protocol::lever::RemoveCopies {
            confirmation: "check".into(),
        }),
        ClientRequest::ProjectCopies(crowbar_protocol::lever::ProjectCopies {
            project: "p-book".into(),
            before: None,
            id: None,
        }),
        ClientRequest::CheckWorkFolder(crowbar_protocol::lever::CheckWorkFolder {
            project: "p-book".into(),
            folder: Some("/work/book".into()),
            request_id: Some("first-1".into()),
        }),
        ClientRequest::CancelProjectCopy(crowbar_protocol::lever::CancelProjectCopy {
            project: "p-book".into(),
            key: "draft".into(),
        }),
        ClientRequest::SetProjectStart(crowbar_protocol::lever::SetProjectStart {
            project: "p-book".into(),
            expected: Default::default(),
            start: Default::default(),
        }),
        ClientRequest::OpenProject {
            expected_identity: None,
            path: folder.display().to_string(),
            create: false,
        },
        ClientRequest::AddProjectFolder {
            project: "p-book".into(),
            path: folder.display().to_string(),
        },
        ClientRequest::ChooseProject {
            thread: thread(),
            project: None,
        },
        ClientRequest::RecoverProjectFolder(Box::new(crowbar_protocol::lever::RecoverProjectFolder {
            project: "p-book".into(),
            shared: Vec::new(),
            path: "/work/book".into(),
            identity: crowbar_protocol::lever::DirectoryIdentity("1:2".into()),
            action: crowbar_protocol::lever::FolderRecovery::TryAgain,
        })),
        ClientRequest::MoveToProject(Box::new(crowbar_protocol::lever::MoveToProject {
            thread: thread(),
            turns: 2,
            from: crowbar_protocol::lever::ThreadLocation {
                project: None,
                cwd: "/home/person".into(),
                folder_identity: None,
            },
            to: crowbar_protocol::lever::ThreadLocation {
                project: Some("p-book".into()),
                cwd: "/work/book".into(),
                folder_identity: Some(crowbar_protocol::lever::WorkingFolderIdentity::Registered(
                    crowbar_protocol::lever::DirectoryIdentity("1:2".into()),
                )),
            },
        })),
        ClientRequest::MakeProject {
            thread: thread(),
            name: Some("project".into()),
            place: None,
            path: None,
        },
        ClientRequest::ListDirs {
            path: Some(folder.to_string_lossy().into_owned()),
            exact: true,
        },
        ClientRequest::LaunchThread(crowbar_protocol::lever::LaunchThread {
            project: Some("absent".into()),
            ..Default::default()
        }),
        ClientRequest::Delegate(crowbar_protocol::lever::DelegateRequest {
            team: None,
            thread: thread(),
            turn: 1,
            key: "key".into(),
            purpose: None,
            messages: false,
            earlier_turns: false,
            alternatives: false,
            report: crowbar_protocol::lever::TaskReport::Each,
            assignments: vec![crowbar_protocol::lever::Assignment {
                role: None,
                instance: "work".into(),
                model: "chosen".into(),
                effort: "high".into(),
                purpose: None,
                brief: "Fix the count.".into(),
                access: Some(crowbar_protocol::lever::DelegateAccess::Parent),
                continue_child: None,
                context: None,
                files: vec!["src/a.rs".into()],
                done_when: None,
                stop_when: None,
                deadline: None,
                after: Vec::new(),
                workspace: None,
            }],
        }),
        ClientRequest::DelegateTargets {
            thread: Some(thread()),
            project: None,
            cwd: None,
            parent_instance: None,
            parent_mode: None,
            instance: None,
        },
        ClientRequest::Models {
            instance: None,
            cwd: None,
            refresh: false,
            include_hidden: false,
        },
        ClientRequest::SetFreeModels {
            instance: None,
            enabled: false,
        },
        ClientRequest::SetModel {
            thread: thread(),
            model: "a/model".into(),
            instance: None,
        },
        ClientRequest::Efforts {
            cwd: None,
            instance: None,
            model: "a/model".into(),
        },
        ClientRequest::SetSwitch {
            thread: thread(),
            switch: "fast".into(),
            on: true,
        },
        ClientRequest::SetEffort {
            thread: thread(),
            effort: None,
        },
        ClientRequest::Commands {
            thread: None,
            instance: None,
        },
        ClientRequest::SetMode {
            thread: thread(),
            mode: "ask-first".into(),
        },
        ClientRequest::RememberMode {
            instance: "fake".into(),
            cwd: None,
            model: None,
            mode: "plan".into(),
        },
        ClientRequest::SetDefaultMode {
            mode: "ask-first".into(),
        },
        ClientRequest::Instances,
        ClientRequest::AddInstance {
            instance: an_instance(),
            secrets: BTreeMap::new(),
        },
        ClientRequest::UpdateInstance {
            instance: an_instance(),
        },
        ClientRequest::InstanceAccess {
            id: "no-such-instance".into(),
            change: Some(crowbar_protocol::lever::AccessChange {
                choice: crowbar_protocol::lever::AccessChoice::Auto,
                version: "version".into(),
            }),
        },
        ClientRequest::InstanceRevision {
            instance: an_instance(),
        },
        ClientRequest::UpdateInstanceIfUnchanged {
            instance: an_instance(),
            revision: "example".into(),
        },
        ClientRequest::RemoveInstance {
            id: "no-such-instance".into(),
        },
        ClientRequest::ResetInstance {
            id: "no-such-instance".into(),
        },
        ClientRequest::SetInstanceSecret {
            instance: "no-such-instance".into(),
            name: "EXAMPLE_KEY".into(),
            value: SecretValue::new("not-a-secret"),
        },
        ClientRequest::RemoveInstanceSecret {
            instance: "no-such-instance".into(),
            name: "EXAMPLE_KEY".into(),
        },
        ClientRequest::CheckInstances { id: None },
        ClientRequest::SetNewThread {
            new_thread: NewThreadStart::default(),
        },
        ClientRequest::SetLastPick {
            last_pick: LastPick::default(),
        },
        ClientRequest::SetProjectDelegation {
            expected: vec![],
            projects: vec![],
        },
        ClientRequest::CopyStorage,
        ClientRequest::SetCopyRetention(crowbar_protocol::lever::SetCopyRetention {
            expected: Default::default(),
            retention: crowbar_protocol::lever::CopyRetention::SevenDays,
        }),
        ClientRequest::SetDelegation {
            expected: Default::default(),
            delegation: Default::default(),
        },
        ClientRequest::SetTitleModel {
            titles: TitleModel::default(),
        },
        ClientRequest::AgentHome(crowbar_protocol::lever::AgentHomeRequest::List {}),
        ClientRequest::Fleet(Box::new(crowbar_protocol::lever::FleetRequest::List {})),
        ClientRequest::PairedThreads(Box::new(crowbar_protocol::lever::PairedThreadsRequest::Owners {})),
        ClientRequest::LinkedProject(Box::new(crowbar_protocol::lever::LinkedProjectRequest::Links {
            local: None,
        })),
        ClientRequest::Guidance(crowbar_protocol::lever::GuidanceTarget::Thread("t1".into())),
        ClientRequest::CapabilityStatus,
        ClientRequest::ThreadImageStatus { thread: "t1".into() },
        ClientRequest::ProjectCapabilityStatus(crowbar_protocol::lever::ProjectCapabilityQuery::folder(
            folder.display().to_string(),
        )),
        ClientRequest::SetProjectCapabilities {
            expected: vec![],
            projects: vec![],
        },
        ClientRequest::AddProvider {
            provider: ProviderConfig {
                id: "images".into(),
                kind: ProviderKind::OpenaiImages,
                name: "Images".into(),
                base_url: Some("http://127.0.0.1:8080".into()),
                api_key_secret: None,
                default_model: None,
                models: Vec::new(),
                enabled: true,
                allow_insecure_http: false,
            },
            api_key: None,
        },
        ClientRequest::UpdateProvider {
            expected: None,
            provider: ProviderConfig {
                id: "no-such-provider".into(),
                kind: ProviderKind::GoogleGemini,
                name: "Gemini".into(),
                base_url: None,
                api_key_secret: None,
                default_model: None,
                models: Vec::new(),
                enabled: true,
                allow_insecure_http: false,
            },
        },
        ClientRequest::RemoveProvider {
            expected: None,
            id: "no-such-provider".into(),
        },
        ClientRequest::SetProviderSecret {
            expected: None,
            provider: "no-such-provider".into(),
            value: SecretValue::new("not-a-secret"),
        },
        ClientRequest::RemoveProviderSecret {
            expected: None,
            provider: "no-such-provider".into(),
        },
        ClientRequest::SetCapabilities {
            capabilities: CapabilitySettings::default(),
        },
        ClientRequest::GenerateImage(crowbar_protocol::lever::GenerateImageRequest {
            request_id: Some("cap-test".into()),
            prompt: "A blue square".into(),
            reference_images: Vec::new(),
            aspect_ratio: Some("1:1".into()),
            size: None,
            output_path: None,
            backend: None,
            provider: None,
            expected_provider: None,
            model: None,
        }),
        ClientRequest::CancelCapability(crowbar_protocol::lever::CancelCapabilityRequest {
            request_id: "cap-missing".into(),
        }),
        ClientRequest::Waits {
            thread: None,
            watch: false,
        },
        ClientRequest::EndWait {
            wait: "no-such-wait".into(),
        },
        ClientRequest::Notified {
            app: "org.example.App".into(),
        },
        ClientRequest::TerminalText {
            scope: "visible".into(),
            text: "$ ls".into(),
            truncated: Some(false),
            total_bytes: Some(4),
        },
        ClientRequest::McpListTools {
            auth: "not-the-token".into(),
        },
        ClientRequest::McpCall {
            auth: "not-the-token".into(),
            session: "no-such-session".into(),
            meta_session: None,
            tool: "no-such-tool".into(),
            arguments: json!({}),
        },
    ]
}

fn ops_the_wire_defines() -> BTreeSet<String> {
    let refused = serde_json::from_value::<ClientRequest>(json!({ "op": NO_SUCH_OP }))
        .expect_err("no request has this op")
        .to_string();
    let (_, expected) = refused
        .split_once("expected one of ")
        .unwrap_or_else(|| panic!("serde no longer lists the ops it expects: {refused}"));
    expected.split('`').skip(1).step_by(2).map(str::to_string).collect()
}

fn fixture() -> (TempDir, Service, Log) {
    let dir = TempDir::new();
    let store = Store::open(&dir.0.join("lever.db"), unix_now()).expect("open store");
    let log = Log::open(dir.0.join("lever.log")).expect("open log");
    let harness = FakeHarnessHandle::new(HarnessCapabilities::default());
    let service = Service::new(
        store,
        Some(HarnessConfig {
            id: "fake".into(),
            name: "Fake".into(),
            program: "fake-harness".into(),
            args: Vec::new(),
            env: Vec::new(),
            watch_paths: Vec::new(),
            kind: HarnessKind::Acp,
        }),
        Box::new(harness.factory()),
        None,
        None,
        dir.0.join("tool.sock"),
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    (dir, service, log)
}

fn answer_on(socket: Socket, frame: &Value) -> Option<Value> {
    let (_dir, mut service, mut log) = fixture();
    service
        .handle_request(1, socket == Socket::Person, socket == Socket::Tool, frame, &mut log)
        .reply
}

#[test]
fn a_thread_or_unknown_process_cannot_use_the_person_socket_to_manage_the_agents_home_or_fleet() {
    let (_dir, mut service, mut log) = fixture();
    for request in [
        json!({"op":"copy-storage"}),
        json!({"op":"set-copy-retention","expected":"forever","retention":"one-day"}),
        json!({"op":"fleet","action":"list"}),
        json!({"op":"linked-project","action":"links"}),
        json!({"op":"fleet","action":"offer","name":"Other","listen":"127.0.0.1:0"}),
        json!({"op":"mcp-servers"}),
        json!({"op":"preview-mcp-servers"}),
        json!({"op":"import-mcp-servers"}),
        json!({"op":"check-mcp-server"}),
        json!({"op":"change-mcp-servers"}),
        json!({"op":"agent-home","action":"list"}),
        json!({"op":"agent-home","action":"edit","path":"global/instructions/rules.md","text":"Keep this."}),
        json!({"op":"guidance","project":"p-a"}),
    ] {
        for outcome in [
            service.handle_thread_request(1, true, "t-a", &request, &mut log),
            service.handle_request_from(2, true, false, None, &request, &mut log),
        ] {
            let reply = outcome.reply.expect("an immediate refusal");
            assert_eq!(reply["code"], "unauthorized", "{reply}");
        }
    }
}

#[test]
fn machine_activity_is_only_for_the_person_on_either_client_socket() {
    let (_dir, mut service, mut log) = fixture();
    for request in [
        json!({"op":"inspect-activity","request":1,"query":{"action":"read"}}),
        json!({"op":"inspect-activity","request":2,"query":{"action":"preview","thread":"t-a"}}),
        json!({"op":"inspect-activity","request":3,"query":{"action":"stop","thread":"t-a","preview":"a".repeat(64)}}),
    ] {
        for person in [true, false] {
            for outcome in [
                service.handle_thread_request(1, person, "t-a", &request, &mut log),
                service.handle_request_from(2, person, false, None, &request, &mut log),
            ] {
                assert!(outcome.subscribe.is_none() && outcome.broadcasts.is_empty());
                assert_eq!(outcome.reply.unwrap()["code"], "unauthorized");
            }
        }
    }
}

#[test]
fn decision_links_are_person_reads_and_never_take_an_answer() {
    let (_dir, mut service, mut log) = fixture();
    let list = json!({"op":"decisions","version":1});
    let open = json!({"op":"open-decision","version":1,"link":{"thread":"t-a","turn":1,
        "target":{"kind":"review","group":"g-1","revision":1}}});
    let request = json!({"op":"open-request","link":{"thread":"t-a","turn":1,"request":"r-1"}});
    for (person, frame) in [(true, &list), (false, &list), (false, &open), (false, &request)] {
        for outcome in [
            service.handle_thread_request(1, person, "t-a", frame, &mut log),
            service.handle_request_from(2, person, false, None, frame, &mut log),
        ] {
            assert!(outcome.subscribe.is_none() && outcome.broadcasts.is_empty());
            assert_eq!(outcome.reply.unwrap()["code"], "unauthorized");
        }
    }
    let mut answer = open.clone();
    answer["answer"] = json!("once");
    let mut stale = open.clone();
    stale["link"]["target"]["revision"] = json!(0);
    let mut extra = open.clone();
    extra["link"]["target"]["answer"] = json!("no");
    let mut kind = open;
    kind["link"]["target"] = json!({"kind":"request","id":"r-1"});
    for bad in [
        answer,
        stale,
        extra,
        kind,
        json!({"op":"decisions"}),
        json!({"op":"decisions","version":2}),
        json!({"op":"decisions","version":1,"answer":"once"}),
    ] {
        let outcome = service.handle_request(3, false, false, &bad, &mut log);
        assert!(outcome.subscribe.is_none() && outcome.broadcasts.is_empty());
        assert_eq!(outcome.reply.unwrap()["reply"], "error", "{bad}");
    }
    let outcome = service.handle_request(3, true, false, &list, &mut log);
    assert!(outcome.subscribe.is_none() && outcome.broadcasts.is_empty());
    assert_eq!(
        outcome.reply.unwrap(),
        json!({"reply":"decisions","version":1,"decisions":[]})
    );
}

#[test]
fn only_the_person_can_read_or_move_paired_threads_on_either_client_socket() {
    let (_dir, mut service, mut log) = fixture();
    let pair = json!({"local":{"name":"Desk","id":"A"},"peer":{"name":"Desk","id":"B"},"pairing":"binding"});
    let to = json!({"pair":pair,"address":"127.0.0.1:1234"});
    let transfer = json!({"source":"A","destination":"B","pairing":"binding","thread":"t-a",
        "instance":"fake","revision":"0".repeat(64)});
    let review = json!({"destination":to,"transfer":transfer,"source_revision":"1".repeat(64),
        "title":"Draft","project":null,"turns":1,"withheld":0});
    for request in [
        json!({"op":"paired-threads","action":"owners"}),
        json!({"op":"paired-threads","action":"list","owner":null}),
        json!({"op":"paired-threads","action":"list","owner":pair}),
        json!({"op":"paired-threads","action":"refresh","destination":to}),
        json!({"op":"paired-threads","action":"open","destination":to,"thread":"t-a"}),
        json!({"op":"paired-threads","action":"review","destination":to,"thread":"t-a"}),
        json!({"op":"paired-threads","action":"move","review":review}),
    ] {
        for terminal in [true, false] {
            for outcome in [
                service.handle_thread_request(1, terminal, "t-a", &request, &mut log),
                service.handle_request_from(2, terminal, false, None, &request, &mut log),
            ] {
                assert!(outcome.subscribe.is_none() && outcome.broadcasts.is_empty());
                let reply = outcome.reply.expect("an immediate refusal");
                assert_eq!(reply["code"], "unauthorized", "{reply}");
            }
        }
        let reply = answer_on(Socket::Tool, &request).unwrap();
        assert_eq!(reply["code"], "unsupported", "{reply}");
    }
}

#[test]
fn paired_assignment_actions_round_trip_on_the_person_socket_only() {
    let mut actions = BTreeSet::new();
    let mut replies = BTreeSet::new();
    let (_dir, mut service, mut log) = fixture();
    for block in include_str!("../../fleet-tasks.md").split("```json\n").skip(1) {
        let frame: Value = serde_json::from_str(block.split_once("```").unwrap().0).unwrap();
        if frame.get("reply").is_some() {
            let reply = serde_json::from_value::<crowbar_protocol::lever::Reply>(frame.clone()).unwrap();
            assert_eq!(serde_json::to_value(reply).unwrap(), frame);
            replies.insert(frame["result"].as_str().unwrap().to_owned());
            continue;
        }
        let request = serde_json::from_value::<ClientRequest>(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(&request).unwrap(), frame);
        assert!(matches!(request, ClientRequest::Fleet(_)));
        actions.insert(frame["action"].as_str().unwrap().to_owned());
        for outcome in [
            service.handle_thread_request(1, true, "t-a", &frame, &mut log),
            service.handle_request_from(2, true, false, None, &frame, &mut log),
        ] {
            assert_eq!(outcome.reply.unwrap()["code"], "unauthorized");
        }
        for socket in EVERY_SOCKET {
            let reply = answer_on(socket, &frame);
            let unknown = answer_on(socket, &json!({"op":NO_SUCH_OP}));
            assert_eq!(reply == unknown, socket != Socket::Person, "{socket:?} {frame}");
        }
    }
    assert_eq!(
        actions,
        BTreeSet::from(
            [
                "accept-tasks",
                "task-targets",
                "handoffs",
                "assign",
                "sync-task",
                "task-question",
                "answer-task",
                "close-task"
            ]
            .map(str::to_owned)
        )
    );
    assert_eq!(
        replies,
        BTreeSet::from(["accepting-tasks", "assigned", "closed-task", "stopped-before-sending"].map(str::to_owned))
    );
}

#[test]
fn every_request_the_wire_defines_reaches_a_handler_on_each_socket_that_takes_it() {
    let folder = TempDir::new();
    let requests = one_request_of_each_kind(&folder.0);

    let frames: Vec<Value> = requests
        .iter()
        .map(|request| serde_json::to_value(request).expect("a request is JSON"))
        .collect();
    let ops: Vec<String> = frames
        .iter()
        .map(|frame| frame["op"].as_str().expect("a request names its op").to_string())
        .collect();
    let distinct: BTreeSet<String> = ops.iter().cloned().collect();
    assert_eq!(distinct.len(), ops.len(), "an op is listed twice: {ops:?}");
    assert_eq!(
        distinct,
        ops_the_wire_defines(),
        "this test sends one request of every kind the wire defines"
    );

    for (request, frame) in requests.iter().zip(&frames) {
        assert_eq!(
            serde_json::from_value::<ClientRequest>(frame.clone()).expect("a request reads back"),
            *request
        );
    }

    for socket in EVERY_SOCKET {
        let refusal = answer_on(socket, &json!({ "op": NO_SUCH_OP })).expect("an unknown op is answered");
        assert_eq!(refusal["reply"], "error", "{socket:?}: {refusal}");
        assert_eq!(refusal["code"], "unsupported", "{socket:?}: {refusal}");

        for ((request, frame), op) in requests.iter().zip(&frames).zip(&ops) {
            let reply = answer_on(socket, frame);
            if sockets_that_take(request).contains(&socket) {
                assert_ne!(
                    reply.as_ref(),
                    Some(&refusal),
                    "{op} on the {socket:?} socket was refused as an op Lever does not know"
                );
            } else {
                assert_eq!(
                    reply.as_ref(),
                    Some(&refusal),
                    "{op} on the {socket:?} socket is not one that socket takes"
                );
            }
        }
    }
}
