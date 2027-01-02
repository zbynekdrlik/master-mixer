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

use mm_settings::{Change, DeviceSettings, DfbSettings, Settings, StripSettings, Values, What};
use mm_sound::{Card, FromSound, Now, Playhead, SoundError, Start, ToSound, Wanted, run};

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
        network: "nowhere".into(),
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
    fn until<T>(&mut self, mut look: impl FnMut(FromSound) -> Option<T>) -> T {
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            let line = self.from.next().unwrap().unwrap();
            let word = serde_json::from_str(&line).unwrap();
            match &word {
                FromSound::Now(now) => self.now = now.clone(),
                FromSound::Levels(_) => self.levels += 1,
                FromSound::Loud(_)
                | FromSound::Heard(_)
                | FromSound::Playing(_)
                | FromSound::Filters { .. } => {}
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
            FromSound::Levels(levels) => {
                let is_it = levels.len() == 2 && levels.iter().zip(&wanted).all(close);
                is_it.then_some(())
            }
            _ => None,
        });
    }
}

#[test]
fn it_plays_and_takes_changes_until_nobody_speaks_to_it() {
    let mut played = Played::new(&ToSound::Start(Box::new(start(Card::Clock {
        hears: 0.5,
        opens_ms: 0,
    }))));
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
fn loudness_is_told_before_the_fader_and_after_the_mute() {
    let mut first = start(Card::Clock {
        hears: 0.5,
        opens_ms: 0,
    });
    first.settings.strips.get_mut("voice").unwrap().fader_db = Some(-10.0);
    let mut played = Played::new(&ToSound::Start(Box::new(first)));
    let loud = played.until(|word| match word {
        FromSound::Loud(loud) => loud,
        _ => None,
    });
    let [before, after, bus, hall] = [0, 1, 2, 3].map(|nth| loud[nth].short.unwrap());
    // Two channels of a square wave at -6 dB, and what the standard adds at 1 kHz.
    assert!((before - -3.0).abs() < 1.0, "{before}");
    assert!((before - after - 10.0).abs() < 0.1, "{before} {after}");
    assert!(
        (after - bus).abs() < 0.1 && (bus - hall).abs() < 0.1,
        "{loud:?}"
    );
    assert!(loud[0].voice.is_some());
}

#[test]
fn what_is_played_is_told_with_how_far_it_is_and_only_while_it_plays() {
    let mut first = start(Card::Clock {
        hears: 0.0,
        opens_ms: 0,
    });
    first.set_up = SET_UP.replace("card = [1]\n", "player = true\n");
    let mut played = Played::new(&ToSound::Start(Box::new(first)));
    let strip = || "voice".to_owned();
    let places = |played: &mut Played| {
        let mut told = Vec::new();
        for _ in 0..3 {
            played.until(|word| match word {
                FromSound::Playing(all) => {
                    told.push(all);
                    None
                }
                FromSound::Levels(_) => Some(()),
                _ => None,
            });
        }
        told
    };
    assert_eq!(places(&mut played), [[]; 0]);
    for word in [
        ToSound::Play {
            strip: strip(),
            play: 3,
        },
        ToSound::Feed {
            strip: strip(),
            samples: vec![0.5; 2 * 480],
        },
    ] {
        played.say(&serde_json::to_string(&word).unwrap());
    }
    let wanted = [Playhead {
        strip: strip(),
        play: 3,
        frames: Some(480),
    }];
    played.until(|word| match word {
        FromSound::Playing(all) => (all == wanted).then_some(()),
        _ => None,
    });
    played.say(&serde_json::to_string(&ToSound::Stop { strip: strip() }).unwrap());
    places(&mut played);
    assert_eq!(places(&mut played), [[]; 0]);
}

fn listen(places: &[&str]) -> String {
    let wanted = places.iter().map(|place| Wanted {
        at: place.parse().unwrap(),
        wish: 1,
    });
    serde_json::to_string(&ToSound::Listen(wanted.collect())).unwrap()
}

#[test]
fn a_fader_goes_to_its_level_by_itself() {
    let mut played = Played::new(&ToSound::Start(Box::new(start(Card::Clock {
        hears: 0.5,
        opens_ms: 0,
    }))));
    played.until_levels([[0.5; 2]; 2]);
    played.say(&listen(&["voice@after-fader"]));
    // When it has come in.
    let heard = |word| match word {
        FromSound::Heard(heard) => (heard.first >= 480).then_some(heard),
        _ => None,
    };
    let mut next = played.until(heard).first;
    let fade = |strip: &str, to| ToSound::Fade {
        strip: strip.into(),
        from: 0.0,
        to,
        ms: 300,
    };
    for fade in [fade("nobody", 0.0), fade("voice", -30.0)] {
        played.say(&serde_json::to_string(&fade).unwrap());
    }
    // Nobody says anything more, and no step is heard on its way: 1 dB is 1 ms.
    let (mut before, mut steps, mut ends) = (None, 0, false);
    while !ends {
        let heard = played.until(heard);
        let highs: Vec<f32> = heard.samples.iter().map(|sample| sample.abs()).collect();
        // On a busy computer something may be missing.
        before = before.filter(|_| heard.first == next);
        next = heard.first + highs.len() as u64 / 2;
        for high in highs.iter().step_by(2) {
            let before = before.replace(*high).unwrap_or(*high);
            assert!(
                *high <= before + 1e-6 && *high > before * 0.998,
                "{before} {high}"
            );
            steps += usize::from(*high < before);
        }
        ends = highs
            .iter()
            .all(|high| (high - 0.5 * 0.031_623).abs() < 1e-4);
    }
    assert!(steps > 10_000, "{steps}");
}

#[test]
fn the_sound_of_a_place_is_passed_on_while_it_is_wanted() {
    let mut played = Played::new(&ToSound::Start(Box::new(start(Card::Clock {
        hears: 0.5,
        opens_ms: 0,
    }))));
    let heard = |place: &'static str| {
        move |word| match word {
            FromSound::Heard(heard) => (heard.at.to_string() == place).then_some(heard),
            _ => None,
        }
    };
    let change = Change {
        strip: "voice".into(),
        what: What::FaderDb(Some(-20.0)),
    };
    played.say(&serde_json::to_string(&ToSound::Change(vec![change])).unwrap());
    // It glides there.
    played.until_levels([[0.05; 2]; 2]);
    played.say(&listen(&["voice@before-fader"]));
    let first = played.until(heard("voice@before-fader"));
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_micros() as u64;
    assert!((first.began_us..first.began_us + 20_000_000).contains(&now));
    // Another one beside it, and the first goes on.
    played.say(&listen(&["hall@after-mute", "voice@before-fader"]));
    let (mut next, mut is_other_there) = (first.first + first.samples.len() as u64 / 2, false);
    let mut whole = BTreeMap::new();
    for _ in 0..40 {
        let word = played.until(|word| match word {
            FromSound::Heard(heard) => Some(heard),
            _ => None,
        });
        let high = if word.at.strip == "voice" { 0.5 } else { 0.05 };
        // It comes in from silence within 5 ms, and then it is there.
        let is = |sample: &f32| (sample.abs() - high).abs() < 1e-3;
        let is_whole = whole.entry(word.at.to_string()).or_insert(false);
        let comes = match *is_whole {
            true => 0,
            false => (word.samples.iter().position(is)).unwrap_or(word.samples.len()),
        };
        let mut rest = word.samples.iter().skip(comes);
        assert!(rest.all(is), "{} at {}", word.at, word.first);
        *is_whole |= comes < word.samples.len();
        if word.at.strip == "voice" {
            // What was lost on a busy computer is left out of the count.
            assert!(word.first >= next, "{} {next}", word.first);
            next = word.first + word.samples.len() as u64 / 2;
        } else {
            is_other_there = true;
        }
    }
    assert!(is_other_there && whole.values().all(|is_whole| *is_whole));
    // Nobody wants the first any more, and what is not there is told in the log.
    played.say(&listen(&["hall@after-mute", "nobody@in"]));
    let quiet = Instant::now() + Duration::from_millis(300);
    let mut last = String::new();
    while Instant::now() < quiet {
        last = played.until(|word| match word {
            FromSound::Heard(heard) => Some(heard.at.to_string()),
            _ => None,
        });
    }
    assert_eq!(last, "hall@after-mute");
}

