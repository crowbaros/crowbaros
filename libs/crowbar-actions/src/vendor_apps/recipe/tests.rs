use super::*;
use crowbar_ipc::identity_check::Action;
use crowbar_ipc::root_helper::{MAX_ACTS_BESIDE_SYSTEM_FILES, RootAct, SYSTEM_FILES_DIR, SystemFilesRule};
use proptest::prelude::*;
use serde_json::json;
use std::path::Path;

const CODEX: &str = include_str!("../../../recipes/codex.toml");
const T3_CODE: &str = include_str!("../../../recipes/t3-code.toml");
const CLAUDE_CODE: &str = include_str!("../../../recipes/claude-code.toml");
const GOOGLE_CHROME: &str = include_str!("../../../recipes/google-chrome.toml");
const CURSOR: &str = include_str!("../../../recipes/cursor.toml");
const ANTIGRAVITY_CLI: &str = include_str!("../../../recipes/antigravity-cli.toml");
const SPOTIFY: &str = include_str!("../../../recipes/spotify.toml");
const SLACK: &str = include_str!("../../../recipes/slack.toml");
const ZED: &str = include_str!("../../../recipes/zed.toml");
const OLLAMA: &str = include_str!("../../../recipes/ollama.toml");
const BRAVE: &str = include_str!("../../../recipes/brave-browser.toml");
const MICROSOFT_EDGE: &str = include_str!("../../../recipes/microsoft-edge.toml");
const ZEN: &str = include_str!("../../../recipes/zen.toml");
const OBSIDIAN: &str = include_str!("../../../recipes/obsidian.toml");
const VSCODE: &str = include_str!("../../../recipes/vscode.toml");
const CLAUDE_DESKTOP: &str = include_str!("../../../recipes/claude-desktop.toml");
const CHATGPT: &str = include_str!("../../../recipes/chatgpt.toml");
const ONE_PASSWORD: &str = include_str!("../../../recipes/1password.toml");
const ONE_PASSWORD_FILES: &str = include_str!("../../../system-files/1password.json");

fn parse(text: &str) -> Result<Recipe, String> {
    Entry::parse("app", text).map(|entry| entry.download().unwrap().clone())
}

fn assert_survives_rendering(text: &str) {
    let entry = Entry::parse("app", text).unwrap();
    let rendered = entry.to_toml();
    let reread = Entry::parse("app", &rendered).unwrap_or_else(|e| panic!("{e}, in:\n{rendered}"));
    assert_eq!(reread, entry, "{rendered}");
}

const MANIFESTS: &str =
    "manifests = \"https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests\"";

#[test]
fn the_shipped_antigravity_cli_recipe_reads_and_is_supported() {
    let recipe = parse(ANTIGRAVITY_CLI).unwrap();
    recipe.check_supported().unwrap();
    assert_eq!(recipe.format, Format::Tarball);
    assert_eq!(recipe.checksum, Checksum::Manifests {});
    assert!(recipe.updates_itself);
    assert!(recipe.install.is_none());
    assert_eq!(recipe.machine("x86_64", false).unwrap(), "x86_64");
    assert_eq!(recipe.machine("aarch64", true).unwrap(), "aarch64-musl");
    assert_eq!(recipe.asset("x86_64").unwrap(), "linux_amd64.json");
    assert_eq!(recipe.asset("x86_64-musl").unwrap(), "linux_amd64_musl.json");
    assert_eq!(recipe.links_for("x86_64")["agy"], "antigravity");
    assert_eq!(
        recipe.origin_summary(),
        "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests"
    );
    assert_survives_rendering(ANTIGRAVITY_CLI);
}

#[test]
fn release_manifests_are_checked_against_themselves_and_name_only_the_latest() {
    for (from, to, what) in [
        (
            "source = \"manifests\"",
            "source = \"github-digest\"",
            "checked against the manifest",
        ),
        (MANIFESTS, "manifests = \"ftp://example.org\"", "`origin.manifests`"),
        (
            MANIFESTS,
            "manifests = \"https://example.org/m?x=1\"",
            "`origin.manifests`",
        ),
        (
            MANIFESTS,
            "manifests = \"https://example.org\"\nurl = \"https://example.org\"",
            "one of `github`, `url`, `apt`, and `manifests`",
        ),
        (
            MANIFESTS,
            "manifests = \"https://example.org\"\ntag = \"1.5.25\"",
            "`origin.tag` is not for release manifests",
        ),
        (
            MANIFESTS,
            "manifests = \"https://example.org\"\nlatest = \"latest\"",
            "not for release manifests",
        ),
        (
            "x86_64 = \"linux_amd64.json\"",
            "x86_64 = \"../linux_amd64.json\"",
            "`assets.x86_64`",
        ),
        (
            "x86_64 = \"linux_amd64.json\"",
            "x86_64 = \"linux_amd64.json?x=1\"",
            "`assets.x86_64`",
        ),
    ] {
        assert!(ANTIGRAVITY_CLI.contains(from), "{from}");
        let error = parse(&ANTIGRAVITY_CLI.replace(from, to)).unwrap_err();
        assert!(error.contains(what), "{to}: {error}");
    }
    let codex = CODEX.replace("source = \"github-digest\"", "source = \"manifests\"");
    assert!(parse(&codex).unwrap_err().contains("checked against the manifest"));
    parse(&ANTIGRAVITY_CLI.replace("\"linux_amd64.json\"", "\"linux/amd64.json\"")).unwrap();
}

#[test]
fn the_shipped_google_chrome_recipe_reads_and_is_supported() {
    let recipe = parse(GOOGLE_CHROME).unwrap();
    recipe.check_supported().unwrap();
    assert_eq!(recipe.format, Format::Deb);
    assert_eq!(recipe.checksum, Checksum::Apt {});
    assert!(!recipe.updates_itself);
    assert_eq!(
        recipe.origin.apt.as_deref(),
        Some("https://dl.google.com/linux/chrome/deb")
    );
    assert_eq!(recipe.origin.package.as_deref(), Some("google-chrome-stable"));
    assert_eq!(recipe.asset("x86_64").unwrap(), "amd64");
    assert_eq!(recipe.asset("aarch64").unwrap(), "arm64");
    assert_eq!(
        recipe.links_for("x86_64")["google-chrome"],
        "opt/google/chrome/google-chrome"
    );
    let desktop = recipe.desktop.unwrap();
    assert_eq!(desktop.entry.as_deref(), Some("google-chrome.desktop"));
    assert_eq!(
        desktop.icons.as_deref(),
        Some("opt/google/chrome/product_logo_{size}.png")
    );
}

#[test]
fn chrome_starts_with_base_s_program_and_its_launcher_actions() {
    let recipe = parse(GOOGLE_CHROME).unwrap();
    let start = recipe.start.as_ref().unwrap();
    assert_eq!(start.with, "google-chrome");
    let actions: Vec<_> = start.actions.iter().map(|action| action.argument.as_str()).collect();
    assert_eq!(actions, ["--crowbar-agent-sign-in", "--crowbar-agent-clear"]);
    assert_survives_rendering(GOOGLE_CHROME);

    for (from, to, what) in [
        (
            "with = \"google-chrome\"",
            "with = \"../google-chrome\"",
            "`start.with`",
        ),
        ("id = \"agent-clear\"", "id = \"agent-sign-in\"", "`start.actions`"),
        ("id = \"agent-clear\"", "id = \"a]\"", "`start.actions`"),
        (
            "name = \"Sign in for the Agent\"",
            "name = \"a\\nExec=b\"",
            "single display name",
        ),
        (
            "argument = \"--crowbar-agent-clear\"",
            "argument = \"--a %u\"",
            "must be one option",
        ),
        (
            "argument = \"--crowbar-agent-clear\"",
            "argument = \"--\"",
            "must be one option",
        ),
        (
            "argument = \"--crowbar-agent-clear\"",
            "argument = \"---\"",
            "must be one option",
        ),
        (
            "argument = \"--crowbar-agent-clear\"",
            "argument = \"a\"",
            "must be one option",
        ),
    ] {
        assert!(GOOGLE_CHROME.contains(from), "{from}");
        let error = parse(&GOOGLE_CHROME.replace(from, to)).unwrap_err();
        assert!(error.contains(what), "{to}: {error}");
    }
    let codex = format!("{CODEX}\n[start]\nwith = \"codex\"\n");
    assert!(parse(&codex).unwrap_err().contains("`[start]` is for a `.deb`"));
}

#[test]
fn zen_names_a_start_program_without_a_link_or_version_command() {
    let recipe = parse(ZEN).unwrap();
    assert_eq!(recipe.start.unwrap().with, "zen");
    assert!(recipe.version.is_empty() && recipe.links.is_empty());
    let error = parse(&ZEN.replace("with = \"zen\"", "with = \"../zen\"")).unwrap_err();
    assert!(error.contains("`start.with`"), "{error}");
}

#[test]
fn the_shipped_cursor_recipe_installs_the_stable_editor_on_both_architectures() {
    let recipe = parse(CURSOR).unwrap();
    recipe.check_supported().unwrap();
    assert_eq!(recipe.format, Format::Deb);
    assert_eq!(recipe.checksum, Checksum::Apt {});
    assert_eq!(recipe.origin.package.as_deref(), Some("cursor"));
    assert_eq!(recipe.version, ["cursor", "--version"]);
    assert!(recipe.root.is_none());
    for (arch, deb) in [("x86_64", "amd64"), ("aarch64", "arm64")] {
        assert_eq!(recipe.asset(arch).unwrap(), deb);
        assert_eq!(recipe.links_for(arch)["cursor"], "usr/share/cursor/bin/cursor");
    }
    assert_survives_rendering(CURSOR);
}

