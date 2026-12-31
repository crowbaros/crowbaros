use super::{Families, Owner, ProcessId};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

pub(super) struct Invocation {
    pub(super) turn: u64,
    pub(super) helper: Option<String>,
    harness: u32,
    arguments: Vec<[u8; 32]>,
}

fn arguments(words: &[String]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for word in words {
        hash.update(word);
        hash.update([0]);
    }
    hash.finalize().into()
}

impl Invocation {
    pub(super) fn parse(harness: u32, turn: u64, helper: Option<&str>, line: &str) -> Option<Self> {
        if line.contains('\0') {
            return None;
        }
        let words = shlex::split(line)?;
        if words.is_empty() {
            return None;
        }
        let mut programs = vec![arguments(&words)];
        let script = match &words[..] {
            [shell, flag, script]
                if matches!(shell.rsplit('/').next()?, "sh" | "bash" | "zsh")
                    && matches!(flag.as_str(), "-c" | "-lc") =>
            {
                let command = shlex::split(script)?;
                programs.push(arguments(&command));
                script.as_str()
            }
            _ => line,
        };
        if let Some((first, rest)) = script.split_once('|')
            && !rest.starts_with('|')
            && let Some(program) = shlex::split(first)
            && !program.is_empty()
        {
            programs.push(arguments(&program));
        }
        Some(Self {
            turn,
            helper: helper.map(str::to_owned),
            harness,
            arguments: programs,
        })
    }
}