#[test]
fn levels_come_thirty_times_a_second_and_loudness_five() {
    let mut played = Played::new(&ToSound::Start(Box::new(start(Card::Clock {
        hears: 0.5,
        opens_ms: 0,
    }))));
    played.say(&listen(&["voice@in"]));
    // By the time of the sound itself, as this here may be held up.
    let (mut looks, mut levels, mut louds, mut first) = (Vec::new(), 0, 0, None);
    let ms = loop {
        match played.until(Some) {
            FromSound::Heard(heard) => {
                let ms = heard.first / 96;
                let first = *first.get_or_insert(ms);
                if ms >= first + 1500 {
                    break ms - first;
                }
                looks.push(ms);
            }
            FromSound::Levels(_) if first.is_some() => levels += 1,
            FromSound::Loud(_) if first.is_some() => louds += 1,
            _ => {}
        }
    };
    // On a busy computer the sound is taken less often, and they can come only then.
    let (mut due, mut wanted) = (looks[0], 0);
    for at in looks {
        if at >= due {
            due = at.max(due + 30);
            wanted += 1;
        }
    }
    assert!(
        (wanted * 9 / 10 - 1..=ms / 20).contains(&levels),
        "{levels} and not {wanted} in {ms} ms"
    );
    assert!(
        (ms / 600..=ms / 200 + 2).contains(&louds),
        "{louds} in {ms} ms"
    );
}