#[test]
fn a_deb_comes_from_an_apt_repository_checked_against_its_index_and_nothing_else_does() {
    for (from, to, what) in [
        ("format = \"deb\"", "format = \"tarball\"", "only a `.deb` does"),
        (
            "source = \"apt\"",
            "source = \"github-digest\"",
            "checked against its index",
        ),
        ("suite = \"stable\"\n", "", "needs `origin.suite`"),
        (
            "package = \"google-chrome-stable\"",
            "package = \"../x\"",
            "`origin.package`",
        ),
        (
            "component = \"main\"",
            "component = \"main/../x\"",
            "`origin.component`",
        ),
        ("x86_64 = \"amd64\"", "x86_64 = \"amd64/../x\"", "`assets.x86_64`"),
        (
            "apt = \"https://dl.google.com/linux/chrome/deb\"",
            "apt = \"ftp://example.org\"",
            "`origin.apt`",
        ),
        (
            "apt = \"https://dl.google.com/linux/chrome/deb\"",
            "apt = \"https://example.org\"\nlatest = \"latest\"",
            "not for an apt repository",
        ),
        (
            "icons = \"opt/google/chrome/product_logo_{size}.png\"",
            "icons = \"logo.png\"",
            "`{size}`",
        ),
        (
            "icons = \"opt/google/chrome/product_logo_{size}.png\"",
            "icons = \"../{size}.png\"",
            "`desktop.icons`",
        ),
        (
            "updates_itself = false",
            "updates_itself = true",
            "does not update itself",
        ),
    ] {
        assert!(GOOGLE_CHROME.contains(from), "{from}");
        let error = parse(&GOOGLE_CHROME.replace(from, to)).unwrap_err();
        assert!(error.contains(what), "{to}: {error}");
    }
    let github = CODEX.replace("format = \"tarball\"", "format = \"deb\"");
    assert!(parse(&github).unwrap_err().contains("apt repository"));
    let stray = CODEX.replace("[origin]\n", "[origin]\nsuite = \"stable\"\n");
    assert!(
        parse(&stray)
            .unwrap_err()
            .contains("`origin.suite` is for an apt repository")
    );
}

#[test]
fn a_deb_s_recipe_names_no_install_step_only_a_deb_names_icons_and_musl_is_refused() {
    let step = format!("{GOOGLE_CHROME}\n[install]\nrun = [\"x\"]\ncreates = [\".local/bin/x\"]\n");
    let error = parse(&step).unwrap_err();
    assert!(error.contains("names no install step"), "{error}");
    let icons = T3_CODE.replace("[desktop]", "[desktop]\nicons = \"x_{size}.png\"");
    let error = parse(&icons).unwrap_err();
    assert!(error.contains("`desktop.icons` is for a `.deb`"), "{error}");
    let chrome = parse(GOOGLE_CHROME).unwrap();
    assert!(chrome.machine("x86_64", false).is_ok());
    assert!(chrome.machine("x86_64", true).unwrap_err().contains("glibc"));
}

#[test]
fn the_shipped_claude_code_recipe_reads_and_is_supported() {
    let recipe = parse(CLAUDE_CODE).unwrap();
    recipe.check_supported().unwrap();
    assert_eq!(recipe.format, Format::Binary);
    assert!(recipe.updates_itself);
    assert_eq!(
        recipe.origin.url.as_deref(),
        Some("https://downloads.claude.ai/claude-code-releases")
    );
    assert_eq!(recipe.machine("x86_64", false).unwrap(), "x86_64");
    assert_eq!(recipe.machine("x86_64", true).unwrap(), "x86_64-musl");
    assert_eq!(recipe.machine("aarch64", true).unwrap(), "aarch64-musl");
    assert_eq!(
        recipe.asset_of("x86_64", "2.1.332").unwrap(),
        "2.1.332/linux-x64/claude.zst"
    );
    let Checksum::Manifest { file, field } = &recipe.checksum else {
        panic!("{:?}", recipe.checksum)
    };
    assert_eq!(file, "{version}/manifest.zst.json");
    assert_eq!(
        field.for_machine("x86_64-musl").unwrap(),
        "platforms.linux-x64-musl.checksum"
    );
    let step = recipe.install.as_ref().unwrap();
    assert_eq!(step.run, ["claude", "install", "{version}"]);
    assert!(step.makes_program("claude"));
    assert!(recipe.links.is_empty());
    assert!(recipe.signature.is_some());
}

#[test]
fn a_machine_with_musl_takes_its_architecture_s_file_where_no_musl_one_is_named() {
    let recipe = parse(CODEX).unwrap();
    assert_eq!(recipe.machine("x86_64", true).unwrap(), "x86_64");
    assert!(recipe.machine("riscv64", false).unwrap_err().contains("riscv64"));
    let error = parse(&CODEX.replace("aarch64 =", "aarch64-glibc =")).unwrap_err();
    assert!(error.contains("`aarch64-glibc`"), "{error}");
}

#[test]
fn a_vendor_s_site_needs_where_its_latest_version_is_and_paths_under_it() {
    for (change, what) in [
        (("latest = \"latest\"\n", ""), "`origin.latest`"),
        (("latest = \"latest\"", "latest = \"../latest\""), "`origin.latest`"),
        (("latest = \"latest\"", "latest = \"latest?x=1\""), "`origin.latest`"),
        (
            (
                "url = \"https://downloads.claude.ai/claude-code-releases\"",
                "url = \"ftp://example.org\"",
            ),
            "`origin.url`",
        ),
        (
            (
                "x86_64 = \"{version}/linux-x64/claude.zst\"",
                "x86_64 = \"/etc/passwd\"",
            ),
            "`assets.x86_64`",
        ),
        (
            ("file = \"{version}/manifest.zst.json\"", "file = \"../m.json\""),
            "`checksum.file`",
        ),
    ] {
        assert!(CLAUDE_CODE.contains(change.0), "{}", change.0);
        let error = parse(&CLAUDE_CODE.replace(change.0, change.1)).unwrap_err();
        assert!(error.contains(what), "{what}: {error}");
    }
    let pinned = CLAUDE_CODE.replace("latest = \"latest\"", "tag = \"2.1.332\"");
    parse(&pinned).unwrap();
    let both = CODEX.replace(
        "github = \"openai/codex\"",
        "github = \"openai/codex\"\nlatest = \"latest\"",
    );
    assert!(parse(&both).unwrap_err().contains("`origin.latest`"));
}

#[test]
fn a_manifest_s_field_is_named_for_every_machine_or_for_all() {
    let missing = CLAUDE_CODE.replace("aarch64 = \"platforms.linux-arm64.checksum\"\n", "");
    let error = parse(&missing).unwrap_err();
    assert!(error.contains("no field for `aarch64`"), "{error}");
    let extra = CLAUDE_CODE.replace("aarch64 = \"{version}/linux-arm64/claude.zst\"\n", "");
    let error = parse(&extra).unwrap_err();
    assert!(error.contains("`checksum.field.aarch64`"), "{error}");
    let empty = CLAUDE_CODE.replace("platforms.linux-x64.checksum", "platforms..checksum");
    assert!(parse(&empty).unwrap_err().contains("`checksum.field.x86_64`"));
    let one = CODEX.replace(
        "source = \"github-digest\"",
        "source = \"manifest\"\nfile = \"manifest.json\"\nfield = \"sha256\"",
    );
    let recipe = parse(&one).unwrap();
    recipe.check_supported().unwrap();
    let Checksum::Manifest { field, .. } = &recipe.checksum else {
        panic!()
    };
    assert_eq!(field.for_machine("aarch64").unwrap(), "sha256");
    let old = CODEX.replace(
        "source = \"github-digest\"",
        "source = \"manifest\"\nurl = \"https://example.org/m.json\"\nfield = \"sha\"",
    );
    assert!(parse(&old).unwrap_err().contains("`url`"));
}

#[test]
fn an_install_step_lists_what_it_makes_and_never_a_folder_other_apps_share() {
    let creates =
        "creates = [\".local/bin/claude\", \".local/share/claude\", \".local/state/claude\", \".cache/claude\"]";
    assert!(CLAUDE_CODE.contains(creates));
    for (bad, what) in [
        ("creates = []", "names nothing"),
        ("creates = [\".local/share\"]", "holds more than this app's files"),
        ("creates = [\".local/bin/\"]", "written plainly"),
        ("creates = [\".local//bin\"]", "written plainly"),
        ("creates = [\".local/./bin\"]", "written plainly"),
        ("creates = [\".local/.\"]", "written plainly"),
        ("creates = [\".cache/.\"]", "written plainly"),
        ("creates = [\".cache/claude/..\"]", "written plainly"),
        (
            "creates = [\".local/share/crowbaros/x\"]",
            "holds more than this app's files",
        ),
        ("creates = [\".cache\"]", "holds more than this app's files"),
        (
            "creates = [\".local/share/crowbaros/apps\"]",
            "holds more than this app's files",
        ),
        ("creates = [\"../elsewhere\"]", "`install.creates`"),
        ("creates = [\".ssh\"]", "must be under .local or .cache"),
        (
            "creates = [\".claude\", \".local/bin/claude\"]",
            "must be under .local or .cache",
        ),
        ("creates = [\".localx/bin\"]", "must be under .local or .cache"),
        ("creates = [\"/usr/bin/claude\"]", "`install.creates`"),
    ] {
        let error = parse(&CLAUDE_CODE.replace(creates, bad)).unwrap_err();
        assert!(error.contains(what), "{bad}: {error}");
    }
    let error = parse(&CLAUDE_CODE.replace("run = [\"claude\", \"install\", \"{version}\"]", "run = []")).unwrap_err();
    assert!(error.contains("`install.run`"), "{error}");
    let error = parse(&CLAUDE_CODE.replace("run = [\"claude\",", "run = [\"../claude\",")).unwrap_err();
    assert!(error.contains("`install.run`"), "{error}");
}

#[test]
fn the_version_command_s_program_is_one_the_recipe_links_or_its_step_makes() {
    let recipe = parse(&CLAUDE_CODE.replace("creates = [\".local/bin/claude\", ", "creates = [")).unwrap();
    let error = recipe.check_supported().unwrap_err();
    assert!(error.contains("nor .local/bin/claude in `install.creates`"), "{error}");
    let recipe = parse(&format!("{CLAUDE_CODE}\n[links]\nclaude = \"claude\"\n")).unwrap();
    recipe.check_supported().unwrap();
    let bare = CLAUDE_CODE.split("# The version is given").next().unwrap();
    let error = parse(bare).unwrap().check_supported().unwrap_err();
    assert!(error.contains("or name an install step"), "{error}");
}

#[test]
fn the_shipped_codex_recipe_reads_and_is_supported() {
    let recipe = parse(CODEX).unwrap();
    recipe.check_supported().unwrap();
    assert_eq!(recipe.origin.github.as_deref(), Some("openai/codex"));
    assert_eq!(recipe.origin.tag, None);
    assert_eq!(recipe.checksum, Checksum::GithubDigest {});
    assert!(!recipe.updates_itself);
    assert_eq!(
        recipe.asset("x86_64").unwrap(),
        "codex-package-x86_64-unknown-linux-musl.tar.gz"
    );
    assert_eq!(
        recipe.asset("aarch64").unwrap(),
        "codex-package-aarch64-unknown-linux-musl.tar.gz"
    );
    assert_eq!(recipe.links_for("x86_64")["codex"], "bin/codex");
    assert_eq!(recipe.version, ["codex", "--version"]);
    let removal = recipe.remove.as_ref().unwrap();
    assert_eq!(removal.before, ["codex", "app-server", "daemon", "stop"]);
    assert!(removal.keeps.iter().any(|path| path == ".codex/sessions"));
    assert_survives_rendering(CODEX);
}

