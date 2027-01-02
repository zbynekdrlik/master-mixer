//! The filters as the mixer has them: with their threads, and the real network.

#![allow(clippy::unwrap_used, reason = "a test may fail this way")]

use std::f64::consts::TAU;
use std::path::Path;
use std::time::{Duration, Instant};

use astack_beside::Relay;
use astack_core::Beside;
use mm_dfb::{Filters, open};
use mm_mix::Filter;
use mm_settings::{Change, DeviceSettings, DfbSettings, Values, What};

const RATE: u32 = 96_000;
const BLOCK: usize = 128;
/// There is no network in this folder, so it is dfb's own.
const NOWHERE: &str = "nowhere";
/// A block that is not there by then never comes.
const PATIENCE: Duration = Duration::from_secs(20);

fn filter(strip: &str) -> Filter {
    Filter {
        strip: strip.into(),
        device: "dfb".into(),
        set: DfbSettings {
            pa_after_ms: 5.0,
            quieter_there: false,
        },
        on: true,
        is_muted: false,
        without_db: -12.0,
        processors: Vec::new(),
    }
}

fn opened(filters: &[Filter]) -> (Vec<Relay>, Filters) {
    opened_in(Path::new(NOWHERE), filters)
}

fn opened_in(folder: &Path, filters: &[Filter]) -> (Vec<Relay>, Filters) {
    let (relays, filters) = open(filters, (RATE, BLOCK), folder).unwrap();
    (relays, filters.unwrap())
}

/// A tone with overtones that gets louder and quieter, as somebody who sings.
fn voice(nth: u64) -> f64 {
    let t = TAU * nth as f64 / f64::from(RATE);
    let tones = (1..9).map(|k| (180.0 * t * f64::from(k)).sin() / f64::from(k));
    0.05 * tones.sum::<f64>() * (1.0 + 0.5 * (3.0 * t).sin())
}

/// What comes out of a filter for so many blocks of the voice, and the voice itself.
fn play(relay: &mut Relay, from: u64, blocks: u64) -> (Vec<f64>, Vec<f64>) {
    let (mut heard, mut sound) = (Vec::new(), Vec::new());
    for block in from..from + blocks {
        let start = block * BLOCK as u64;
        let coming: Vec<f64> = (start..).take(BLOCK).map(voice).collect();
        let silent = [0.0; BLOCK];
        relay.hand([&coming, &coming], [&silent, &silent]);
        let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
        relay.take([&mut left, &mut right], Instant::now() + PATIENCE);
        assert_eq!(left, right);
        heard.extend(left);
        sound.extend(coming);
    }
    (heard, sound)
}

fn change(strip: &str, what: What) -> Change {
    let strip = strip.into();
    Change { strip, what }
}

fn switch(on: bool) -> What {
    let values = Values::Dfb(filter("").set);
    What::Device {
        id: "dfb".into(),
        set: DeviceSettings { on, values },
    }
}

/// The highest of each five milliseconds.
fn peaks(sound: &[f64]) -> Vec<f64> {
    let peak = |part: &[f64]| part.iter().fold(0.0, |peak: f64, s| peak.max(s.abs()));
    sound.chunks(RATE as usize / 200).map(peak).collect()
}

