use super::super::eligible::{self, MAX_TEXT, Reason};
use super::super::index::{Entry, FileEntry, Identity, Index, decode, encode};
use super::super::run::{SystemCopyRunArgs, Tail, validate};
use super::super::store::valid_id;
use super::super::*;
use crate::error::ErrorKind;
use crate::unseen::unseen;
use proptest::prelude::*;
use std::os::unix::ffi::OsStringExt;

fn name() -> impl Strategy<Value = OsString> {
    prop::collection::vec(
        prop::num::u8::ANY.prop_filter("a name", |b| !matches!(b, 0 | b'/')),
        1..12,
    )
    .prop_map(OsString::from_vec)
    .prop_filter("no way up", |name| name != "." && name != "..")
}

fn path() -> impl Strategy<Value = PathBuf> {
    prop::collection::vec(name(), 0..5).prop_map(PathBuf::from_iter)
}

fn entry() -> impl Strategy<Value = Entry> {
    let fixed = prop::option::of(prop::sample::select(vec![
        Reason::Owner,
        Reason::Names,
        Reason::Attributes,
    ]));
    let file = (
        any::<(u32, u64, u64, i64, i64)>(),
        prop::option::of(any::<u64>()),
        fixed,
    );
    prop_oneof![
        any::<u32>().prop_map(|mode| Entry::Folder { mode }),
        name().prop_map(|target| Entry::Link { target }),
        Just(Entry::LeftOut),
        file.prop_map(|((mode, inode, size, seconds, nanoseconds), kept, fixed)| {
            Entry::File(FileEntry {
                mode,
                identity: Identity {
                    inode,
                    size,
                    changed: (seconds, nanoseconds),
                },
                kept,
                fixed,
            })
        }),
    ]
}

use std::ffi::OsString;

fn hidden(c: char) -> bool {
    unseen(c) || c != ' ' && c.is_whitespace() || matches!(c, '\u{2800}' | '\u{fe00}'..='\u{fe0f}')
}

fn written() -> impl Strategy<Value = Vec<u8>> {
    let odd = prop::sample::select(vec![
        '\n', '\t', '\r', '\u{1b}', '\u{ad}', '\u{a0}', '\u{202e}', '\u{2800}',
    ]);
    let letters =
        prop_oneof![8 => "[a-zé日 ]".prop_map(|text| text.chars().next().unwrap()), 1 => odd, 1 => any::<char>()];
    prop_oneof![
        3 => prop::collection::vec(letters, 0..12).prop_map(|text| String::from_iter(text).into_bytes()),
        1 => prop::collection::vec(any::<u8>(), 0..64),
    ]
}