#[test]
fn removal_runs_a_program_the_app_has_and_keeps_only_the_app_s_own_dot_paths() {
    let removal = "[remove]\nbefore = [\"codex\", \"app-server\", \"daemon\", \"stop\"]\n";
    let keeps = "keeps = [\".codex/sessions\"]";
    let holds = "holds = \"past sessions\"";
    let codex = format!("{}{removal}{keeps}\n{holds}\n", CODEX.split_once(removal).unwrap().0);
    for (bad, what) in [
        ("keeps = [\".config\"]", "holds more than this app's files"),
        ("keeps = [\".local/share\"]", "holds more than this app's files"),
        (
            "keeps = [\".local/share/crowbaros/apps/codex\"]",
            "holds more than this app's files",
        ),
        ("keeps = [\".config/crowbaros\"]", "holds more than this app's files"),
        ("keeps = [\".local/share/Trash\"]", "holds more than this app's files"),
        (
            "keeps = [\".local/share/Trash/files\"]",
            "holds more than this app's files",
        ),
        ("keeps = [\"Documents\"]", "a dot folder or file of the home"),
        ("keeps = [\".ssh\"]", "the person's own keys or settings"),
        (
            "keeps = [\".gnupg/private-keys-v1.d\"]",
            "the person's own keys or settings",
        ),
        (
            "keeps = [\".local/share/keyrings\"]",
            "the person's own keys or settings",
        ),
        ("keeps = [\".bashrc\"]", "the person's own keys or settings"),
        ("keeps = [\"../elsewhere\"]", "written plainly"),
        ("keeps = [\"/etc\"]", "written plainly"),
        ("keeps = [\".codex/\"]", "written plainly"),
    ] {
        let error = parse(&codex.replace(keeps, bad)).unwrap_err();
        assert!(
            error.contains(what) && error.contains("`remove.keeps`"),
            "{bad}: {error}"
        );
    }
    let recipe = parse(&codex.replace(keeps, "keeps = [\".config/T3 Code\", \".claude.json\"]")).unwrap();
    recipe.check_supported().unwrap();

    let before = "before = [\"codex\", \"app-server\", \"daemon\", \"stop\"]";
    let error = parse(&codex.replace(before, "before = [\"../codex\"]")).unwrap_err();
    assert!(error.contains("`remove.before`"), "{error}");
    let error = parse(&codex.replace(before, "before = [\"other\", \"stop\"]"))
        .unwrap()
        .check_supported()
        .unwrap_err();
    assert!(
        error.contains("`remove.before` starts with `other`, which is neither one of the programs in `links`"),
        "{error}"
    );
    let with_none = |work: &str| parse(&codex.replace(&format!("{before}\n{keeps}\n{holds}\n"), work));
    let error = with_none("").unwrap_err();
    assert!(error.contains("`[remove]` names none of"), "{error}");
    with_none("work = [\".codex/worktrees\"]\n").unwrap();
    let error = parse(&CLAUDE_CODE.replace("\".claude.json\"", "\".local/share/claude/data\"")).unwrap_err();
    assert!(
        error.contains("overlaps .local/share/claude in `install.creates`"),
        "{error}"
    );
    parse(CLAUDE_CODE).unwrap().check_supported().unwrap();
    let error = parse(&codex.replace(keeps, "kept = []")).unwrap_err();
    assert!(error.contains("unknown field `kept`"), "{error}");

    let error = parse(&codex.replace(&format!("{keeps}\n"), "")).unwrap_err();
    assert!(error.contains("`remove.holds`"), "{error}");
    let of = |characters| format!("holds = \"{}\"", "é".repeat(characters));
    parse(&codex.replace(holds, &of(MAX_HOLDS))).unwrap();
    let long = of(MAX_HOLDS + 1);
    let error = parse(&codex.replace(holds, &long)).unwrap_err();
    assert!(error.contains("`remove.holds`"), "{error}");
}

#[test]
fn an_unknown_key_is_refused_by_its_name() {
    for (text, key) in [
        (format!("homepage = \"https://example.org\"\n{CODEX}"), "homepage"),
        (CODEX.replace("[origin]\n", "[origin]\nbranch = \"main\"\n"), "branch"),
        (CODEX.replace("[app]\n", "[app]\nauthor = \"Me\"\n"), "author"),
        (
            CODEX.replace(
                "source = \"github-digest\"",
                "source = \"github-digest\"\nalgorithm = \"sha256\"",
            ),
            "algorithm",
        ),
    ] {
        let error = parse(&text).unwrap_err();
        assert!(error.contains(&format!("`{key}`")), "{error}");
    }
}

#[test]
fn a_missing_key_is_refused_by_its_name() {
    for key in ["description", "format", "updates_itself", "version"] {
        let text: String = CODEX
            .lines()
            .filter(|line| !line.starts_with(&format!("{key} =")))
            .map(|line| format!("{line}\n"))
            .collect();
        let error = parse(&text).unwrap_err();
        assert!(error.contains(&format!("`{key}`")), "{key}: {error}");
    }
    let error = parse(&CODEX.replace("source = \"github-digest\"", "")).unwrap_err();
    assert!(error.contains("`source`"), "{error}");
    let error = parse(&CODEX.replace("source = \"github-digest\"", "source = \"sums\"")).unwrap_err();
    assert!(error.contains("`file`"), "{error}");
}

#[test]
fn an_unknown_architecture_is_refused_by_its_name() {
    let error = parse(&CODEX.replace("aarch64 =", "arm64 =")).unwrap_err();
    assert!(error.contains("`arm64`"), "{error}");
}

#[test]
fn the_parts_left_for_later_are_refused_as_not_supported_yet() {
    let binary = CODEX.replace("format = \"tarball\"", "format = \"binary\"");
    let recipe = parse(&format!("{binary}\n[desktop]\nentry = \"x.desktop\"\n")).unwrap();
    let error = recipe.check_supported().unwrap_err();
    assert!(
        error.contains("`[desktop]`") && error.ends_with("is not supported yet"),
        "{error}"
    );
}

#[test]
fn the_shipped_t3_code_recipe_reads_and_is_supported() {
    let recipe = parse(T3_CODE).unwrap();
    recipe.check_supported().unwrap();
    assert_eq!(recipe.format, Format::Appimage);
    assert_eq!(recipe.origin.github.as_deref(), Some("pingdotgg/t3code"));
    assert_eq!(recipe.checksum, Checksum::GithubDigest {});
    assert!(recipe.updates_itself);
    assert_eq!(recipe.asset("x86_64").unwrap(), "T3-Code-x86_64.AppImage");
    assert_eq!(recipe.asset("aarch64").unwrap(), "T3-Code-arm64.AppImage");
    assert_eq!(recipe.desktop.unwrap().entry.as_deref(), Some("t3code.desktop"));
    assert!(recipe.version.is_empty() && recipe.links.is_empty());
}

#[test]
fn an_appimage_s_recipe_names_no_version_and_links_no_program() {
    let error = parse(&format!("version = [\"t3code\"]\n{T3_CODE}")).unwrap_err();
    assert!(error.contains("names no `version`"), "{error}");
    let recipe = parse(&format!("{T3_CODE}\n[links]\nt3code = \"t3-code.AppImage\"\n")).unwrap();
    assert!(recipe.check_supported().unwrap_err().contains("links no program"));
    let recipe = parse(&format!(
        "{T3_CODE}\n[install]\nrun = [\"t3code\"]\ncreates = [\".local/bin/t3code\"]\n"
    ))
    .unwrap();
    assert!(recipe.check_supported().unwrap_err().contains("names no install step"));
    for entry in ["../x.desktop", "x.txt", ""] {
        let text = T3_CODE.replace("entry = \"t3code.desktop\"", &format!("entry = {entry:?}"));
        assert!(parse(&text).unwrap_err().contains("`desktop.entry`"), "{entry}");
    }
    let error = parse(&T3_CODE.replace("[desktop]", "[desktop]\nicon = \"x\"")).unwrap_err();
    assert!(error.contains("`icon`"), "{error}");
}

#[test]
fn a_signature_has_its_place_and_is_not_refused() {
    let recipe = parse(&format!("{CODEX}\n[signature]\nsigstore = \"x.sigstore\"\n")).unwrap();
    recipe.check_supported().unwrap();
    assert!(recipe.signature.is_some());
}

#[test]
fn a_link_out_of_the_apps_folder_is_refused() {
    for target in ["../../.bashrc", "/usr/bin/sh", ""] {
        let text = CODEX.replace("codex = \"bin/codex\"", &format!("codex = {target:?}"));
        assert!(parse(&text).unwrap_err().contains("`links.codex`"), "{target}");
    }
}

#[test]
fn a_name_cannot_reach_out_of_the_recipe_folder() {
    for name in ["../codex", "Codex", "", ".hidden", "a/b"] {
        assert!(check_name(name).is_err(), "{name}");
    }
    for name in ["codex", "claude-code", "t3-code", "app.2"] {
        check_name(name).unwrap();
    }
}

#[test]
fn a_person_s_recipe_wins_and_says_so() {
    let dir = tempfile::TempDir::new().unwrap();
    let (person, shipped) = (dir.path().join("person"), dir.path().join("shipped"));
    std::fs::create_dir_all(&person).unwrap();
    std::fs::create_dir_all(&shipped).unwrap();
    std::fs::write(shipped.join("codex.toml"), CODEX).unwrap();
    let places = Places {
        person: person.clone(),
        shipped: shipped.clone(),
    };
    let found = places.find("codex").unwrap().unwrap();
    assert_eq!(found.path, shipped.join("codex.toml"));
    assert!(found.replaces.is_none());
    assert!(found.describe().starts_with("Using CrowbarOS's recipe"));
    std::fs::write(person.join("codex.toml"), CODEX.replace("OpenAI's", "My")).unwrap();
    let found = places.find("codex").unwrap().unwrap();
    assert_eq!(found.path, person.join("codex.toml"));
    assert_eq!(found.replaces.as_deref(), Some(shipped.join("codex.toml").as_path()));
    assert!(found.describe().contains("takes the place of CrowbarOS's"));
    assert!(places.find("nothing").unwrap().is_none());
    std::fs::write(person.join("codex.toml"), "broken = ").unwrap();
    assert!(places.find("codex").is_err());
    std::fs::remove_file(person.join("codex.toml")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("gone.toml"), person.join("codex.toml")).unwrap();
    let error = places.find("codex").err().unwrap();
    assert!(error.contains("cannot read the recipe"), "{error}");
}

