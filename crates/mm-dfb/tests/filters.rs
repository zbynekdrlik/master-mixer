//! The filters as the mixer has them: with their threads, and the real network.

#![allow(clippy::unwrap_used, reason = "a test may fail this way")]

use std::f64::consts::TAU;
use std::time::{Duration, Instant};

use astack_beside::Aside;
use astack_core::Beside;
use mm_dfb::{Filters, network, open};
use mm_mix::Filter;
use mm_settings::{Change, DeviceSettings, DfbSettings, Values, What};

const RATE: u32 = 96_000;
const BLOCK: usize = 128;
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

fn opened(filters: &[Filter]) -> (Vec<Aside>, Filters) {
    // There is none in this folder, so it is dfb's own.
    let network = network(std::path::Path::new(env!("CARGO_MANIFEST_DIR")));
    open(filters, (RATE, BLOCK), &network).unwrap()
}

/// A tone with overtones that gets louder and quieter, as somebody who sings.
fn voice(nth: u64) -> f64 {
    let t = TAU * nth as f64 / f64::from(RATE);
    let tones = (1..9).map(|k| (180.0 * t * f64::from(k)).sin() / f64::from(k));
    0.05 * tones.sum::<f64>() * (1.0 + 0.5 * (3.0 * t).sin())
}

/// What comes out of a filter for so many blocks of the voice, and the voice itself.
fn play(aside: &mut Aside, from: u64, blocks: u64) -> (Vec<f64>, Vec<f64>) {
    let (mut heard, mut sound) = (Vec::new(), Vec::new());
    for block in from..from + blocks {
        let start = block * BLOCK as u64;
        let coming: Vec<f64> = (start..).take(BLOCK).map(voice).collect();
        let silent = [0.0; BLOCK];
        aside.hand([&coming, &coming], [&silent, &silent]);
        let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
        aside.take([&mut left, &mut right], Instant::now() + PATIENCE);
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
    let (mut asides, mut filters) = opened(&[filter("one"), filter("two")]);
    let mut second = asides.pop().unwrap();
    let mut first = asides.pop().unwrap();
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
        let all = filters.look().map(|does| {
            assert_eq!((does.device, does.past), ("dfb", None));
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
    let (mut asides, filters) = opened(&[muted]);
    let (heard, _) = play(&mut asides[0], 0, 100);
    assert_eq!(peaks(&heard).last().unwrap(), &0.0);
    filters.change(&[change("one", What::Muted(false))]);
    let (heard, _) = play(&mut asides[0], 100, 100);
    assert!(peaks(&heard).last().unwrap() > &0.01);
    filters.change(&[change("one", What::Muted(true))]);
    let (heard, _) = play(&mut asides[0], 200, 100);
    assert_eq!(peaks(&heard).last().unwrap(), &0.0);
}

#[test]
fn what_it_was_late_with_is_told() {
    let (mut asides, mut filters) = opened(&[filter("one")]);
    play(&mut asides[0], 0, 10);
    let past = |filters: &mut Filters| filters.look().next().unwrap().past;
    assert_eq!(past(&mut filters), None);
    let silent = [0.0; BLOCK];
    asides[0].hand([&silent, &silent], [&silent, &silent]);
    let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
    // It is to be there at once.
    asides[0].take([&mut left, &mut right], Instant::now());
    let late = Some("it was late (blocks: 1)".to_owned());
    assert_eq!(past(&mut filters), late);
    assert_eq!(past(&mut filters), None);
    assert_eq!(filters.problems(), ["one: dfb: it was late (blocks: 1)"]);
}

#[test]
fn the_log_hears_of_those_that_did_something() {
    let off = Filter {
        on: false,
        ..filter("off")
    };
    let (mut asides, mut filters) = opened(&[filter("one"), off]);
    assert_eq!(filters.report(), [""; 0]);
    for aside in &mut asides {
        play(aside, 0, 20);
    }
    filters.look().for_each(drop);
    let told = filters.report();
    assert!(
        told[0].starts_with("one: dfb: 20 steps: median "),
        "{told:?}"
    );
    let blocks = "of 20 blocks since the start 0 went past it, 0 of them as it was late";
    assert!(told[0].ends_with(blocks), "{told:?}");
    assert_eq!(told.len(), 1);
    assert_eq!(filters.report(), [""; 0]);
}

#[test]
fn what_cannot_be_is_told_with_its_name() {
    let network = network(std::path::Path::new("nowhere"));
    let error = open(&[filter("one")], (44_100, BLOCK), &network).err();
    let words = "one: dfb: it works at 48 and 96 kHz, not at 44100 Hz";
    assert_eq!(error.unwrap().to_string(), words);
    let nowhere = Filter {
        processors: vec![64],
        ..filter("one")
    };
    let error = open(&[nowhere], (RATE, BLOCK), &network).err();
    let words = "one: dfb: there is no processor 64: they count from 0 to 63";
    assert_eq!(error.unwrap().to_string(), words);
}
