//! The process with the sound from its first line to its last, with a clock for a card.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test may fail this way"
)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Lines, PipeReader, PipeWriter, Write, pipe};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mm_settings::{Change, Settings, StripSettings, What};
use mm_sound::{Card, FromSound, Now, SoundError, Start, ToSound, run};

const SET_UP: &str = r#"
name = "Test"
rate = 96000
block = 128

[[strip]]
id = "voice"
name = "Voice"
kind = "input"
card = [1]

[[strip]]
id = "hall"
name = "Hall"
kind = "bus"
strips = ["voice@after-mute"]

[[output]]
name = "Hall"
card = [1, 2]
from = "hall@after-mute"
"#;

fn settings() -> Settings {
    let strip = StripSettings {
        trim_db: 0.0,
        pan: 0.0,
        fader_db: Some(0.0),
        muted: false,
        devices: BTreeMap::new(),
    };
    let strips = ["voice", "hall"].map(|id| (id.to_owned(), strip.clone()));
    Settings {
        strips: BTreeMap::from(strips),
    }
}

fn start(card: Card) -> Start {
    Start {
        set_up: SET_UP.to_owned(),
        settings: settings(),
        doors: Vec::new(),
        card,
    }
}

struct Played {
    to: Option<PipeWriter>,
    /// What it said last of how it stands.
    now: Now,
    /// How often it told levels.
    levels: usize,
    from: Lines<BufReader<PipeReader>>,
    ended: JoinHandle<Result<(), SoundError>>,
}

impl Played {
    fn new(first: &ToSound) -> Self {
        let (input, to) = pipe().unwrap();
        let (from, output) = pipe().unwrap();
        let mut played = Self {
            to: Some(to),
            now: Now::default(),
            levels: 0,
            from: BufReader::new(from).lines(),
            ended: std::thread::spawn(move || run(input, output)),
        };
        played.say(&serde_json::to_string(first).unwrap());
        played
    }

    fn say(&mut self, line: &str) {
        writeln!(self.to.as_mut().unwrap(), "{line}").unwrap();
    }

    /// The first word that is the one looked for.
    fn until<T>(&mut self, look: impl Fn(FromSound) -> Option<T>) -> T {
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            let line = self.from.next().unwrap().unwrap();
            let word = serde_json::from_str(&line).unwrap();
            match &word {
                FromSound::Now(now) => self.now = now.clone(),
                FromSound::Levels(_) => self.levels += 1,
            }
            if let Some(found) = look(word) {
                return found;
            }
        }
        panic!("it was not said")
    }

    fn until_levels(&mut self, wanted: [[f32; 2]; 2]) {
        let close =
            |(a, b): (&[f32; 2], &[f32; 2])| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4);
        self.until(|word| match word {
            FromSound::Levels(levels) => levels.iter().zip(&wanted).all(close).then_some(()),
            FromSound::Now(_) => None,
        });
    }
}

#[test]
fn it_plays_and_takes_changes_until_nobody_speaks_to_it() {
    let mut played = Played::new(&ToSound::Start(Box::new(start(Card::Clock { hears: 0.5 }))));
    played.until_levels([[0.5; 2]; 2]);
    while !played.now.plays {
        played.until(Some);
    }
    // At once, and not when it is looked for the next time a second later.
    assert!(played.levels < 15, "{}", played.levels);
    let now = &played.now;
    assert_eq!((&now.because, now.resets), (&None, 0));
    assert_eq!(now.broken, []);
    // What makes no sense is told in the log, and the sound goes on.
    played.say("what?");
    let change = |strip: &str, what| Change {
        strip: strip.to_owned(),
        what,
    };
    for (changes, levels) in [
        (vec![change("voice", What::Muted(true))], [[0.0; 2]; 2]),
        (
            vec![
                change("nobody", What::Pan(0.0)),
                change("voice", What::Muted(false)),
            ],
            [[0.0; 2]; 2],
        ),
        (
            vec![
                change("voice", What::Muted(false)),
                change("hall", What::FaderDb(None)),
            ],
            [[0.5; 2], [0.0; 2]],
        ),
    ] {
        played.say(&serde_json::to_string(&ToSound::Change(changes)).unwrap());
        played.until_levels(levels);
    }
    drop(played.to.take());
    played.ended.join().unwrap().unwrap();
}

#[test]
fn levels_come_thirty_times_a_second() {
    let mut played = Played::new(&ToSound::Start(Box::new(start(Card::Clock { hears: 0.5 }))));
    let levels = |word| matches!(word, FromSound::Levels(_)).then_some(());
    played.until(levels);
    let began = Instant::now();
    (0..15).for_each(|_| played.until(levels));
    let took = began.elapsed();
    assert!(took >= Duration::from_millis(450), "{took:?}");
}

#[test]
fn a_card_that_is_not_there_is_told() {
    let mut played = Played::new(&ToSound::Start(Box::new(start(Card::Asio(
        "No card".into(),
    )))));
    let now = played.until(|word| match word {
        FromSound::Now(now) => now.because.is_some().then_some(now),
        FromSound::Levels(_) => None,
    });
    assert!(!now.plays, "{now:?}");
    assert_eq!(
        Now {
            because: None,
            ..now
        },
        Now::default()
    );
}

#[test]
fn what_cannot_begin_says_why() {
    let other = |change: &dyn Fn(&mut Start)| {
        let mut start = start(Card::Clock { hears: 0.0 });
        change(&mut start);
        serde_json::to_string(&ToSound::Start(Box::new(start))).unwrap()
    };
    for (first, why) in [
        (String::new(), "the first line is no start: nothing came"),
        (
            r#"{"change":[]}"#.into(),
            "the first line is no start: it is a change",
        ),
        ("{}".into(), "the first line is no start: "),
        (
            other(&|start| start.set_up = String::new()),
            "the set-up file is wrong: TOML parse error",
        ),
        (
            other(&|start| start.settings = Settings::default()),
            "the settings are not those of this set-up file",
        ),
    ] {
        let line = first.clone() + if first.is_empty() { "" } else { "\n" };
        let error = run(std::io::Cursor::new(line), Vec::new()).unwrap_err();
        assert!(error.to_string().starts_with(why), "{error}");
    }
}

#[test]
fn it_ends_when_nobody_listens() {
    let first = ToSound::Start(Box::new(start(Card::Clock { hears: 0.5 })));
    let Played {
        to, from, ended, ..
    } = Played::new(&first);
    drop(from);
    ended.join().unwrap().unwrap();
    drop(to);
}