#[test]
fn root_steps_validate_expand_and_round_trip_through_toml() {
    let with_root = format!(
        "{CODEX}\n\
         [root]\n\
         packages = [\"libfoo\", \"bar\"]\n\n\
         [[root.install]]\n\
         argv = [\"/usr/bin/install\", \"-d\", \"/etc/codex-{{version}}\"]\n\
         cwd = \"/tmp\"\n\n\
         [[root.remove]]\n\
         argv = [\"/usr/bin/rm\", \"-rf\", \"/etc/codex-{{version}}\"]\n"
    );
    let recipe = parse(&with_root).unwrap();
    recipe.check_supported().unwrap();
    assert!(recipe.needs_root());
    let acts = recipe.install_root_acts("1.2.3", |_| false).unwrap();
    assert_eq!(acts.len(), 2);
    assert_eq!(
        acts[0],
        RootAct::Action {
            thing: "software".into(),
            act: "install".into(),
            args: json!({ "packages": ["libfoo", "bar"], "sync": true }),
        }
    );
    assert_eq!(
        acts[1],
        RootAct::Command {
            argv: vec!["/usr/bin/install".into(), "-d".into(), "/etc/codex-1.2.3".into()],
            cwd: "/tmp".into(),
        }
    );
    let remove = recipe.remove_root_commands("1.2.3").unwrap();
    assert_eq!(remove.len(), 1);
    assert_eq!(remove[0].argv, vec!["/usr/bin/rm", "-rf", "/etc/codex-1.2.3"]);
    assert_eq!(remove[0].cwd, "/");

    for bad_tag in ["", "../etc", "-rf", ".hidden", "1.0/../../etc", "1.0;id"] {
        assert!(
            recipe.install_root_acts(bad_tag, |_| true).is_err(),
            "tag {bad_tag:?} must fail"
        );
        assert!(
            recipe.remove_root_commands(bad_tag).is_err(),
            "tag {bad_tag:?} must fail"
        );
    }

    for sample in [CODEX, CLAUDE_CODE, T3_CODE, GOOGLE_CHROME, with_root.as_str()] {
        assert_survives_rendering(sample);
    }

    let removals = |packages: &str, count: usize| {
        let removal = "[[root.remove]]\nargv = [\"/usr/bin/true\"]\n".repeat(count);
        parse(&format!("{CODEX}\n[root]\npackages = [{packages}]\n{removal}"))
    };
    assert!(removals("\"bar\"", 31).is_ok() && removals("", 32).is_ok());
    for refused in [removals("\"bar\"", 32), removals("", 33)] {
        assert!(refused.err().unwrap().contains("removal acts"));
    }

    for (bad_root, needle) in [
        ("[root]\n", "names no packages"),
        ("[root]\npackages = [\"-y\"]\n", "valid Void package"),
        ("[[root.install]]\nargv = []\n", "must name a program"),
        (
            "[[root.install]]\nargv = [\"./rel\"]\n",
            "absolute path or a plain program",
        ),
        (
            "[[root.install]]\nargv = [\"/usr/bin/{version}\"]\n",
            "must not substitute",
        ),
        (
            "[[root.install]]\nargv = [\"/usr/bin/true\"]\ncwd = \"relative\"\n",
            "absolute path",
        ),
    ] {
        let err = parse(&format!("{CODEX}\n{bad_root}")).unwrap_err();
        assert!(err.contains(needle), "{bad_root} -> {err}");
    }
}

#[test]
fn list_all_merges_person_over_shipped_and_collects_warnings() {
    let dir = tempfile::TempDir::new().unwrap();
    let (person, shipped) = (dir.path().join("person"), dir.path().join("shipped"));
    std::fs::create_dir_all(&person).unwrap();
    std::fs::create_dir_all(&shipped).unwrap();
    std::fs::write(shipped.join("codex.toml"), CODEX).unwrap();
    std::fs::write(shipped.join("t3-code.toml"), T3_CODE).unwrap();
    std::fs::write(person.join("codex.toml"), CODEX.replace("OpenAI's", "My")).unwrap();
    std::fs::write(person.join("broken.toml"), "not valid = [").unwrap();
    let places = Places { person, shipped };
    let (found, warnings) = places.list_all();
    let names: Vec<&str> = found.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, vec!["codex", "t3-code"]);
    assert!(found[0].mine && found[0].replaces.is_some());
    assert!(!found[1].mine && found[1].replaces.is_none());
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("broken.toml"));
}

#[test]
fn ghostty_uses_the_community_release_for_each_architecture() {
    let text = include_str!("../../../recipes/ghostty.toml");
    let recipe = parse(text).unwrap();
    recipe.check_supported().unwrap();
    assert_eq!(recipe.format, Format::Appimage);
    assert_eq!(recipe.origin.github.as_deref(), Some("pkgforge-dev/ghostty-appimage"));
    assert_eq!(recipe.checksum, Checksum::GithubDigest {});
    assert_survives_rendering(text);
    for arch in ["aarch64", "x86_64"] {
        for tag in ["v1.4.0", "1.4.0"] {
            assert_eq!(
                recipe.asset_of(arch, tag).unwrap(),
                format!("Ghostty-1.4.0-{arch}.AppImage")
            );
        }
    }
    for id in ["", "bad/id", "abc\\nExec=other"] {
        assert!(
            parse(&text.replace("com.mitchellh.ghostty", id))
                .unwrap_err()
                .contains("desktop.app_id")
        );
    }
    for file in ["../other.png", "/tmp/other.png", "ghostty.svg", "icons/app.png"] {
        assert!(
            parse(&text.replace("ghostty.png", file))
                .unwrap_err()
                .contains("desktop.icon_file")
        );
    }
    for invalid in [
        text.replace("false", "true"),
        text.replace("terminal = \"Ghostty\"", "terminal = \"Ghostty\\nExec=other\""),
        format!("{text}\nentry = \"other.desktop\""),
    ] {
        assert!(parse(&invalid).unwrap_err().contains("desktop.terminal"));
    }
}

#[test]
fn the_shipped_spotify_slack_zed_and_ollama_recipes_read_and_are_supported() {
    for text in [SPOTIFY, SLACK, ZED, OLLAMA] {
        let recipe = parse(text).unwrap();
        recipe.check_supported().unwrap();
        assert_survives_rendering(text);
    }
    for text in [SPOTIFY, SLACK] {
        let recipe = parse(text).unwrap();
        assert_eq!(recipe.asset("x86_64").unwrap(), "amd64");
        assert!(recipe.asset("aarch64").is_err(), "neither index lists an ARM package");
    }
    let root = parse(SPOTIFY).unwrap().root.unwrap();
    assert_eq!(root.packages, ["libayatana-appindicator", "libayatana-indicator"]);
    assert!(root.install.is_empty() && root.remove.is_empty());
    for text in [SLACK, ZED, OLLAMA] {
        assert!(!parse(text).unwrap().needs_root());
    }
}

#[test]
fn the_shipped_browsers_editors_and_assistants_take_what_their_vendors_publish_for_each_architecture() {
    let debs = ("amd64", Some("arm64"));
    for (text, (x86_64, aarch64)) in [
        (BRAVE, debs),
        (MICROSOFT_EDGE, ("amd64", None)),
        (VSCODE, debs),
        (CLAUDE_DESKTOP, debs),
        (CHATGPT, debs),
        (ZEN, ("zen-x86_64.AppImage", Some("zen-aarch64.AppImage"))),
        (
            OBSIDIAN,
            ("Obsidian-1.16.2.AppImage", Some("Obsidian-1.16.2-arm64.AppImage")),
        ),
    ] {
        let recipe = parse(text).unwrap();
        recipe.check_supported().unwrap();
        assert_eq!(recipe.asset_of("x86_64", "v1.16.2").unwrap(), x86_64);
        assert_eq!(recipe.asset_of("aarch64", "v1.16.2").ok().as_deref(), aarch64);
        assert!(!recipe.updates_itself && !recipe.needs_root());
        assert_survives_rendering(text);
    }
}

#[test]
fn the_version_command_s_variables_are_named_as_variables_and_belong_to_a_command() {
    let set = "version_env = { OLLAMA_HOST = \"127.0.0.1:1\" }";
    assert!(OLLAMA.contains(set));
    for (bad, what) in [
        ("{ \"A=B\" = \"x\" }", "not an environment variable"),
        ("{ \"\" = \"x\" }", "not an environment variable"),
        ("{ \"1A\" = \"x\" }", "not an environment variable"),
        ("{ A = \"x\\u0000\" }", "control character"),
        ("{ A = \"x\\ny\" }", "control character"),
    ] {
        let error = parse(&OLLAMA.replace(set, &format!("version_env = {bad}"))).unwrap_err();
        assert!(error.contains("`version_env") && error.contains(what), "{bad}: {error}");
    }
    let sized = |count: usize, name: usize, value: usize| {
        let variables: Vec<String> = (0..count)
            .map(|i| format!("{i:A>name$} = \"{}\"", "x".repeat(value)))
            .collect();
        parse(&OLLAMA.replace(set, &format!("version_env = {{ {} }}", variables.join(", "))))
    };
    assert_eq!(sized(16, 64, 1024).unwrap().version_env.len(), 16);
    for (count, name, value, what) in [
        (17, 64, 1024, "more than 16 variables"),
        (1, 65, 1, "longer than 64 bytes"),
        (1, 1, 1, "not an environment variable"),
        (1, 2, 1025, "longer than 1024"),
    ] {
        let error = sized(count, name, value).unwrap_err();
        assert!(error.contains("`version_env`") && error.contains(what), "{error}");
    }
    let image = format!("version_env = {{ A = \"x\" }}\n{T3_CODE}");
    let error = parse(&image).unwrap_err();
    assert!(error.contains("this recipe names none"), "{error}");
}

