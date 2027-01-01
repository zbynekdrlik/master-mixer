//! Listening beside the thread of the sound: how loud each strip is, and the sound of
//! the places that somebody wants to hear.

use std::time::{Duration, Instant, SystemTime};

use astack_graph::Ears;
use astack_loudness::LoudnessWindow;
use mm_mix::{Controls, Listeners};
use mm_site::Tap;

use crate::wire::{FromSound, Heard, Loud};

/// How often loudness is told. Surfaces get it 5 times a second.
const TELLS: Duration = Duration::from_millis(200);
/// So much sound is played until a listener has surely left its place: 5 ms it goes
/// out, and that begins with a block.
const LEAVES_MS: u32 = 40;

pub(crate) struct Listening {
    rate: u32,
    loudness: Vec<(Ears, LoudnessWindow)>,
    sounds: Vec<Sound>,
    /// The places that somebody wants to hear and nobody listens to yet.
    waiting: Vec<Tap>,
    /// As much as waits at most.
    room: Vec<f32>,
    tells: Instant,
}

/// One that can listen to any place.
struct Sound {
    ears: Ears,
    at: At,
}

enum At {
    Nowhere,
    Place(Tap, Count),
    /// What it hears is still of the place before, until so many frames are played.
    Leaves(u32),
}

/// The frames of a place since it is listened to.
#[derive(Debug, Default)]
struct Count {
    frames: u64,
    /// How many were lost by then, ever.
    lost: u64,
    /// When the first one was. Whatever comes late only makes it earlier.
    began: Option<SystemTime>,
}

impl Listening {
    pub fn new(listeners: Listeners, rate: u32) -> Self {
        let loudness = listeners.loudness.into_iter();
        let sounds = listeners.sounds.into_iter().map(|ears| Sound {
            ears,
            at: At::Nowhere,
        });
        Self {
            rate,
            loudness: loudness
                .map(|ears| (ears, LoudnessWindow::new(rate)))
                .collect(),
            sounds: sounds.collect(),
            waiting: Vec::new(),
            room: vec![0.0; rate as usize],
            tells: Instant::now(),
        }
    }

    /// Listens to these places and to no other. One that is heard already goes on
    /// without a hole. Of more than there are listeners for the last have to wait.
    pub fn want(&mut self, controls: &mut Controls, mut wanted: Vec<Tap>) {
        for (nth, sound) in self.sounds.iter_mut().enumerate() {
            let At::Place(tap, _) = &sound.at else {
                continue;
            };
            if wanted.contains(tap) {
                wanted.retain(|wanted| wanted != tap);
                continue;
            }
            if let Err(error) = controls.listen(nth, None) {
                tracing::error!(%error, "a listener does not stop");
            }
            sound.at = At::Leaves(self.rate / 1000 * LEAVES_MS);
        }
        self.waiting = wanted;
        self.begin(controls);
    }

    /// Whoever listens nowhere takes the next place that waits.
    fn begin(&mut self, controls: &mut Controls) {
        let mut waiting = std::mem::take(&mut self.waiting).into_iter();
        for (nth, sound) in self.sounds.iter_mut().enumerate() {
            if !matches!(sound.at, At::Nowhere) {
                continue;
            }
            let next = waiting.by_ref().find(|tap| {
                let done = controls.listen(nth, Some(tap));
                if let Err(error) = &done {
                    tracing::error!(%error, "there is nothing to hear");
                }
                done.is_ok()
            });
            let Some(tap) = next else {
                return;
            };
            let count = Count {
                lost: controls.unheard(nth),
                ..Count::default()
            };
            sound.at = At::Place(tap, count);
        }
        self.waiting = waiting.collect();
    }

    /// Takes what came since the last time, and says what there is to tell of it.
    pub fn take(&mut self, controls: &mut Controls) -> Vec<FromSound> {
        let mut told = Vec::new();
        // Loudness is heard all the time, so it says how much was played.
        let mut played = 0;
        for (ears, window) in &mut self.loudness {
            let samples = ears.take(&mut self.room);
            let samples = self.room.get(..samples).unwrap_or_default();
            let side = |nth| -> Vec<f32> { samples.iter().skip(nth).step_by(2).copied().collect() };
            let left = side(0);
            window.feed(&left, &side(1));
            played = left.len() as u32;
        }
        for (nth, sound) in self.sounds.iter_mut().enumerate() {
            let samples = sound.ears.take(&mut self.room);
            let samples = self.room.get(..samples).unwrap_or_default();
            match &mut sound.at {
                At::Nowhere => {}
                At::Leaves(left) => match left.checked_sub(played) {
                    Some(still) => *left = still,
                    None => sound.at = At::Nowhere,
                },
                At::Place(tap, count) => {
                    let unheard = controls.unheard(nth);
                    let heard = count.heard(tap, samples, self.rate, unheard);
                    told.extend(heard.map(FromSound::Heard));
                }
            }
        }
        self.begin(controls);
        let now = Instant::now();
        if self.tells.saturating_duration_since(now).is_zero() {
            self.tells = now + TELLS;
            let loud = self.loudness.iter().map(|(_, window)| Loud {
                short: window.short_term().map(|loud| loud as f32),
                voice: window.voice().map(|loud| loud as f32),
            });
            told.push(FromSound::Loud(loud.collect()));
        }
        told
    }
}

