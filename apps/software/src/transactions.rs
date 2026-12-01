// SPDX-License-Identifier: MIT
use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    os::unix::net::UnixDatagram,
    process::{Command, Stdio},
    time::Duration,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    Install(String),
    Remove(String),
    Updates,
}

impl Operation {
    fn command(&self, preview: bool) -> Result<(&'static str, Vec<&str>), String> {
        let (tool, mut args, target) = match self {
            Self::Install(name) => ("/usr/bin/xbps-install", vec![], Some(name)),
            Self::Remove(name) => ("/usr/bin/xbps-remove", vec!["-R"], Some(name)),
            // Fetch current indexes in memory. This also works for the person's
            // unprivileged dry run, including with a read-only system index.
            Self::Updates => (
                "/usr/bin/xbps-install",
                vec![if preview { "-M" } else { "-S" }, "-u"],
                None,
            ),
        };
        if preview {
            args.push("-n");
        }
        if let Some(name) = target {
            if !valid_name(name) {
                return Err("Invalid package name".into());
            }
            args.extend(["--", name]);
        }
        Ok((tool, args))
    }

    fn system_command(&self, preview: bool) -> Result<(&'static str, Vec<&str>), String> {
        let (tool, mut args) = self.command(preview)?;
        if matches!(self, Self::Install(_)) && needs_index()? {
            args.insert(0, if preview { "-M" } else { "-S" });
        }
        Ok((tool, args))
    }

    pub fn title(&self) -> String {
        match self {
            Self::Install(name) => format!("Install {name}"),
            Self::Remove(name) => format!("Remove {name}"),
            Self::Updates => "System updates".into(),
        }
    }
}

fn valid_name(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    check_output(program, out)
}

fn check_output(program: &str, out: std::process::Output) -> Result<String, String> {
    let err = String::from_utf8_lossy(&out.stderr);
    // Some XBPS operations return success after reporting an unusable mirror.
    if !out.status.success()
        || err
            .lines()
            .any(|l| l.starts_with("ERROR:") || l.contains("failed to fetch"))
    {
        let diagnostic = if err.trim().is_empty() {
            String::from_utf8_lossy(&out.stdout)
        } else {
            err
        };
        return Err(format!("{program} ({})\n{}", out.status, diagnostic.trim()));
    }
    String::from_utf8(out.stdout).map_err(|_| format!("{program} returned invalid text"))
}

#[derive(Clone, Debug)]
pub struct SearchHit {
    pub name: String,
    pub version: String,
    pub description: String,
    pub installed_version: Option<String>,
}

fn parse_search(text: &str, installed: &HashMap<String, String>) -> Result<Vec<SearchHit>, String> {
    text.lines()
        .filter(|l| !l.starts_with("[*] Updating repository `"))
        .map(|line| {
            let (marker, rest) = line.split_once(' ').ok_or("Incomplete repository result")?;
            if marker != "[*]" && marker != "[-]" {
                return Err(format!("Unexpected repository result: {line}"));
            }
            let rest = rest.trim_start();
            let (id, desc) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let (name, version) = split_id(id)?;
            Ok(SearchHit {
                name: name.into(),
                version: version.into(),
                description: desc.trim().into(),
                installed_version: installed.get(name).cloned(),
            })
        })
        .collect()
}

fn split_id(id: &str) -> Result<(&str, &str), String> {
    id.rsplit_once('-')
        .filter(|(name, v)| valid_name(name) && !v.is_empty())
        .ok_or_else(|| format!("Invalid XBPS package identifier: {id}"))
}

fn needs_index() -> Result<bool, String> {
    let repos = output("/usr/bin/xbps-query", &["-L"])?;
    if repos.trim().is_empty() {
        return Err("No XBPS repositories are configured.".into());
    }
    Ok(repos.lines().any(|line| line.split_whitespace().next() == Some("-1")))
}

pub fn search(query: &str) -> Result<Vec<SearchHit>, String> {
    let mode = if needs_index()? { "-MRs" } else { "-Rs" };
    let text = output("/usr/bin/xbps-query", &[mode, query])?;
    let installed = super::installed()?.into_iter().map(|p| (p.name, p.version)).collect();
    parse_search(&text, &installed)
}

pub fn details(hit: &SearchHit) -> Result<String, String> {
    let id = format!("{}-{}", hit.name, hit.version);
    let mode = if needs_index()? { "-MR" } else { "-R" };
    let result = output("/usr/bin/xbps-query", &[mode, "--", &id])?;
    let prop = |name: &str| {
        result
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .unwrap_or("Unavailable")
    };
    Ok(format!(
        "Installed size {}   ·   License {}",
        prop("installed_size: "),
        prop("license: ")
    ))
}