/// A pipe that breaks in this way at its second word.
struct Breaks(std::io::ErrorKind, usize);

impl Write for Breaks {
    fn write(&mut self, word: &[u8]) -> std::io::Result<usize> {
        self.1 += 1;
        if self.1 > 1 {
            return Err(self.0.into());
        }
        Ok(word.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn only_a_server_that_is_gone_is_no_error() {
    use std::io::ErrorKind::{BrokenPipe, StorageFull};
    let first = ToSound::Start(Box::new(start(Card::Clock {
        hears: 0.5,
        opens_ms: 0,
    })));
    let first = serde_json::to_string(&first).unwrap() + "\n";
    let run = |kind| {
        // Somebody who still speaks.
        let (input, mut to) = pipe().unwrap();
        to.write_all(first.as_bytes()).unwrap();
        run(input, Breaks(kind, 0))
    };
    assert!(run(BrokenPipe).is_ok());
    let ended = run(StorageFull);
    assert!(matches!(ended, Err(SoundError::Pipe(_))), "{ended:?}");
}

#[test]
fn a_card_that_is_not_there_is_told() {
    let mut played = Played::new(&ToSound::Start(Box::new(start(Card::Asio(
        "No card".into(),
    )))));
    let now = played.until(|word| match word {
        FromSound::Now(now) => now.because.is_some().then_some(now),
        _ => None,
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
        let mut start = start(Card::Clock {
            hears: 0.0,
            opens_ms: 0,
        });
        change(&mut start);
        serde_json::to_string(&ToSound::Start(Box::new(start))).unwrap()
    };
    for (first, why) in [
        (String::new(), "the first line is no start: nothing came"),
        (
            r#"{"change":[]}"#.into(),
            "the first line is no start: it is something else",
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
    let first = ToSound::Start(Box::new(start(Card::Clock {
        hears: 0.5,
        opens_ms: 0,
    })));
    let Played {
        to, from, ended, ..
    } = Played::new(&first);
    drop(from);
    ended.join().unwrap().unwrap();
    drop(to);
}

/// dfb on the voice, with what the hall plays as its key.
#[test]
fn what_dfb_does_is_told_and_it_hears_of_changes() {
    let mut first = start(Card::Clock {
        hears: 0.5,
        opens_ms: 0,
    });
    let dfb =
        "devices = [{ id = \"dfb\", own = \"dfb\", key = \"hall@after-mute\", without_db = -12 }]";
    first.set_up = SET_UP.replace("card = [1]\n", &format!("card = [1]\n{dfb}\n"));
    let set = |on| DeviceSettings {
        on,
        values: Values::Dfb(DfbSettings {
            pa_after_ms: 5.0,
            quieter_there: false,
        }),
    };
    let voice = first.settings.strips.get_mut("voice").unwrap();
    voice.devices.insert("dfb".into(), set(false));
    let mut played = Played::new(&ToSound::Start(Box::new(first)));
    // Off it lets the sound through as it is.
    played.until_levels([[0.5; 2]; 2]);
    let does = |word: FromSound| match word {
        FromSound::Filters { all, .. } => Some(all),
        _ => None,
    };
    let told = played.until(does);
    assert_eq!(told.len(), 1);
    assert_eq!((&*told[0].strip, &*told[0].device), ("voice", "dfb"));
    assert_eq!((&*told[0].does, told[0].takes_db), ("off", 0.0));
    let change = Change {
        strip: "voice".into(),
        what: What::Device {
            id: "dfb".into(),
            set: set(true),
        },
    };
    played.say(&serde_json::to_string(&ToSound::Change(vec![change])).unwrap());
    // The loudspeakers play what it lets through, and it looks for them in the microphone.
    played.until(|word| does(word).filter(|all| all[0].does != "off"));
    let is_last = |word: FromSound| does(word).map(|all| all[0].does.clone());
    let word = played.until(is_last);
    assert!(["looks", "knows"].contains(&&*word), "{word}");
}
