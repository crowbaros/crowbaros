//! An app's launcher entry, as the Desktop Entry Specification writes one:
//! the entry a vendor ships, made to start the app from where the command
//! keeps it, and named for the icons the command writes beside it.

use crowbar_actions::apps::{MAX_DESKTOP_ENTRY_BYTES, main_group_pairs, web_app_id};
use crowbar_actions::vendor_apps::recipe::{Entry, StartAction, WebApp};
use std::fmt::Write as _;
use std::path::Path;

/// The largest entry the command takes from an app: the largest the
/// launcher reads.
pub(crate) const MAX_BYTES: usize = MAX_DESKTOP_ENTRY_BYTES as usize;

/// The group every launcher entry starts with.
const MAIN: &str = "[Desktop Entry]";
/// The command, where Base keeps it.
const CROWBAR: &str = "/usr/local/bin/crowbar";
/// The icon a theme has for a website.
const NO_ICON: &str = "applications-internet";

/// The path as one argument of an entry's `Exec` line, or why it cannot be
/// one safely. A path of plain characters is written as it is, and one with
/// a space or another character the specification reserves is put in double
/// quotes. A path that would need an escape inside the quotes, `"`, `` ` ``,
/// `$`, or `\`, is refused, as is one with `%`, which `Exec` reads as a field
/// code, or with a control character such as a newline, which would end the
/// line: launchers disagree on those, and a wrong reading starts something
/// other than the app.
pub(crate) fn exec_argument(path: &Path) -> Result<String, String> {
    let text = path
        .to_str()
        .ok_or_else(|| format!("{} is not UTF-8", path.display()))?;
    let refused = |c: char| c.is_control() || "\"`$\\%".contains(c);
    if let Some(c) = text.chars().find(|&c| refused(c)) {
        return Err(format!(
            "the app would be kept at {text:?}, which holds {c:?}: a launcher entry's Exec line cannot hold that \
             path safely, so nothing is installed. A home whose path has none of \" ` $ \\ % or a control \
             character can hold the app"
        ));
    }
    if text.chars().any(|c| " '><~|&;*?#()".contains(c)) {
        Ok(format!("\"{text}\""))
    } else {
        Ok(text.to_string())
    }
}

/// The launcher entry of a web app, which starts it through `crowbar web-app`
/// so that the browser is chosen each time it opens. A web app's address holds
/// nothing that an entry reads inside double quotes but `%`, which is doubled.
pub(crate) fn of_web_app(name: &str, entry: &Entry, web: &WebApp, has_icon: bool) -> String {
    let icon = if has_icon { name } else { NO_ICON };
    let line = |text: &str| text.replace('\\', "\\\\");
    format!(
        "{MAIN}\nType=Application\nName={}\nComment={}\nExec={CROWBAR} web-app \"{}\"\nIcon={icon}\n\
         Terminal=false\nCategories=Network;\nStartupWMClass={}\n",
        line(&entry.app.name),
        line(&entry.description),
        web.address.replace('%', "%%"),
        web_app_id(&web.address),
    )
}

/// The value of `key` in the entry's `[Desktop Entry]` group, as written.
pub(crate) fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    main_group_pairs(text).find(|(k, _)| *k == key).map(|(_, v)| v)
}

