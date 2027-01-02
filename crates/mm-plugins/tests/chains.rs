//! Chains of plug-ins, each in a process of its own, opened and entered.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test may fail this way"
)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

#[cfg(unix)]
use astack_host::HostError;
use astack_host::{DirectChain, Event};
use astack_testplug::{CRASH, Settings};
use mm_mix::{Chain, Hosted};
use mm_plugins::{Look, PluginError, Plugins, State, enter, open};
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
    every_strip_has_its_own_chain();
    each_plug_in_is_switched_by_itself();
    one_hears_of_its_switch_and_of_the_mute();
    a_setting_that_a_plug_in_does_not_have_is_told();
    #[cfg(unix)]
    one_that_hangs_holds_nobody_up();
    a_chain_that_is_off_harms_nothing();
    #[cfg(target_os = "linux")]
    nothing_is_left_of_what_was_opened();
    a_window_is_opened_and_closed();
    one_that_cannot_be_loaded_is_passed_by();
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
        on: true,
        switch: None,
        mute: None,
    };
    Chain {
        strip: "voice".to_owned(),
        plugins: vec![plugin("filter", 0.5), plugin("eq", 0.25)],
        key: None,
        without_db: -20.0,
        is_muted: false,
    }
}

fn opened(folder: &Path, name: &str) -> Result<Plugins, PluginError> {
    let file = astack_testplug::install(folder).unwrap();
    let files = [(name.to_owned(), file)];
    running(&[chain(name)], &files)
}

fn running(chains: &[Chain], files: &[(String, PathBuf)]) -> Result<Plugins, PluginError> {
    let mut plugins = open(&std::env::current_exe().unwrap(), chains, files, &site())?;
    plugins.wait()?;
    Ok(plugins)
}