pub(super) fn listed(
    families: &Families<'_>,
    owners: &mut HashMap<ProcessId, Owner>,
    commands: &HashMap<String, Invocation>,
) -> HashSet<ProcessId> {
    if commands.is_empty() {
        return HashSet::new();
    }
    let mut sessions = HashMap::new();
    for job in commands.values() {
        let mut matches = families.by_pid.values().filter_map(|child| {
            let session = child.session?;
            if owners[&child.process.id].turn != job.turn
                || !child.arguments.iter().any(|args| job.arguments.contains(args))
            {
                return None;
            }
            families
                .by_pid
                .get(&session)
                .is_some_and(|leader| {
                    leader.session == Some(session)
                        && leader.parent == Some(job.harness)
                        && leader.process.id.started <= child.process.id.started
                        && owners[&leader.process.id].turn == job.turn
                })
                .then_some(session)
        });
        if let Some(session) = matches.next()
            && matches.all(|id| id == session)
        {
            sessions
                .entry(session)
                .and_modify(|only| *only = None)
                .or_insert(Some(job));
        }
    }
    families
        .by_pid
        .values()
        .filter_map(|child| {
            let job = sessions.get(&child.session?)?;
            let id = child.process.id;
            if let Some(job) = job
                && let Some(owner) = owners.get_mut(&id)
                && owner.turn == job.turn
            {
                owner.helper.clone_from(&job.helper);
            }
            Some(id)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn quoted_arguments_match_the_process_without_splitting_its_arguments(
            args in proptest::collection::vec("[a-z0-9_'| &;\\\\]{0,10}",0..6)
        ) {
            let command = std::iter::once("serve").chain(args.iter().map(String::as_str));
            let line = shlex::try_join(command.clone()).unwrap();
            let bytes = command.map(|word| format!("{word}\0")).collect::<String>();
            let expected: [u8;32] = Sha256::digest(bytes).into();
            let wrapped = shlex::try_join(["/bin/bash", "-lc", &line]).unwrap();
            let direct = Invocation::parse(1, 1, None, &line).unwrap();
            prop_assert_eq!(direct.arguments, vec![expected]);
            let shell = Invocation::parse(1, 1, None, &wrapped).unwrap();
            prop_assert!(shell.arguments.contains(&expected));
        }
    }

    #[test]
    fn only_one_matching_terminal_on_the_same_turn_can_cover_a_listener() {
        use std::process::{Command, Stdio};

        let programs = [0, 1].map(|_| Command::new("cat").stdin(Stdio::piped()).spawn().unwrap());
        let pids = programs.each_ref().map(std::process::Child::id);
        let mut found = super::super::children(pids.to_vec(), &[]);
        for mut program in programs {
            drop(program.stdin.take());
            assert!(program.wait().unwrap().success());
        }
        let harness = std::process::id();
        let commands = HashMap::from([("job".into(), Invocation::parse(harness, 1, None, "serve").unwrap())]);
        let mut owners = HashMap::new();
        for child in &mut found {
            child.arguments = vec![arguments(&["serve".into()])];
            child.session = Some(child.process.id.pid);
            owners.insert(child.process.id, Owner { turn: 1, helper: None });
        }
        let covered = |children: &[_], owners: &mut _| listed(&Families::from_children(children), owners, &commands);
        let first = found[0].process.id;
        let second = found[1].process.id;
        assert!(covered(&found, &mut owners).is_empty());
        found[1].parent = Some(first.pid);
        assert_eq!(covered(&found, &mut owners), HashSet::from([first]));
        found[1].session = Some(first.pid);
        assert_eq!(covered(&found, &mut owners), HashSet::from([first, second]));
        owners.get_mut(&first).unwrap().turn = 2;
        assert!(covered(&found, &mut owners).is_empty());
        owners.get_mut(&first).unwrap().turn = 1;
        found[0].parent = None;
        assert!(covered(&found, &mut owners).is_empty());
        found[0].parent = Some(harness);
        let mut shared = commands;
        shared.insert(
            "other".into(),
            Invocation::parse(harness, 1, Some("other"), "serve").unwrap(),
        );
        owners.get_mut(&first).unwrap().helper = Some("earlier".into());
        let listed = listed(&Families::from_children(&found), &mut owners, &shared);
        assert_eq!(listed, HashSet::from([first, second]));
        assert_eq!(owners[&first].helper.as_deref(), Some("earlier"));
    }

    #[test]
    fn the_script_path_and_every_argument_must_match_the_job() {
        use std::process::{Command, Stdio};

        let mut program = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let mut found = super::super::children(vec![program.id()], &[]);
        drop(program.stdin.take());
        assert!(program.wait().unwrap().success());
        let harness = std::process::id();
        let id = found[0].process.id;
        found[0].session = Some(id.pid);
        let mut owners = HashMap::from([(id, Owner { turn: 1, helper: None })]);
        let commands = HashMap::from([(
            "task".into(),
            Invocation::parse(harness, 1, None, "npm run dev").unwrap(),
        )]);
        for (args, name, matched) in [
            ("npm run dev\0\0\0", "npm run dev", true),
            ("npm run dev\0\0\0", "node", false),
            ("npm run dev\0", "npm run dev", false),
            ("npm run dev extra\0\0\0", "npm run dev extra", false),
            ("npm run dev\0extra\0", "npm run dev", false),
            ("node\0/usr/bin/npm\0run\0dev\0", "node", true),
            ("node\0/usr/bin/npm\0run\0test\0", "node", false),
            ("node\0/usr/bin/npm\0run\0dev\0local\0", "node", false),
            ("node\0/usr/bin/pnpm\0run\0dev\0", "node", false),
            ("cat\0/usr/bin/npm\0run\0dev\0", "cat", false),
        ] {
            found[0].arguments = super::super::scan::process_arguments(args.as_bytes(), Some(name));
            let seen = listed(&Families::from_children(&found), &mut owners, &commands);
            assert_eq!(seen.contains(&id), matched, "{args:?}");
        }
    }

    #[test]
    fn the_full_npm_script_name_must_match_even_when_the_kernel_shortens_the_title() {
        let command = Invocation::parse(1, 1, None, "npm run start:dev").unwrap();
        for (args, name, matched) in [
            ("npm run start:dev\0\0\0", "npm run start:d", true),
            ("npm run start:demo\0\0\0", "npm run start:d", false),
            ("npm run start:dev\0\0\0", "npm run start:t", false),
            ("npm run start:dev\0\0\0", "npm run start:", false),
            ("npm run start:dev\0x\0", "npm run start:d", false),
            ("npm run start:dev\0", "npm run start:d", false),
        ] {
            let seen = super::super::scan::process_arguments(args.as_bytes(), Some(name));
            assert_eq!(
                seen.iter().any(|args| command.arguments.contains(args)),
                matched,
                "{args:?} {name}"
            );
        }
    }

    #[test]
    fn only_a_real_pipe_splits_a_command() {
        let first = arguments(&["serve".into()]);
        let pipeline = Invocation::parse(1, 1, None, "serve | cat").unwrap();
        assert!(pipeline.arguments.contains(&first));
        for literal in ["serve '|' cat", "serve \"|\" cat", "serve \\| cat"] {
            let quoted = Invocation::parse(1, 1, None, literal).unwrap();
            assert!(!quoted.arguments.contains(&first), "{literal}");
        }
        assert!(Invocation::parse(1, 1, None, "serve\0name").is_none());
    }
}
