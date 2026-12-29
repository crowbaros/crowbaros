use super::*;
use crowbar_protocol::lever::ProjectScriptStatus;
use proptest::prelude::*;

struct Pipe {
    bytes: Vec<u8>,
    sizes: Vec<usize>,
    reads: usize,
}

impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let size = self.sizes[self.reads % self.sizes.len()].min(buf.len());
        self.reads += 1;
        let taken = size.min(self.bytes.len());
        buf[..taken].copy_from_slice(&self.bytes[..taken]);
        self.bytes.drain(..taken);
        Ok(taken)
    }
}

fn read(bytes: &[u8], sizes: &[usize]) -> Output {
    let mut output = Output::default();
    let mut pipe = Pipe {
        bytes: bytes.to_vec(),
        sizes: sizes.to_vec(),
        reads: 0,
    };
    while !output.closed {
        output.read(&mut pipe).unwrap();
        assert!(output.bytes.len() <= HELD);
    }
    output
}

fn shown(bytes: &[u8], sizes: &[usize]) -> (String, u64) {
    read(bytes, sizes).within(OUTPUT_LIMIT, char::len_utf8)
}

fn modeled(bytes: &[u8], limit: usize, size: Size) -> (String, u64) {
    let whole = String::from_utf8_lossy(bytes);
    if sized(&whole, size) <= limit {
        return (whole.into_owned(), 0);
    }
    let mut characters: Vec<(usize, char)> = Vec::new();
    for chunk in bytes.utf8_chunks() {
        characters.extend(chunk.valid().chars().map(|ch| (ch.len_utf8(), ch)));
        if !chunk.invalid().is_empty() {
            characters.push((chunk.invalid().len(), char::REPLACEMENT_CHARACTER));
        }
    }
    let text = |part: &[(usize, char)]| part.iter().map(|(_, ch)| ch).collect::<String>();
    let mut first = 0;
    let mut used = 0;
    while used + size(characters[first].1) <= limit / 4 {
        used += size(characters[first].1);
        first += 1;
    }
    let mut last = characters.len();
    used = 0;
    while used + size(characters[last - 1].1) <= limit - limit / 4 - MARKER_ROOM {
        last -= 1;
        used += size(characters[last].1);
    }
    assert!(first < last && text(&characters) == whole);
    let (start, end) = (text(&characters[..first]), text(&characters[last..]));
    let left_out = characters[first..last].iter().map(|(bytes, _)| *bytes as u64).sum();
    let line = if start.ends_with('\n') { "" } else { "\n" };
    let marker = format!("{line}[{} left out here]\n", amount(left_out));
    (format!("{start}{marker}{end}"), left_out)
}

fn piece() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        "[ -~]{0,60}\n".prop_map(String::into_bytes),
        "[aé第🎵]{1,20}".prop_map(String::into_bytes),
        prop::sample::select(vec![
            &b"\xff"[..],
            b"\x80",
            b"\xe2\x82",
            b"\xf0\x9f\x98",
            b"\xf0\x9f\x98\x80",
            b"\xf0\x9f\x98(",
            b"\x80\x80\x80\x80\x80",
        ])
        .prop_map(<[u8]>::to_vec),
        prop::collection::vec(any::<u8>(), 1..40),
    ]
}

fn printed(parts: &[(Vec<u8>, usize)]) -> Vec<u8> {
    parts
        .iter()
        .flat_map(|(piece, times)| piece.repeat(*times).into_iter().take(40_000))
        .collect()
}

fn finished(command: String) -> ProjectScriptRun {
    ProjectScriptRun {
        run_id: "a-0123456789abcdef01234567".into(),
        request_id: None,
        project: "p-0123456789ab".into(),
        script_id: "tests".into(),
        name: "Run tests".into(),
        command,
        cwd: "/work/Book/chapters".into(),
        thread_id: Some("t-0123456789abcdef01234567".into()),
        setup: false,
        status: ProjectScriptStatus::Failed,
        elapsed_ms: 170_000,
        stdout: String::new(),
        stderr: String::new(),
        stdout_truncated: false,
        stderr_truncated: false,
        stdout_omitted_bytes: 0,
        stderr_omitted_bytes: 0,
        exit_code: Some(101),
        signal: None,
        diagnostic: Some("The command failed (exit status: 101). Check its output before retrying.".into()),
    }
}

