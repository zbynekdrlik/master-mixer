//! A chain of two plug-ins in a process of its own, opened and entered.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test may fail this way"
)]

use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use astack_testplug::{CRASH, Settings};
use mm_mix::{Chain, Hosted};
use mm_plugins::{PluginError, Plugins, enter, open};
use mm_settings::PluginState;
use mm_site::Site;

const BLOCK: usize = 128;
/// On a computer that has much else to do.
const LONG: Duration = Duration::from_secs(20);

fn main() -> ExitCode {
    if let Some(code) = astack_host::run_if_helper() {
        return code;
    }
    // One after the other: each one starts a process.
    sound_goes_through_and_is_counted();
    what_is_not_there_is_told();
    println!("ok");
    ExitCode::SUCCESS
}

fn site() -> Site {
    Site::parse("name = \"Test\"\nrate = 96000\nblock = 128\n").unwrap()
}

fn chain(name: &str) -> Chain {
    let plugin = |device: &str, gain| Hosted {
        device: device.to_owned(),
        name: name.to_owned(),
        state: PluginState(
            Settings {
                gain,
                ..Settings::default()
            }
            .to_state(),
        ),
    };
    Chain {
        strip: "voice".to_owned(),
        plugins: vec![plugin("filter", 0.5), plugin("eq", 0.25)],
        key: None,
        without_db: -20.0,
    }
}

fn opened(folder: &Path, name: &str) -> Result<Plugins, PluginError> {
    let file = astack_testplug::install(folder).unwrap();
    let files = [(name.to_owned(), file)];
    open(
        &std::env::current_exe().unwrap(),
        &[chain(name)],
        &files,
        &site(),
    )
}

fn sound_goes_through_and_is_counted() {
    let folder = tempfile::tempdir().unwrap();
    let chains = [chain("astack-testplug")];
    let plugins = opened(folder.path(), "astack-testplug").unwrap();
    let names: Vec<(&str, usize)> = (plugins.names())
        .map(|(strip, names)| (strip, names.len()))
        .collect();
    assert_eq!(names, [("voice", 2)]);
    let doors = plugins.doors();
    let mut inside = enter(&chains, &doors).unwrap();
    let why = enter(&chains, &doors).err().unwrap().to_string();
    assert!(
        why.starts_with("voice: astack-testplug, astack-testplug: "),
        "{why}"
    );

    let chain = &mut inside[0];
    let mut play = |value: f64| {
        let sound = [value; BLOCK];
        chain.hand([&sound, &sound], [&[], &[]]);
        let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
        chain.take([&mut left, &mut right], Instant::now() + LONG);
        left[BLOCK - 1]
    };
    // The first blocks of a new process are silent.
    let heard: Vec<f64> = (0..20).map(|_| play(0.8)).collect();
    assert!(
        heard[15..].iter().all(|heard| (heard - 0.1).abs() < 1e-6),
        "{heard:?}"
    );
    assert_eq!(plugins.problems(20), [""; 0]);
    let passed_by: Vec<_> = plugins.passed_by().collect();
    let devices = ["filter".to_owned(), "eq".to_owned()];
    assert_eq!(passed_by, [("voice", devices.as_slice(), None)]);
    // Gone: the voice goes on at the level that the chain says.
    play(CRASH);
    play(0.8);
    let heard = play(0.8);
    assert!((heard - 0.08).abs() < 1e-6, "{heard}");
    let problems = plugins.problems(23);
    let told = "voice: astack-testplug, astack-testplug: ";
    assert!(
        problems.len() == 1 && problems[0].starts_with(told),
        "{problems:?}"
    );
    assert!(
        problems[0].ends_with(" of 23 blocks went past them"),
        "{problems:?}"
    );
}

fn what_is_not_there_is_told() {
    let folder = tempfile::tempdir().unwrap();
    let chains = [chain("astack")];
    let why = open(Path::new("none"), &chains, &[], &site())
        .err()
        .unwrap();
    assert_eq!(why.to_string(), "where is the plug-in astack?");
    // A part of its name is not its name.
    let why = opened(folder.path(), "astack").err().unwrap().to_string();
    let told = "voice: astack, astack: the file has astack-testplug ";
    assert!(
        why.starts_with(told) && why.ends_with(", not astack"),
        "{why}"
    );
    let why = enter(&chains, &[]).err().unwrap().to_string();
    assert_eq!(why, "0 chains of plug-ins are open, and there are 1");
}
