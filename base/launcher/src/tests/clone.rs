use super::*;
use crowbar_protocol::lever::DirectoryIdentity;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::fs;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

fn bare_repository(home: &Home) -> PathBuf {
    let source = home.path().join("Books.git");
    assert!(
        Command::new("git")
            .args(["init", "--bare", "-q", "--template="])
            .arg(&source)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap()
            .status
            .success()
    );
    source
}

fn request(source: &Path, destination: &Path) -> Value {
    json!({"op":"clone_repository","args":{"remote":source,"destination":destination}})
}

fn check_success(reply: Value, destination: &Path) {
    let checkout = destination.symlink_metadata().unwrap();
    assert!(reply == json!({"ok":true,"identity":DirectoryIdentity::from(&checkout)}));
}

#[test]
fn the_shell_can_request_a_private_checkout_owned_by_the_person() {
    let home = Home::new();
    let source = bare_repository(&home);
    let destination = home.path().join("Reading");
    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("shell.sock");
    let server = test_shell_server(&home, &dir, MAX_IN_FLIGHT);
    let accept = accept_shell_connections(server.clone(), UnixListener::bind(&socket).unwrap(), 2, FakeRunner::new);
    let clone = request(&source, &destination);
    check_success(exchange_json(&socket, &clone), &destination);
    let checkout = destination.symlink_metadata().unwrap();
    assert!(checkout.is_dir());
    assert_eq!(checkout.uid(), server.person.uid);
    assert_eq!(checkout.mode() & 0o777, 0o700);
    assert!(destination.join(".git/HEAD").is_file());
    let occupied = exchange_json(&socket, &clone);
    assert_eq!(occupied["error"]["kind"], "conflict");
    assert!(!occupied.to_string().contains("Books.git"));
    accept.join().unwrap();
}

#[test]
fn clone_refusals_keep_the_remote_private_and_allow_retry() {
    let home = Home::new();
    let destination = home.path().join("Reading");
    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("shell.sock");
    let server = test_shell_server(&home, &dir, MAX_IN_FLIGHT);
    let accept = accept_shell_connections(server.clone(), UnixListener::bind(&socket).unwrap(), 3, FakeRunner::new);
    let mut invalid = request(Path::new("https://name:private@example.org/Book"), &destination);
    let refused = exchange_json(&socket, &invalid);
    assert_eq!(refused["error"]["kind"], "invalid-input");
    assert!(!refused.to_string().contains("private"));
    invalid["args"]["remote"] = json!(home.path().join("Books.git"));
    let failed = exchange_json(&socket, &invalid);
    assert_eq!(failed["error"]["kind"], "io-error");
    assert_eq!(failed["error"]["field"], "remote");
    assert!(!failed.to_string().contains("Books.git"));
    assert!(!destination.exists());
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 1);
    bare_repository(&home);
    check_success(exchange_json(&socket, &invalid), &destination);
    assert!(destination.join(".git/HEAD").is_file());
    accept.join().unwrap();
}

#[test]
fn a_check_answers_from_the_persons_folders_and_changes_nothing() {
    use std::os::unix::fs::symlink;

    let home = Home::new();
    let shelf = home.path().join(".shelf");
    fs::create_dir(&shelf).unwrap();
    symlink(&shelf, home.path().join("Code")).unwrap();
    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("shell.sock");
    let server = test_shell_server(&home, &dir, MAX_IN_FLIGHT);
    let accept = accept_shell_connections(server.clone(), UnixListener::bind(&socket).unwrap(), 4, FakeRunner::new);
    let check = |parent: &str| {
        let source = Path::new("/source/Books.git");
        let mut ask = request(source, &home.path().join(parent).join("Reading"));
        ask["op"] = json!("check_clone");
        exchange_json(&socket, &ask)
    };
    let projects = home.path().join("Projects/Reading");
    assert_eq!(
        check("Projects"),
        json!({"ok":true,"destination":projects,"makes_parent":true})
    );
    assert_eq!(
        check("Code"),
        json!({"ok":true,"destination":shelf.join("Reading"),"makes_parent":false})
    );
    let missing = check("Missing");
    assert_eq!(missing["error"]["kind"], "unavailable");
    assert_eq!(missing["error"]["field"], "parent");
    fs::create_dir(shelf.join("Reading")).unwrap();
    let occupied = check("Code");
    assert_eq!(occupied["error"]["kind"], "conflict");
    assert_eq!(occupied["error"]["field"], "name");
    assert!(!occupied.to_string().contains("Books.git"));
    assert!(!home.path().join("Projects").exists());
    assert_eq!(fs::read_dir(&shelf).unwrap().count(), 1);
    accept.join().unwrap();
}