/// The vendor's entry, made to start the app's program at `kept`, an
/// AppImage or a program a package holds, and to name the icon `icon`.
/// With no icon, the vendor's `Icon` lines are kept, for an icon the
/// system's theme may hold. Every `Exec` line,
/// the main group's and each action's, starts the program with the
/// arguments the vendor gave; `TryExec` names it; `DBusActivatable` goes,
/// so a launcher starts the app by its `Exec` line and nothing else. The
/// rest is kept as the vendor wrote it.
pub(crate) fn rewrite(text: &str, kept: &Path, icon: Option<&str>) -> Result<String, String> {
    if text.len() > MAX_BYTES {
        return Err(format!("its launcher entry is larger than {MAX_BYTES} bytes"));
    }
    let program = exec_argument(kept)?;
    let try_exec = kept.to_str().ok_or("the app's path is not UTF-8")?;
    let first_group = text.lines().map(str::trim).find(|line| line.starts_with('['));
    if first_group != Some(MAIN) {
        return Err(format!("its launcher entry does not start with {MAIN}"));
    }
    if value(text, "Type") != Some("Application") {
        return Err("its launcher entry is not an application's (`Type=Application`)".into());
    }
    if value(text, "Exec").is_none_or(str::is_empty) {
        return Err("its launcher entry has no Exec line".into());
    }

    let mut out = String::with_capacity(text.len() + 256);
    let mut main = false;
    let mut wrote_try_exec = false;
    let mut wrote_icon = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            if main {
                finish_main(&mut out, try_exec, icon, wrote_try_exec, wrote_icon);
            }
            main = trimmed == MAIN;
            out.push_str(trimmed);
            out.push('\n');
            continue;
        }
        let Some((key, rest)) = trimmed.split_once('=').filter(|_| !trimmed.starts_with('#')) else {
            out.push_str(line);
            out.push('\n');
            continue;
        };
        match key.trim() {
            "Exec" => {
                let arguments = arguments_after_program(rest.trim())?;
                let _ = writeln!(out, "Exec={program}{arguments}");
            }
            "TryExec" => {
                let _ = writeln!(out, "TryExec={try_exec}");
                wrote_try_exec |= main;
            }
            "Icon" if icon.is_some() => {
                let _ = writeln!(out, "Icon={}", icon.unwrap_or_default());
                wrote_icon |= main;
            }
            // A translated icon names the vendor's, which is not written.
            key if icon.is_some() && key.starts_with("Icon[") => {}
            "DBusActivatable" => {}
            _ => {
                out.push_str(trimmed);
                out.push('\n');
            }
        }
    }
    if main {
        finish_main(&mut out, try_exec, icon, wrote_try_exec, wrote_icon);
    }
    within_limit(out)
}

fn within_limit(entry: String) -> Result<String, String> {
    if entry.len() > MAX_BYTES {
        return Err(format!("its launcher entry is larger than {MAX_BYTES} bytes"));
    }
    Ok(entry)
}

/// An entry [`rewrite`] made, with `actions` added after the vendor's own.
/// Each starts the program at `kept` with its one argument.
pub(crate) fn add_actions(entry: &str, kept: &Path, actions: &[StartAction]) -> Result<String, String> {
    if actions.is_empty() {
        return Ok(entry.to_string());
    }
    let program = exec_argument(kept)?;
    let own = value(entry, "Actions").unwrap_or_default();
    let mut ids: Vec<&str> = own.split(';').map(str::trim).filter(|id| !id.is_empty()).collect();
    for action in actions {
        if ids.contains(&action.id.as_str()) {
            return Err(format!("its launcher entry has an action {} already", action.id));
        }
        ids.push(&action.id);
    }
    let mut out = String::with_capacity(entry.len() + 512);
    let mut main = false;
    for line in entry.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            main = trimmed == MAIN;
        }
        if main && trimmed.split_once('=').is_some_and(|(key, _)| key.trim() == "Actions") {
            continue;
        }
        let _ = writeln!(out, "{line}");
        if trimmed == MAIN {
            let _ = writeln!(out, "Actions={};", ids.join(";"));
        }
    }
    for StartAction { id, name, argument } in actions {
        let _ = write!(out, "\n[Desktop Action {id}]\nName={name}\nExec={program} {argument}\n");
    }
    within_limit(out)
}

pub(crate) fn with_app_id(entry: &str, app_id: &str) -> Result<String, String> {
    let mut out = String::with_capacity(entry.len() + app_id.len() + 32);
    let mut main = false;
    for line in entry.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            main = trimmed == MAIN;
        }
        if main
            && trimmed
                .split_once('=')
                .is_some_and(|(key, _)| key.trim() == "StartupWMClass")
        {
            continue;
        }
        let _ = writeln!(out, "{line}");
        if trimmed == MAIN {
            let _ = writeln!(out, "StartupWMClass={app_id}");
        }
    }
    within_limit(out)
}

