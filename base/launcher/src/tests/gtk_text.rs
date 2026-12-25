use super::*;
use crate::gtk_text::GtkText;
use crowbar_actions::gsettings::{self, KEYS};
use crowbar_theme::typography::{FontName, TextSize, Typography};
use proptest::prelude::*;
use std::collections::BTreeMap;

const DEFAULTS: [&str; 3] = ["1.0", "'Cantarell 11'", "'Source Code Pro 10'"];

fn fonts(interface: &str) -> Typography {
    Typography {
        interface: FontName::new(interface).unwrap(),
        ..Typography::default()
    }
}

#[derive(Clone, Copy, Debug)]
struct Failure {
    after: usize,
    takes_effect: bool,
}

#[derive(Default)]
struct Desk {
    set: BTreeMap<String, String>,
    failing: Option<Failure>,
    ran: Vec<String>,
}

fn printed(value: &str) -> String {
    if value == "0.8181818181818182" {
        "0.81818181818181823".into()
    } else {
        value.into()
    }
}

fn is_set_to_defaults(command: &RecordedCommand) -> bool {
    let (name, value) = gsettings::DEFAULTS;
    command.env.contains(&(name.to_owned(), Some(value.to_owned())))
}

impl Desk {
    fn value(&self, key: &str) -> String {
        let default = DEFAULTS[KEYS.iter().position(|known| *known == key).unwrap()];
        self.set.get(key).cloned().unwrap_or_else(|| default.to_owned())
    }

    fn answer(&mut self, command: &RecordedCommand) -> CommandOutput {
        match self.failing.take() {
            Some(Failure { after: 0, takes_effect }) => {
                if takes_effect {
                    self.done(command);
                }
                fail_out("No bus")
            }
            Some(failure) => {
                let after = failure.after - 1;
                self.failing = Some(Failure { after, ..failure });
                self.done(command)
            }
            None => self.done(command),
        }
    }

    fn done(&mut self, command: &RecordedCommand) -> CommandOutput {
        assert_eq!(command.program, gsettings::PROGRAM_PATH);
        let mut args: Vec<_> = command.args.iter().map(String::as_str).collect();
        assert_eq!(args.remove(1), "org.gnome.desktop.interface");
        let defaults = is_set_to_defaults(command);
        match args[..] {
            ["get", key] if defaults => ok_out(&format!("{}\n", Self::default().value(key))),
            ["get", key] => ok_out(&format!("{}\n", self.value(key))),
            ["set", key, value] if !defaults => {
                self.ran.push(args.join(" "));
                self.set.insert(key.into(), printed(value));
                ok_out("")
            }
            ["reset", key] if !defaults => {
                self.ran.push(args.join(" "));
                self.set.remove(key);
                ok_out("")
            }
            _ => fail_out("usage"),
        }
    }
}

fn runner(desk: &Arc<Mutex<Desk>>) -> FakeRunner {
    let desk = desk.clone();
    FakeRunner::with_handler(move |command| desk.lock().unwrap().answer(command))
}

#[test]
fn gsettings_takes_the_latest_text_choices_once_as_the_person_and_again_after_a_failure() {
    let home = tempfile::tempdir().unwrap();
    let alex = person(home.path());
    let desk = Arc::new(Mutex::new(Desk {
        failing: Some(Failure {
            after: 0,
            takes_effect: false,
        }),
        ..Desk::default()
    }));
    let mut runner = runner(&desk);
    let text = GtkText::default();
    let bundled = Typography::default();
    let chosen = fonts("Source Sans 3");
    assert!(!text.give(&alex, &mut runner));
    for (wanted, waited) in [
        (vec![(18, bundled)], true),
        (vec![], false),
        (vec![(18, bundled)], true),
        (vec![(18, bundled)], false),
        (vec![(11, bundled)], true),
        (vec![(20, bundled), (13, chosen)], true),
        (vec![(13, chosen)], false),
        (vec![(13, bundled)], true),
        (vec![(13, bundled)], false),
    ] {
        for (pixels, fonts) in &wanted {
            text.want(TextSize::new(*pixels).unwrap(), *fonts);
        }
        assert_eq!(text.give(&alex, &mut runner), waited, "{wanted:?}");
        assert!(!text.give(&alex, &mut runner), "{wanted:?}");
    }
    assert_eq!(
        desk.lock().unwrap().ran,
        [
            "set text-scaling-factor 1.3636363636363635",
            "set text-scaling-factor 0.8181818181818182",
            "reset text-scaling-factor",
            "set font-name 'Source Sans 3, 11'",
            "reset font-name",
        ]
    );
    for command in &runner.outputs_ran {
        let env = |name: &str| {
            command
                .env
                .iter()
                .find(|(key, _)| key == name)
                .and_then(|(_, value)| value.clone())
        };
        assert_eq!(env("HOME").as_deref(), home.path().to_str());
        assert_eq!(env("DBUS_SESSION_BUS_ADDRESS"), Some(session_bus::address(alex.uid)));
    }
    assert!(runner.launched.is_empty() && runner.powered.is_empty());
}

#[test]
fn gsettings_takes_a_text_size_wanted_while_an_earlier_one_was_being_given() {
    let home = tempfile::tempdir().unwrap();
    let alex = person(home.path());
    let text = Arc::new(GtkText::default());
    let during = text.clone();
    let desk = Arc::new(Mutex::new(Desk::default()));
    let answers = desk.clone();
    let mut runner = FakeRunner::with_handler(move |command| {
        if command.args.last().is_some_and(|value| value.starts_with("1.5")) {
            during.want(TextSize::new(11).unwrap(), Typography::default());
        }
        answers.lock().unwrap().answer(command)
    });
    text.want(TextSize::new(20).unwrap(), Typography::default());
    assert!(text.give(&alex, &mut runner));
    assert!(text.give(&alex, &mut runner));
    assert!(!text.give(&alex, &mut runner));
    let factors = [
        "set text-scaling-factor 1.5454545454545454",
        "set text-scaling-factor 0.8181818181818182",
    ];
    assert_eq!(desk.lock().unwrap().ran, factors);
}

