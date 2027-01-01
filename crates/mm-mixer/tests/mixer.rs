//! The whole mixer without a card: this test, the process with the sound, and that
//! of a plug-in.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test may fail this way"
)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mm_mixer::{Mixer, Setup, Stands};
use mm_settings::{Change, DeviceSettings, PluginState, Settings, StripSettings, Values, What};
use mm_sound::Card;

const PROGRAM: &str = env!("CARGO_BIN_EXE_mm-mixer");
const HALL: &str = r#"
name = "Test"
rate = 96000
block = 128

[[strip]]
id = "voice"
name = "Voice"
kind = "input"
card = [1]
devices = [{ id = "eq", plugin = "astack-testplug", without_db = -20 }]

[[strip]]
id = "band"
name = "Band"
kind = "input"
card = [2, 3]

[[output]]
name = "Voice"
card = [1, 2]
from = "voice@after-mute"
"#;

struct Stage {
    folder: tempfile::TempDir,
    plugin: PathBuf,
}

impl Stage {
    /// Every input hears 0.5, and the plug-in makes a quarter of it.
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let plugin = astack_testplug::install(folder.path()).unwrap();
        let stage = Self { folder, plugin };
        let state = astack_testplug::Settings {
            gain: 0.25,
            ..astack_testplug::Settings::default()
        };
        let eq = DeviceSettings {
            on: true,
            values: Values::Plugin(PluginState(state.to_state())),
        };
        let strip = |devices| StripSettings {
            trim_db: 0.0,
            pan: 0.0,
            fader_db: Some(0.0),
            muted: false,
            devices,
        };
        let strips = [
            ("voice", strip(BTreeMap::from([("eq".to_owned(), eq)]))),
            ("band", strip(BTreeMap::new())),
        ];
        let settings = Settings {
            strips: strips.map(|(id, strip)| (id.to_owned(), strip)).into(),
        };
        std::fs::write(stage.path("hall.toml"), HALL).unwrap();
        let text = serde_json::to_string(&settings).unwrap();
        std::fs::write(stage.path("settings.json"), text).unwrap();
        stage
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn setup(&self) -> Setup {
        Setup {
            program: PROGRAM.into(),
            set_up: self.path("hall.toml"),
            settings: self.path("settings.json"),
            plugins: vec![("astack-testplug".to_owned(), self.plugin.clone())],
            card: Card::Clock { hears: 0.5 },
            log: Some(self.path("logs")),
        }
    }

    fn settings(&self) -> Settings {
        let text = std::fs::read(self.path("settings.json")).unwrap();
        serde_json::from_slice(&text).unwrap()
    }

    /// What the sound wrote into its log.
    fn log(&self, program: &str) -> String {
        let files = std::fs::read_dir(self.path("logs")).unwrap();
        let files = files.map(|file| file.unwrap().path());
        let of = files.filter(|file| {
            file.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(program)
        });
        of.map(|file| std::fs::read_to_string(file).unwrap())
            .collect()
    }
}