#[test]
fn a_host_a_redirect_may_lead_to_is_spelled_out_and_never_a_pattern_or_an_address() {
    let host = "redirects = [\"d3fo0g5hm7lbuv.cloudfront.net\"]";
    assert!(SLACK.contains(host));
    for bad in [
        "",
        "*",
        "*.cloudfront.net",
        "https://cdn.example.org",
        "cdn.example.org/",
        "cdn.example.org/path",
        "me@cdn.example.org",
        "cdn..example.org",
        ".example.org",
        "cdn.example.org.",
        "cdn.example.org:",
        "cdn.example.org:0",
        "cdn.example.org:99999",
        "cdn.example.org:+80",
        "cdn example.org",
        "-cdn.example.org",
    ] {
        let error = parse(&SLACK.replace(host, &format!("redirects = [{bad:?}]"))).unwrap_err();
        assert!(error.contains("`origin.redirects`"), "{bad:?}: {error}");
    }
    for (text, origin) in [
        (CODEX, "[origin]\n"),
        (CLAUDE_CODE, "[origin]\n"),
        (ANTIGRAVITY_CLI, "[origin]\n"),
    ] {
        let named = text.replace(
            origin,
            "[origin]\nredirects = [\"cdn.example.org\", \"cdn.example.org:8443\"]\n",
        );
        let recipe = parse(&named).unwrap();
        assert_eq!(recipe.origin.redirects, ["cdn.example.org", "cdn.example.org:8443"]);
        assert_survives_rendering(&named);
    }
}

#[test]
fn a_launcher_entry_is_a_path_in_an_unpacked_app_s_folder_and_a_tarball_s_recipe_always_names_it() {
    let entry = "entry = \"zed.app/share/applications/dev.zed.Zed.desktop\"\n";
    assert!(ZED.contains(entry));
    for (text, what) in [
        (ZED.replace(entry, ""), "needs `desktop.entry`"),
        (
            ZED.replace(entry, "entry = \"../dev.zed.Zed.desktop\"\n"),
            "`desktop.entry`",
        ),
        (
            ZED.replace(entry, "entry = \"/usr/share/zed.desktop\"\n"),
            "`desktop.entry`",
        ),
        (
            ZED.replace(entry, "entry = \"zed.app/share\"\n"),
            "not a launcher entry's name",
        ),
        (
            T3_CODE.replace("entry = \"t3code.desktop\"", "entry = \"usr/share/t3code.desktop\""),
            "`desktop.entry`",
        ),
        (
            ZED.replace("app_id = \"dev.zed.Zed\"", "app_id = \"a\\nExec=b\""),
            "`desktop.app_id`",
        ),
        (
            ZED.replace("dev.zed.Zed\"", &format!("{}\"", "a".repeat(256))),
            "at most 255",
        ),
    ] {
        let error = parse(&text).unwrap_err();
        assert!(error.contains(what), "{what}: {error}");
    }
    parse(&SPOTIFY.replace("entry = \"usr/share/spotify/spotify.desktop\"\n", "")).unwrap();
    parse(&ZED.replace("dev.zed.Zed\"", &format!("{}\"", "a".repeat(255)))).unwrap();

    let step = "\n[install]\nrun = [\"zed.app/install\"]\ncreates = [\".local/bin/other\"]\n";
    let made = ZED.replace("version = [\"zed\"", "version = [\"other\"") + step;
    let error = parse(&made).unwrap().check_supported().unwrap_err();
    assert!(error.contains("which the launcher entry starts"), "{error}");
}

fn codex_with(key: &str, value: &str) -> Result<Entry, String> {
    let text: String = CODEX
        .lines()
        .filter(|line| !line.starts_with(&format!("{key} = ")))
        .map(|line| match line {
            "[app]" if key != "description" => format!("[app]\n{key} = {value}\n"),
            line => format!("{line}\n"),
        })
        .collect();
    let head = if key == "description" {
        format!("description = {value}\n")
    } else {
        String::new()
    };
    Entry::parse("codex", &(head + &text))
}

#[test]
fn each_value_people_see_is_held_to_its_length_and_to_text_that_can_be_seen() {
    let text = |length: usize| format!("{:?}", "é".repeat(length));
    let list = |of: &str, length: usize| format!("[{}]", vec![of; length].join(", "));
    for (key, most) in [("description", 80), ("name", 40), ("maker", 40)] {
        codex_with(key, &text(most)).unwrap();
        for bad in [
            text(most + 1),
            text(0),
            "\"two\\nlines\"".into(),
            "\" spaced\"".into(),
            "\"turned \\u202E round\"".into(),
        ] {
            let error = codex_with(key, &bad).unwrap_err();
            assert!(error.contains(&format!("{key}`")), "{key} = {bad}: {error}");
        }
    }
    for (key, good, bad) in [
        ("name", "\"Codex\"".to_string(), vec!["\"a\\\\b\"".to_string()]),
        (
            "about",
            "\"One.\\n\\nTwo.\"".into(),
            vec![text(601), text(0), "\"a\\tb\"".into()],
        ),
        (
            "notes",
            list(&text(160), 3),
            vec![list("\"a\"", 4), list(&text(161), 1), "[\"\"]".into()],
        ),
        (
            "words",
            list(&text(24), 12),
            vec![
                list("\"ab\"", 13),
                "[\"a\"]".into(),
                "[\"Ab\"]".into(),
                "[\"a b\"]".into(),
                list(&text(25), 1),
            ],
        ),
        (
            "homepage",
            "\"https://example.org/\"".into(),
            vec!["\"http://example.org/\"".into(), "\"example.org\"".into()],
        ),
        (
            "group",
            "\"services\"".into(),
            vec!["\"games\"".into(), "\"Chat\"".into()],
        ),
    ] {
        codex_with(key, &good).unwrap_or_else(|e| panic!("{key} = {good}: {e}"));
        for bad in bad {
            assert!(codex_with(key, &bad).is_err(), "{key} = {bad}");
        }
    }
    let nameless = CODEX.replace("name = \"Codex\"\n", "");
    assert!(Entry::parse("codex", &nameless).unwrap_err().contains("`name`"));
}

#[test]
fn what_people_see_holds_nothing_drawn_as_nothing_or_as_another_space() {
    for (key, bad) in [
        ("name", "\u{2800}"),
        ("name", "\u{a0}"),
        ("name", "\u{3000}"),
        ("name", "\u{fe0f}"),
        ("name", "Google\u{3000}Chrome"),
        ("name", "Google\u{a0}Chrome"),
        ("name", "Codex\u{2800}"),
        ("name", "Codex\u{fff9}"),
        ("name", "Codex\u{fe00}"),
        ("name", "\u{2764}\u{fe0f} Notes"),
        ("name", "a\u{200d}b"),
        ("maker", "\u{2800}"),
        ("description", "Fast\u{2003}editor"),
        ("about", "\u{2800}"),
        ("about", " \n\n "),
        ("about", "\nOne."),
        ("about", "One.\n"),
        ("about", "One.\u{3000}Two."),
    ] {
        let text = serde_json::to_string(bad).unwrap();
        let error = codex_with(key, &text).expect_err(&text);
        assert!(error.contains(&format!("{key}`")), "{key} = {text}: {error}");
    }
    for (key, bad) in [
        ("notes", "\u{2800}"),
        ("words", "\u{2800}\u{2800}"),
        ("words", "  "),
        ("words", "ab\u{fe0f}"),
    ] {
        let text = serde_json::to_string(&[bad]).unwrap();
        assert!(codex_with(key, &text).is_err(), "{key} = {text}");
    }
    for name in [
        "Café",
        "Cafe\u{301}",
        "中文输入",
        "Блокнот",
        "ملاحظات",
        "नोट्स",
        "\u{2764} Notes",
        "🎨 Paint",
    ] {
        let entry = codex_with("name", &serde_json::to_string(name).unwrap()).unwrap();
        assert_eq!(entry.app.name, name);
    }
    codex_with("about", "\"One line\\nof two.\\n\\nTwo.\"").unwrap();
}

#[test]
fn a_root_command_holds_nothing_that_reads_as_something_else() {
    let with = |argument: &str, cwd: &str| {
        let argv = serde_json::to_string(&["/usr/bin/install", argument]).unwrap();
        let cwd = serde_json::to_string(cwd).unwrap();
        parse(&format!("{CODEX}\n[[root.install]]\nargv = {argv}\ncwd = {cwd}\n"))
    };
    with("-d /etc/exámple", "/var/lib").unwrap();
    for bad in ["a\nb", "a\u{1b}[2Jb", "a\u{202e}b", "a\u{a0}b", "a\u{2800}b"] {
        for error in [with(bad, "/").unwrap_err(), with("a", &format!("/{bad}")).unwrap_err()] {
            assert!(error.contains("`root.install[0]`"), "{bad:?}: {error}");
        }
    }
}

#[test]
fn a_recipe_file_that_is_no_plain_file_or_too_large_is_refused_and_the_rest_are_read() {
    let dir = tempfile::TempDir::new().unwrap();
    let places = Places {
        person: dir.path().join("person"),
        shipped: dir.path().join("shipped"),
    };
    for folder in [&places.person, &places.shipped] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(places.shipped.join("codex.toml"), CODEX).unwrap();
    let padded = |length: usize| format!("{CODEX}#{}\n", "x".repeat(length - CODEX.len() - 2));
    std::fs::write(places.person.join("most.toml"), padded(128 << 10)).unwrap();
    std::fs::write(places.person.join("large.toml"), padded((128 << 10) + 1)).unwrap();
    rustix::fs::mknodat(
        rustix::fs::CWD,
        places.person.join("pipe.toml"),
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        0,
    )
    .unwrap();
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (found, warnings) = places.list_all();
        let names: Vec<String> = found.into_iter().map(|recipe| recipe.name).collect();
        let _ = tell.send((names, warnings));
    });
    let (names, warnings) = told
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the reader waits for a pipe's writer");
    assert_eq!(names, ["codex", "most"]);
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains("large.toml") && warnings[1].contains("pipe.toml"));
    assert!(Entry::parse("codex", &padded((128 << 10) + 1)).is_err());
}

#[test]
fn a_name_that_is_not_an_app_s_leads_to_no_file() {
    let dir = tempfile::TempDir::new().unwrap();
    let places = Places {
        person: dir.path().join("person"),
        shipped: dir.path().join("shipped"),
    };
    std::fs::create_dir_all(&places.shipped).unwrap();
    std::fs::write(dir.path().join("other.toml"), CODEX).unwrap();
    std::fs::write(places.shipped.join("codex.toml"), CODEX).unwrap();
    assert!(places.file("codex").is_some());
    assert!(places.file("../other").is_none());
}

#[test]
fn only_a_blank_line_starts_a_paragraph_of_what_is_said_about_an_app() {
    for (about, said) in [
        ("One.", vec!["One."]),
        ("One line\nof two.\n\nTwo.", vec!["One line of two.", "Two."]),
        ("One.\n \n\n\n  Two.  \nStill two.", vec!["One.", "Two. Still two."]),
        ("", vec![]),
    ] {
        assert_eq!(paragraphs(about), said, "{about:?}");
    }
}