#[derive(Clone, Copy, Debug)]
enum Act {
    Choose(Option<&'static str>),
    Own(Option<&'static str>),
    Restart,
    Fail(Failure),
}

fn act() -> impl Strategy<Value = Act> {
    prop_oneof![
        3 => prop::sample::select(vec![None, Some("Inter"), Some("Geist")]).prop_map(Act::Choose),
        2 => prop::sample::select(vec![None, Some("'Mine 12'"), Some("'Other 9'")]).prop_map(Act::Own),
        1 => Just(Act::Restart),
        2 => (0..5usize, any::<bool>()).prop_map(|(after, takes_effect)| Act::Fail(Failure { after, takes_effect })),
    ]
}

const SETTLED: usize = 8;

proptest! {
    #[test]
    fn a_choice_wins_until_the_person_sets_their_own_and_what_was_there_comes_back(
        acts in prop::collection::vec(act(), 1..12),
    ) {
        let home = tempfile::tempdir().unwrap();
        let alex = person(home.path());
        let desk = Arc::new(Mutex::new(Desk::default()));
        let mut runner = runner(&desk);
        let mut offer = |text: &GtkText, chosen: Option<&str>, times: usize| {
            for _ in 0..times {
                text.want(TextSize::DEFAULT, chosen.map_or_else(Typography::default, fonts));
                text.give(&alex, &mut runner);
            }
        };
        let mut text = GtkText::default();
        let (mut own, mut chosen, mut theirs_is_later) = (DEFAULTS[1].to_owned(), None, false);
        for act in acts {
            match act {
                Act::Choose(font) => {
                    let times = if theirs_is_later { SETTLED } else { 1 };
                    theirs_is_later &= chosen == font;
                    chosen = font;
                    offer(&text, chosen, times);
                }
                Act::Own(value) => {
                    offer(&text, chosen, SETTLED);
                    let mut desk = desk.lock().unwrap();
                    match value {
                        Some(value) => drop(desk.set.insert(KEYS[1].into(), value.into())),
                        None => drop(desk.set.remove(KEYS[1])),
                    }
                    own = desk.value(KEYS[1]);
                    theirs_is_later = true;
                }
                Act::Restart => text = GtkText::default(),
                Act::Fail(failure) => desk.lock().unwrap().failing = Some(failure),
            }
            if desk.lock().unwrap().failing.is_none() {
                offer(&text, chosen, 1);
                let expected = match chosen {
                    Some(font) if !theirs_is_later => format!("'{font}, 11'"),
                    _ => own.clone(),
                };
                prop_assert_eq!(desk.lock().unwrap().value(KEYS[1]), expected, "after {:?}", act);
            }
        }
        desk.lock().unwrap().failing = None;
        offer(&text, None, 1);
        prop_assert_eq!(desk.lock().unwrap().value(KEYS[1]), own);
    }
}

struct RealSettings<'a> {
    home: &'a Path,
}

impl CommandRunner for RealSettings<'_> {
    fn launch_with_output(&mut self, _: &mut Command, _: app::LaunchOutput) -> Result<(), String> {
        unreachable!("nothing is launched")
    }

    fn output(&mut self, command: &mut Command) -> Result<CommandOutput, String> {
        let (backend, defaults) = gsettings::DEFAULTS;
        if !is_set_to_defaults(&RecordedCommand::from_command(command)) {
            assert_ne!(defaults, "keyfile");
            command.env(backend, "keyfile");
        }
        command
            .env("HOME", self.home)
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env("XDG_RUNTIME_DIR", self.home)
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
        SystemRunner.output(command)
    }

    fn power(&mut self, _: PowerAct) -> Result<(), String> {
        unreachable!("no power act")
    }
}

#[test]
fn the_real_gsettings_gets_each_choice_and_then_what_was_there_before() {
    let home = tempfile::tempdir().unwrap();
    let alex = person(home.path());
    let mut real = RealSettings { home: home.path() };
    let mut run = |args: &[&str]| {
        let mut command = Command::new(gsettings::PROGRAM_PATH);
        let out = real.output(command.env_clear().args(args)).ok()?;
        out.success
            .then(|| String::from_utf8(out.stdout).unwrap().trim().to_owned())
    };
    let Some(default) = run(&gsettings::get_args(KEYS[2])) else {
        return;
    };
    run(&gsettings::set_args(KEYS[0], "1.25")).unwrap();
    run(&gsettings::set_args(KEYS[1], "'Mine 12'")).unwrap();
    let mut choose = |size: u8, fonts: Typography| {
        let text = GtkText::default();
        text.want(TextSize::new(size).unwrap(), fonts);
        text.give(&alex, &mut RealSettings { home: home.path() });
        KEYS.map(|key| run(&gsettings::get_args(key)).unwrap())
    };
    let mine = ["1.25".to_owned(), "'Mine 12'".to_owned(), default];
    assert_eq!(choose(13, Typography::default()), mine);
    let chosen = Typography {
        interface: FontName::new("Source Sans 3").unwrap(),
        monospace: FontName::new("Hack").unwrap(),
    };
    assert_eq!(
        choose(18, chosen),
        ["1.3636363636363635", "'Source Sans 3, 11'", "'Hack, 11'"]
    );
    assert_eq!(choose(11, chosen)[0], "0.81818181818181823");
    assert_eq!(choose(13, Typography::default()), mine);
}