fn until(mixer: &Mixer, what: &str, is: impl Fn(&Stands) -> bool) -> Stands {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let stands = mixer.stands();
        if is(&stands) {
            return stands;
        }
        assert!(Instant::now() < end, "{what}: {stands:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn until_levels(mixer: &Mixer, voice: f32, band: f32) -> Stands {
    until(mixer, "levels", |stands| {
        let wanted = [[voice; 2], [band; 2]];
        let pairs = stands.levels.iter().flatten().zip(wanted.iter().flatten());
        stands.levels.len() == 2 && { pairs }.all(|(a, b)| (a - b).abs() < 1e-4)
    })
}

fn change(strip: &str, what: What) -> Change {
    Change {
        strip: strip.to_owned(),
        what,
    }
}

/// As a crash would, or a program that hangs.
fn signal(stands: &Stands, signal: &str) {
    let process = stands.process.unwrap().to_string();
    #[cfg(unix)]
    let mut command = Command::new("kill");
    #[cfg(unix)]
    command.args([signal, &process]);
    #[cfg(windows)]
    let mut command = Command::new("taskkill");
    #[cfg(windows)]
    command.args(["/F", "/PID", &process]).stdout(Stdio::null());
    assert!(command.status().unwrap().success(), "{signal}");
}

#[test]
fn a_crash_of_the_sound_costs_a_moment_and_no_setting() {
    let stage = Stage::new();
    let mixer = Mixer::start(stage.setup()).unwrap();
    let first = until_levels(&mixer, 0.125, 0.5);
    assert_eq!(first.starts, 1);
    until(&mixer, "it plays", |stands| {
        stands.sound.as_ref().is_some_and(|now| now.plays)
    });
    mixer
        .change(vec![
            change("voice", What::FaderDb(Some(6.0))),
            change("band", What::Muted(true)),
        ])
        .unwrap();
    until_levels(&mixer, 0.125 * 10f32.powf(0.3), 0.0);

    signal(&first, "-KILL");
    until(&mixer, "its end", |stands| stands.process != first.process);
    // Nobody waits for it with a change.
    mixer
        .change(vec![change("band", What::Muted(false))])
        .unwrap();
    let second = until_levels(&mixer, 0.125 * 10f32.powf(0.3), 0.5);
    assert_eq!(second.starts, 2);
    assert!(second.process.is_some() && second.process != first.process);

    let wrong = vec![
        change("band", What::Muted(true)),
        change("nobody", What::Muted(true)),
    ];
    let why = mixer.change(wrong).unwrap_err();
    assert_eq!(why, ["there is no strip nobody"]);
    until_levels(&mixer, 0.125 * 10f32.powf(0.3), 0.5);
}

#[test]
fn settings_are_kept_and_it_comes_back_with_them() {
    let stage = Stage::new();
    let mixer = Mixer::start(stage.setup()).unwrap();
    until_levels(&mixer, 0.125, 0.5);
    mixer
        .change(vec![change("band", What::Muted(true))])
        .unwrap();
    assert!(!stage.settings().strips["band"].muted, "it waits for more");
    let changed = Instant::now();
    while !stage.settings().strips["band"].muted {
        assert!(changed.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    }
    // What is changed last is written at the end at once.
    mixer
        .change(vec![change("voice", What::FaderDb(None))])
        .unwrap();
    drop(mixer);
    assert_eq!(stage.settings().strips["voice"].fader_db, None);
    assert!(
        stage
            .log("sound")
            .contains("the server is gone, and the sound ends")
    );

    let mixer = Mixer::start(stage.setup()).unwrap();
    until_levels(&mixer, 0.0, 0.0);
}

#[cfg(unix)]
#[test]
fn a_sound_that_hangs_is_started_again() {
    let stage = Stage::new();
    let mixer = Mixer::start(stage.setup()).unwrap();
    let first = until_levels(&mixer, 0.125, 0.5);
    signal(&first, "-STOP");
    until(&mixer, "another one", |stands| stands.starts == 2);
    until_levels(&mixer, 0.125, 0.5);
}

#[test]
fn a_sound_that_ends_at_once_is_not_started_all_the_time() {
    let stage = Stage::new();
    let mut setup = stage.setup();
    // The plug-ins want the program itself, so this has none.
    std::fs::write(
        stage.path("hall.toml"),
        "name = \"T\"\nrate = 96000\nblock = 128\n",
    )
    .unwrap();
    std::fs::write(stage.path("settings.json"), "{\"strips\":{}}").unwrap();
    setup.program = if cfg!(windows) { "whoami" } else { "true" }.into();
    let mixer = Mixer::start(setup).unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    let starts = mixer.stands().starts;
    assert!((2..=3).contains(&starts), "{starts}");
}

#[test]
fn what_is_missing_is_told() {
    let why = |stage: &Stage| Mixer::start(stage.setup()).err().unwrap().to_string();
    let stage = Stage::new();
    std::fs::write(stage.path("settings.json"), "{").unwrap();
    assert!(
        why(&stage).starts_with("the settings do not read ("),
        "{}",
        why(&stage)
    );
    let stage = Stage::new();
    std::fs::remove_file(stage.path("settings.json")).unwrap();
    assert!(
        why(&stage).contains("settings.json: there are no settings"),
        "{}",
        why(&stage)
    );
    std::fs::remove_file(stage.path("hall.toml")).unwrap();
    assert!(why(&stage).contains("hall.toml: "), "{}", why(&stage));
}

#[test]
fn the_program_runs_until_it_is_ended_and_its_sound_ends_with_it() {
    let stage = Stage::new();
    let setup = stage.setup();
    let mut program = Command::new(PROGRAM);
    program.arg("--set-up").arg(&setup.set_up);
    program.arg("--settings").arg(&setup.settings);
    program.arg("--log").arg(stage.path("logs"));
    program.args(["--hears", "0.5"]);
    let without = program.stderr(Stdio::piped()).output().unwrap();
    let said = String::from_utf8_lossy(&without.stderr).into_owned();
    assert!(
        !without.status.success() && said.contains("where is the plug-in"),
        "{said}"
    );

    program.arg("--plugin");
    program.arg(format!("astack-testplug={}", stage.plugin.display()));
    let mut child = program.spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    let says = |words: &str| {
        while !(stage.log("mixer") + &stage.log("sound")).contains(words) {
            assert!(Instant::now() < end, "{words}: {}", stage.log("mixer"));
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    says("plays: true");
    assert!(child.try_wait().unwrap().is_none());
    child.kill().unwrap();
    child.wait().unwrap();
    says("the server is gone, and the sound ends");
}