#[test]
fn one_that_is_off_is_not_there_and_switching_it_is_no_hole() {
    let (mut relays, mut filters) = opened(&[filter("one"), filter("two")]);
    let mut second = relays.pop().unwrap();
    let mut first = relays.pop().unwrap();
    play(&mut first, 0, 100);
    // Of the other strip, of another device, and of another sort: nothing for it.
    filters.change(&[
        change("two", switch(false)),
        change("one", What::TrimDb(3.0)),
        change(
            "one",
            What::Device {
                id: "gate".into(),
                set: DeviceSettings {
                    on: false,
                    values: Values::GainDb(0.0),
                },
            },
        ),
    ]);
    let words = |filters: &mut Filters| -> Vec<String> {
        let all = filters.look().into_iter().map(|does| {
            assert_eq!((&*does.device, does.past), ("dfb", None));
            format!("{}: {}", does.strip, does.word)
        });
        all.collect()
    };
    play(&mut first, 100, 10);
    play(&mut second, 0, 10);
    assert_eq!(words(&mut filters), ["one: waits", "two: off"]);

    filters.change(&[change("one", switch(false))]);
    let (heard, sound) = play(&mut first, 110, 100);
    let close = |heard: &[f64], sound: &[f64]| {
        let pairs = heard.iter().zip(sound);
        pairs.fold(0.0, |most: f64, (a, b)| most.max((a - b).abs()))
    };
    // 10 ms of it is the way from the one to the other.
    let after = BLOCK * 10;
    assert!(close(&heard[after..], &sound[after..]) < 1e-7);
    filters.change(&[change("one", switch(true))]);
    let (again, _) = play(&mut first, 210, 100);
    let lowest = |all: &[f64]| peaks(all).into_iter().fold(f64::INFINITY, f64::min);
    for part in [&heard, &again] {
        let db = 20.0 * (lowest(part) / lowest(&sound)).log10();
        assert!(db > -3.0, "{db} dB while it was switched");
    }
    assert_eq!(words(&mut filters), ["one: waits", "two: off"]);
    assert!(filters.problems().is_empty());
}

/// dfb is told of the mute, also of one from the start, and closes within 10 ms.
#[test]
fn the_mute_of_its_strip_reaches_it() {
    let muted = Filter {
        is_muted: true,
        ..filter("one")
    };
    let (mut relays, filters) = opened(&[muted]);
    let (heard, _) = play(&mut relays[0], 0, 100);
    assert!(peaks(&heard).last().unwrap() < &1e-9);
    filters.change(&[change("one", What::Muted(false))]);
    let (heard, _) = play(&mut relays[0], 100, 100);
    assert!(peaks(&heard).last().unwrap() > &0.01);
    filters.change(&[change("one", What::Muted(true))]);
    let (heard, _) = play(&mut relays[0], 200, 100);
    assert!(peaks(&heard).last().unwrap() < &1e-9);
}

#[test]
fn what_it_was_late_with_is_told() {
    let (mut relays, mut filters) = opened(&[filter("one")]);
    play(&mut relays[0], 0, 10);
    let past = |filters: &mut Filters| filters.look().remove(0).past;
    assert_eq!(past(&mut filters), None);
    // Each is to be there at once, and on a busy computer one or another is.
    let sound = [0.1; BLOCK];
    for _ in 0..50 {
        relays[0].hand([&sound, &sound], [&sound, &sound]);
        let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
        relays[0].take([&mut left, &mut right], Instant::now());
    }
    let late = past(&mut filters).unwrap();
    // It is left out for a while then.
    let why = "it does not keep up (blocks without it: ";
    assert!(late.starts_with(why), "{late}");
    assert_eq!(past(&mut filters), None);
    // These are since the start.
    let problem = filters.problems().remove(0);
    let is_whole = problem.starts_with(&format!("one: dfb: {why}")) && problem.ends_with("of 60)");
    assert!(is_whole, "{problem}");
}

#[test]
fn the_log_hears_of_those_that_did_something() {
    let off = Filter {
        on: false,
        ..filter("off")
    };
    let (mut relays, mut filters) = opened(&[filter("one"), off]);
    assert_eq!(filters.report(), [""; 0]);
    for relay in &mut relays {
        // One that sleeps wakes for a step now and then.
        play(relay, 0, 300);
    }
    filters.look();
    let told = filters.report();
    assert!(
        told[0].starts_with("one: dfb: 300 steps: median "),
        "{told:?}"
    );
    let blocks = "of 300 blocks since the start 0 went past it, 0 of them as it was late";
    assert!(told[0].ends_with(blocks), "{told:?}");
    assert_eq!(told.len(), 1);
    assert_eq!(filters.report(), [""; 0]);
}