proptest! {
    #[test]
    fn an_index_reads_back_as_it_was_written(index in prop::collection::btree_map(path(), entry(), 0..20)) {
        let index: Index = index;
        prop_assert_eq!(decode(&encode(&index)), Some(index));
    }

    #[test]
    fn an_index_cut_short_is_never_taken_for_a_whole_one(
        index in prop::collection::btree_map(path(), entry(), 1..6),
        cut in any::<prop::sample::Index>(),
    ) {
        let index: Index = index;
        let whole = encode(&index);
        prop_assert_ne!(decode(&whole[..cut.index(whole.len())]), Some(index));
    }

    #[test]
    fn only_a_named_unprotected_file_below_etc_can_be_applied(below in path(), etc in any::<bool>()) {
        let path = if etc { Path::new("etc").join(&below) } else { below.clone() };
        if eligible::path(&path).is_ok() {
            let shown = path.to_str().unwrap();
            prop_assert!(shown.starts_with("etc/"));
            prop_assert!(!shown.chars().any(char::is_control));
            prop_assert!(!shown.to_lowercase().contains("crowbar"));
        }
        if !path.starts_with("etc") {
            prop_assert_eq!(eligible::path(&path), Err(Reason::OutsideEtc));
        }
    }

    #[test]
    fn a_file_can_be_applied_only_when_all_read_it_and_root_alone_writes_it(mode in 0_u32..0o10000) {
        let plain = mode & 0o444 == 0o444 && mode & 0o022 == 0 && mode < 0o1000;
        prop_assert_eq!(eligible::mode(mode).is_ok(), plain);
    }

    #[test]
    fn text_is_given_whole_when_all_of_it_is_seen_and_refused_for_what_is_not(bytes in written()) {
        let other = |c: &char| !matches!(c, '\n' | '\t');
        let expected = match String::from_utf8(bytes.clone()) {
            Err(_) => Err(Reason::NotText),
            Ok(text) if text.chars().filter(other).any(char::is_control) => Err(Reason::NotText),
            Ok(text) if text.chars().filter(other).any(hidden) => Err(Reason::Unseen),
            Ok(text) => Ok(text),
        };
        prop_assert_eq!(eligible::text(bytes), expected);
    }

    #[test]
    fn the_end_of_what_a_command_wrote_starts_with_a_whole_character(
        part in "[aé€😀]{1,9}", before in "[a-d]{0,5}", size in 1_usize..5000,
    ) {
        let whole = before + &part.repeat((66 << 10) / part.len());
        let (mut tail, mut heard) = (Tail::default(), String::new());
        for bytes in whole.as_bytes().chunks(size) {
            heard += &tail.take(bytes);
        }
        prop_assert_eq!(&heard, &whole);
        let (end, left_out) = tail.finish();
        prop_assert!(whole.ends_with(&end));
        prop_assert_eq!(end.len() as u64 + left_out, whole.len() as u64);
        prop_assert!(end.len() + 4 > 64 << 10);
    }

    #[test]
    fn output_that_fits_is_given_from_its_first_byte(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
        let mut tail = Tail::default();
        tail.take(&bytes);
        prop_assert_eq!(tail.finish(), (String::from_utf8_lossy(&bytes).into_owned(), 0));
    }

    #[test]
    fn a_folder_name_a_copy_may_have_is_an_id_and_no_other_is(text in "(c-)?[0-9A-Za-z./]{0,9}(\\.new|\\.gone)?") {
        let expected = text.len() == 10
            && text.starts_with("c-")
            && text[2..].bytes().all(|b| b.is_ascii_alphanumeric());
        prop_assert_eq!(valid_id(&text), expected);
    }
}

#[test]
fn accounts_sign_in_startup_and_crowbaros_files_are_protected() {
    for protected in [
        "passwd",
        "passwd-",
        "shadow",
        "group.lock",
        "gshadow-",
        "subuid",
        "sudoers",
        "sudoers.d/extra",
        "sudoers.dist",
        "pam.d/login",
        "ssh/sshd_config",
        "ld.so.preload",
        "runit/1",
        "sv/sshd/run",
        "sv/crowbar-lever/run",
        "rc.local",
        "rc.shutdown",
        "rc.conf",
        "fstab",
        "crypttab",
        "doas.conf",
        "profile",
        "profile.d/mine.sh",
        "environment",
        "bash/bashrc.d/mine.sh",
        "crontab",
        "cron.d/mine",
        "cron.daily/mine",
        "modprobe.d/mine.conf",
        "modules-load.d/mine.conf",
        "udev/rules.d/90-mine.rules",
        "dracut.conf",
        "dracut.conf.d/mine.conf",
        "default/grub",
        "grub.d/40_custom",
        "kernel.d/post-install/50-mine",
        "sysctl.conf",
        "sysctl.d/90-mine.conf",
        "ld.so.conf",
        "ld.so.conf.d/mine.conf",
        "nsswitch.conf",
        "resolvconf.conf",
        "dhcpcd.enter-hook",
        "zzz.d/resume/mine",
        "sysctl.d/30-crowbaros.conf",
        "zzz.d/suspend/50-crowbar-lock",
    ] {
        let path = Path::new("etc").join(protected);
        assert_eq!(eligible::path(&path), Err(Reason::Protected), "{protected}");
    }
    for open in [
        "motd",
        "hosts",
        "hostname",
        "locale.conf",
        "resolv.conf",
        "chrony.conf",
        "dhcpcd.conf",
        "iwd/main.conf",
        "fonts/local.conf",
        "xdg/user-dirs.conf",
        "groups",
    ] {
        assert_eq!(eligible::path(&Path::new("etc").join(open)), Ok(()), "{open}");
    }
    assert_eq!(eligible::text(vec![b'a'; MAX_TEXT as usize + 1]), Err(Reason::Large));
    assert!(eligible::text(vec![b'a'; MAX_TEXT as usize]).is_ok());
}