#[derive(Debug, PartialEq)]
pub struct Preview {
    pub rows: Vec<String>,
    pub download: u128,
    pub disk_change: i128,
}

fn installed_sizes(db: &str) -> Result<HashMap<String, (String, u64)>, String> {
    let xml = roxmltree::Document::parse_with_options(
        db,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )
    .map_err(|e| format!("Reading XBPS database: {e}"))?;
    let dict = xml
        .root_element()
        .first_element_child()
        .filter(|n| n.has_tag_name("dict"))
        .ok_or("Missing XBPS database dictionary")?;
    let mut sizes = HashMap::new();
    for item in dict.children().filter(|n| n.has_tag_name("dict")) {
        let get = |key: &str| {
            item.children()
                .find(|n| n.has_tag_name("key") && n.text() == Some(key))?
                .next_sibling_element()?
                .text()
        };
        if let (Some(id), Some(size)) = (get("pkgver"), get("installed_size")) {
            sizes.insert(
                split_id(id)?.0.to_owned(),
                (id.to_owned(), size.parse().map_err(|_| "Invalid installed size")?),
            );
        }
    }
    Ok(sizes)
}

fn summarize(text: &str, installed: &HashMap<String, (String, u64)>) -> Result<Preview, String> {
    let mut plan = Preview {
        rows: Vec::new(),
        download: 0,
        disk_change: 0,
    };
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        // -M announces remote index downloads on stdout before the dry run.
        if line.starts_with("[*] Updating repository ") {
            continue;
        }
        let columns: Vec<_> = line.split_whitespace().collect();
        let [id, action, _arch, repo, size, archive] = columns.as_slice() else {
            return Err(format!("Unexpected XBPS transaction row: {line}"));
        };
        let size = size.parse::<u64>().map_err(|_| "Invalid installed size")?;
        let archive = archive.parse::<u64>().map_err(|_| "Invalid download size")?;
        // A local repository supplies its archive without a network transfer.
        let remote_bytes = if repo.contains("://") { u128::from(archive) } else { 0 };
        let (name, _) = split_id(id)?;
        let mut label = format!("{action}   {id}");
        match *action {
            "install" => {
                plan.disk_change += i128::from(size);
                plan.download += remote_bytes;
            }
            "update" | "reinstall" | "downgrade" => {
                let (old_id, old_size) = installed
                    .get(name)
                    .ok_or_else(|| format!("Installed size unavailable for {name}. Refresh the preview."))?;
                plan.disk_change += i128::from(size) - i128::from(*old_size);
                plan.download += remote_bytes;
                label = format!("{action}   {old_id} → {id}");
            }
            "remove" => plan.disk_change -= i128::from(size),
            "configure" | "hold" => (),
            other => return Err(format!("Unknown XBPS transaction action: {other}")),
        }
        plan.rows.push(label);
    }
    Ok(plan)
}

pub fn preview(op: &Operation) -> Result<Preview, String> {
    let (tool, args) = op.system_command(true)?;
    let text = output(tool, &args)?;
    let db =
        fs::read_to_string("/var/db/xbps/pkgdb-0.38.plist").map_err(|e| format!("Reading installed sizes: {e}"))?;
    summarize(&text, &installed_sizes(&db)?)
}

// This companion runs inside foot, as the person. sudo authenticates on the
// terminal before we forward any output. XBPS owns the final, locked plan and
// reads its own confirmation there. No code supplies a yes on stdin.
pub fn terminal(args: &[String]) -> Result<i32, String> {
    let op = match args {
        [_, kind] if kind == "updates" => Operation::Updates,
        [_, kind, name] if kind == "install" => Operation::Install(name.clone()),
        [_, kind, name] if kind == "remove" => Operation::Remove(name.clone()),
        _ => return Err("Invalid transaction arguments".into()),
    };
    let (tool, flags) = op.system_command(false)?;
    let socket = UnixDatagram::unbound().map_err(|e| e.to_string())?;
    socket.connect(&args[0]).map_err(|e| e.to_string())?;
    let auth = Command::new("/usr/bin/sudo")
        .arg("-v")
        .status()
        .map_err(|e| e.to_string())?;
    if !auth.success() {
        let _ = socket.send(b"Authentication cancelled or refused.\n");
        return Err("Authentication cancelled or refused.".into());
    }
    let (mut reader, writer) = io::pipe().map_err(|e| e.to_string())?;
    let mut command = Command::new("/usr/bin/sudo");
    command
        .args(["-n", "--", "/usr/bin/stdbuf", "-oL", "-e0", tool])
        .args(flags)
        .stdout(writer.try_clone().map_err(|e| e.to_string())?)
        .stderr(writer);
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    drop(command);
    let mut buf = [0; 4096];
    let mut tty = io::stdout().lock();
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        let _ = tty.write_all(&buf[..n]).and_then(|_| tty.flush());
        let _ = socket.send(&buf[..n]);
    }
    Ok(child.wait().map_err(|e| e.to_string())?.code().unwrap_or(1))
}