impl Count {
    /// What was just taken. `unheard` is how many frames this listener had no room
    /// for, ever.
    fn heard(&mut self, tap: &Tap, samples: &[f32], rate: u32, unheard: u64) -> Option<Heard> {
        if samples.is_empty() {
            return None;
        }
        let many = samples.len() as u64 / 2;
        let (first, began) = self.next(many, rate, unheard, SystemTime::now())?;
        Some(Heard {
            at: tap.clone(),
            first,
            began_us: began.as_micros() as u64,
            samples: samples.to_vec(),
        })
    }

    /// The number of the first of so many frames that came until now, and when the
    /// frame with the number 0 was.
    fn next(
        &mut self,
        many: u64,
        rate: u32,
        unheard: u64,
        now: SystemTime,
    ) -> Option<(u64, Duration)> {
        let first = self.frames;
        let end = first + many;
        // Lost is what came when all this was waiting already.
        self.frames = end + (unheard - self.lost);
        self.lost = unheard;
        let long = Duration::from_secs_f64(end as f64 / f64::from(rate));
        let began = now.checked_sub(long)?;
        let began = self.began.map_or(began, |before| before.min(began));
        self.began = Some(began);
        let began = began.duration_since(SystemTime::UNIX_EPOCH).ok()?;
        Some((first, began))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use mm_mix::{Mixer, Plan, SOUNDS};
    use mm_settings::{Settings, StripSettings};
    use mm_site::Site;

    use super::*;

    const BLOCK: usize = 128;
    /// Hears so many strips, of which each is this much louder than the one before.
    const STRIPS: usize = 12;
    const STEP: f32 = 0.05;

    /// The mixer, played by hand.
    struct Played {
        sound: mm_mix::Sound,
        controls: Controls,
        listening: Listening,
        start: u64,
    }

    impl Played {
        fn new() -> Self {
            let strips = (1..=STRIPS).map(|nth| {
                format!(
                    "[[strip]]\nid = \"s{nth}\"\nname = \"S\"\nkind = \"input\"\ncard = [{nth}]\n"
                )
            });
            let strips: String = strips.collect();
            let site = format!("name = \"Test\"\nrate = 96000\nblock = {BLOCK}\n{strips}");
            let site = Site::parse(&site).unwrap();
            let strip = StripSettings {
                trim_db: 0.0,
                pan: 0.0,
                fader_db: Some(0.0),
                muted: false,
                devices: std::collections::BTreeMap::new(),
            };
            let strips = site
                .strips
                .iter()
                .map(|has| (has.id.clone(), strip.clone()));
            let settings = Settings {
                strips: strips.collect(),
            };
            let plan = Plan::new(&site, &settings, &[]).unwrap();
            let none: Vec<astack_host::DirectChain> = Vec::new();
            let Mixer {
                sound,
                controls,
                listeners,
            } = plan.build(none).unwrap();
            Self {
                sound,
                controls,
                listening: Listening::new(listeners, 96_000),
                start: 0,
            }
        }

        fn want(&mut self, strips: std::ops::RangeInclusive<usize>) {
            let taps = strips.map(|nth| format!("s{nth}@in").parse().unwrap());
            self.listening.want(&mut self.controls, taps.collect());
        }

        /// Plays so many blocks and takes what was heard only then.
        fn play(&mut self, blocks: usize) -> Vec<Heard> {
            self.pass(blocks);
            let told = self.listening.take(&mut self.controls).into_iter();
            let heard = told.filter_map(|word| match word {
                FromSound::Heard(heard) => Some(heard),
                _ => None,
            });
            heard.collect()
        }

        /// Plays so many blocks, and nobody takes what was heard.
        fn pass(&mut self, blocks: usize) {
            for _ in 0..blocks {
                for nth in 1..=STRIPS {
                    let strip = self.controls.strip(&format!("s{nth}")).unwrap();
                    let to = self.sound.engine.input(strip, BLOCK);
                    for side in to {
                        side.fill(f64::from(STEP) * nth as f64);
                    }
                }
                self.sound.engine.process(self.start, BLOCK, &[]);
                self.start += BLOCK as u64;
            }
        }
    }

    /// The strip's number, and the sound so many times as loud as the quietest.
    fn strip(heard: &Heard) -> usize {
        heard.at.strip.trim_start_matches('s').parse().unwrap()
    }

    #[test]
    fn a_sound_never_comes_under_the_name_of_another_place() {
        let mut played = Played::new();
        played.want(1..=SOUNDS);
        let mut ends = std::collections::BTreeMap::<usize, u64>::new();
        // The last that is wanted is another one each time, and it is taken from it
        // once soon and once late, with nobody listening in between.
        let wishes = [
            (1..=8, 1, 80),
            (2..=9, 30, 5),
            (5..=12, 1, 80),
            (1..=8, 30, 5),
            (3..=4, 2, 40),
        ];
        for (wanted, blocks, times) in wishes {
            played.want(wanted.clone());
            let mut last = Vec::new();
            for _ in 0..times {
                last = played.play(blocks);
                for heard in &last {
                    let loud = STEP * strip(heard) as f32;
                    let (first, rest) = heard.samples.split_first().unwrap();
                    // It comes in from silence, and is never louder than it is.
                    let rises = rest.iter().try_fold(*first, |before, now| {
                        (before - 1e-6..loud + 1e-6).contains(now).then_some(*now)
                    });
                    assert!(rises.is_some(), "{}: {:?}", heard.at, heard.samples);
                    let end = ends.entry(strip(heard)).or_default();
                    if heard.first == 0 {
                        assert!(*first < 0.01, "{}: {first}", heard.at);
                    } else {
                        assert_eq!(heard.first, *end, "{}", heard.at);
                    }
                    *end = heard.first + heard.samples.len() as u64 / 2;
                }
            }
            let mut strips: Vec<usize> = last.iter().map(strip).collect();
            strips.sort_unstable();
            assert_eq!(strips, wanted.collect::<Vec<_>>());
            for heard in &last {
                let loud = STEP * strip(heard) as f32;
                assert!((heard.samples.last().unwrap() - loud).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn more_than_there_are_listeners_for_wait_for_one() {
        let mut played = Played::new();
        played.want(1..=SOUNDS + 1);
        let strips = |heard: Vec<Heard>| heard.iter().map(strip).collect::<Vec<_>>();
        assert_eq!(strips(played.play(1)), [1, 2, 3, 4, 5, 6, 7, 8]);
        played.want(2..=SOUNDS + 1);
        (0..40).for_each(|_| drop(played.play(1)));
        assert_eq!(strips(played.play(1)), [9, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn nothing_of_the_place_before_is_heard_when_the_taker_was_held_up() {
        for blocks in [1, 10, 29, 31, 45, 75] {
            let mut played = Played::new();
            played.want(5..=12);
            (0..40).for_each(|_| drop(played.play(1)));
            played.pass(blocks);
            played.want(1..=8);
            for heard in (0..60).flat_map(|_| played.play(1)) {
                let loud = STEP * strip(&heard) as f32 + 1e-6;
                assert!(
                    heard.samples.iter().all(|sample| *sample <= loud),
                    "{} after {blocks}",
                    heard.at
                );
            }
        }
    }

    #[test]
    fn a_card_that_stood_still_leaves_a_hole_as_long_as_that() {
        let mut played = Played::new();
        played.want(1..=1);
        let before = played.play(1).remove(0);
        let end = Instant::now() + Duration::from_millis(100);
        while Instant::now() < end {
            assert_eq!(played.play(0), []);
            std::thread::sleep(Duration::from_millis(5));
        }
        let after = played.play(1).remove(0);
        let stood = after.first - before.first;
        assert!((9_500..90_000).contains(&stood), "{stood}");
        assert!(before.began_us.abs_diff(after.began_us) < 20_000);
    }

    #[test]
    fn what_nobody_took_is_missing_in_the_numbers() {
        let mut played = Played::new();
        played.want(1..=1);
        let first = played.play(150).remove(0);
        // 200 ms wait, 150 of them had room in whole blocks.
        assert_eq!((first.first, first.samples.len()), (0, 2 * 150 * BLOCK));
        let second = played.play(160).remove(0);
        assert_eq!(
            (second.first, second.samples.len()),
            (19_200, 2 * 150 * BLOCK)
        );
        let third = played.play(1).remove(0);
        assert_eq!(third.first, 19_200 + 160 * 128);
    }

    #[test]
    fn frames_have_numbers_and_the_first_one_a_moment() {
        let mut count = Count {
            lost: 5,
            ..Count::default()
        };
        let ms = Duration::from_millis;
        let mut next = |many, unheard, now: u64| {
            let now = SystemTime::UNIX_EPOCH + ms(now);
            count.next(many, 1000, unheard, now)
        };
        assert_eq!(next(10, 5, 2010), Some((0, ms(2000))));
        // Late by 7 ms, which says nothing of when it was.
        assert_eq!(next(10, 5, 2027), Some((10, ms(2000))));
        // Earlier than thought: the first was late as well.
        assert_eq!(next(10, 9, 2028), Some((20, ms(1998))));
        // Four were lost behind it.
        assert_eq!(next(10, 9, 2042), Some((34, ms(1998))));
    }
}
