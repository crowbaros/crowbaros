use super::*;
use proptest::prelude::*;

const RECORDED: &str = include_str!("slow-update.txt");

fn package(name: &str, to: Option<&str>, download: u64) -> PendingPackage {
    PendingPackage {
        name: name.into(),
        action: "update".into(),
        from: Some("1".into()),
        to: to.map(str::to_string),
        download,
        size: 0,
    }
}

fn recorded_look() -> Vec<PendingPackage> {
    vec![
        package("app", Some("1.1_1"), 3_000_000),
        package("linux6.19", Some("6.19.1_1"), 6_000_000),
        package("linux", Some("6.19_1"), 600),
        package("linux6.18", Some("6.18.10_1"), 6_000_000),
        package("gone", None, 0),
    ]
}

#[test]
fn a_recorded_update_is_followed_from_its_first_byte_to_its_last_package() {
    let mut output = UpdateOutput::of(&recorded_look());
    let mut told = Vec::new();
    for line in RECORDED.split_inclusive('\n') {
        output.push(line);
        let now = (output.download().done, output.packages().done, output.has_downloaded());
        if told.last() != Some(&now) {
            told.push(now);
        }
    }
    let total = 15_000_600;
    assert_eq!(output.download().total, total);
    assert_eq!(told[0], (0, 0, false));
    assert!(told.contains(&(990_000, 0, false)), "{told:?}");
    assert!(told.contains(&(3_000_000 + 1_680_000, 0, false)), "{told:?}");
    let after: Vec<_> = told.iter().filter(|(.., downloaded)| *downloaded).collect();
    assert_eq!(
        after,
        [0, 1, 2, 3, 4]
            .map(|ready| (total, ready, true))
            .iter()
            .collect::<Vec<_>>()
    );
    assert_eq!(output.packages(), Far { done: 4, total: 4 });
    assert_eq!(output.now(), Some("linux6.18"));
}

#[test]
fn an_update_of_xbps_itself_fetches_twice() {
    let mut look = recorded_look();
    look.push(package("xbps", Some("0.61_1"), 100));
    let mut output = UpdateOutput::of(&look);
    output.push("xbps-0.61_1.x86_64.xbps: 100B [avg rate: 1KB/s]\n[*] Collecting package files\n");
    assert!(!output.has_downloaded());
    assert_eq!(output.download().done, 100);
    output.push("[*] Collecting package files\n");
    assert!(output.has_downloaded());
    assert_eq!(output.download().done, output.download().total);
}

proptest! {
    #[test]
    fn what_is_done_never_falls_or_passes_its_total(
        order in prop::collection::vec(any::<prop::sample::Index>(), 0..120),
        noise in "\\PC{0,40}",
        cut in 1..30_usize,
    ) {
        let lines: Vec<&str> = RECORDED.lines().chain([noise.as_str()]).collect();
        let text: String = order.iter().map(|at| format!("{}\n", lines[at.index(lines.len())])).collect();
        let mut output = UpdateOutput::of(&recorded_look());
        let mut last = (0, 0);
        let characters: Vec<char> = text.chars().collect();
        for piece in characters.chunks(cut) {
            output.push(&piece.iter().collect::<String>());
            let (download, packages) = (output.download(), output.packages());
            prop_assert!(download.done >= last.0 && download.done <= download.total);
            prop_assert!(packages.done >= last.1 && packages.done <= packages.total);
            last = (download.done, packages.done);
        }
    }
}