#[test]
fn a_running_clone_uses_one_slot_and_stops_on_cancellation_or_disconnect() {
    for cancel in [true, false] {
        let home = Home::new();
        let source = bare_repository(&home);
        let config = source.join("config");
        fs::remove_file(&config).unwrap();
        sys::tests::mkfifo(&config);
        let destination = home.path().join("Reading");
        let dir = TempDir::new().unwrap();
        let socket = dir.path().join("shell.sock");
        let server = test_shell_server(&home, &dir, 2);
        let accept = accept_shell_connections(server.clone(), UnixListener::bind(&socket).unwrap(), 4, FakeRunner::new);
        let mut stream = UnixStream::connect(&socket).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        let clone = request(&source, &destination);
        line::write_json_line(&mut stream, &clone).unwrap();
        let mut hold = None;
        wait_until(
            || {
                hold = fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(&config)
                    .ok();
                hold.is_some()
            },
            Duration::from_secs(8),
        );
        let staging = fs::read_dir(home.path())
            .unwrap()
            .flatten()
            .find(|item| item.file_name().as_encoded_bytes().starts_with(b".crowbar-clone-"))
            .unwrap();
        let private = staging.metadata().unwrap();
        assert_eq!(private.uid(), server.person.uid);
        assert_eq!(private.mode() & 0o777, 0o700);
        assert!(!destination.exists());
        assert_eq!(server.in_flight.active.load(Ordering::Acquire), 1);
        let busy = exchange_json(&socket, &clone);
        assert_eq!(busy["error"]["kind"], "unavailable");
        wait_until(
            || server.in_flight.active.load(Ordering::Acquire) == 1,
            Duration::from_secs(2),
        );
        assert_eq!(exchange_json(&socket, &json!({"op":"drawer_place"}))["ok"], true);
        if cancel {
            stream.shutdown(std::net::Shutdown::Write).unwrap();
            let line = line::read_bounded_line(&stream, crowbar_protocol::launcher::MAX_REPLY_BYTES).unwrap();
            let reply = serde_json::from_str::<Value>(&line).unwrap();
            assert_eq!(reply["ok"], false);
            assert!(reply["error"]["message"].as_str().unwrap().contains("cancelled"));
            assert!(!staging.path().exists());
        }
        drop(stream);
        wait_until(
            || server.in_flight.active.load(Ordering::Acquire) == 0,
            Duration::from_secs(4),
        );
        assert!(!destination.exists() && !staging.path().exists());
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 2);
        let mut writer = [PollFd::new(hold.as_ref().unwrap(), PollFlags::empty())];
        let timeout = Timespec::try_from(Duration::from_secs(2)).unwrap();
        assert_eq!(poll(&mut writer, Some(&timeout)).unwrap(), 1);
        assert!(writer[0].revents().contains(PollFlags::ERR));
        drop(hold);
        fs::remove_file(&config).unwrap();
        fs::write(&config, "[core]\n\tbare = true\n").unwrap();
        check_success(exchange_json(&socket, &clone), &destination);
        accept.join().unwrap();
    }
}
