use super::*;
use crate::project::Folder;
use crate::project::history::Scope;
use crowbar_protocol::lever::DirectoryIdentity;
use sha2::{Digest as _, Sha256};
use std::fs;
use std::path::PathBuf;

const TEXT_FILES: usize = 2_000;
const TEXT_SIZE: usize = 10_240;
const LARGE_FILES: usize = 5;
const LARGE_SIZE: usize = 8 << 20;

fn setting(name: &str, usual: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| usual.into())
}

fn figure(file: &str, name: &str) -> i64 {
    let text = fs::read_to_string(format!("/proc/self/{file}")).unwrap();
    let line = text.lines().find_map(|line| line.strip_prefix(name)).unwrap();
    line.trim_start_matches(':')
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

fn resident() -> i64 {
    figure("status", "VmRSS") / 1024
}

fn peak() -> i64 {
    figure("status", "VmHWM") / 1024
}

fn forget_peak() {
    fs::write("/proc/self/clear_refs", "5").unwrap();
}

fn cpu() -> Duration {
    let time = rustix::time::clock_gettime(rustix::time::ClockId::ProcessCPUTime);
    Duration::new(time.tv_sec.unsigned_abs(), u32::try_from(time.tv_nsec).unwrap())
}

fn text(number: usize, edited: bool) -> String {
    let line = format!("file {number} {} line\n", if edited { "after!" } else { "before" });
    let mut text = line.repeat(TEXT_SIZE / line.len());
    text.extend(std::iter::repeat_n('.', TEXT_SIZE - text.len()));
    text
}

fn large(number: usize, edited: bool) -> Vec<u8> {
    let mut bytes = vec![u8::try_from(number).unwrap(); LARGE_SIZE];
    bytes[LARGE_SIZE - 1] = u8::from(edited) + 100;
    bytes
}

fn advance_until(history: &mut History, ready: impl Fn(&History, usize) -> bool) -> Vec<Finished> {
    let mut finished = Vec::new();
    loop {
        finished.extend(history.advance());
        if ready(history, finished.len()) {
            return finished;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Reports the resident memory that turns ending together need in a project
/// near the limits. `LEVER_TURNS`, `LEVER_EDITS` (`none`, `one` or `many`),
/// `LEVER_TREE` (`text` or `full`) and `LEVER_POINTS` (`kept`, `slow` or
/// `none`) pick the case. Run each case in its own process.
#[test]
#[ignore = "measures resident memory, one case to a process"]
fn memory_of_turns_that_end_together() {
    let turns: usize = setting("LEVER_TURNS", "1").parse().unwrap();
    let (edits, tree, points) = (
        setting("LEVER_EDITS", "none"),
        setting("LEVER_TREE", "full"),
        setting("LEVER_POINTS", "kept"),
    );
    let outer = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("lever-memory-{}", crate::sys::random_hex(8)));
    let (root, state): (PathBuf, PathBuf) = (outer.join("book"), outer.join("state"));
    fs::create_dir_all(&state).unwrap();
    let write_text = |number: usize, edited| {
        let folder = root.join(format!("part-{}", number / 100));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(format!("{number}.txt")), text(number, edited)).unwrap();
    };
    let write_large = |number, edited| fs::write(root.join(format!("{number}.bin")), large(number, edited)).unwrap();
    let larges = if tree == "full" { LARGE_FILES } else { 0 };
    (0..TEXT_FILES).for_each(|number| write_text(number, false));
    (0..larges).for_each(|number| write_large(number, false));
    let cwd = root.to_str().unwrap().to_owned();
    let target = ChangeTarget {
        id: 1,
        project: "p".into(),
        scope: Scope {
            folders: vec![Folder {
                path: cwd.clone(),
                identity: DirectoryIdentity::at(&root).unwrap().0,
            }],
            cwd,
            excluded: BTreeSet::new(),
            excluded_identities: BTreeSet::new(),
        },
        compared: true,
    };
    let mut history = History::default();
    let keeper = history.keeper(&state).unwrap().clone();
    assert!(keeper.settled());
    keeper.prune(BTreeSet::new());
    assert!(keeper.settled());
    let blocker = rusqlite::Connection::open(Keeper::file(&state)).unwrap();
    if points == "slow" {
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    }

    let names: Vec<_> = (0..turns).map(|turn| format!("t{turn}")).collect();
    let idle = resident();
    let (cpu_at, read_at) = (cpu(), figure("io", "rchar"));
    forget_peak();
    for name in &names {
        let point = (points != "none").then(|| (name.clone(), 1));
        assert!(history.start(name, 1, target.clone(), point, Some(Vec::new())));
    }
    advance_until(&mut history, |history, _| {
        !names.iter().any(|name| history.pending(name))
    });
    if points != "slow" {
        assert!(keeper.settled());
    }
    let starting = peak() - idle;
    let watching = resident() - idle;
    let (cpu_of_start, read_by_start) = (cpu().saturating_sub(cpu_at), figure("io", "rchar") - read_at);

    match edits.as_str() {
        "one" => write_text(7, true),
        "many" => {
            (0..TEXT_FILES).for_each(|number| write_text(number, true));
            (0..larges).for_each(|number| write_large(number, true));
        }
        _ => {}
    }
    let (cpu_at, read_at, at) = (cpu(), figure("io", "rchar"), Instant::now());
    forget_peak();
    let mut finished = Vec::new();
    for name in &names {
        finished.extend(history.finish(name, 1, Some(&target), Some(Vec::new())));
    }
    let unavailable = finished.len();
    finished.extend(advance_until(&mut history, |_, done| done + unavailable == turns));
    let took = at.elapsed();
    let compared = peak() - idle;
    if points == "slow" {
        blocker.execute_batch("ROLLBACK").unwrap();
    }
    assert!(keeper.settled());
    let ending = peak() - idle;
    let (cpu_of_end, read_by_end) = (cpu().saturating_sub(cpu_at), figure("io", "rchar") - read_at);

    let mut digest = Sha256::new();
    let mut complete = 0;
    for (comparison, _) in finished.iter().filter_map(|turn| turn.result.as_ref()) {
        complete += usize::from(!comparison.incomplete);
        for (file, patch) in &comparison.files {
            digest.update(format!("{file:?}{patch:?}"));
        }
    }
    let count = |query: &str| -> i64 { blocker.query_row(query, [], |row| row.get(0)).unwrap() };
    println!(
        "CASE tree={tree} edits={edits} points={points} turns={turns} start_peak={starting} watching={watching} \
         compared_peak={compared} end_peak={ending} start_cpu_ms={} end_cpu_ms={} start_read_mib={} end_read_mib={} \
         took_ms={} results={} complete={complete} ended={} changed={} result={:.8}",
        cpu_of_start.as_millis(),
        cpu_of_end.as_millis(),
        read_by_start >> 20,
        read_by_end >> 20,
        took.as_millis(),
        finished.iter().filter(|turn| turn.result.is_some()).count(),
        count("SELECT count(*) FROM points WHERE ended"),
        count("SELECT count(*) FROM files WHERE after"),
        hex(&digest.finalize()),
    );
    drop(history);
    fs::remove_dir_all(outer).unwrap();
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