/// What the main group must hold that the vendor's did not.
fn finish_main(out: &mut String, try_exec: &str, icon: Option<&str>, wrote_try_exec: bool, wrote_icon: bool) {
    if !wrote_try_exec {
        let _ = writeln!(out, "TryExec={try_exec}");
    }
    if let (Some(icon), false) = (icon, wrote_icon) {
        let _ = writeln!(out, "Icon={icon}");
    }
}

/// An `Exec` value with its program taken off: the space before the
/// arguments and the arguments, as the vendor wrote them. The program is
/// the first word, or the first quoted argument.
fn arguments_after_program(exec: &str) -> Result<&str, String> {
    let end = if let Some(quoted) = exec.strip_prefix('"') {
        let mut escaped = false;
        let close = quoted.char_indices().find_map(|(i, c)| {
            let close = c == '"' && !escaped;
            escaped = c == '\\' && !escaped;
            close.then_some(i)
        });
        let end = close
            .map(|i| i + 2)
            .ok_or("its launcher entry's Exec line has a quote it does not close")?;
        // Quoted program must be followed by whitespace or end-of-line.
        if !exec[end..].is_empty() && !exec[end..].starts_with([' ', '\t']) {
            return Err("its launcher entry's Exec line has text straight after its quoted program".into());
        }
        end
    } else {
        exec.find([' ', '\t']).unwrap_or(exec.len())
    };
    if end == 0 {
        return Err("its launcher entry's Exec line names no program".into());
    }
    Ok(&exec[end..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::apps::{check_address, matches_app_id, parse_desktop_entry_with, site};
    use proptest::prelude::*;

    fn exec_words(exec: &str) -> Vec<String> {
        let (program, quoted) = exec.split_once(" \"").unwrap();
        let quoted = quoted.strip_suffix('"').unwrap();
        assert!(!quoted.contains(['"', '`', '$', '\\']), "{quoted}");
        let mut address = String::new();
        let mut rest = quoted.chars();
        while let Some(c) = rest.next() {
            if c == '%' {
                assert_eq!(rest.next(), Some('%'), "a field code in {quoted}");
            }
            address.push(c);
        }
        let mut words: Vec<String> = program.split(' ').map(str::to_string).collect();
        words.push(address);
        words
    }

    proptest! {
        #[test]
        fn a_web_app_s_entry_starts_it_at_its_very_address_and_says_what_people_are_told(
            path in "(/[!-~]{0,12}){0,3}",
            title in "[!-~é“](.{0,20}[!-~é”])?",
            description in "[!-~é“](.{0,40}[!-~é”])?",
        ) {
            let web = WebApp { address: format!("https://notes.example.org{path}") };
            prop_assume!(check_address(&web.address).is_ok());
            let text = format!(
                "description = {description:?}\n[app]\nname = {title:?}\n[web]\naddress = {:?}\n",
                web.address,
            );
            let Ok(entry) = Entry::parse("notes", &text) else {
                return Ok(());
            };
            let written = of_web_app("notes", &entry, &web, true);
            let exec = value(&written, "Exec").unwrap();
            prop_assert_eq!(exec_words(exec), ["/usr/local/bin/crowbar", "web-app", web.address.as_str()]);
            let read = parse_desktop_entry_with("notes.desktop".into(), "/a".into(), &written, "C", |_| true).unwrap();
            prop_assert_eq!(&read.name, &entry.app.name);
            prop_assert_eq!(&read.description, &entry.description);
            let window = format!("brave-{}-Profile_2", site(&web.address));
            prop_assert!(matches_app_id(&read.id, &read.wm_class, &window));
        }
    }

    const APPIMAGE: &str = "/home/alex/.local/share/crowbaros/apps/t3-code/t3-code.AppImage";

    /// The entry T3 Code's AppImage carries, as seen in its release v0.1.13.
    const VENDOR: &str = "[Desktop Entry]
Name=T3 Code (Beta)
Exec=AppRun %U
Terminal=false
Type=Application
Icon=t3code
StartupWMClass=com.t3tools.T3Code
X-AppImage-Version=0.1.13
Comment=T3 Code is an open-source desktop app for coding agents.
MimeType=x-scheme-handler/t3code;x-scheme-handler/t3code-dev;
Categories=Development;
";

    #[test]
    fn the_vendor_s_entry_starts_the_kept_appimage_and_names_its_icon() {
        let entry = rewrite(VENDOR, Path::new(APPIMAGE), Some("t3-code")).unwrap();
        assert_eq!(value(&entry, "Exec"), Some(format!("{APPIMAGE} %U").as_str()));
        assert_eq!(value(&entry, "TryExec"), Some(APPIMAGE));
        assert_eq!(value(&entry, "Icon"), Some("t3-code"));
        for kept in [
            "Name",
            "Terminal",
            "StartupWMClass",
            "X-AppImage-Version",
            "MimeType",
            "Categories",
        ] {
            assert_eq!(value(&entry, kept), value(VENDOR, kept), "{kept}");
        }
        assert_eq!(
            entry.matches("Exec=").count(),
            2,
            "Exec and TryExec, once each:\n{entry}"
        );
        assert!(!entry.contains("AppRun"));
    }

    #[test]
    fn every_exec_line_and_try_exec_point_at_the_appimage_and_d_bus_activation_goes() {
        let vendor = "# The vendor's comment\n[Desktop Entry]\nType=Application\nName=App\n\
                      TryExec=AppRun\nExec=\"AppRun\" --open \"a b\" %F\nDBusActivatable=true\nActions=new;\n\
                      \n[Desktop Action new]\nName=New window\nExec=AppRun\tnew-window\nIcon=vendor-icon\n";
        let entry = rewrite(vendor, Path::new("/home/a b/app.AppImage"), Some("app")).unwrap();
        assert_eq!(
            entry,
            "# The vendor's comment\n[Desktop Entry]\nType=Application\nName=App\n\
             TryExec=/home/a b/app.AppImage\nExec=\"/home/a b/app.AppImage\" --open \"a b\" %F\nActions=new;\n\
             \nIcon=app\n[Desktop Action new]\nName=New window\nExec=\"/home/a b/app.AppImage\"\tnew-window\n\
             Icon=app\n"
        );
    }

    #[test]
    fn an_app_id_takes_the_place_of_the_vendor_s_window_class_in_the_main_group_alone() {
        let entry = "[Desktop Entry]\nName=App\nStartupWMClass=old\n\n[Desktop Action a]\nName=A\nStartupWMClass=a\n";
        assert_eq!(
            with_app_id(entry, "dev.vendor.App").unwrap(),
            "[Desktop Entry]\nStartupWMClass=dev.vendor.App\nName=App\n\n[Desktop Action a]\nName=A\nStartupWMClass=a\n"
        );
        let none = with_app_id("[Desktop Entry]\nName=App\n", "dev.vendor.App").unwrap();
        assert_eq!(value(&none, "StartupWMClass"), Some("dev.vendor.App"));
    }

    #[test]
    fn an_entry_grown_past_what_the_launcher_reads_is_refused_whatever_grew_it() {
        let filled = |spare: usize| {
            let start = "[Desktop Entry]\nType=Application\nExec=a\nComment=";
            format!("{start}{}\n", "x".repeat(MAX_BYTES - start.len() - 1 - spare))
        };
        let line = "StartupWMClass=dev.vendor.App\n".len();
        assert_eq!(with_app_id(&filled(line), "dev.vendor.App").unwrap().len(), MAX_BYTES);
        for grown in [
            with_app_id(&filled(line - 1), "dev.vendor.App"),
            rewrite(&filled(0), Path::new(APPIMAGE), None),
        ] {
            assert!(grown.unwrap_err().contains("larger"));
        }
    }

    #[test]
    fn added_actions_follow_the_vendor_s_and_an_id_is_never_used_twice() {
        let action = |id: &str| StartAction {
            id: id.into(),
            name: "Sign in".into(),
            argument: "--sign-in".into(),
        };
        let vendor = "[Desktop Entry]\nType=Application\nExec=a\nActions=new;\n\n[Desktop Action new]\nExec=a new\n";
        let kept = Path::new("/home/a b/start");
        assert_eq!(
            add_actions(vendor, kept, &[action("sign-in")]).unwrap(),
            "[Desktop Entry]\nActions=new;sign-in;\nType=Application\nExec=a\n\n[Desktop Action new]\nExec=a new\n\
             \n[Desktop Action sign-in]\nName=Sign in\nExec=\"/home/a b/start\" --sign-in\n"
        );
        assert_eq!(add_actions(vendor, kept, &[]).unwrap(), vendor);
        assert!(add_actions(vendor, kept, &[action("new")]).is_err());
        let alone = add_actions("[Desktop Entry]\nExec=a\n", kept, &[action("sign-in")]).unwrap();
        assert_eq!(value(&alone, "Actions"), Some("sign-in;"));
    }

    #[test]
    fn an_app_with_no_icon_of_its_own_keeps_the_vendor_s_icon_name() {
        let entry = rewrite(VENDOR, Path::new(APPIMAGE), None).unwrap();
        assert_eq!(value(&entry, "Icon"), Some("t3code"));
        let translated = format!("{VENDOR}Icon[de]=t3code-de\n");
        let entry = rewrite(&translated, Path::new(APPIMAGE), Some("t3-code")).unwrap();
        assert!(!entry.contains("Icon[de]"), "{entry}");
        assert_eq!(value(&entry, "Icon"), Some("t3-code"));
    }

    #[test]
    fn a_path_the_exec_line_cannot_hold_safely_is_refused() {
        for path in [
            "/home/al\"ex/a.AppImage",
            "/home/al`ex/a.AppImage",
            "/home/$USER/a.AppImage",
            "/home/al\\ex/a.AppImage",
            "/home/100%/a.AppImage",
            "/home/alex\n/a.AppImage",
            "/home/alex\t/a.AppImage",
        ] {
            let error = exec_argument(Path::new(path)).unwrap_err();
            assert!(error.contains("cannot hold that path safely"), "{path:?}: {error}");
            assert!(rewrite(VENDOR, Path::new(path), None).is_err(), "{path:?}");
        }
        use std::os::unix::ffi::OsStrExt;
        let not_utf8 = std::ffi::OsStr::from_bytes(b"/home/\xff/a.AppImage");
        assert!(exec_argument(Path::new(not_utf8)).is_err());
    }

    #[test]
    fn a_path_with_a_reserved_character_is_quoted_and_a_plain_one_is_not() {
        assert_eq!(exec_argument(Path::new(APPIMAGE)).unwrap(), APPIMAGE);
        assert_eq!(
            exec_argument(Path::new("/home/a.b-c_d+e,f@g")).unwrap(),
            "/home/a.b-c_d+e,f@g"
        );
        assert_eq!(exec_argument(Path::new("/home/zoë")).unwrap(), "/home/zoë");
        for path in [
            "/home/a b",
            "/home/o'brien",
            "/home/a;b",
            "/home/a(b)",
            "/home/~a",
            "/home/a#b",
        ] {
            assert_eq!(exec_argument(Path::new(path)).unwrap(), format!("\"{path}\""));
        }
    }

    #[test]
    fn an_entry_that_is_not_an_application_s_is_refused() {
        for (vendor, why) in [
            (
                "[Desktop Entry]\nType=Link\nURL=https://example.org\nExec=x\n",
                "Type=Application",
            ),
            ("[Desktop Entry]\nType=Application\nName=App\n", "no Exec"),
            ("[Desktop Entry]\nType=Application\nExec=\n", "no Exec"),
            (
                "[Other]\nType=Application\nExec=x\n[Desktop Entry]\nType=Application\nExec=x\n",
                "start with",
            ),
            (
                "[Desktop Entry]\nType=Application\nExec=\"AppRun %U\n",
                "does not close",
            ),
            (
                "[Desktop Entry]\nType=Application\nExec=\"AppRun\"--foo %U\n",
                "straight after its quoted program",
            ),
            (
                "[Desktop Entry]\nType=Application\nExec=\"AppRun\"\"x\"\n",
                "straight after its quoted program",
            ),
            ("[Desktop Entry]\nType=Application\nExec= \n", "no Exec"),
        ] {
            let error = rewrite(vendor, Path::new(APPIMAGE), None).unwrap_err();
            assert!(error.contains(why), "{vendor:?}: {error}");
        }
        let huge = format!("{VENDOR}Comment[xx]={}\n", "x".repeat(MAX_BYTES));
        assert!(
            rewrite(&huge, Path::new(APPIMAGE), None)
                .unwrap_err()
                .contains("larger")
        );
    }

    #[test]
    fn a_value_is_read_from_the_main_group_alone() {
        let text = "[Desktop Entry]\n# X-AppImage-Version=9\nX-AppImage-Version = 0.1.13\n\
                    [Desktop Action a]\nName=Other\n";
        assert_eq!(value(text, "X-AppImage-Version"), Some("0.1.13"));
        assert_eq!(value(text, "Name"), None);
    }

    #[test]
    fn a_value_is_the_first_the_main_group_gives_its_key() {
        let awkward_files = [
            (
                "a repeated key",
                "[Desktop Entry]\nExec=a %u\nExec=b\nName=One\nName=Two\n",
                Some("One"),
                Some("a %u"),
            ),
            (
                "keys before the group",
                "Name=Before\nExec=x %u\n[Desktop Entry]\nName=A\n",
                Some("A"),
                None,
            ),
            (
                "a second group",
                "[Desktop Entry]\nName=A\n[Desktop Action n]\nName=B\nExec=b %U\n",
                Some("A"),
                None,
            ),
            (
                "the group opened twice",
                "[Desktop Entry]\nName=A\n[Other]\nName=B\n[Desktop Entry]\nExec=c %u\n",
                Some("A"),
                Some("c %u"),
            ),
            (
                "comments",
                "[Desktop Entry]\n#Name=No\n  # Exec=no %u\nName=A\n",
                Some("A"),
                None,
            ),
            ("blank lines", "\n\n[Desktop Entry]\n\n   \nName=A\n\n", Some("A"), None),
            (
                "lines that end in a carriage return",
                "[Desktop Entry]\r\nName=A\r\nExec=a %U\r\n",
                Some("A"),
                Some("a %U"),
            ),
            (
                "space around the group, a key, and a value",
                "  [Desktop Entry]  \n\tName\t=\tA B\t\n Exec = a  %u \n",
                Some("A B"),
                Some("a  %u"),
            ),
            (
                "a line with no equals sign",
                "[Desktop Entry]\nName\nExec=a\n",
                None,
                Some("a"),
            ),
            (
                "a bracket that is never closed",
                "[Desktop Entry]\nName=A\n[oops\nExec=a %u\n",
                Some("A"),
                None,
            ),
            (
                "an unclosed bracket that holds a key",
                "[Desktop Entry]\n[Exec=a %u\nName=A\n",
                None,
                None,
            ),
            (
                "text after the group's name",
                "[Desktop Entry] again\nName=A\nExec=a %u\n",
                None,
                None,
            ),
            (
                "empty values and an empty key",
                "[Desktop Entry]\nName=\nExec=\n=x\n",
                Some(""),
                Some(""),
            ),
            (
                "a name in another language",
                "[Desktop Entry]\nName[fr]=Un\nName=A\nName[en_US]=B\n",
                Some("A"),
                None,
            ),
            (
                "an equals sign in a value",
                "[Desktop Entry]\nExec=env A=b app %u\n",
                None,
                Some("env A=b app %u"),
            ),
            (
                "a repeated key with space around it",
                "[Desktop Entry]\nDBusActivatable=false\nDBusActivatable = true \n",
                None,
                None,
            ),
            ("no newline at the end", "[Desktop Entry]\nName=A", Some("A"), None),
            ("an empty file", "", None, None),
        ];
        for (class, text, name, exec) in awkward_files {
            assert_eq!(value(text, "Name"), name, "{class}: {text:?}");
            assert_eq!(value(text, "Exec"), exec, "{class}: {text:?}");
        }
        let long = "x".repeat(100_000);
        let text = format!("[Desktop Entry]\nName={long}\nExec=a %u\n");
        assert_eq!(value(&text, "Name"), Some(long.as_str()));
        assert_eq!(value(&text, "Exec"), Some("a %u"));
        assert_eq!(value("[Desktop Entry]\n=x\n", ""), Some("x"));
    }
}