fn sound_goes_through_and_is_counted() {
    let folder = tempfile::tempdir().unwrap();
    let chains = [chain("astack-testplug")];
    let mut plugins = opened(folder.path(), "astack-testplug").unwrap();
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
    let look: Vec<_> = plugins.look().collect();
    assert_eq!((look.len(), look[0].strip), (1, "voice"));
    assert_eq!(
        (look[0].devices, &look[0].state),
        (&["filter".to_owned(), "eq".to_owned()][..], &State::Runs)
    );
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

fn every_strip_has_its_own_chain() {
    let folder = tempfile::tempdir().unwrap();
    let voice = chain("astack-testplug");
    let band = Chain {
        strip: "band".to_owned(),
        plugins: voice.plugins[..1].to_vec(),
        ..voice.clone()
    };
    let chains = [voice, band];
    let file = astack_testplug::install(folder.path()).unwrap();
    let files = [("astack-testplug".to_owned(), file)];
    let mut plugins = running(&chains, &files).unwrap();
    let mut inside = enter(&chains, &plugins.doors()).unwrap();
    let mut play = |nth: usize, value: f64| {
        let (sound, chain): (_, &mut DirectChain) = ([value; BLOCK], &mut inside[nth]);
        chain.hand([&sound, &sound], [&[], &[]]);
        let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
        chain.take([&mut left, &mut right], Instant::now() + LONG);
        left[BLOCK - 1]
    };
    let heard = [(0, 0.1), (1, 0.4)].map(|(nth, wanted)| {
        let heard = (0..20).map(|_| play(nth, 0.8)).last().unwrap();
        (heard - wanted).abs() < 1e-6
    });
    assert_eq!(heard, [true; 2]);
    // What happens to one of them is told of its strip.
    play(1, CRASH);
    let end = Instant::now() + LONG;
    let crashed = loop {
        let passed_by = |look: &Look<'_>| matches!(look.state, State::PassedBy(_));
        if let Some(look) = plugins.look().find(passed_by) {
            break look.strip.to_owned();
        }
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(crashed, "band");
}

fn each_plug_in_is_switched_by_itself() {
    let folder = tempfile::tempdir().unwrap();
    let mut voice = chain("astack-testplug");
    voice.plugins[0].on = false;
    // Two chains of one strip, as sound is taken from between them.
    let behind = Chain {
        plugins: vec![Hosted {
            device: "more".to_owned(),
            ..voice.plugins[1].clone()
        }],
        ..voice.clone()
    };
    let chains = [voice, behind];
    let file = astack_testplug::install(folder.path()).unwrap();
    let files = [("astack-testplug".to_owned(), file)];
    let plugins = running(&chains, &files).unwrap();
    let mut inside = enter(&chains, &plugins.doors()).unwrap();
    let mut play =
        |patience| [0, 1].map(|nth: usize| through_within(&mut inside[nth], 0.8, patience));
    let is = |heard: [f64; 2], wanted: [f64; 2]| {
        let mut both = heard.iter().zip(wanted);
        both.all(|(heard, wanted)| (heard - wanted).abs() < 1e-6)
    };
    let mut until = |wanted| {
        let end = Instant::now() + LONG;
        loop {
            let heard = play(LONG);
            if is(heard, wanted) {
                return;
            }
            assert!(Instant::now() < end, "{heard:?} {wanted:?}");
        }
    };
    until([0.2, 0.2]);
    assert!(plugins.switch("voice", "filter", true));
    until([0.1, 0.2]);
    assert!(plugins.switch("voice", "more", false) && plugins.switch("voice", "eq", false));
    until([0.4, 0.8]);
    for (strip, device) in [("band", "eq"), ("voice", "gate")] {
        assert!(!plugins.switch(strip, device, true), "{strip} {device}");
    }
    // At the end none of them works any more, and each one is passed by: the one that is
    // on at its level for that, and of the one that is off nobody hears it.
    drop(plugins);
    let heard = play(Duration::from_millis(50));
    assert!(is(heard, [0.08, 0.8]), "{heard:?}");
}

/// Each of two plug-ins has its cut, which takes all away: the first one for its switch, and
/// the second one for the mute.
fn one_hears_of_its_switch_and_of_the_mute() {
    let folder = tempfile::tempdir().unwrap();
    let file = astack_testplug::install(folder.path()).unwrap();
    let files = [("astack-testplug".to_owned(), file)];
    let chain = |on: [bool; 2], is_muted| {
        let mut chain = chain("astack-testplug");
        for (plugin, on) in chain.plugins.iter_mut().zip(on) {
            plugin.on = on;
        }
        chain.plugins[0].switch = Some("Cut".to_owned());
        chain.plugins[1].mute = Some("Cut".to_owned());
        [Chain { is_muted, ..chain }]
    };
    for (on, is_muted, wanted) in [
        ([true, true], false, 0.0),
        ([false, true], false, 0.2),
        ([false, true], true, 0.0),
        ([false, false], true, 0.8),
    ] {
        let chains = chain(on, is_muted);
        let plugins = running(&chains, &files).unwrap();
        let mut inside = enter(&chains, &plugins.doors()).unwrap();
        // From the beginning, and not only after a while: before, nothing has come through yet.
        for nth in 0..100 {
            let heard = through(&mut inside[0], 0.8);
            let is = (heard - wanted).abs() < 1e-6;
            assert!(
                is || nth < 50 && heard == 0.0,
                "{on:?} {is_muted} {nth} {heard}"
            );
        }
    }

    let chains = chain([true, true], false);
    let mut plugins = running(&chains, &files).unwrap();
    let mut inside = enter(&chains, &plugins.doors()).unwrap();
    until(&mut inside[0], 0.0);
    assert!(plugins.switch("voice", "filter", false));
    until(&mut inside[0], 0.2);
    plugins.mute("voice", true);
    until(&mut inside[0], 0.0);
    plugins.mute("band", false);
    // It is another process then, and is told all the same.
    let process = process_of(&mut plugins, |event| match event {
        Event::Started { process, .. } => Some(*process),
        _ => None,
    });
    through(&mut inside[0], CRASH);
    let next = process_of(&mut plugins, |event| match event {
        Event::Back { process } => Some(*process),
        _ => None,
    });
    assert_ne!(process, next);
    until(&mut inside[0], 0.0);
    plugins.mute("voice", false);
    until(&mut inside[0], 0.2);
    // That it is off it was told too, and not only passed by.
    let filter = plugins.editor("voice", "filter").unwrap();
    // It is passed by first, and told after that.
    let until_cut = |wanted: f64| {
        let end = Instant::now() + LONG;
        loop {
            let state = filter.save(next).unwrap().unwrap();
            let cut = Settings::from_state(&state.0).unwrap().cut;
            if cut == wanted {
                return;
            }
            assert!(Instant::now() < end, "{cut}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    until_cut(0.0);
    assert!(plugins.switch("voice", "filter", true));
    until(&mut inside[0], 0.0);
    until_cut(1.0);
    assert!(plugins.look().all(|look| look.unset.is_empty()));
    assert!(plugins.switch("voice", "filter", false));
    until(&mut inside[0], 0.2);
    until_cut(0.0);
}

/// The process that one of the events tells of.
fn process_of(plugins: &mut Plugins, is: impl Fn(&Event) -> Option<u32>) -> u32 {
    let end = Instant::now() + LONG;
    loop {
        let told = plugins
            .look()
            .find_map(|look| look.events.iter().find_map(&is));
        if let Some(process) = told {
            return process;
        }
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// It is passed by all the same when it is off.
fn a_setting_that_a_plug_in_does_not_have_is_told() {
    let folder = tempfile::tempdir().unwrap();
    let file = astack_testplug::install(folder.path()).unwrap();
    let files = [("astack-testplug".to_owned(), file)];
    let mut chains = [chain("astack-testplug")];
    let filter = &mut chains[0].plugins[0];
    filter.on = false;
    (filter.switch, filter.mute) = (Some("Amount".to_owned()), Some("Cut".to_owned()));
    let mut plugins = running(&chains, &files).unwrap();
    let mut inside = enter(&chains, &plugins.doors()).unwrap();
    until(&mut inside[0], 0.2);
    let end = Instant::now() + LONG;
    let unset = loop {
        let look = plugins.look().next().unwrap();
        assert_eq!(look.state, State::Runs);
        if let [unset] = look.unset {
            break unset.clone();
        }
        assert!(look.unset.is_empty() && Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(
        unset.starts_with("Amount of astack-testplug ") && unset.contains("no setting Amount"),
        "{unset}"
    );
    // It stays known, also to whoever asks only at the end.
    assert!(plugins.look().all(|look| look.unset.len() == 1));
    let problems = plugins.problems(0);
    assert!(
        matches!(&problems[..], [.., last] if last.ends_with(&unset)),
        "{problems:?}"
    );
}

/// Plays a block of this value through a chain, and gives its last sample.
fn through(chain: &mut DirectChain, value: f64) -> f64 {
    through_within(chain, value, LONG)
}

fn through_within(chain: &mut DirectChain, value: f64, patience: Duration) -> f64 {
    let sound = [value; BLOCK];
    chain.hand([&sound, &sound], [&[], &[]]);
    let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
    chain.take([&mut left, &mut right], Instant::now() + patience);
    left[BLOCK - 1]
}

/// Plays until it sounds like this.
fn until(chain: &mut DirectChain, wanted: f64) {
    let end = Instant::now() + LONG;
    loop {
        let heard = through(chain, 0.8);
        if (heard - wanted).abs() < 1e-6 {
            return;
        }
        assert!(Instant::now() < end, "{heard} and not {wanted}");
    }
}

fn a_chain_that_is_off_harms_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let file = astack_testplug::install(folder.path()).unwrap();
    let files = [("astack-testplug".to_owned(), file)];
    // Off from the beginning, and while it plays.
    for is_first in [true, false] {
        let mut chain = chain("astack-testplug");
        chain
            .plugins
            .iter_mut()
            .for_each(|plugin| plugin.on = !is_first);
        let chains = [chain];
        let plugins = running(&chains, &files).unwrap();
        let mut inside = enter(&chains, &plugins.doors()).unwrap();
        if !is_first {
            until(&mut inside[0], 0.1);
            assert!(plugins.switch("voice", "eq", false));
            until(&mut inside[0], 0.4);
            assert!(plugins.switch("voice", "filter", false));
        }
        until(&mut inside[0], 0.8);
        through(&mut inside[0], CRASH);
        let crashed = Instant::now();
        while crashed.elapsed() < Duration::from_millis(500) {
            let heard = through(&mut inside[0], 0.8);
            // What made it crash is heard as it came in, as late as with the plug-ins.
            let is_as_it_came = (heard - 0.8).abs() < 1e-6 || heard == CRASH;
            assert!(is_as_it_came, "{heard}");
        }
        // It is heard again as soon as one of them is on.
        assert!(plugins.switch("voice", "filter", true));
        until(&mut inside[0], 0.4);
    }
}

/// The next start of a chain hangs, as its plug-in cannot be read.
#[cfg(unix)]
fn one_that_hangs_holds_nobody_up() {
    let folder = tempfile::tempdir().unwrap();
    let file = astack_testplug::install(folder.path()).unwrap();
    let files = [("astack-testplug".to_owned(), file.clone())];
    let voice = chain("astack-testplug");
    let band = Chain {
        strip: "band".to_owned(),
        ..voice.clone()
    };
    let chains = [band, voice];
    let plugins = running(&chains, &files).unwrap();
    let mut inside = enter(&chains, &plugins.doors()).unwrap();
    until(&mut inside[0], 0.1);
    until(&mut inside[1], 0.1);
    let library = library(&file);
    std::fs::remove_file(&library).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&library).status();
    assert!(made.unwrap().success());
    through(&mut inside[0], CRASH);
    until(&mut inside[0], 0.08);
    std::thread::sleep(Duration::from_millis(500));
    for strip in ["band", "voice"] {
        assert!(plugins.switch(strip, "eq", false));
    }
    let began = Instant::now();
    // Its window would be there only when its plug-ins are.
    let window = plugins.editor("band", "eq").unwrap().open();
    assert!(matches!(window, Err(HostError::Down)), "{window:?}");
    until(&mut inside[1], 0.4);
    // And where none is on any more, that is heard at once, whatever its process does.
    assert!(plugins.switch("band", "filter", false));
    until(&mut inside[0], 0.8);
    assert!(began.elapsed() < Duration::from_secs(2));
    let began = Instant::now();
    drop(plugins);
    let took = began.elapsed();
    assert!(took < Duration::from_secs(5), "{took:?}");
}

/// Also while one is switched, and it takes no longer than that.
#[cfg(target_os = "linux")]
fn nothing_is_left_of_what_was_opened() {
    for is_switched in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let mut plugins = opened(folder.path(), "astack-testplug").unwrap();
        let started = plugins.look().flat_map(|look| look.events);
        let mut processes = started.filter_map(|event| match event {
            astack_host::Event::Started { process, .. } => Some(process),
            _ => None,
        });
        let process = processes.next().unwrap();
        drop(processes);
        let is_there = || Path::new(&format!("/proc/{process}")).exists();
        assert!(is_there());
        if is_switched {
            assert!(plugins.switch("voice", "eq", false));
        }
        let began = Instant::now();
        drop(plugins);
        assert!(!is_there(), "switched: {is_switched}");
        let took = began.elapsed();
        assert!(took < Duration::from_secs(1), "{took:?}");
    }
}

/// The file in a plug-in's folder that is loaded.
#[cfg(unix)]
fn library(plugin: &Path) -> std::path::PathBuf {
    if plugin.is_file() {
        return plugin.to_owned();
    }
    let all = std::fs::read_dir(plugin)
        .unwrap()
        .map(|entry| entry.unwrap().path());
    let mut found =
        all.filter(|path| path.is_dir() || path.extension().is_some_and(|is| is == "so"));
    library(&found.next().unwrap())
}

fn a_window_is_opened_and_closed() {
    let folder = tempfile::tempdir().unwrap();
    let mut plugins = opened(folder.path(), "astack-testplug").unwrap();
    for (strip, device) in [("voice", "none"), ("none", "eq")] {
        assert!(plugins.editor(strip, device).is_none());
    }
    let eq = plugins.editor("voice", "eq").unwrap();
    // The plug-in for tests has none as it is here, and to close none is no mistake.
    let why = eq.open().err().unwrap().to_string();
    assert!(!why.contains("do not run"), "{why}");
    eq.close().unwrap();
    assert_eq!(eq.to_string(), "voice: eq");
    // Its own, and not those of the other one in the chain.
    let wanted = chain("").plugins.remove(1).state.0;
    let events: Vec<Event> = plugins.look().flat_map(|look| look.events).collect();
    let started = events.iter().find_map(|event| match event {
        Event::Started { process, .. } => Some(*process),
        _ => None,
    });
    let process = started.unwrap();
    let saved = eq.save(process).unwrap().unwrap().0;
    assert!(saved.starts_with(&wanted), "{saved:?}");
    // What was turned was turned in another one, which crashed.
    assert!(eq.save(process + 1).is_err());
    // Only the one of these plug-ins is this one.
    assert!(eq == plugins.editor("voice", "eq").unwrap());
    let others = tempfile::tempdir().unwrap();
    let others = opened(others.path(), "astack-testplug").unwrap();
    assert!(eq != others.editor("voice", "eq").unwrap());
    drop(plugins);
    let down = "the plug-ins do not run just now";
    assert_eq!(eq.open().err().unwrap().to_string(), down);
    assert_eq!(eq.close().err().unwrap().to_string(), down);
    assert_eq!(eq.save(1).err().unwrap().to_string(), down);
}

fn one_that_cannot_be_loaded_is_passed_by() {
    let folder = tempfile::tempdir().unwrap();
    let file = astack_testplug::install(folder.path()).unwrap();
    let away = folder.path().join("away");
    let band = Chain {
        strip: "band".to_owned(),
        ..chain("other")
    };
    let chains = [chain("astack-testplug"), band];
    let files = [
        ("astack-testplug".to_owned(), file),
        ("other".to_owned(), away),
    ];
    let program = std::env::current_exe().unwrap();
    let mut plugins = open(&program, &chains, &files, &site()).unwrap();
    // Nobody waits for them, and the sound goes through as it can.
    let mut inside = enter(&chains, &plugins.doors()).unwrap();
    let states = |plugins: &mut Plugins| plugins.look().map(|look| look.state).collect::<Vec<_>>();
    assert_eq!(states(&mut plugins)[0], State::Starts);
    assert!(!plugins.are_known());
    until(&mut inside[1], 0.08);
    until(&mut inside[0], 0.1);
    let end = Instant::now() + LONG;
    while !plugins.are_known() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
    let told = states(&mut plugins);
    let State::PassedBy(why) = &told[1] else {
        panic!("{told:?}");
    };
    assert!(why.starts_with("they cannot be loaded: ") && why.contains("away"));
    assert_eq!(told[0], State::Runs);
    let why = plugins.wait().unwrap_err().to_string();
    assert!(why.starts_with("band: other, other: "), "{why}");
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
    let is_told = why.starts_with("voice: astack, astack: the plug-in in ")
        && why.ends_with(" is astack-testplug, not astack");
    assert!(is_told, "{why}");
    let why = enter(&chains, &[]).err().unwrap().to_string();
    assert_eq!(why, "0 chains of plug-ins are open, and there are 1");
}