#[test]
fn a_note_that_would_change_the_recipe_is_written_with_the_whole_of_it_anew() {
    for text in [
        CODEX.replace("[app]", "[ app ]"),
        CODEX.replace("[app]", "[app] # what people see"),
        LINEAR.replace("[web]", "about = \"\"\"\n[app]\nthread = 1\"\"\"\n[web]"),
    ] {
        let entry = Entry::parse("tool", &text).unwrap();
        let (saved, toml) = saved_by("tool", entry.clone(), text, Some("t-0123456789ab"));
        assert_eq!(saved.app.thread.as_deref(), Some("t-0123456789ab"));
        assert_eq!(Entry::parse("tool", &toml).unwrap(), saved, "{toml}");
        assert_eq!((saved.app.about, saved.source), (entry.app.about, entry.source));
    }
}

#[test]
fn a_recipe_s_thread_is_an_id_and_nothing_else() {
    assert!(codex_with("thread", "\"t-0123456789ab\"").is_ok());
    for bad in ["\"\"", "\"../t-1\"", "\"t 1\"", "1"] {
        assert!(codex_with("thread", bad).is_err(), "{bad}");
    }
}

#[test]
fn a_recipe_says_where_its_releases_are_asked_for_and_cannot_dress_the_address_up() {
    let summary = |api: &str| {
        let text = CODEX.replace(
            "github = \"openai/codex\"",
            &format!("github = \"openai/codex\"\n{api}"),
        );
        parse(&text).map(|recipe| recipe.origin_summary())
    };
    assert_eq!(summary("").unwrap(), "github:openai/codex");
    assert_eq!(
        summary("api = \"https://api.github.com/\"").unwrap(),
        "github:openai/codex"
    );
    assert_eq!(
        summary("api = \"https://example.org\"").unwrap(),
        "https://example.org/repos/openai/codex"
    );
    for bad in [
        "https://github.com@example.org",
        "https://github.com\\\\.example.org",
        "https://g\u{456}thub.com",
        "https://example.org/\u{202e}moc.buhtig",
        "https://example.org/a b",
    ] {
        assert!(summary(&format!("api = \"{bad}\"")).is_err(), "{bad}");
        let site = CLAUDE_CODE.replace("https://downloads.claude.ai/claude-code-releases", bad);
        assert!(parse(&site).unwrap_err().contains("`origin.url`"), "{bad}");
    }
}

#[test]
fn a_command_of_a_recipe_is_words_that_can_be_read() {
    for (key, words) in [
        ("version", "version = [\"codex\", \"--ver\\u200bsion\"]"),
        ("remove.before", "before = [\"codex\", \"a\\nb\"]"),
    ] {
        let name = key.rsplit('.').next().unwrap();
        let line = CODEX
            .lines()
            .find(|line| line.starts_with(&format!("{name} = ")))
            .unwrap();
        let said = parse(&CODEX.replace(line, words)).unwrap_err();
        assert!(
            said.contains(&format!("`{key}`")) && said.contains("control character"),
            "{said}"
        );
    }
}

#[test]
fn the_commands_of_a_recipe_leave_out_the_one_that_only_asks_for_the_version() {
    let commands = |text: &str| -> Vec<String> {
        let recipe = parse(text).unwrap();
        recipe
            .commands()
            .into_iter()
            .map(|(_, words)| words.join(" "))
            .collect()
    };
    assert_eq!(commands(CODEX), ["codex app-server daemon stop"]);
    assert_eq!(commands(CLAUDE_CODE), ["claude install {version}"]);
    assert_eq!(commands(OLLAMA), ["ollama --version"], "it gets a variable");
    assert_eq!(commands(ZED), [""; 0]);
    let more = CODEX.replace("\"--version\"", "\"-e\", \"1\"");
    assert_eq!(commands(&more)[0], "codex -e 1");
}

#[test]
fn github_is_reached_by_a_repository_s_releases_alone() {
    let codex = |api: &str| {
        let named = format!("github = \"openai/codex\"\napi = \"{api}\"");
        CODEX.replace("github = \"openai/codex\"", &named)
    };
    let recipe = |key: &str, address: &str| match key {
        "api" => codex(address),
        "url" => CLAUDE_CODE.replace("https://downloads.claude.ai/claude-code-releases", address),
        "apt" => GOOGLE_CHROME.replace("https://dl.google.com/linux/chrome/deb", address),
        _ => ANTIGRAVITY_CLI.replace(
            "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests",
            address,
        ),
    };
    for key in ["api", "url", "apt", "manifests"] {
        for address in [
            "https://github.com/openai/codex",
            "https://GitHub.com/openai/codex/raw/main",
            "https://www.github.com:443/openai/codex",
            "http://github.com",
            "https://raw.githubusercontent.com/openai/codex/main",
            "https://api.github.com/repos/openai/codex",
        ] {
            let said = parse(&recipe(key, address)).unwrap_err();
            assert!(
                said.contains(&format!("`origin.{key}` is an address of GitHub's")),
                "{address}: {said}"
            );
        }
        for address in ["https://openai.github.io/codex", "https://notgithub.com/openai"] {
            assert_eq!(parse(&recipe(key, address)).err(), None, "{key} {address}");
        }
        for address in [
            "https://%67ithub.com/openai",
            "https://github.com./openai",
            "https:///openai",
        ] {
            assert!(parse(&recipe(key, address)).is_err(), "{key} {address}");
        }
    }
    for own in ["https://api.github.com", "https://api.github.com/"] {
        assert!(parse(&codex(own)).unwrap().origin.is_github_s_own());
    }
    assert!(!parse(&codex("https://example.org")).unwrap().origin.is_github_s_own());
}

#[test]
fn a_recipe_with_no_app_table_is_named_for_its_file() {
    let (before, rest) = CODEX.split_once("[app]\n").unwrap();
    let (_, after) = rest.split_once("\n\n").unwrap();
    let bare = format!("{before}{after}");
    for (file, name) in [
        ("my-tool", "My Tool"),
        ("t3-code", "T3 Code"),
        ("app.2_beta", "App 2 Beta"),
        ("a--b", "A B"),
    ] {
        let entry = Entry::parse(file, &bare).unwrap();
        assert_eq!(entry.app, App::named_for(file));
        assert_eq!(entry.app.name, name);
        assert_eq!(entry.app.group, None);
    }
}

#[test]
fn a_release_date_in_a_signature_is_read_from_the_file() {
    let entry = Entry::parse(
        "codex",
        &format!("{CODEX}\n[signature]\nsince = 2026-01-02T03:04:05Z\n"),
    )
    .unwrap();
    let signature = entry.download().unwrap().signature.as_ref().unwrap();
    assert!(signature["since"].is_datetime());
}

#[test]
fn a_recipe_of_the_person_s_own_adds_void_packages_and_runs_no_command_as_root() {
    let dir = tempfile::TempDir::new().unwrap();
    let places = Places {
        person: dir.path().join("person"),
        shipped: dir.path().join("shipped"),
    };
    let command = "[[root.install]]\nargv = [\"/usr/bin/true\"]\n";
    let removal = "[[root.remove]]\nargv = [\"/usr/bin/true\"]\n";
    let packages = "[root]\npackages = [\"libfoo\"]\n";
    for (root, allowed) in [
        (packages.to_string(), true),
        (command.to_string(), false),
        (removal.to_string(), false),
        (format!("{packages}\n{command}"), false),
    ] {
        for (folder, taken) in [(&places.shipped, true), (&places.person, allowed)] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("codex.toml"), format!("{CODEX}\n{root}")).unwrap();
            let (found, warnings) = places.list_all();
            assert_eq!(found.len(), usize::from(taken), "{root}");
            match places.find("codex") {
                Ok(found) => assert!(taken && found.is_some(), "{root}"),
                Err(error) => {
                    assert!(!taken && error.contains("runs no other command as root"), "{error}");
                    assert_eq!(warnings, [error]);
                }
            }
        }
        std::fs::remove_file(places.person.join("codex.toml")).unwrap();
    }
}

const LINEAR: &str = include_str!("../../../recipes/linear.toml");

#[test]
fn a_web_app_is_a_page_and_what_people_see_of_it_and_nothing_else() {
    let entry = Entry::parse("linear", LINEAR).unwrap();
    assert_eq!(entry.source.kind(), AppKind::Web);
    assert_eq!(entry.web().unwrap().address, "https://linear.app/login");
    assert_eq!(entry.web().unwrap().host(), "linear.app");
    assert_eq!(entry.download(), None);
    for (from, to, why) in [
        (
            "[app]",
            "format = \"deb\"\n\n[app]",
            "`[web]` is for a web app, which has no `format`",
        ),
        (
            "[web]",
            "[remove]\nkeeps = [\".config/linear\"]\n\n[web]",
            "which has no `remove`",
        ),
        (
            "[web]",
            "[root]\npackages = [\"chromium\"]\n\n[web]",
            "which has no `root`",
        ),
        ("group =", "maker = \"Linear\"\ngroup =", "`app.maker`"),
        ("https://linear.app/login", "http://linear.app/login", "`web.address`"),
        ("https://linear.app/login", "https://linear.app/$HOME", "`web.address`"),
        ("address =", "icon = \"a.png\"\naddress =", "unknown field `icon`"),
        (
            "address = \"https://linear.app/login\"\n",
            "",
            "missing field `address`",
        ),
    ] {
        assert!(LINEAR.contains(from), "{from}");
        let error = Entry::parse("linear", &LINEAR.replacen(from, to, 1)).unwrap_err();
        assert!(error.contains(why), "{to}: {error}");
    }
}

const TAILSCALE: &str = include_str!("../../../recipes/tailscale.toml");
const EVERY_VOID_KEY: &str = r#"description = "A web browser"
[void]
packages = ["firefox", "firefox-i18n-de"]
entry = "firefox.desktop"
services = ["one", "two"]
stays = "Your profile stays."
[[void.setup]]
argv = ["/usr/bin/firefox", "--for={person}"]
cwd = "/var"
[[void.setup]]
argv = ["second"]
[[void.undo]]
argv = ["/usr/bin/firefox", "--not-for", "{person}"]
[remove]
keeps = [".mozilla"]
work = [".config/firefox"]
holds = "bookmarks"
"#;