pub fn execute(op: &Operation, mut progress: impl FnMut(&str)) -> Result<(), String> {
    op.command(false)?;
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let path = dir.path().join("output");
    let socket = UnixDatagram::bind(&path).map_err(|e| e.to_string())?;
    socket
        .set_read_timeout(Some(Duration::from_millis(100)))
        .map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut term = Command::new("/usr/bin/foot");
    term.args(["--title", "Packages transaction", "--"])
        .arg(exe)
        .arg("--transaction")
        .arg(&path);
    match op {
        Operation::Install(n) => term.args(["install", n]),
        Operation::Remove(n) => term.args(["remove", n]),
        Operation::Updates => term.arg("updates"),
    };
    let mut child = term
        .spawn()
        .map_err(|e| format!("Opening the transaction terminal: {e}"))?;
    let mut buf = [0; 4096];
    loop {
        match socket.recv(&mut buf) {
            Ok(n) => progress(&String::from_utf8_lossy(&buf[..n])),
            Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => {
                if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                    return if status.success() {
                        Ok(())
                    } else {
                        Err(format!(
                            "Transaction terminal exited with {status}. Check authentication and the output above."
                        ))
                    };
                }
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repository_results_report_an_older_installed_version() {
        let rows = parse_search(
            "[-] a-lib-2_1    My library\n[*] bin-1_1 Tool",
            &HashMap::from([("a-lib".into(), "1_1".into()), ("bin".into(), "1_1".into())]),
        )
        .unwrap();
        assert_eq!(rows[0].name, "a-lib");
        assert_eq!(rows[0].installed_version.as_deref(), Some("1_1"));
        assert_eq!(rows[1].description, "Tool");
        assert!(parse_search("error", &HashMap::new()).is_err());
    }
    #[test]
    fn preview_accounts_for_the_prior_version_and_excludes_removed_archives() {
        let db = r#"<plist><dict><key>tool</key><dict><key>pkgver</key><string>tool-1_1</string><key>installed_size</key><integer>100</integer></dict></dict></plist>"#;
        let sizes = installed_sizes(db).unwrap();
        let plan = summarize(
            "tool-2_1 update x86_64 https://example.org 120 80\nlib-1_1 install noarch /local 12 4\nold-1_1 remove noarch repo 40 8",
            &sizes,
        )
        .unwrap();
        assert_eq!((plan.download, plan.disk_change), (80, -8));
        assert!(plan.rows[0].contains("tool-1_1 → tool-2_1"));
        for row in [
            "malformed",
            "tool-2_1 surprise x86_64 repo 4 1",
            "other-1_1 update noarch repo 12 4",
        ] {
            assert!(summarize(row, &sizes).is_err());
        }
    }
    #[test]
    fn unreachable_repository_with_zero_exit_is_an_error() {
        use std::os::unix::process::ExitStatusExt;
        let out = std::process::Output {
            status: std::process::ExitStatus::from_raw(0),
            stdout: vec![],
            stderr: b"ERROR: failed to open repository: Input/output error".to_vec(),
        };
        assert!(
            check_output("xbps-install", out)
                .unwrap_err()
                .contains("failed to open repository")
        );
    }

    #[test]
    fn only_valid_package_operands_reach_interactive_commands() {
        for name in ["--repository", "./tool", "-y", "a b", ""] {
            assert!(Operation::Install(name.into()).command(false).is_err());
        }
        for op in [
            Operation::Updates,
            Operation::Remove("test-thing".into()),
            Operation::Install("libc++".into()),
        ] {
            assert!(op.command(true).unwrap().1.contains(&"-n"));
            assert!(!op.command(false).unwrap().1.contains(&"-y"));
        }
    }
}