#[test]
fn what_cannot_be_seen_as_it_is_cannot_be_applied() {
    for hidden in [
        '\u{7}',
        '\u{1b}',
        '\u{85}',
        '\u{a0}',
        '\u{ad}',
        '\u{61c}',
        '\u{180e}',
        '\u{2003}',
        '\u{200b}',
        '\u{200d}',
        '\u{200e}',
        '\u{2028}',
        '\u{2029}',
        '\u{202e}',
        '\u{202f}',
        '\u{2060}',
        '\u{2066}',
        '\u{2069}',
        '\u{2800}',
        '\u{3000}',
        '\u{3164}',
        '\u{fe0f}',
        '\u{feff}',
        '\u{e0041}',
        '\u{e0100}',
    ] {
        let named = format!("etc/mo{hidden}td");
        assert_eq!(eligible::path(Path::new(&named)), Err(Reason::Name), "{hidden:?}");
        assert_eq!(
            eligible::text(format!("a{hidden}b\n").into_bytes()),
            Err(if hidden.is_control() {
                Reason::NotText
            } else {
                Reason::Unseen
            }),
            "{hidden:?}"
        );
    }
    for seen in ["plain\ttext\n", "caf\u{e9} \u{65e5}\u{672c} \u{1f600} \u{2014}"] {
        assert_eq!(eligible::text(seen.into()), Ok(seen.to_owned()));
    }
}

#[test]
fn a_command_is_words_within_bounds_and_nothing_else() {
    let args = |argv: &[&str]| SystemCopyRunArgs {
        id: "c-00000000".into(),
        argv: argv.iter().map(|word| (*word).to_owned()).collect(),
        cwd: None,
        timeout_seconds: None,
    };
    let (cwd, limit) = {
        let plain = args(&["true"]);
        let (cwd, limit) = validate(&plain).unwrap();
        (cwd.to_owned(), limit)
    };
    assert_eq!((cwd.as_str(), limit), ("/", Duration::from_secs(120)));
    let long = "a".repeat(65 << 10);
    let many = vec!["a"; MAX_WORDS + 1];
    let mut refused = vec![args(&[]), args(&[""]), args(&["a\0b"]), args(&[&long]), args(&many)];
    for cwd in ["etc", "", "/a\0"] {
        refused.push(SystemCopyRunArgs {
            cwd: Some(cwd.into()),
            ..args(&["true"])
        });
    }
    for seconds in [0, MAX_SECONDS + 1, u64::MAX] {
        refused.push(SystemCopyRunArgs {
            timeout_seconds: Some(seconds),
            ..args(&["true"])
        });
    }
    for args in refused {
        assert_eq!(validate(&args).unwrap_err().kind, ErrorKind::InvalidInput, "{args:?}");
    }
}

#[test]
fn the_control_group_says_which_thread_asks_before_the_environment_does() {
    let read = |named: Option<&str>, group: &str| {
        Caller::read(named.map(str::to_owned), format!("0::{group}\n").as_bytes()).map_err(|error| error.kind)
    };
    let thread = |id: &str| Ok(Caller::Thread(id.into()));
    let own = "/crowbar-lever/threads/t-0123456789ab";
    assert_eq!(read(None, own), thread("t-0123456789ab"));
    assert_eq!(read(Some("t-other"), own), thread("t-0123456789ab"));
    assert_eq!(read(None, "/"), Ok(Caller::Person));
    assert_eq!(read(Some(""), "/"), Ok(Caller::Person));
    assert_eq!(read(Some("t-other"), "/"), thread("t-other"));
    assert_eq!(read(Some("t-other"), "/crowbar-lever/lever"), thread("t-other"));
    let denied = Err(ErrorKind::PermissionDenied);
    assert_eq!(read(None, "/crowbar-lever/lever"), denied);
    assert_eq!(read(Some("t-other"), "/crowbar-lever/moved"), denied);
    for named in [None, Some("t-other")] {
        assert_eq!(read(named, "/crowbar-bus"), denied);
    }
    for unknown in ["a b", "../t", &"t".repeat(5000)] {
        assert_eq!(read(Some(unknown), "/"), denied);
    }
}