proptest! {
    #[test]
    fn any_output_keeps_its_start_and_its_end_and_counts_exactly_what_lies_between(
        parts in prop::collection::vec((piece(), 1..3000_usize), 0..12),
        sizes in prop::collection::vec(1..=8192_usize, 1..6),
        shorter in 100..OUTPUT_LIMIT,
    ) {
        let bytes = printed(&parts);
        let output = read(&bytes, &sizes);
        for (limit, size) in [(OUTPUT_LIMIT, char::len_utf8 as Size), (shorter, encoded)] {
            let (text, left_out) = output.within(limit, size);
            let (expected, amount) = modeled(&bytes, limit, size);
            prop_assert!(sized(&text, size) <= limit);
            prop_assert_eq!(left_out, amount);
            prop_assert!(text == expected, "{} bytes read as {sizes:?} within {limit}", bytes.len());
        }
    }

    #[test]
    fn what_the_agent_gets_fits_with_its_command_and_gives_each_stream_its_share(
        out in prop::collection::vec((piece(), 1..3000_usize), 0..6),
        err in prop::collection::vec((piece(), 1..3000_usize), 0..6),
        command in "([ -~]|\n|é){0,6000}",
        status in prop::sample::select(vec![
            ProjectScriptStatus::Succeeded,
            ProjectScriptStatus::Failed,
            ProjectScriptStatus::Stopped,
            ProjectScriptStatus::TimedOut,
        ]),
    ) {
        let streams = [printed(&out), printed(&err)];
        let [stdout, stderr] = streams.each_ref().map(|bytes| read(bytes, &[8192]));
        let limit = if status == ProjectScriptStatus::Succeeded { 24_000 } else { 9_500 };
        let mut whole = ProjectScriptRun { status, ..finished(command) };
        let output = Printed { stdout, stderr };
        output.show(&mut whole);
        let run = output.for_agent(whole.clone());
        let size = |run: &ProjectScriptRun| serde_json::to_string(run).unwrap().len();
        prop_assert!(size(&run) < limit + 100, "{}", size(&run));
        if size(&whole) <= limit && sized(&whole.command, encoded) <= AGENT_COMMAND_LIMIT {
            prop_assert_eq!(&run, &whole);
        }
        let texts = [
            (&run.stdout, run.stdout_truncated, run.stdout_omitted_bytes),
            (&run.stderr, run.stderr_truncated, run.stderr_omitted_bytes),
        ];
        for (bytes, (text, truncated, left_out)) in streams.iter().zip(texts) {
            prop_assert_eq!(truncated, left_out > 0);
            if truncated {
                let shown = sized(text, encoded);
                let share = (limit - 2_000) / 2;
                prop_assert!(shown + 50 > share, "{shown}");
                let all = String::from_utf8_lossy(bytes);
                let (start, end) = text.split_once(&format!("[{} left out here]\n", amount(left_out))).unwrap();
                prop_assert!(all.starts_with(start.trim_end_matches('\n')) && all.ends_with(end));
                prop_assert!(sized(start, encoded) + 100 > share / 4 && sized(end, encoded) + 200 > share / 4 * 3);
            } else {
                prop_assert_eq!(text, &String::from_utf8_lossy(bytes));
            }
        }
    }

    #[test]
    fn a_character_counts_as_many_bytes_as_json_writes_for_it(ch in prop_oneof![any::<char>(), prop::char::range('\0', '\u{ff}')]) {
        prop_assert_eq!(encoded(ch), serde_json::to_string(&ch).unwrap().len() - 2);
    }
}

#[test]
fn output_is_whole_up_to_the_limit_and_one_byte_more_is_cut_in_the_middle() {
    let mut bytes = b"a".repeat(OUTPUT_LIMIT);
    assert_eq!(shown(&bytes, &[8192]), (String::from_utf8(bytes.clone()).unwrap(), 0));
    bytes.extend_from_slice(b"!");
    let (text, left_out) = shown(&bytes, &[1000]);
    let end = "a".repeat(END_LIMIT - 1);
    let start = "a".repeat(START_LIMIT);
    assert_eq!(left_out, 65);
    assert_eq!(text, format!("{start}\n[65 bytes left out here]\n{end}!"));
}

#[test]
fn bytes_that_are_not_text_leave_more_of_the_middle_out_and_never_the_end() {
    let mut bytes = b"started\n".to_vec();
    bytes.extend(b"\xff".repeat(OUTPUT_LIMIT - 100));
    bytes.extend_from_slice(b"\nthe error");
    let (text, left_out) = shown(&bytes, &[8192]);
    assert!(text.len() <= OUTPUT_LIMIT);
    assert!(text.starts_with("started\n") && text.ends_with("\nthe error"));
    let replaced = text.matches(char::REPLACEMENT_CHARACTER).count();
    assert_eq!(left_out as usize, OUTPUT_LIMIT - 100 - replaced);
}

#[test]
fn a_character_split_between_two_reads_is_whole() {
    let song = "🎵第é".repeat(200);
    assert_eq!(shown(song.as_bytes(), &[1]), (song, 0));
}

#[test]
fn the_largest_amount_fits_the_room_kept_for_it() {
    assert_eq!(amount(1), "1 byte");
    assert_eq!(amount(999), "999 bytes");
    assert_eq!(amount(1_000), "1,000 bytes");
    let largest = amount(u64::MAX);
    assert_eq!(largest, "18,446,744,073,709,551,615 bytes");
    assert!(format!("\n[{largest} left out here]\n").len() <= MARKER_ROOM);
}

#[test]
fn what_a_stopped_command_left_in_an_enlarged_pipe_is_read_to_its_end() {
    let mut bytes = b"x".repeat(1024 * 1024 - 5);
    bytes.extend_from_slice(b"error");
    let total = bytes.len() as u64;
    let mut pipe = Pipe {
        bytes,
        sizes: vec![8192],
        reads: 0,
    };
    let mut output = Output::default();
    output.drain(&mut pipe).unwrap();
    let (text, left_out) = output.within(OUTPUT_LIMIT, char::len_utf8);
    assert!(text.ends_with("xerror"));
    assert_eq!(left_out, total - (START_LIMIT + END_LIMIT) as u64);
}