#[test]
fn an_app_of_void_s_packages_is_its_packages_and_their_setup_and_nothing_of_a_download() {
    let entry = Entry::parse("tailscale", TAILSCALE).unwrap();
    assert_eq!(entry.source.kind(), AppKind::Void);
    assert_eq!((entry.download(), entry.web()), (None, None));
    let void = entry.void().unwrap();
    assert_eq!(
        (void.package(), entry.void_packages()),
        ("tailscale", &["tailscale".to_string()][..])
    );
    assert_eq!(void.services, ["tailscaled"]);
    assert_eq!(
        void.setup[0].for_person("alex").argv,
        ["/usr/bin/tailscale", "set", "--operator=alex"]
    );
    let every = Entry::parse("firefox", EVERY_VOID_KEY).unwrap();
    assert_eq!(every.removal().unwrap().keeps, [".mozilla"]);
    assert_eq!(every.void().unwrap().undo[0].for_person("alex").argv[2], "alex");

    let many = |name: &str, count: usize| {
        let names: Vec<String> = (0..count).map(|n| format!("\"{name}{n}\"")).collect();
        format!("[{}]", names.join(", "))
    };
    let command = "[[void.setup]]\nargv = [\"/usr/bin/tailscale\", \"set\", \"--operator={person}\"]\n";
    for (from, to, why) in [
        (
            "[app]",
            "format = \"deb\"\n[app]",
            "`[void]` is for an app in Void's packages, which has no `format`",
        ),
        ("[void]", "[root]\npackages = [\"a\"]\n[void]", "which has no `root`"),
        ("[void]", "[web]\naddress = \"https://a.example/\"\n[void]", "not both"),
        (
            "[void]",
            "[remove]\nbefore = [\"tailscale\"]\n[void]",
            "`remove.before` is for a download",
        ),
        ("[void]", "[remove]\nkeeps = [\".ssh\"]\n[void]", "`remove.keeps`"),
        ("group =", "maker = \"Tailscale\"\ngroup =", "`app.maker`"),
        ("[\"tailscale\"]", "[]", "names no package"),
        ("[\"tailscale\"]", "[\"--repository\"]", "is not a Void package's name"),
        (
            "[\"tailscale\"]",
            "[\"tailscale\", \"tailscale\"]",
            "names `tailscale` twice",
        ),
        ("[\"tailscale\"]", &many("p", 17), "more than 16"),
        ("[\"tailscaled\"]", "[\"../sshd\"]", "is not a service's name"),
        ("[\"tailscaled\"]", "[\"dbus\"]", "which Base keeps up"),
        ("[\"tailscaled\"]", &many("s", 5), "more than 4"),
        (
            "services =",
            "entry = \"../tailscale.desktop\"\nservices =",
            "`void.entry`",
        ),
        ("services =", "colour = \"red\"\nservices =", "unknown field `colour`"),
        ("stays = \"", "stays = \" ", "`void.stays`"),
        ("{person}", "{version}", "`void.setup[0]`"),
        ("/usr/bin/tailscale\"", "/usr/bin/{person}\"", "`argv[0]`"),
        ("--operator", "--\u{200b}operator", "drawn as nothing"),
        (command, &command.repeat(5), "`void.setup` has more than 4"),
        (
            command,
            &command.replace("setup", "undo").repeat(5),
            "`void.undo` has more than 4",
        ),
    ] {
        assert!(TAILSCALE.contains(from), "{from}");
        let error = Entry::parse("tailscale", &TAILSCALE.replacen(from, to, 1)).unwrap_err();
        assert!(error.contains(why), "{to}: {error}");
    }
}

#[test]
fn a_next_step_names_programs_of_the_app_and_a_site_by_its_https_address() {
    for (from, to, why) in [
        ("label = \"Sign in\"", "label = \"\"", "`next.label`"),
        ("One step left.", "One\u{202e}step", "`next.says`"),
        (
            "done = [\"tailscale\", \"status\"]",
            "done = []",
            "`next.done` names no program",
        ),
        ("done_says = [", "done_says = [\"\", ", "`next.done_says`"),
        (
            "done_says = [",
            "done_says = [\"a\", \"b\", \"c\", ",
            "has more than 4 lines",
        ),
        ("run = [\"tailscale\"", "run = [\"/bin/sh\"", "`next.run`"),
        ("\"up\"", "\"u\\np\"", "no control character"),
        ("https://login", "http://login", "`next.link`"),
        ("tailscale.com/\"\n", "tailscale.com/a\"\n", "must end in `/`"),
        ("label =", "icon = \"a\"\nlabel =", "unknown field `icon`"),
        ("link = \"https://login.tailscale.com/\"\n", "", "missing field `link`"),
    ] {
        let (head, next) = TAILSCALE.split_once("[next]").unwrap();
        assert!(next.contains(from), "{from}");
        let error = Entry::parse("tailscale", &format!("{head}[next]{}", next.replacen(from, to, 1))).unwrap_err();
        assert!(error.contains(why), "{to}: {error}");
    }
    let (_, next) = TAILSCALE.split_once("[next]").unwrap();
    let error = Entry::parse("linear", &format!("{LINEAR}\n[next]{next}")).unwrap_err();
    assert!(error.contains("a web app has none"), "{error}");
    let next = format!("[next]{}", next.replace("[\"tailscale\"", "[\"codex\""));
    let codex = Entry::parse("codex", &format!("{CODEX}\n{next}")).unwrap();
    assert_eq!(codex.next.as_ref().unwrap().run, ["codex", "up"]);
    let error = Entry::parse("codex", &format!("{CODEX}\n{}", next.replace("codex", "other"))).unwrap_err();
    assert!(error.contains("not one of the programs in `links`"), "{error}");
}

#[test]
fn a_step_is_done_when_its_check_succeeds_or_prints_one_of_its_lines_whole() {
    let next = Entry::parse("tailscale", TAILSCALE).unwrap().next.unwrap();
    assert!(next.is_done(true, "Logged out."));
    assert!(next.is_done(false, "# Health check:\n  Tailscale is stopped.\n"));
    for said in [
        "",
        "Logged out.\n",
        "Tailscale is stopped. Not really.",
        "unexpected state: NoState",
    ] {
        assert!(!next.is_done(false, said), "{said}");
    }
}

#[test]
fn the_address_a_step_goes_on_at_is_found_wherever_its_program_prints_it_and_only_whole() {
    let next = Entry::parse("tailscale", TAILSCALE).unwrap().next.unwrap();
    let link = "https://login.tailscale.com/a/0123456789abc";
    let plain = format!("\nTo authenticate, visit:\n\n\t{link}\n\n");
    let json = format!("{{\n\t\"AuthURL\": \"{link}\",\n\t\"BackendState\": \"NeedsLogin\"\n}}\n");
    for said in [
        plain,
        json,
        format!("go to <{link}> now"),
        format!("`{link}`"),
        format!("see:{link}\u{7}"),
        format!("Go to {link}. Then come back."),
        format!("Is https://login.tailscale.com/ reachable? Go to {link} to see."),
    ] {
        assert_eq!(next.address_in(&said, false).as_deref(), Some(link), "{said}");
    }
    let cut = format!("\t{link}");
    assert_eq!(next.address_in(&cut, false), None, "more of it may come");
    assert_eq!(next.address_in(&cut, true).as_deref(), Some(link));
    for said in [
        "https://login.tailscale.example/a/1 ",
        "https://login.tailscale.com.example/ ",
        "http://login.tailscale.com/a/1 ",
        "https://login.tailscale.com/a/$HOME ",
        "https://login.tailscale.com/../a ",
        "failed to reach https://login.tailscale.com/ in time",
        "failed to reach https://login.tailscale.com/: connection refused",
        "failed to reach (https://login.tailscale.com/).",
        "Post \"https://login.tailscale.com/machine/register\": connection refused",
        "https://login.tailscale.com/key: connection refused",
        "",
    ] {
        assert_eq!(next.address_in(said, true), None, "{said}");
    }
    let second = format!("https://login.tailscale.com/%zz {link} ");
    assert_eq!(next.address_in(&second, false).as_deref(), Some(link));
}

#[test]
fn a_recipe_of_the_person_s_own_is_no_app_of_void_s_and_names_no_next_step() {
    let dir = tempfile::TempDir::new().unwrap();
    let places = Places {
        person: dir.path().join("person"),
        shipped: dir.path().join("shipped"),
    };
    let (_, next) = TAILSCALE.split_once("[next]").unwrap();
    let next = next.replace("[\"tailscale\"", "[\"codex\"");
    for (name, text, why) in [
        (
            "tailscale",
            TAILSCALE.to_string(),
            "an app of the catalog with `crowbar vendor-apps install`, and any other package with `crowbar software install`",
        ),
        ("codex", format!("{CODEX}\n[next]{next}"), "names a next step"),
    ] {
        for folder in [&places.shipped, &places.person] {
            std::fs::create_dir_all(folder).unwrap();
            assert!(folder == &places.shipped || places.find(name).unwrap().is_some());
            std::fs::write(folder.join(format!("{name}.toml")), &text).unwrap();
        }
        let error = places.find(name).err().unwrap();
        assert!(error.contains(why), "{error}");
        assert!(places.list_all().1.contains(&error));
    }
}

fn app() -> impl Strategy<Value = App> {
    let line = "[!-~é“](.{0,20}[!-~é”])?".prop_filter("nothing unseen", |text| {
        !text.chars().any(crowbar_ipc::root_helper::misleads) && text.trim() == text
    });
    (
        line.clone()
            .prop_filter("a name has no backslash", |name| !name.contains('\\')),
        prop::option::of(prop::sample::select(Group::ALL.to_vec())),
        prop::option::of(line.clone()),
        prop::option::of("[a-z\"“]{1,20}(\n\n[a-z\"“]{1,20})?"),
        prop::collection::vec(line, 0..=3),
        prop::collection::vec("[a-z0-9é\"]{2,24}", 0..=12),
        prop::option::of(Just("https://example.org/a?b=%20c".to_string())),
        any::<bool>(),
        prop::option::of("[A-Za-z0-9_-]{1,40}"),
    )
        .prop_map(
            |(name, group, maker, about, notes, words, homepage, plate, thread)| App {
                name,
                group,
                maker,
                about,
                notes,
                words,
                homepage,
                plate,
                thread,
            },
        )
}

fn read_by_hand(text: &str) -> String {
    let mut lines = vec!["# Kept by hand.".to_string()];
    for line in text.lines() {
        lines.push(line.to_string());
        if line == "[app]" {
            lines.push("# What people see.".into());
        }
    }
    lines.join("\n") + "\n"
}

fn dot_path() -> impl Strategy<Value = String> {
    prop::collection::vec("[ab]", 1..4).prop_map(|parts| format!(".{}", parts.join("/")))
}