#[test]
fn what_cannot_be_is_told_with_its_name() {
    let error = open(&[filter("one")], (44_100, BLOCK), Path::new(NOWHERE)).err();
    let words = "one: dfb: it works at 48 and 96 kHz, not at 44100 Hz";
    assert_eq!(error.unwrap().to_string(), words);
}

/// It is worth more than its place.
#[test]
fn a_filter_whose_processors_are_not_there_plays_on_others() {
    let nowhere = Filter {
        processors: vec![64],
        ..filter("one")
    };
    let (mut relays, mut filters) = opened(&[nowhere]);
    play(&mut relays[0], 0, 20);
    let does = filters.look().remove(0);
    assert_eq!((does.past, does.is_out), (None, false));
}

/// Somebody copies it into the folder while the mixer plays.
#[test]
fn another_network_is_taken_while_it_plays() {
    let folder = tempfile::tempdir().unwrap();
    let (mut relays, mut filters) = opened_in(folder.path(), &[filter("one"), filter("two")]);
    filters.change(&[change("two", switch(false))]);
    let mut blocks = 0;
    let mut heard = Vec::new();
    let mut play_on = |filters: &mut Filters, looks: usize| {
        for _ in 0..looks {
            for relay in &mut relays {
                let (sound, _) = play(relay, blocks, 20);
                heard.push(sound);
            }
            blocks += 20;
            for does in filters.look() {
                assert_eq!((does.past, does.is_out), (None, false));
            }
        }
    };
    play_on(&mut filters, 5);
    // One that is none changes nothing.
    let file = folder.path().join("voice.dfnn");
    std::fs::write(&file, b"it is none").unwrap();
    let until = Instant::now() + PATIENCE;
    while filters.unused().is_none() {
        assert!(Instant::now() < until);
        play_on(&mut filters, 1);
    }
    let why = filters.unused().unwrap();
    assert!(why.contains("voice.dfnn: "), "{why}");
    play_on(&mut filters, 5);
    let steps = |filters: &mut Filters| filters.report().concat();
    let told = steps(&mut filters);
    let played = told.split(" blocks since the start 0 went past it").next();
    let played = played.and_then(|told| told.rsplit(' ').next()).unwrap();
    assert!(played.parse::<u64>().unwrap() >= 200, "{told}");
    let other = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/other.dfnn");
    std::fs::copy(other, file).unwrap();
    let until = Instant::now() + PATIENCE;
    loop {
        play_on(&mut filters, 1);
        // The next ones count anew.
        let told = steps(&mut filters);
        if told.contains("of 20 blocks since the start") || told.contains("of 0 blocks") {
            break;
        }
        assert!(Instant::now() < until, "{told}");
    }
    assert_eq!(filters.unused(), None);
    play_on(&mut filters, 5);
    // The one that was switched off is so again, and the other one has no hole.
    let does = filters.look();
    assert_eq!([&*does[0].word, &*does[1].word], ["waits", "off"]);
    let one: Vec<f64> = heard.iter().step_by(2).skip(1).flatten().copied().collect();
    let lowest = peaks(&one).into_iter().fold(f64::INFINITY, f64::min);
    assert!(lowest > 0.005, "{lowest}");
    assert!(filters.problems().is_empty(), "{:?}", filters.problems());
}

/// It plays all the same, with the network that is built in.
#[test]
fn a_network_that_is_none_is_told_from_the_start_until_it_is_gone() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("voice.dfnn");
    std::fs::write(&file, b"it is none").unwrap();
    let (mut relays, mut filters) = opened_in(folder.path(), &[filter("one")]);
    assert!(filters.unused().is_some());
    play(&mut relays[0], 0, 20);
    assert_eq!(filters.look().remove(0).past, None);
    std::fs::remove_file(file).unwrap();
    let until = Instant::now() + PATIENCE;
    while filters.unused().is_some() {
        assert!(Instant::now() < until);
        filters.look();
        std::thread::sleep(Duration::from_millis(10));
    }
}