proptest! {
    #[test]
    fn no_path_offered_for_deletion_is_holds_or_is_in_one_where_the_person_s_work_can_be(
        keeps in prop::collection::vec(dot_path(), 1..4),
        work in prop::collection::vec(dot_path(), 0..4),
    ) {
        let list = |paths: &[String]| serde_json::to_string(paths).unwrap();
        let (before, _) = CODEX.split_once("[remove]\n").unwrap();
        let read = parse(&format!("{before}[remove]\nkeeps = {}\nwork = {}\n", list(&keeps), list(&work)));
        let apart = keeps.iter().all(|kept| {
            work.iter().all(|work| {
                let (kept, work) = (std::path::Path::new(kept), std::path::Path::new(work));
                !kept.starts_with(work) && !work.starts_with(kept)
            })
        });
        prop_assert_eq!(read.is_ok(), apart, "{:?}", read);
    }

    #[test]
    fn an_entry_is_the_same_after_it_is_written_and_read_again(
        app in prop::option::of(app()),
        file in "[a-z0-9][a-z0-9._-]{0,63}",
        text in prop::sample::select(vec![
            ANTIGRAVITY_CLI, CLAUDE_CODE, CODEX, CURSOR, GOOGLE_CHROME, OLLAMA, SLACK, SPOTIFY, T3_CODE, ZED, LINEAR, TAILSCALE,
            EVERY_VOID_KEY,
        ]),
    ) {
        let mut entry = Entry::parse(&file, text).unwrap();
        entry.app = app.unwrap_or_else(|| App::named_for(&file));
        if entry.download().is_none() {
            entry.app.maker = None;
        }
        prop_assert_eq!(Entry::parse("another", &entry.to_toml()).unwrap(), entry);
    }

    #[test]
    fn a_recipe_names_who_saved_it_last_and_keeps_every_other_line(
        text in prop::sample::select(vec![
            ANTIGRAVITY_CLI, CLAUDE_CODE, CODEX, CURSOR, GOOGLE_CHROME, OLLAMA, SLACK, SPOTIFY, T3_CODE, ZED, LINEAR,
        ]),
        has_a_table in any::<bool>(),
        by in prop::collection::vec(prop::option::of("t-[0-9a-f]{12}"), 1..4),
    ) {
        let mut text = read_by_hand(text);
        if !has_a_table {
            let (before, rest) = text.split_once("[app]").unwrap();
            let after = rest.find("\n[").map_or("", |at| &rest[at..]);
            text = format!("{before}{after}");
        }
        let without = |text: &str| -> Vec<String> {
            text.lines().filter(|line| !line.starts_with("thread = ")).map(str::to_owned).collect()
        };
        let written = Entry::parse("tool", &text).unwrap();
        let mut now = (written.clone(), text.clone());
        for thread in &by {
            now = saved_by("tool", now.0, now.1, thread.as_deref());
            prop_assert_eq!(&Entry::parse("tool", &now.1).unwrap(), &now.0);
            prop_assert_eq!(&now.0.app.thread, thread);
            prop_assert_eq!(&Entry { app: App { thread: None, ..now.0.app.clone() }, ..now.0.clone() }, &written);
            prop_assert!(now.1.starts_with(&text) || has_a_table, "{}", now.1);
            if has_a_table {
                prop_assert_eq!(without(&now.1), without(&text));
            }
        }
    }

    #[test]
    fn only_the_void_packages_missing_are_asked_for_and_every_root_command_is(
        packages in prop::collection::btree_map("lib[a-z]{1,6}", any::<bool>(), 0..6),
        commands in 0usize..4,
    ) {
        let command = RootCommand { argv: vec!["/usr/bin/true".into()], cwd: "/".into() };
        let mut recipe = parse(CODEX).unwrap();
        recipe.root = Some(RootSteps {
            packages: packages.keys().cloned().collect(),
            install: vec![command.clone(); commands],
            remove: Vec::new(),
        });
        let missing: Vec<String> = packages.iter().filter(|(_, there)| !**there).map(|(name, _)| name.clone()).collect();
        let mut expected = Vec::new();
        if !missing.is_empty() {
            expected.push(RootAct::software_install(&missing, Some(true)));
        }
        expected.extend(vec![command.to_root_act(None).unwrap(); commands]);
        prop_assert_eq!(recipe.install_root_acts("1.2.3", |name| packages[name]).unwrap(), expected);
    }
}

fn one_password(text: &str) -> Result<Entry, String> {
    Entry::parse("1password", text)
}

#[test]
fn a_recipe_with_system_files_reads_with_the_list_it_names() {
    let entry = one_password(ONE_PASSWORD).unwrap();
    let recipe = entry.download().unwrap();
    recipe.check_supported().unwrap();
    assert!(recipe.needs_root());
    assert_eq!(recipe.origin.every_package(), ["1password", "1password-cli"]);
    assert_eq!(
        recipe.origin_summary(),
        "https://downloads.1password.com/linux/debian/amd64 (1password, 1password-cli)"
    );
    let from = TakenFrom::of(recipe, "x86_64", None).unwrap();
    assert_eq!(from.package.unwrap().name, "1password, 1password-cli");
    assert_eq!(one_password(&entry.to_toml()).unwrap(), entry);
    let rule: SystemFilesRule = serde_json::from_str(ONE_PASSWORD_FILES).unwrap();
    rule.check().unwrap();
    assert!(rule.special.contains_key(&recipe.links["op"]));
    let listed: Vec<&str> = rule.release.packages.keys().map(String::as_str).collect();
    assert_eq!(listed, recipe.origin.every_package());
}

#[test]
fn each_identity_check_belongs_to_a_program_whose_release_crowbaros_lists() {
    for action in Action::ALL {
        assert_eq!(action.system_files(), "1password");
        let rule: SystemFilesRule = serde_json::from_str(ONE_PASSWORD_FILES).unwrap();
        assert_eq!(action.app(), rule.title);
        let entry = one_password(ONE_PASSWORD).unwrap();
        assert_eq!(entry.app.name, rule.title);
        let recipe = entry.download().unwrap();
        assert_eq!(recipe.links[&recipe.version[0]], action.program());
    }
}

#[test]
fn system_files_are_for_a_deb_under_its_own_name_and_stay_inside_their_folder() {
    let files = "files = \"1password\"";
    let from = "from = \"opt/1Password\"";
    let also = "op = \"usr/bin/op\"";
    let apt = "component = \"main\"";
    for (was, is, what) in [
        (files, "files = \"other\"", "`system.files` must be `1password`"),
        (files, "files = \"../x\"", "`system.files`"),
        (from, "from = \"/opt\"", "`system.from`"),
        ("\"pam-mcp\"", "\"../pam-mcp\"", "`system.leave`"),
        (also, "op = \"../op\"", "`system.also`"),
        (also, "\"../op\" = \"usr/bin/op\"", "`system.also`"),
        ("[remove]\n", "[remove]\nbefore = [\"op\"]\n", "`remove.before`"),
        ("[system]\n", "[start]\nwith = \"x\"\n\n[system]\n", "`[start]`"),
        (
            "[system]\n",
            "[next]\nlabel = \"Sign in\"\nsays = \"Sign in.\"\ndone = [\"op\"]\nrun = [\"op\"]\nlink = \"https://example.org/\"\n\n[system]\n",
            "`[next]` is not for a recipe with `[system]`",
        ),
        (
            "[system]\n",
            "[void]\npackages = [\"1password\"]\n\n[system]\n",
            "`[void]` is for an app in Void's packages, which has no `",
        ),
        (
            "[system]\n",
            "[web]\naddress = \"https://example.org/\"\n\n[system]\n",
            "`[web]` is for a web app, which has no `",
        ),
        (apt, "component = \"main\"\ntag = \"8.12.50\"", "`origin.tag`"),
        (
            apt,
            "component = \"main\"\npackage = \"1password\"",
            "either `package` or `packages`",
        ),
        ("\"1password-cli\"]", "\"1password\"]", "named twice"),
        ("\"1password-cli\"]", "\"a/b\"]", "`origin.packages`"),
    ] {
        assert!(ONE_PASSWORD.contains(was), "{was}");
        let error = one_password(&ONE_PASSWORD.replace(was, is)).unwrap_err();
        assert!(error.contains(what), "{is}: {error}");
    }
    let (_, system) = ONE_PASSWORD.split_once("[system]").unwrap();
    let codex = CODEX.to_string() + "\n[system]" + &system.replace("1password\"", "app\"");
    assert!(parse(&codex).unwrap_err().contains("`[system]` is for a `.deb`"));
    let packages = CODEX.replace("[origin]\n", "[origin]\npackages = [\"codex\"]\n");
    assert!(
        parse(&packages)
            .unwrap_err()
            .contains("`origin.packages` is for an apt repository")
    );
}

#[test]
fn a_recipe_has_no_more_root_acts_beside_its_system_files_than_one_ask_shows() {
    let command = |of: &str| format!("[[root.{of}]]\nargv = [\"/usr/bin/true\"]\n\n");
    let with = |packages: &str, of: &str, commands: usize| {
        let root = format!(
            "[root]\npackages = [{packages}]\n\n{}[system]\n",
            command(of).repeat(commands)
        );
        one_password(&ONE_PASSWORD.replace("[system]\n", &root))
    };
    for (packages, others) in [("", 0), ("\"libnotify\"", 1)] {
        for of in ["install", "remove"] {
            let most = MAX_ACTS_BESIDE_SYSTEM_FILES - others;
            with(packages, of, most).unwrap();
            let error = with(packages, of, most + 1).unwrap_err();
            assert!(error.contains("more than the 6 one ask shows"), "{error}");
        }
    }
}

#[test]
fn a_recipe_of_the_person_s_own_never_has_root_put_a_file_in_place() {
    let dir = tempfile::TempDir::new().unwrap();
    let places = Places {
        person: dir.path().join("person"),
        shipped: dir.path().join("shipped/recipes"),
    };
    assert_eq!(places.system_files(), dir.path().join("shipped/system-files"));
    for folder in [&places.shipped, &places.person] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(places.shipped.join("1password.toml"), ONE_PASSWORD).unwrap();
    assert!(places.find("1password").unwrap().is_some());
    std::fs::write(places.person.join("1password.toml"), ONE_PASSWORD).unwrap();
    let Err(error) = places.find("1password") else {
        panic!("the person's own took the shipped one's place");
    };
    assert!(
        error.contains("only a recipe that comes with CrowbarOS can add files as root"),
        "{error}"
    );
    assert_eq!(places.list_all().1, [error]);
    let shipped = Places {
        person: places.person,
        shipped: SHIPPED_RECIPES_DIR.into(),
    };
    assert_eq!(shipped.system_files(), Path::new(SYSTEM_FILES_DIR));
}
